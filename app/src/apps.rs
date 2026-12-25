//! Apps: the Start menu's list (written by the `--scan` child into `startmenu.json`), the
//! pinned apps, which open windows belong to which app, starting apps, and their icons (saved
//! as PNGs by the `icons` thread).

use crate::pins::{Entry, Launch, Pin, tidy_pins};
use crate::startmenu::{hash, save_exe_icon, save_icon};
use crate::tasks::Task;
use crate::ui::Item;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

/// Apps that come with Windows: a QA run lists only these (when this PC has them), so its
/// screenshots show the same apps on any PC and nothing of what this one has installed.
const BUILT_IN: &[&str] = &[
    "Calculator", "Camera", "Clock", "Command Prompt", "Control Panel", "File Explorer", "Media Player", "Microsoft Edge", "Microsoft Store", "Notepad", "Paint",
    "Photos", "Settings", "Snipping Tool", "Task Manager", "Terminal", "Windows PowerShell",
];

pub fn only_built_in(entries: Vec<Entry>) -> Vec<Entry> {
    let kept: Vec<Entry> = entries.iter().filter(|e| BUILT_IN.iter().any(|b| b.eq_ignore_ascii_case(&e.name))).cloned().collect();
    if kept.len() >= 5 { kept } else { entries }
}

pub fn load_entries(cache: &Path) -> Vec<Entry> {
    let Ok(text) = std::fs::read_to_string(cache.join("startmenu.json")) else { return Vec::new() };
    let Ok(Value::Array(list)) = serde_json::from_str::<Value>(&text) else { return Vec::new() };
    let mut out: Vec<Entry> = list
        .iter()
        .filter_map(|v| {
            let name = v.get("name")?.as_str()?.to_owned();
            let app_id = v.get("appId")?.as_str()?.to_owned();
            let icon = v.get("icon").and_then(Value::as_str).map(PathBuf::from);
            let exe = v.get("exe").and_then(Value::as_str).map(str::to_lowercase).or_else(|| path_of_app_id(&app_id));
            Some(Entry { name, app_id, icon, exe })
        })
        .collect();
    out.sort_by_key(|e| e.name.to_lowercase());
    out
}

/// A program's path as the pins keep it: lower case.
pub fn plain_path(exe: &str) -> String {
    exe.to_lowercase()
}

/// What an app ID starts, as Explorer names it.
pub fn describe_id(id: &str) -> String {
    format!("shell:AppsFolder\\{id}")
}

/// Whether an app ID is a program's path (Windows' own ID for programs that set none:
/// `{known folder}\dir\program.exe`) rather than one the program chose.
pub fn path_like(app_id: &str) -> bool {
    app_id.starts_with('{') || app_id.contains('\\')
}

/// The program a path-like app ID stands for, lower case.
pub fn path_of_app_id(app_id: &str) -> Option<String> {
    if !path_like(app_id) || !app_id.to_lowercase().ends_with(".exe") {
        return None;
    }
    if let Some(rest) = app_id.strip_prefix('{') {
        let (guid, tail) = rest.split_once("}\\")?;
        let base = known_folder(guid)?;
        return Some(format!("{}\\{}", base.trim_end_matches('\\'), tail).to_lowercase());
    }
    Some(app_id.to_lowercase())
}

fn known_folder(guid: &str) -> Option<String> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    let id = windows::core::GUID::try_from(guid).ok()?;
    // SAFETY: the returned string is copied, then freed.
    unsafe {
        let p = SHGetKnownFolderPath(&id, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as _));
        s
    }
}

/// Whether an open window belongs to a pinned app or Start menu entry, given the app's ID and
/// program. A window with an app ID of its own belongs only to an app with that ID, or to one
/// known only by its program (`Chrome._crx_…`, a web app, never joins Chrome's button).
pub fn belongs(app_id: Option<&str>, exe: Option<&str>, t: &Task) -> bool {
    if let (Some(a), Some(w)) = (app_id, t.aumid.as_deref())
        && a.eq_ignore_ascii_case(w)
    {
        return true;
    }
    if t.exe.is_empty() {
        return false;
    }
    // A packaged app's pin ("Claude_pzs8sxrjxfjjc!Claude") takes the windows its package's
    // programs open, unless they name another packaged app: an Electron app in a package
    // often sets an app ID of its own, or none.
    if let Some((family, _)) = app_id.and_then(|a| a.split_once('!'))
        && package_family_of(&t.exe).is_some_and(|f| f.eq_ignore_ascii_case(family))
        && t.aumid.as_deref().is_none_or(|w| !w.contains('!'))
    {
        return true;
    }
    // A window with its own app ID groups by it, as on Windows' taskbar: it joins a program's
    // pin only when that pin names it, or names the program by path.
    if t.aumid.is_some() && app_id.is_none_or(|a| !path_like(a)) {
        return false;
    }
    let program = exe.map(str::to_lowercase).or_else(|| app_id.and_then(path_of_app_id));
    program.is_some_and(|p| p == t.exe || (t.aumid.is_none() && starts_version(&p, &t.exe)))
}

/// Whether `launcher` is the small program that starts `exe` from a version folder beside it:
/// Discord's shortcut names `discord\discord.exe`, its window belongs to
/// `discord\phoenix-2.0.101989\discord.exe`. Both paths are lower case.
fn starts_version(launcher: &str, exe: &str) -> bool {
    let Some((dir, file)) = launcher.rsplit_once('\\') else { return false };
    let Some((folder, name)) = exe.strip_prefix(dir).and_then(|r| r.strip_prefix('\\')).and_then(|r| r.split_once('\\')) else { return false };
    let version = folder.rsplit('-').next().unwrap_or(folder);
    name == file && version.contains('.') && version.split('.').all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// The package family ("Claude_pzs8sxrjxfjjc") of a program installed from a package, from
/// its folder under WindowsApps ("claude_19.9903.1.0_x64__pzs8sxrjxfjjc": name, version,
/// architecture, resource ID, publisher ID; package names have no underscores).
pub fn package_family_of(exe: &str) -> Option<String> {
    let lower = exe.to_lowercase();
    let at = lower.find("\\windowsapps\\")? + "\\windowsapps\\".len();
    let folder = lower[at..].split('\\').next()?;
    let name = folder.split('_').next()?;
    let publisher = folder.rsplit('_').next()?;
    (folder.matches('_').count() >= 4 && !name.is_empty() && !publisher.is_empty()).then(|| format!("{name}_{publisher}"))
}

/// A name for a window's app that has no Start menu entry. (QA's stand-ins are all one program:
/// their titles tell them apart.)
pub fn task_name(t: &Task, qa: bool) -> String {
    if t.exe.is_empty() || qa { t.title.clone() } else { program_name(&t.exe) }
}

/// A name for a program that has no Start menu entry: its file description, else its file
/// name.
pub fn program_name(exe: &str) -> String {
    if let Some(d) = file_description(exe) {
        return d;
    }
    let stem = Path::new(exe).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let mut c = stem.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => "App".into(),
    }
}

fn file_description(exe: &str) -> Option<String> {
    use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    let path = windows::core::HSTRING::from(exe);
    // SAFETY: the version block is read into a buffer of the size Windows reports; the
    // translation table and string are read from inside that buffer.
    unsafe {
        let size = GetFileVersionInfoSizeW(&path, None);
        if size == 0 {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        GetFileVersionInfoW(&path, None, size, buf.as_mut_ptr().cast()).ok()?;
        let mut ptr: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut len = 0u32;
        let lang = if VerQueryValueW(buf.as_ptr().cast(), windows::core::w!("\\VarFileInfo\\Translation"), &mut ptr, &mut len).as_bool() && len >= 4 {
            let t = std::slice::from_raw_parts(ptr as *const u16, 2);
            format!("{:04x}{:04x}", t[0], t[1])
        } else {
            "040904b0".into()
        };
        let key = windows::core::HSTRING::from(format!("\\StringFileInfo\\{lang}\\FileDescription"));
        if !VerQueryValueW(buf.as_ptr().cast(), &key, &mut ptr, &mut len).as_bool() || len == 0 {
            return None;
        }
        let s = std::slice::from_raw_parts(ptr as *const u16, len as usize);
        let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
        let d = String::from_utf16_lossy(&s[..end]).trim().to_owned();
        (!d.is_empty() && d.len() < 60).then_some(d)
    }
}

/// Starts an app (as administrator with `admin`). In a QA run nothing starts: the log says
/// what would have.
pub fn launch(l: &Launch, admin: bool) -> bool {
    crate::log(&format!("action launch{} {}", if admin { "-admin" } else { "" }, l.describe()));
    if crate::qa() {
        return true;
    }
    match (l, admin) {
        (Launch::AppId(id), true) => match path_of_app_id(id) {
            Some(exe) => crate::platform::shell(&exe, None, true),
            None => crate::platform::shell(&l.describe(), None, false),
        },
        (_, admin) => crate::platform::shell(&l.describe(), None, admin),
    }
}

/// The pinned apps Windows' own taskbar has (its pinned shortcuts), for the first start.
pub fn windows_taskbar_pins(entries: &[Entry]) -> Vec<Pin> {
    let dir = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_default().join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar");
    let Ok(read) = std::fs::read_dir(&dir) else { return Vec::new() };
    let mut links: Vec<(std::time::SystemTime, PathBuf)> = read
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")))
        .map(|e| (e.metadata().and_then(|m| m.created()).unwrap_or(std::time::UNIX_EPOCH), e.path()))
        .collect();
    links.sort();
    let mut pins = Vec::new();
    for (_, path) in links {
        let (exe, aumid) = crate::platform::read_link(&path);
        let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let entry = entries.iter().find(|e| aumid.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(&e.app_id)) || (exe.is_some() && e.exe == exe));
        pins.push(Pin { name: entry.map(|e| e.name.clone()).unwrap_or(name), app_id: aumid.or_else(|| entry.map(|e| e.app_id.clone())), exe, link: Some(path.to_string_lossy().to_string()) });
    }
    tidy_pins(pins, |p| Path::new(p).exists())
}

// ---------- Icons ----------

/// Where an icon comes from.
#[derive(Clone, Debug)]
pub enum IconSource {
    /// A shell parsing name: a shortcut, a program, or `shell:AppsFolder\<id>`.
    Shell(String),
    /// A program's own icon resource.
    Exe(String),
    /// A window's icon handle (owned by its program; read at once).
    Window(isize),
}

/// Where a dock button's icon comes from, the best first.
pub fn icon_sources(pin: Option<&Pin>, it: &Item, qa: bool) -> Vec<IconSource> {
    let mut sources = Vec::new();
    if let Some(p) = pin {
        if let Some(l) = &p.link {
            sources.push(IconSource::Shell(l.clone()));
        }
        if let Some(a) = &p.app_id {
            sources.push(IconSource::Shell(format!("shell:AppsFolder\\{a}")));
        }
    } else if let Some(a) = &it.aumid {
        sources.push(IconSource::Shell(format!("shell:AppsFolder\\{a}")));
    }
    // QA's stand-ins are all glassbar.exe; the icon they were given is on the window.
    if qa
        && let Some(&w) = it.windows.first()
    {
        sources.push(IconSource::Window(crate::tasks::window_icon(w)));
    }
    if let Some(e) = &it.exe {
        sources.push(IconSource::Exe(e.clone()));
        sources.push(IconSource::Shell(e.clone()));
    }
    if let Some(&w) = it.windows.first() {
        sources.push(IconSource::Window(crate::tasks::window_icon(w)));
    }
    sources
}

/// Where the icon of a program that plays sound comes from.
pub fn program_icon(exe: &str) -> Vec<IconSource> {
    vec![IconSource::Exe(exe.to_owned()), IconSource::Shell(exe.to_owned())]
}

pub struct Icons {
    jobs: Sender<(String, Vec<IconSource>)>,
    done: Receiver<(String, Option<PathBuf>)>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// Sofa (github.com/AGregDev/sofa), the couch home screen, where its setup installs it.
pub fn sofa_exe(qa: bool) -> Option<PathBuf> {
    if qa {
        return Some(PathBuf::from(r"C:\QA\Sofa\Sofa.exe"));
    }
    let exe = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Programs").join("Sofa").join("Sofa.exe");
    exe.is_file().then_some(exe)
}

/// Whether a window's program is Sofa.
pub fn is_sofa(exe: &str) -> bool {
    Path::new(exe).file_name().is_some_and(|n| n.eq_ignore_ascii_case("sofa.exe"))
}

/// Deletes icons saved by earlier versions (before they were cropped to fill their square).
pub fn drop_old_icons(cache: &Path) {
    let Ok(dir) = std::fs::read_dir(cache.join("icons")) else { return };
    for f in dir.flatten() {
        let name = f.file_name().to_string_lossy().into_owned();
        if name.starts_with("dock-") || name.starts_with("app-") {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

/// The PNG an icon is saved as.
pub fn icon_file(cache: &Path, key: &str) -> PathBuf {
    cache.join("icons").join(format!("dock2-{}.png", hash(key)))
}

impl Icons {
    /// The `icons` thread: saves each icon asked for as a PNG in `cache\icons` and tells
    /// `notify` (WM_ICONS).
    pub fn start(cache: PathBuf, notify: isize, msg: u32) -> Icons {
        let (jobs, rx) = channel::<(String, Vec<IconSource>)>();
        let (tx, done) = channel();
        let thread = std::thread::Builder::new()
            .name("icons".into())
            .spawn(move || {
                // SAFETY: COM for this thread's shell and WIC calls.
                let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED) };
                for (key, sources) in rx {
                    let out = icon_file(&cache, &key);
                    let _ = std::fs::remove_file(&out);
                    let ok = sources.iter().any(|s| match s {
                        IconSource::Shell(name) => save_icon(name, &out),
                        IconSource::Exe(exe) => save_exe_icon(exe, &out),
                        IconSource::Window(hicon) => crate::startmenu::save_hicon(*hicon, &out),
                    });
                    if tx.send((key, ok.then_some(out))).is_err() {
                        break;
                    }
                    crate::post(notify, msg, 0);
                }
            })
            .ok();
        Icons { jobs, done, thread }
    }

    pub fn ask(&self, key: &str, sources: Vec<IconSource>) {
        let _ = self.jobs.send((key.to_owned(), sources));
    }

    pub fn take(&self) -> Vec<(String, Option<PathBuf>)> {
        self.done.try_iter().collect()
    }

    /// Quitting: the thread ends after the icon it is saving. Returns it to wait for.
    pub fn stop(&mut self) -> Option<std::thread::JoinHandle<()>> {
        self.jobs = channel().0;
        self.thread.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explorer_windows_join_the_file_explorer_pin() {
        let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into()).to_lowercase();
        let exe = format!(r"{windir}\explorer.exe");
        assert_eq!(crate::tasks::implicit_app_id(&exe), Some("Microsoft.Windows.Explorer"));
        assert_eq!(crate::tasks::implicit_app_id(r"c:\tools\explorer.exe"), None);
        let t = task(&exe, crate::tasks::implicit_app_id(&exe));
        assert!(belongs(Some("Microsoft.Windows.Explorer"), None, &t));
    }

    #[test]
    fn a_packaged_pin_takes_its_package_windows() {
        let exe = r"c:\program files\windowsapps\claude_19.9903.1.0_x64__pzs8sxrjxfjjc\app\claude.exe";
        assert_eq!(package_family_of(exe).as_deref(), Some("claude_pzs8sxrjxfjjc"));
        assert_eq!(package_family_of(r"c:\tools\thing.exe"), None);
        let pin = Some("Claude_pzs8sxrjxfjjc!Claude");
        assert!(belongs(pin, None, &task(exe, None)));
        assert!(belongs(pin, None, &task(exe, Some("com.squirrel.AnthropicClaude.claude"))));
        assert!(!belongs(pin, None, &task(exe, Some("Claude_pzs8sxrjxfjjc!Other"))));
        assert!(!belongs(Some("Other_abc!App"), None, &task(exe, None)));
    }

    fn task(exe: &str, aumid: Option<&str>) -> Task {
        Task { hwnd: 1, title: String::new(), pid: 1, exe: exe.into(), aumid: aumid.map(Into::into), minimized: false }
    }

    #[test]
    fn windows_find_their_app() {
        let chrome = r"c:\program files\google\chrome\application\chrome.exe";
        // By app ID, without case.
        assert!(belongs(Some("Chrome"), Some(chrome), &task(chrome, Some("chrome"))));
        // A web app has its own ID: never Chrome's button, though it is Chrome's program.
        assert!(!belongs(Some("Chrome"), Some(chrome), &task(chrome, Some("Chrome._crx_abc"))));
        // A program without an app ID joins the app that starts it.
        assert!(belongs(None, Some(r"C:\Tools\Thing.exe"), &task(r"c:\tools\thing.exe", None)));
        assert!(!belongs(None, Some(r"c:\tools\other.exe"), &task(r"c:\tools\thing.exe", None)));
        // ... but a window with its own ID does not join a pin that names only the program.
        assert!(!belongs(None, Some(r"c:\tools\thing.exe"), &task(r"c:\tools\thing.exe", Some("Vendor.Thing.Mail"))));
        // An app known by a path-like ID matches its program, even when the window has an ID.
        assert!(belongs(Some(r"c:\tools\thing.exe"), None, &task(r"c:\tools\thing.exe", Some("Vendor.Thing"))));
        // A window whose program can't be read matches only by ID.
        assert!(!belongs(None, Some(""), &task("", None)));
    }

    #[test]
    fn a_launcher_pin_takes_the_version_it_starts() {
        let id = Some("com.squirrel.Discord.Discord");
        let pin = Some(r"C:\Apps\Discord\Discord.exe");
        let new = r"c:\apps\discord\phoenix-2.0.101989\discord.exe";
        assert!(belongs(id, pin, &task(new, None)));
        assert!(belongs(None, pin, &task(new, None)));
        assert!(belongs(id, pin, &task(r"c:\apps\discord\app-1.0.9275\discord.exe", None)));
        assert!(belongs(id, pin, &task(r"c:\apps\discord\1.0.9275\discord.exe", None)));
        // A window with another ID, another program, or a folder that is no version stays apart.
        assert!(!belongs(id, pin, &task(new, Some("Vendor.Other"))));
        assert!(!belongs(id, pin, &task(r"c:\apps\discord\phoenix-2.0.101989\helper.exe", None)));
        assert!(!belongs(id, pin, &task(r"c:\apps\discord\beta\discord.exe", None)));
        assert!(!belongs(id, pin, &task(r"c:\apps\discordptb\app-1.0.1\discord.exe", None)));
    }

    #[test]
    fn path_like_app_ids_name_their_program() {
        assert_eq!(path_of_app_id(r"C:\Tools\Thing.EXE"), Some(r"c:\tools\thing.exe".into()));
        assert_eq!(path_of_app_id("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"), None);
        assert_eq!(path_of_app_id(r"{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\notepad.txt"), None);
        let system = path_of_app_id(r"{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\cmd.exe").unwrap();
        assert!(system.ends_with(r"\system32\cmd.exe"), "{system}");
    }

    #[test]
    fn a_pin_with_an_app_id_starts_from_the_apps_folder() {
        let id = Pin { name: "Calc".into(), app_id: Some("Calc!App".into()), ..Default::default() };
        assert_eq!(Launch::of_pin(&id).map(|l| l.describe()), Some(r"shell:AppsFolder\Calc!App".into()));
    }
}
