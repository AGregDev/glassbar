//! Apps on Linux: the desktop entries (listed by the `--scan` child into `startmenu.json`),
//! which open windows belong to which app, starting apps (each in a unit of its own, as Plasma
//! starts them), Plasma's own pins for the first start, and icons (saved as PNGs by the `icons`
//! thread).

use crate::linux::{desktop, scan::hash, wl};
use crate::pins::{Entry, Launch, Pin, tidy_pins};
use crate::tasks::Task;
use crate::ui::Item;
use serde_json::Value;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

/// KDE's own programs and settings: a QA run lists only these (when enough of them are
/// installed), so its screenshots show the same apps on any computer.
const BUILT_IN: &[&str] = &[
    "org.kde.ark", "org.kde.dolphin", "org.kde.gwenview", "org.kde.kate", "org.kde.kcalc", "org.kde.kfind", "org.kde.kinfocenter", "org.kde.konsole", "org.kde.kwrite", "org.kde.okular",
    "org.kde.plasma-systemmonitor", "org.kde.spectacle", "systemsettings",
];

pub fn only_built_in(entries: Vec<Entry>) -> Vec<Entry> {
    let kept: Vec<Entry> = entries.iter().filter(|e| BUILT_IN.contains(&e.app_id.as_str())).cloned().collect();
    if kept.len() >= 5 { kept } else { entries }
}

// ---------- Whose window is it ----------

/// An app as the scan found it: what tells its windows from others'. Entries that menus leave
/// out are here too, since a window may be one of theirs.
#[derive(Clone, Debug, Default, PartialEq)]
struct Known {
    id: String,
    name: String,
    icon: Option<PathBuf>,
    /// `StartupWMClass`: what its windows call themselves.
    class: String,
    /// The program's name ("firefox"), and its file.
    program: String,
    exe: String,
    hidden: bool,
    /// The Steam game it starts.
    game: String,
}

static KNOWN: Mutex<Vec<Known>> = Mutex::new(Vec::new());

/// The apps the launcher lists, by name (and what is known of every app, for `app_of`).
pub fn load_entries(cache: &Path) -> Vec<Entry> {
    let known = read_known(&std::fs::read_to_string(cache.join("startmenu.json")).unwrap_or_default());
    let mut out: Vec<Entry> = known.iter().filter(|k| !k.hidden).map(|k| Entry { name: k.name.clone(), app_id: k.id.clone(), icon: k.icon.clone(), exe: Some(k.exe.clone()).filter(|e| !e.is_empty()) }).collect();
    out.sort_by_key(|e| e.name.to_lowercase());
    if let Ok(mut g) = KNOWN.lock() {
        *g = known;
    }
    out
}

fn read_known(json: &str) -> Vec<Known> {
    let Ok(Value::Array(list)) = serde_json::from_str::<Value>(json) else { return Vec::new() };
    let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
    let known = |v: &Value| Known {
        id: text(v, "appId"),
        name: text(v, "name"),
        icon: v.get("icon").and_then(Value::as_str).map(PathBuf::from),
        class: text(v, "class"),
        program: text(v, "program"),
        exe: text(v, "exe"),
        hidden: v.get("hidden").and_then(Value::as_bool).unwrap_or(false),
        game: text(v, "game"),
    };
    list.iter().map(known).filter(|k| !k.id.is_empty() && !k.name.is_empty()).collect()
}

/// The desktop entry of a window that calls itself `app` (its Wayland app ID or X11 class) and
/// whose program is `exe`.
pub fn app_of(app: &str, exe: &str) -> Option<String> {
    KNOWN.lock().ok().and_then(|k| find_app(&k, app, exe))
}

fn find_app(known: &[Known], app: &str, exe: &str) -> Option<String> {
    let app = app.rsplit('/').next().unwrap_or(app);
    let app = app.strip_suffix(".desktop").unwrap_or(app);
    let last = |id: &str| id.rsplit('.').next().unwrap_or(id).to_lowercase();
    // The apps a rule fits. Several (two entries that start one program): the one that menus
    // show, if that is one alone.
    let one = |fits: &dyn Fn(&Known) -> bool| -> Option<String> {
        let all: Vec<&Known> = known.iter().filter(|k| fits(k)).collect();
        let shown: Vec<&&Known> = all.iter().filter(|k| !k.hidden).collect();
        match (all.as_slice(), shown.as_slice()) {
            ([k], _) => Some(k.id.clone()),
            (_, [k]) => Some(k.id.clone()),
            _ => None,
        }
    };
    if !app.is_empty() {
        let game = app.strip_prefix("steam_app_").unwrap_or("");
        let found = one(&|k| k.id.eq_ignore_ascii_case(app))
            .or_else(|| one(&|k| k.class.eq_ignore_ascii_case(app)))
            .or_else(|| one(&|k| !game.is_empty() && k.game == game))
            .or_else(|| one(&|k| last(&k.id) == last(app)))
            .or_else(|| one(&|k| k.program.eq_ignore_ascii_case(app)));
        if found.is_some() {
            return found;
        }
        // A web app of a browser, a tool with a name of its own: not the program's window.
        if app != file_name(exe) && !exe.is_empty() && known.iter().any(|k| k.exe == exe && !k.class.is_empty()) {
            return None;
        }
    }
    if exe.is_empty() || runs_others(exe) { None } else { one(&|k| k.exe == exe) }
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// A program that runs other programs: its windows say nothing of whose they are.
fn runs_others(exe: &str) -> bool {
    const RUNNERS: [&str; 15] = ["python", "java", "electron", "bash", "sh", "dash", "zsh", "node", "perl", "ruby", "mono", "wine", "gjs", "qml", "bwrap"];
    let name = file_name(exe).to_lowercase();
    RUNNERS.iter().any(|r| name.strip_prefix(r).is_some_and(|rest| rest.is_empty() || !rest.starts_with(|c: char| c.is_alphabetic()) || rest.starts_with("64")))
}

fn known(id: &str) -> Option<Known> {
    KNOWN.lock().ok()?.iter().find(|k| k.id.eq_ignore_ascii_case(id)).cloned()
}

/// The name of an installed app.
pub fn app_name(id: &str) -> Option<String> {
    known(id).map(|k| k.name)
}

/// A program's path as the pins keep it.
pub fn plain_path(exe: &str) -> String {
    exe.to_owned()
}

/// What an app ID starts: its desktop entry.
pub fn describe_id(id: &str) -> String {
    format!("{id}.desktop")
}

/// Whether an app ID is a program's path. (On Linux none is.)
pub fn path_like(app_id: &str) -> bool {
    app_id.starts_with('/')
}

/// Whether an open window belongs to a pinned app or a launcher entry, given the app's ID and
/// program. A window that is known to be some app's belongs to that app alone.
pub fn belongs(app_id: Option<&str>, exe: Option<&str>, t: &Task) -> bool {
    match (app_id, t.aumid.as_deref()) {
        (Some(a), Some(w)) => a.eq_ignore_ascii_case(w),
        _ => exe.is_some_and(|e| !e.is_empty() && e == t.exe && !runs_others(e)),
    }
}

/// A name for a window's app that the launcher does not list. (QA's stand-ins are all one
/// program: their titles tell them apart.)
pub fn task_name(t: &Task, qa: bool) -> String {
    if qa {
        return t.title.clone();
    }
    let id = t.aumid.as_deref().unwrap_or("");
    if let Some(k) = known(id) {
        return k.name;
    }
    // A Proton game without an entry calls itself by a number: its window's title says more.
    if id.starts_with("steam_app_") || (id.is_empty() && t.exe.is_empty()) {
        return t.title.clone();
    }
    program_name(if id.is_empty() { &t.exe } else { id })
}

/// A name for a program: its file's name, or the last part of an app ID.
pub fn program_name(exe: &str) -> String {
    let name = file_name(exe);
    let name = name.strip_suffix(".exe").unwrap_or(name);
    // ("org.gnome.TextEditor", but "Code 1.2" and "game.x86_64" stay whole.)
    let name = if name.matches('.').count() >= 2 && !name.contains(' ') { name.rsplit('.').next().unwrap_or(name) } else { name };
    let mut c = name.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => "App".into(),
    }
}

// ---------- Starting ----------

/// Starts an app. In a QA run nothing starts: the log says what would have.
pub fn launch(l: &Launch, admin: bool) -> bool {
    crate::log(&format!("action launch{} {}", if admin { "-admin" } else { "" }, l.describe()));
    if crate::qa() {
        return true;
    }
    match l {
        Launch::Open(target) => crate::platform::shell(target),
        Launch::AppId(id) => {
            let Some(e) = desktop::by_id(id) else {
                crate::log(&format!("no desktop entry {id}"));
                return false;
            };
            let mut args = desktop::exec_args(&e.exec, &e);
            if e.terminal {
                args.splice(0..0, crate::platform::terminal());
            }
            crate::platform::run(&args, Some(&e.dir).filter(|d| !d.is_empty()).map(String::as_str), id)
        }
    }
}

// ---------- Plasma's pins ----------

/// The pinned apps Plasma's own task bar has, for the first start.
pub fn plasma_pins(entries: &[Entry]) -> Vec<Pin> {
    let text = std::fs::read_to_string(desktop::config_home().join("plasma-org.kde.plasma.desktop-appletsrc")).unwrap_or_default();
    // (Nobody changed them: what Plasma shows then is not written down.)
    let list = launchers(&text).unwrap_or_else(|| "applications:systemsettings.desktop,preferred://filemanager,preferred://browser".into());
    let mut pins = Vec::new();
    for l in list.split(',') {
        // ("[activity,…]applications:x.desktop" for a pin of some activities only.)
        let l = l.rsplit(']').next().unwrap_or(l).trim();
        let id = match l {
            "preferred://browser" => default_for("x-scheme-handler/https"),
            "preferred://filemanager" => default_for("inode/directory"),
            _ => l.strip_prefix("applications:").map(|a| a.split('?').next().unwrap_or(a).to_owned()),
        };
        let Some(id) = id.map(|i| i.strip_suffix(".desktop").unwrap_or(&i).to_owned()) else { continue };
        if let Some(e) = entries.iter().find(|e| e.app_id.eq_ignore_ascii_case(&id)) {
            pins.push(Pin::from_entry(e));
        }
    }
    tidy_pins(pins, |_| true)
}

/// What is here for a program that comes with Windows, by a part of its app ID or file (their
/// names are in the language of that Windows): a desktop entry, or the kind of file or address
/// whose app it is.
const COUNTERPARTS: [(&str, &str); 14] = [
    ("windows.explorer", "inode/directory"),
    ("\\explorer.exe", "inode/directory"),
    ("msedge", "x-scheme-handler/https"),
    ("windowsnotepad", "text/plain"),
    ("\\notepad.exe", "text/plain"),
    ("windowsterminal", "org.kde.konsole"),
    ("\\cmd.exe", "org.kde.konsole"),
    ("powershell", "org.kde.konsole"),
    ("windowscalculator", "org.kde.kcalc"),
    ("immersivecontrolpanel", "systemsettings"),
    ("taskmgr.exe", "org.kde.plasma-systemmonitor"),
    ("windowsstore", "org.kde.discover"),
    ("microsoft.paint", "org.kde.kolourpaint"),
    ("windows.photos", "org.kde.gwenview"),
];

/// The app here for one that was pinned on Windows; None when it is not installed.
pub fn from_windows(p: &Pin, entries: &[Entry]) -> Option<Pin> {
    let told = [p.app_id.as_deref(), p.exe.as_deref()].map(|t| t.unwrap_or("").to_lowercase());
    let counterpart = COUNTERPARTS.iter().find(|(part, _)| told.iter().any(|t| t.contains(part))).and_then(|(_, here)| if here.contains('/') { default_for(here) } else { Some((*here).to_owned()) });
    same_app(p, counterpart.as_deref(), entries).map(Pin::from_entry)
}

/// The entry with the pin's name; else what stands in for it here; else one whose ID or program
/// is called as the pin or its program is; else one whose name goes on after the pin's
/// ("Steam (Runtime)").
fn same_app<'a>(p: &Pin, counterpart: Option<&str>, entries: &'a [Entry]) -> Option<&'a Entry> {
    let plain = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    let words = |s: &str| s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect::<Vec<_>>();
    let id = |e: &Entry| plain(e.app_id.rsplit('.').next().unwrap_or(""));
    let file = |f: &str| plain(f.rsplit(['/', '\\']).next().map_or("", |n| n.strip_suffix(".exe").unwrap_or(n)));
    let (name, start) = (plain(&p.name), words(&p.name));
    if name.is_empty() {
        return None;
    }
    let called = [name.clone(), p.exe.as_deref().map(|e| file(&e.to_lowercase())).unwrap_or_default()];
    let find = |fits: &dyn Fn(&Entry) -> bool| entries.iter().filter(|e| fits(e)).min_by_key(|e| e.name.len());
    find(&|e| plain(&e.name) == name)
        .or_else(|| find(&|e| counterpart.is_some_and(|c| c.strip_suffix(".desktop").unwrap_or(c).eq_ignore_ascii_case(&e.app_id))))
        .or_else(|| find(&|e| called.iter().any(|c| !c.is_empty() && (*c == id(e) || e.exe.as_deref().is_some_and(|x| *c == file(x))))))
        .or_else(|| find(&|e| words(&e.name).starts_with(&start)))
}

/// The pins of Plasma's (icons-only) task manager: the first that has any.
fn launchers(appletsrc: &str) -> Option<String> {
    appletsrc.lines().filter_map(|l| l.trim().strip_prefix("launchers=")).find(|l| !l.is_empty()).map(str::to_owned)
}

/// The app that opens a kind of file or address: the person's choice, else the system's, else
/// the first that says it can.
fn default_for(kind: &str) -> Option<String> {
    let desktops: Vec<String> = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().split(':').filter(|d| !d.is_empty()).map(|d| format!("{}-mimeapps.list", d.to_lowercase())).chain(["mimeapps.list".to_owned()]).collect();
    let mut dirs = vec![desktop::config_home()];
    dirs.extend(std::env::var("XDG_CONFIG_DIRS").ok().filter(|d| !d.is_empty()).unwrap_or_else(|| "/etc/xdg".into()).split(':').map(PathBuf::from));
    dirs.extend(desktop::data_dirs().into_iter().map(|d| d.join("applications")));
    let files = dirs.iter().flat_map(|d| desktops.iter().map(move |f| (d.join(f), "[Default Applications]")));
    let files = files.chain(desktop::data_dirs().into_iter().map(|d| (d.join("applications/mimeinfo.cache"), "[MIME Cache]")));
    let there = |id: &&str| !id.is_empty() && desktop::by_id(id).is_some();
    files.filter_map(|(f, group)| desktop::ini_value(&std::fs::read_to_string(f).ok()?, group, kind)).find_map(|ids| ids.split(';').find(there).map(str::to_owned))
}

/// Sofa (github.com/AGregDev/sofa), the couch home screen, where its setup installs it.
pub fn sofa_exe(qa: bool) -> Option<PathBuf> {
    if qa {
        return Some(PathBuf::from("/qa/bin/sofa"));
    }
    Some(desktop::home().join(".local/bin/sofa")).filter(|p| p.is_file())
}

/// Whether a window's program (or what a window calls itself) is Sofa.
pub fn is_sofa(exe: &str) -> bool {
    file_name(exe).eq_ignore_ascii_case("sofa")
}

// ---------- Icons ----------

/// Where an icon comes from.
#[derive(Clone, Debug)]
pub enum IconSource {
    /// An icon the scan saved (of an entry menus leave out).
    Saved(PathBuf),
    /// A name in the icon theme, or an icon's file.
    Named(String),
    /// What the window carries: the pipe KWin writes it into.
    Window(Arc<File>),
}

fn app_icon(id: &str, sources: &mut Vec<IconSource>) {
    if let Some(png) = known(id).and_then(|k| k.icon) {
        sources.push(IconSource::Saved(png));
    }
    if let Some(e) = desktop::by_id(id).filter(|e| !e.icon.is_empty()) {
        sources.push(IconSource::Named(e.icon));
    }
    if let Some(n) = id.strip_prefix("steam_app_") {
        sources.push(IconSource::Named(format!("steam_icon_{n}")));
    }
    sources.push(IconSource::Named(id.to_owned()));
    sources.push(IconSource::Named(id.to_lowercase()));
}

/// Where a dock button's icon comes from, the best first.
pub fn icon_sources(pin: Option<&Pin>, it: &Item, _qa: bool) -> Vec<IconSource> {
    let mut sources = Vec::new();
    if let Some(id) = pin.and_then(|p| p.app_id.as_ref()).or(it.aumid.as_ref()) {
        app_icon(id, &mut sources);
    }
    if let Some(&w) = it.windows.first() {
        if let Some(name) = wl::window(w).map(|w| w.icon).filter(|n| !n.is_empty()) {
            sources.push(IconSource::Named(name));
        }
        sources.extend(wl::window_icon(w).map(|f| IconSource::Window(Arc::new(f))));
    }
    if let Some(e) = &it.exe {
        sources.push(IconSource::Named(file_name(e).to_lowercase()));
    }
    sources
}

/// Where the icon of a program that plays sound comes from (its path, or "icon:<name>").
pub fn program_icon(exe: &str) -> Vec<IconSource> {
    let mut sources = Vec::new();
    let name = exe.strip_prefix("icon:").unwrap_or(file_name(exe));
    if let Some(id) = app_of(name, exe) {
        app_icon(&id, &mut sources);
    }
    sources.push(IconSource::Named(name.to_owned()));
    sources.push(IconSource::Named(name.to_lowercase()));
    sources
}

pub struct Icons {
    jobs: Sender<(String, Vec<IconSource>)>,
    done: Receiver<(String, Option<PathBuf>)>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// Deletes saved app icons that no entry names any more (another icon theme, an app gone).
pub fn drop_old_icons(cache: &Path) {
    let Ok(list) = std::fs::read_to_string(cache.join("startmenu.json")) else { return };
    let Ok(dir) = std::fs::read_dir(cache.join("icons")) else { return };
    for f in dir.flatten() {
        let name = f.file_name().to_string_lossy().into_owned();
        if name.starts_with("app2-") && !list.contains(&name) {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

/// The PNG an icon is saved as.
pub fn icon_file(cache: &Path, key: &str) -> PathBuf {
    cache.join("icons").join(format!("dock2-{}.png", hash(key)))
}

impl Icons {
    /// The `icons` thread: saves each icon asked for as a PNG in `cache/icons` and tells
    /// `notify` (WM_ICONS).
    pub fn start(cache: PathBuf, notify: isize, msg: u32) -> Icons {
        let (jobs, rx) = channel::<(String, Vec<IconSource>)>();
        let (tx, done) = channel();
        let thread = std::thread::Builder::new()
            .name("icons".into())
            .spawn(move || {
                for (key, sources) in rx {
                    let out = icon_file(&cache, &key);
                    let _ = std::fs::remove_file(&out);
                    let found = sources.iter().find_map(|s| match s {
                        IconSource::Saved(png) => png.exists().then(|| png.clone()),
                        IconSource::Named(name) => desktop::find_icon(name).filter(|f| desktop::save_icon(f, &out)).map(|_| out.clone()),
                        IconSource::Window(pipe) => window_picture(pipe).filter(|p| desktop::save_picture(p.clone(), &out)).map(|_| out.clone()),
                    });
                    if tx.send((key, found)).is_err() {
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

/// The icon KWin writes for a window: Qt's own format, with each size as a whole PNG inside.
fn window_picture(pipe: &File) -> Option<image::RgbaImage> {
    use std::io::Read;
    use std::os::fd::AsRawFd;
    let mut data = Vec::new();
    let mut part = [0u8; 16 * 1024];
    let mut from = pipe;
    while data.len() < 8 * 1024 * 1024 && wl::readable(from.as_raw_fd(), 2000) {
        match from.read(&mut part) {
            Ok(0) | Err(_) => break,
            Ok(n) => data.extend_from_slice(&part[..n]),
        }
    }
    largest_png(&data)
}

/// The largest PNG inside a block of bytes.
fn largest_png(data: &[u8]) -> Option<image::RgbaImage> {
    const START: &[u8] = b"\x89PNG\r\n\x1a\n";
    let starts = data.windows(START.len()).enumerate().filter(|(_, w)| *w == START).map(|(i, _)| i);
    let width = |i: usize| data.get(i + 16..i + 20).map_or(0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
    let at = starts.max_by_key(|i| width(*i))?;
    image::load_from_memory_with_format(&data[at..], image::ImageFormat::Png).ok().map(image::DynamicImage::into_rgba8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str, class: &str, program: &str, exe: &str) -> Known {
        Known { id: id.into(), name: id.into(), class: class.into(), program: program.into(), exe: exe.into(), ..Known::default() }
    }

    #[test]
    fn windows_find_their_desktop_entry() {
        let mut known = vec![
            app("org.kde.dolphin", "", "dolphin", "/usr/bin/dolphin"),
            app("firefox", "firefox", "firefox", "/usr/lib/firefox/firefox"),
            app("code", "Code", "code", "/opt/code/code"),
            app("google-chrome", "Google-chrome", "google-chrome-stable", "/opt/google/chrome/chrome"),
            app("com.spotify.Client", "spotify", "com.spotify.client", ""),
            app("org.kde.kate", "", "kate", "/usr/bin/kate"),
            Known { hidden: true, ..app("org.kde.kate.handler", "", "kate", "/usr/bin/kate") },
            Known { game: "620".into(), ..app("Portal 2", "", "steam", "") },
            app("idle", "", "python3", "/usr/bin/python3.13"),
        ];
        let find = |k: &[Known], a: &str, e: &str| find_app(k, a, e);
        // By its ID, by the class it names, by the last part of either.
        assert_eq!(find(&known, "org.kde.dolphin", "/usr/bin/dolphin").as_deref(), Some("org.kde.dolphin"));
        assert_eq!(find(&known, "dolphin", "").as_deref(), Some("org.kde.dolphin"));
        assert_eq!(find(&known, "Code", "/opt/code/code").as_deref(), Some("code"));
        assert_eq!(find(&known, "org.mozilla.firefox", "").as_deref(), Some("firefox"));
        assert_eq!(find(&known, "/usr/share/applications/firefox.desktop", "").as_deref(), Some("firefox"));
        assert_eq!(find(&known, "Spotify", "").as_deref(), Some("com.spotify.Client"));
        // A Proton game, by its number.
        assert_eq!(find(&known, "steam_app_620", "").as_deref(), Some("Portal 2"));
        assert_eq!(find(&known, "steam_app_9", ""), None);
        // Without a name of its own: by its program, the entry that menus show.
        assert_eq!(find(&known, "", "/usr/bin/kate").as_deref(), Some("org.kde.kate"));
        assert_eq!(find(&known, "", "/usr/bin/python3.13"), None, "python runs others' programs");
        // Chrome's web app is not Chrome.
        assert_eq!(find(&known, "chrome-abc-Default", "/opt/google/chrome/chrome"), None);
        known.clear();
        assert_eq!(find(&known, "firefox", "/usr/lib/firefox/firefox"), None);
    }

    #[test]
    fn windows_join_their_app_alone() {
        let t = |id: Option<&str>, exe: &str| Task { hwnd: 1, title: String::new(), pid: 1, exe: exe.into(), aumid: id.map(Into::into), minimized: false };
        assert!(belongs(Some("firefox"), Some("/usr/bin/firefox"), &t(Some("Firefox"), "/usr/lib/firefox/firefox")));
        assert!(!belongs(Some("google-chrome"), Some("/opt/chrome"), &t(Some("chrome-abc-Default"), "/opt/chrome")));
        assert!(belongs(Some("thing"), Some("/opt/thing"), &t(None, "/opt/thing")));
        assert!(belongs(None, Some("/opt/thing"), &t(Some("Thing"), "/opt/thing")));
        assert!(!belongs(None, Some(""), &t(None, "")));
        assert!(!belongs(None, Some("/usr/bin/python3.13"), &t(None, "/usr/bin/python3.13")));
    }

    #[test]
    fn programs_without_an_entry_get_a_name() {
        assert_eq!(program_name("/opt/thing/thing"), "Thing");
        assert_eq!(program_name("/games/Portal 2/portal2.exe"), "Portal2");
        assert_eq!(program_name("org.gnome.TextEditor"), "TextEditor");
        assert_eq!(program_name(""), "App");
        assert!(runs_others("/usr/bin/python3.13") && runs_others("/usr/bin/wine64-preloader") && !runs_others("/usr/bin/shotwell") && !runs_others("/usr/bin/nodeeditor"));
    }

    #[test]
    fn plasmas_own_pins_are_read() {
        let t = "[Containments][1][Applets][5][Configuration][General]\nlaunchers=\n[Containments][2][Applets][7][Configuration][General]\nlaunchers=applications:org.kde.dolphin.desktop,preferred://browser\n";
        assert_eq!(launchers(t).as_deref(), Some("applications:org.kde.dolphin.desktop,preferred://browser"));
        assert_eq!(launchers("[General]\nx=1\n"), None);
    }

    #[test]
    fn apps_pinned_on_windows_are_found_here() {
        let entry = |name: &str, id: &str, exe: &str| Entry { name: name.into(), app_id: id.into(), icon: None, exe: Some(exe.to_owned()).filter(|e| !e.is_empty()) };
        let here = [
            entry("Dolphin", "org.kde.dolphin", "/usr/bin/dolphin"),
            entry("Steam (Runtime)", "steam", "/usr/bin/steam-runtime"),
            entry("Steam Tinker Launch", "steamtinkerlaunch", "/usr/bin/steamtinkerlaunch"),
            entry("Discord", "com.discordapp.Discord", ""),
            entry("Firefox Web Browser", "firefox", "/usr/lib/firefox/firefox"),
            entry("Code - OSS", "code-oss", "/usr/lib/code/code"),
            entry("Konsole", "org.kde.konsole", "/usr/bin/konsole"),
        ];
        let pin = |name: &str, id: &str, exe: &str| Pin { name: name.into(), app_id: Some(id.to_owned()).filter(|i| !i.is_empty()), exe: Some(exe.to_owned()).filter(|e| !e.is_empty()), link: Some(r"C:\x.lnk".into()) };
        let find = |p: Pin, counterpart: Option<&str>| same_app(&p, counterpart, &here).map(|e| e.app_id.as_str());
        assert_eq!(find(pin("Discord", "com.squirrel.Discord.Discord", r"c:\users\me\discord\update.exe"), None), Some("com.discordapp.Discord"));
        assert_eq!(find(pin("Steam", "", r"c:\steam\steam.exe"), None), Some("steam"));
        assert_eq!(find(pin("Mozilla Firefox", "308046B0AF4A39CB", r"c:\mozilla\firefox.exe"), None), Some("firefox"), "by its program");
        assert_eq!(find(pin("Visual Studio Code", "Microsoft.VisualStudioCode", r"c:\code\Code.exe"), None), Some("code-oss"));
        assert_eq!(find(pin("Explorer", "Microsoft.Windows.Explorer", ""), Some("org.kde.dolphin.desktop")), Some("org.kde.dolphin"), "in any language");
        assert_eq!(find(pin("League of Legends", "", r"c:\riot games\client.exe"), None), None);
        // An app's pin is the one made from its entry: nothing of Windows' stays in it.
        let p = from_windows(&pin("Terminal", "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App", ""), &here).expect("Konsole");
        assert_eq!((p.app_id.as_deref(), p.link), (Some("org.kde.konsole"), None));
    }

    #[test]
    fn a_window_icon_is_the_largest_picture_in_it() {
        let png = |n: u32| {
            let mut b = std::io::Cursor::new(Vec::new());
            image::RgbaImage::from_pixel(n, n, image::Rgba([n as u8, 0, 0, 255])).write_to(&mut b, image::ImageFormat::Png).expect("png");
            b.into_inner()
        };
        let data = [b"\0\0QPixmapIconEngine".to_vec(), png(16), vec![0, 1, 2], png(64), vec![9], png(32)].concat();
        assert_eq!(largest_png(&data).map(|p| p.dimensions()), Some((64, 64)));
        assert!(largest_png(b"nothing here").is_none());
    }
}
