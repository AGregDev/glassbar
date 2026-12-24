//! Glassbar in Plasma's place, while it runs: Plasma's own panel is out of sight, and the keys
//! that open its launcher and switch between its tasks (Meta alone, Meta+1 to 9, unless the
//! person set others) are answered here. And always given back.
//!
//! The panel: Plasma's scripting interface moves it to a screen that does not exist. It keeps
//! its widgets and settings, and comes back the same way (or by itself when Plasma starts again).
//! Only a panel along the bottom or one that lists windows goes: a bar along the top stays.
//!
//! Its notifications: as they come, they show beside their icon in that panel, and without it
//! in the wrong corner. So Plasma is told the corner by name meanwhile, unless the person chose one.
//!
//! The keys: the shortcut service, a part of KWin, is told that Plasma's two uses of them are
//! not there at the moment, and ours are. The shortcuts saved in System Settings do not change.
//!
//! What was there is written to `plasma.json` in Glassbar's data folder before anything changes.
//! Giving back (`restore`) undoes it and removes the file: on quitting, from `--restore` and
//! `--uninstall`, and from the `--guard` process, which outlives a Glassbar that crashed or was
//! ended. Nothing is taken before that process runs.
//!
//! The thread `plasma` does this when Plasma's shell comes up (again), and reads the desktop's
//! wallpaper when it changes. A QA run does not start it.

use crate::linux::{app, bus, desktop, proc, wake};
use crate::{os, platform, store};
use serde_json::{Value as Json, json};
use std::ffi::CString;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStringExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};
use zbus::Message;
use zbus::zvariant::{OwnedValue, Value};

/// The desktop's wallpaper was read (again).
pub const WM_WALLPAPER: u32 = 0x8000 + 43;
/// One of the borrowed keys was pressed: 0 for the launcher, 1 to 9 for an app on the dock.
pub const WM_KEY: u32 = 0x8000 + 44;

const SHELL: &str = "org.kde.plasmashell";

/// The signals to listen for (`bus::listen`, `heard`).
pub const RULES: [&str; 3] = [
    "type='signal',interface='org.freedesktop.DBus',member='NameOwnerChanged',arg0='org.kde.plasmashell'",
    "type='signal',interface='org.kde.PlasmaShell',member='wallpaperChanged'",
    "type='signal',interface='org.kde.kglobalaccel.Component',member='globalShortcutPressed',path='/component/glassbar'",
];

enum Job {
    /// Plasma's shell came up.
    Shell,
    Wallpaper,
    /// Glassbar is quitting: the thread ends.
    Quit,
}

/// Where `heard` tells the thread of a change.
static EARS: Mutex<Option<Sender<Job>>> = Mutex::new(None);
/// Held while something of Plasma's is taken or given back.
static BUSY: Mutex<()> = Mutex::new(());
static QUITTING: AtomicBool = AtomicBool::new(false);

pub fn start() {
    mark_faults();
    let (tx, rx) = channel();
    let _ = tx.send(Job::Shell);
    if let Ok(mut e) = EARS.lock() {
        *e = Some(tx);
    }
    let _ = std::thread::Builder::new().name("plasma".into()).spawn(move || work(&rx));
}

/// Quitting: the thread ends, and Plasma has back what is Plasma's.
pub fn stop() {
    QUITTING.store(true, SeqCst);
    tell(Job::Quit);
    restore(&store::data_dir());
}

fn tell(j: Job) {
    if let Ok(e) = EARS.lock()
        && let Some(tx) = e.as_ref()
    {
        let _ = tx.send(j);
    }
}

/// A signal from the bus.
pub fn heard(m: &Message) {
    let h = m.header();
    match h.member().map(|n| n.as_str()) {
        Some("NameOwnerChanged") => {
            if m.body().deserialize::<(String, String, String)>().is_ok_and(|(name, _, now)| name == SHELL && !now.is_empty()) {
                tell(Job::Shell);
            }
        }
        Some("wallpaperChanged") => tell(Job::Wallpaper),
        Some("globalShortcutPressed") => {
            if let Ok((_, action, _)) = m.body().deserialize::<(String, String, i64)>()
                && let Some(n) = (0..=9).find(|n| ours(*n)[1] == action)
            {
                crate::post(os::id(os::MAIN), WM_KEY, n);
            }
        }
        _ => {}
    }
}

fn work(rx: &Receiver<Job>) {
    let guarded = start_guard();
    if !guarded {
        crate::log("no guard: Plasma keeps its panel and keys");
    }
    while let Ok(job) = rx.recv() {
        match job {
            Job::Quit => return,
            Job::Shell => {
                if !shell_is_up() {
                    continue;
                }
                if guarded {
                    take(&store::data_dir());
                }
            }
            Job::Wallpaper => {
                // (One signal for each screen, and a short wait until the new one is saved.)
                std::thread::sleep(Duration::from_millis(300));
            }
        }
        let new = read_wallpapers();
        if let Ok(mut w) = WALLPAPERS.lock() {
            *w = new;
        }
        app::notify(WM_WALLPAPER);
    }
}

/// Runs a script in Plasma's shell; what it prints. (Only when the shell runs: asking for it
/// would start it, at the end of a session too.)
fn script(js: &str) -> Result<String, String> {
    if !bus::has(SHELL) {
        return Err("Plasma's shell does not run".into());
    }
    let m = bus::call(bus::session(), SHELL, "/PlasmaShell", "org.kde.PlasmaShell", "evaluateScript", &(js,))?;
    m.body().deserialize().map_err(|e| e.to_string())
}

/// Waits until Plasma's shell has made its panels. (It is on the bus before that.) False when it
/// does not run: its coming is a signal of its own.
fn shell_is_up() -> bool {
    let from = Instant::now();
    while !QUITTING.load(SeqCst) && bus::has(SHELL) {
        let panels = script("print(panels().length)").ok().and_then(|n| n.trim().parse::<u32>().ok());
        // (A desktop may have no panel at all.)
        if panels.is_some_and(|n| n > 0 || from.elapsed() > Duration::from_secs(5)) {
            return true;
        }
        if from.elapsed() > Duration::from_secs(30) {
            break;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    false
}

// ---------- Taking and giving back ----------

const FILE: &str = "plasma.json";
/// A screen no computer has: a panel there is not shown.
const NOWHERE: i64 = 77;

/// What Plasma has back afterwards: each panel's screen, the uses of its keys, and where its
/// notifications come up (what the person's settings said, and what Glassbar put there).
#[derive(Debug, Default, PartialEq)]
struct Taken {
    panels: Vec<(i64, i64)>,
    keys: Vec<usize>,
    notices: Option<(Option<String>, String)>,
}

impl Taken {
    fn read(data: &Path) -> Option<Taken> {
        let v: Json = serde_json::from_str(&std::fs::read_to_string(data.join(FILE)).ok()?).ok()?;
        let list = |k: &str| v[k].as_array().cloned().unwrap_or_default();
        Some(Taken {
            panels: list("panels").iter().filter_map(|p| Some((p[0].as_i64()?, p[1].as_i64()?))).collect(),
            keys: list("keys").iter().filter_map(|k| Some(k.as_u64()? as usize)).filter(|k| *k <= 9).collect(),
            notices: v["notices"][1].as_str().map(|ours| (v["notices"][0].as_str().map(str::to_owned), ours.to_owned())),
        })
    }

    fn write(&self, data: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(data)?;
        std::fs::write(data.join(FILE), json!({ "panels": self.panels, "keys": self.keys, "notices": self.notices }).to_string())
    }
}

/// Hides Plasma's panel and takes its keys, keeping what was there in `plasma.json` first. (The
/// panels and keys in that file already are from before Glassbar: they stay.)
fn take(data: &Path) {
    let Ok(_busy) = BUSY.lock() else { return };
    if QUITTING.load(SeqCst) {
        return;
    }
    let mut taken = Taken::read(data).unwrap_or_default();
    let list = script("print(JSON.stringify(panels().map(p => [p.id, p.screen, p.location, p.widgets().map(w => w.type)])))").unwrap_or_else(|e| {
        crate::log(&format!("panels: {e}"));
        String::new()
    });
    let hide = panels_to_hide(&list);
    for (id, screen) in &hide {
        if !taken.panels.iter().any(|(i, _)| i == id) {
            taken.panels.push((*id, if *screen == NOWHERE { 0 } else { *screen }));
        }
    }
    let keys: Vec<(usize, Vec<Keys>)> = (0..=9).map(|n| (n, keys_of(&plasmas(n)))).filter(|(_, k)| !k.is_empty()).collect();
    for (n, _) in &keys {
        if !taken.keys.contains(n) {
            taken.keys.push(*n);
        }
    }
    let corner = corner(&list, &hide).filter(|_| desktop::kde_setting(NOTICES.0, NOTICES.1, NOTICES.2).is_none_or(|at| at == BY_THE_ICON));
    if let Some(c) = corner {
        taken.notices = Some((notices_at(), c.to_owned()));
    }
    // Nothing changes that could not be undone.
    if let Err(e) = taken.write(data) {
        return crate::log(&format!("Plasma's panel stays: {e}"));
    }
    if let Some(c) = corner {
        let r = show_notices_at(Some(c));
        crate::log(&format!("notifications come up at {c}{}", r.err().map_or(String::new(), |e| format!(": {e}"))));
    }
    if !hide.is_empty() {
        let ids: Vec<i64> = hide.iter().map(|p| p.0).collect();
        let r = script(&format!("panels().forEach(p => {{ if ({}.includes(p.id)) p.screen = {NOWHERE} }})", json!(ids)));
        crate::log(&format!("Plasma's panel hidden ({}){}", ids.len(), r.err().map_or(String::new(), |e| format!(": {e}"))));
    }
    for (n, k) in &keys {
        let (theirs, mine) = (plasmas(*n), ours(*n));
        let r = accel("setInactive", &(&theirs[..],)).and_then(|_| accel("doRegister", &(&mine[..],))).and_then(|_| accel("setShortcutKeys", &(&mine[..], k, PRESENT | AS_GIVEN)));
        if let Err(e) = r {
            crate::log(&format!("key {n}: {e}"));
        }
    }
    crate::log(&format!("{} of Plasma's shortcuts are ours", keys.len()));
}

/// The panels Glassbar takes the place of, as (number, screen): those along the bottom, and any
/// that lists windows.
fn panels_to_hide(list: &str) -> Vec<(i64, i64)> {
    let all: Json = serde_json::from_str(list.trim()).unwrap_or_default();
    let tasks = |p: &Json| p[3].as_array().is_some_and(|w| w.iter().any(|t| t.as_str().is_some_and(|t| t == "org.kde.plasma.icontasks" || t == "org.kde.plasma.taskmanager")));
    let ours = all.as_array().into_iter().flatten().filter(|p| p[2] == "bottom" || tasks(p));
    ours.filter_map(|p| Some((p[0].as_i64()?, p[1].as_i64()?))).collect()
}

/// Where Plasma's notifications come up: the file, group and key of that setting.
const NOTICES: (&str, &str, &str) = ("plasmanotifyrc", "[Notifications]", "PopupPosition");
/// Its value as Plasma comes: beside their icon in the panel.
const BY_THE_ICON: &str = "CloseToWidget";

/// The corner notifications come up in when the panel with their icon is in sight, for the time
/// it is not. None while such a panel stays (or there is none).
fn corner(list: &str, hidden: &[(i64, i64)]) -> Option<&'static str> {
    let all: Json = serde_json::from_str(list.trim()).ok()?;
    let has_icon = |p: &&Json| p[3].as_array().is_some_and(|w| w.iter().any(|t| t.as_str().is_some_and(|t| t == "org.kde.plasma.systemtray" || t == "org.kde.plasma.notifications")));
    let with_icon: Vec<&Json> = all.as_array()?.iter().filter(has_icon).collect();
    if with_icon.iter().any(|p| !hidden.iter().any(|(id, _)| p[0] == *id)) {
        return None;
    }
    Some(match with_icon.first()?[2].as_str()? {
        "top" => "TopRight",
        "left" => "BottomLeft",
        _ => "BottomRight",
    })
}

/// What the person's own settings say about it.
fn notices_at() -> Option<String> {
    let (file, group, key) = NOTICES;
    desktop::ini_value(&std::fs::read_to_string(desktop::config_home().join(file)).ok()?, group, key)
}

/// Writes that setting (None takes it out) as KDE's own programs do, and tells Plasma of it.
fn show_notices_at(place: Option<&str>) -> Result<(), String> {
    let (name, group, key) = NOTICES;
    let file = desktop::config_home().join(name);
    // (The file may be a link into a folder of settings files.)
    let file = file.canonicalize().unwrap_or(file);
    let (old, there) = match std::fs::read_to_string(&file) {
        Ok(t) => (t, true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (String::new(), false),
        Err(e) => return Err(e.to_string()),
    };
    let new = file.with_extension("glassbar");
    if there {
        // With the rights it has.
        std::fs::copy(&file, &new).map_err(|e| e.to_string())?;
    }
    std::fs::write(&new, desktop::with_ini_value(&old, group, key, place)).and_then(|_| std::fs::rename(&new, &file)).map_err(|e| e.to_string())?;
    let changed = std::collections::HashMap::from([(group.trim_matches(['[', ']']), vec![key.as_bytes()])]);
    bus::session().ok_or("no bus")?.emit_signal(None::<&str>, format!("/{name}"), "org.kde.kconfig.notify", "ConfigChanged", &(changed,)).map_err(|e| e.to_string())
}

/// Gives Plasma's panel and keys back. Does nothing when there is no `plasma.json` (they were
/// given back already).
pub fn restore(data: &Path) {
    let Ok(_busy) = BUSY.lock() else { return };
    let Some(taken) = Taken::read(data) else { return };
    for n in &taken.keys {
        let (theirs, mine) = (plasmas(*n), ours(*n));
        let none: &[Keys] = &[];
        let r = accel("setInactive", &(&mine[..],)).and_then(|_| accel("unregister", &(mine[0].as_str(), mine[1].as_str()))).and_then(|_| accel("setShortcutKeys", &(&theirs[..], none, PRESENT)));
        if let Err(e) = r {
            crate::log(&format!("key {n}: {e}"));
        }
    }
    if !taken.panels.is_empty() {
        let back = json!(taken.panels);
        // (A screen that went in the meantime is the first one now.)
        if let Err(e) = script(&format!("const back = {back}; panels().forEach(p => {{ const b = back.find(b => b[0] == p.id); if (b && p.screen == {NOWHERE}) p.screen = b[1] < screenCount ? b[1] : 0 }})")) {
            // Plasma's shell is not there: it brings its panel back itself when it starts.
            crate::log(&format!("panels: {e}"));
        }
    }
    // (Unless the person chose another place in the meantime.)
    if let Some((was, ours)) = &taken.notices
        && notices_at().as_ref() == Some(ours)
        && let Err(e) = show_notices_at(was.as_deref())
    {
        crate::log(&format!("notifications: {e}"));
    }
    let _ = std::fs::remove_file(data.join(FILE));
    crate::log("Plasma's panel and keys given back");
}

// ---------- Keys ----------

/// A shortcut as Qt sends one: up to four keys to press one after the other.
type Keys = (Vec<i32>,);

/// `KGlobalAccel`'s words: the action is there, and has these keys, not saved ones.
const PRESENT: u32 = 2;
const AS_GIVEN: u32 = 4;

fn accel<B: serde::Serialize + zbus::zvariant::DynamicType>(method: &str, body: &B) -> Result<Message, String> {
    bus::call(bus::session(), "org.kde.kglobalaccel", "/kglobalaccel", "org.kde.KGlobalAccel", method, body)
}

/// Plasma's use of a key, as the shortcut service names it: 0 opens the launcher, 1 to 9 a task.
fn plasmas(n: usize) -> [String; 4] {
    match n {
        0 => [SHELL_ID, "activate application launcher", SHELL_ID, "Activate Application Launcher"].map(str::to_owned),
        n => [SHELL_ID.into(), format!("activate task manager entry {n}"), SHELL_ID.into(), format!("Activate Task Manager Entry {n}")],
    }
}
const SHELL_ID: &str = "plasmashell";

/// Ours for the same keys.
fn ours(n: usize) -> [String; 4] {
    match n {
        0 => ["glassbar", "launcher", "Glassbar", "Open the launcher"].map(str::to_owned),
        n => ["glassbar".into(), format!("app {n}"), "Glassbar".into(), format!("Open app {n} on the dock")],
    }
}

/// The keys an action has now.
fn keys_of(action: &[String; 4]) -> Vec<Keys> {
    let all: Vec<Keys> = accel("shortcutKeys", &(&action[..],)).ok().and_then(|m| m.body().deserialize().ok()).unwrap_or_default();
    all.into_iter().filter(|k| k.0.iter().any(|n| *n != 0)).collect()
}

// ---------- The guard ----------

/// Glassbar could not go on (a fault of its own, or KWin ended): the guard starts it again.
const CRASHED: &str = "crashed";
/// The same, as the system wants a path.
static MARK: OnceLock<CString> = OnceLock::new();

pub fn mark_crashed() {
    let _ = std::fs::write(store::data_dir().join(CRASHED), "");
}

/// Should Glassbar stop at a fault of its own, the last thing it does is to leave that mark.
/// (A panic of any thread ends here too: it aborts.)
fn mark_faults() {
    let Ok(path) = CString::new(store::data_dir().join(CRASHED).into_os_string().into_vec()) else { return };
    let _ = MARK.set(path);
    for signal in [libc::SIGSEGV, libc::SIGBUS, libc::SIGILL, libc::SIGFPE, libc::SIGABRT] {
        // SAFETY: a zeroed `sigaction` is an empty one, and `fault` is safe to run at any time.
        unsafe {
            let mut a: libc::sigaction = std::mem::zeroed();
            a.sa_sigaction = fault as extern "C" fn(libc::c_int) as usize;
            a.sa_flags = libc::SA_RESETHAND | libc::SA_NODEFER | libc::SA_ONSTACK;
            libc::sigaction(signal, &a, std::ptr::null_mut());
        }
    }
}

/// Runs in the middle of anything: only calls that are safe there. The signal's own action is
/// back when this runs, so raising it again ends the process as it would have ended.
extern "C" fn fault(signal: libc::c_int) {
    if let Some(p) = MARK.get() {
        // SAFETY: a path that stays, a descriptor used once.
        unsafe {
            let f = libc::open(p.as_ptr(), libc::O_CREAT | libc::O_WRONLY | libc::O_CLOEXEC, 0o600);
            if f >= 0 {
                libc::close(f);
            }
        }
    }
    // SAFETY: sends this thread the signal it is handling.
    unsafe {
        libc::raise(signal);
    }
}

/// Starts the guard of this process and waits until it is on watch. It runs in a unit of its own
/// where there is systemd, which would end it together with Glassbar's.
fn start_guard() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let alone = platform::scope("glassbar").map(|mut c| {
        c.arg(&exe);
        c
    });
    for mut c in alone.into_iter().chain([Command::new(&exe)]) {
        c.args(["--guard", &std::process::id().to_string()]);
        platform::away(&mut c);
        let Ok(mut child) = c.stdout(Stdio::piped()).spawn() else { continue };
        if child.stdout.take().is_some_and(|mut out| wake::wait(&[out.as_raw_fd()], 3000)[0] && out.read(&mut [0; 1]).is_ok_and(|n| n == 1)) {
            return true;
        }
        let _ = child.kill();
        let _ = child.wait();
    }
    false
}

/// `--guard <pid>`: waits for Glassbar's process to end. After a crash it starts Glassbar again
/// (not when it crashed within a minute: it would go on crashing). Otherwise Plasma has its panel
/// and keys back, unless a new Glassbar took over (an update, a restart).
pub fn guard(pid: u32) {
    let (from, data) = (Instant::now(), store::data_dir());
    let _ = std::fs::remove_file(data.join(CRASHED));
    let end = proc::end_of(pid);
    // Who started us waits for this (`start_guard`).
    let mut out = std::io::stdout();
    let _ = out.write_all(b"!").and_then(|_| out.flush());
    while proc::alive(pid) {
        wake::wait(&[end.as_ref().map_or(-1, |e| e.as_raw_fd())], if end.is_some() { -1 } else { 500 });
    }
    let crashed = std::fs::remove_file(data.join(CRASHED)).is_ok();
    std::thread::sleep(Duration::from_millis(800));
    if app::runs() {
        return;
    }
    if crashed && from.elapsed() > Duration::from_secs(60) {
        crate::log("guard: Glassbar crashed, starting it again");
        if let Ok(exe) = std::env::current_exe()
            && platform::run(&[exe.to_string_lossy().into_owned(), "--signin".into()], None, "glassbar")
        {
            std::thread::sleep(Duration::from_secs(5));
            if app::runs() {
                return;
            }
        }
    }
    restore(&data);
}

// ---------- The wallpaper ----------

/// The wallpaper of one screen's desktop, as Plasma describes it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wallpaper {
    /// Which kind ("org.kde.image", "org.kde.color").
    pub plugin: String,
    /// The picture's file or folder; nothing for the global theme's own.
    pub image: String,
    /// How it is fitted, as Qt counts the ways.
    pub fill: i32,
    /// The colour around it (BGR).
    pub color: [u8; 3],
}

static WALLPAPERS: Mutex<Vec<Wallpaper>> = Mutex::new(Vec::new());

/// The wallpaper of the `n`-th screen; None until it was read.
pub fn wallpaper(n: usize) -> Option<Wallpaper> {
    let all = WALLPAPERS.lock().ok()?;
    all.get(n).or(all.first()).cloned()
}

fn read_wallpapers() -> Vec<Wallpaper> {
    let one = |n: u32| -> Option<Wallpaper> {
        let m = bus::call(bus::session(), SHELL, "/PlasmaShell", "org.kde.PlasmaShell", "wallpaper", &(n,)).ok()?;
        let p: std::collections::HashMap<String, OwnedValue> = m.body().deserialize().ok()?;
        let text = |k: &str| p.get(k).and_then(bus::text).unwrap_or_default();
        let plugin = text("wallpaperPlugin");
        (!plugin.is_empty()).then(|| Wallpaper { plugin, image: text("Image"), fill: p.get("FillMode").and_then(|v| i32::try_from(v).ok()).unwrap_or(2), color: p.get("Color").and_then(|v| color(v)).unwrap_or([0x24, 0x20, 0x20]) })
    };
    (0..8).map_while(one).collect()
}

/// A colour as Qt sends one: a structure with 0xAARRGGBB in it (or, written by a script, text).
fn color(v: &Value<'_>) -> Option<[u8; 3]> {
    let n = match v {
        Value::Structure(s) => match s.fields() {
            [Value::U32(n)] => *n,
            _ => return None,
        },
        Value::Str(s) => u32::from_str_radix(s.strip_prefix('#')?, 16).ok()?,
        _ => return None,
    };
    let [b, g, r, _] = n.to_le_bytes();
    Some([b, g, r])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_panels_glassbar_stands_in_for_are_hidden() {
        let list = r#"[[2,0,"bottom",["org.kde.plasma.kickoff","org.kde.plasma.icontasks"]],[5,1,"top",["org.kde.plasma.appmenu"]],[6,1,"left",["org.kde.plasma.taskmanager"]],[7,77,"bottom",[]]]"#;
        assert_eq!(panels_to_hide(list), [(2, 0), (6, 1), (7, 77)]);
        assert!(panels_to_hide("").is_empty() && panels_to_hide("Error: locked").is_empty());
    }

    #[test]
    fn notifications_keep_their_corner() {
        let one = |place: &str| format!(r#"[[2,0,"{place}",["org.kde.plasma.icontasks","org.kde.plasma.systemtray"]]]"#);
        assert_eq!(["bottom", "top", "left", "right"].map(|p| corner(&one(p), &[(2, 0)])), [Some("BottomRight"), Some("TopRight"), Some("BottomLeft"), Some("BottomRight")]);
        let bar = r#"[[2,0,"bottom",["org.kde.plasma.icontasks"]],[5,0,"top",["org.kde.plasma.systemtray"]]]"#;
        assert_eq!(corner(bar, &[(2, 0)]), None, "their icon is on the bar that stays");
        assert_eq!((corner("[]", &[]), corner("", &[])), (None, None));
    }

    #[test]
    fn what_was_taken_is_kept_in_a_file() {
        let dir = std::env::temp_dir().join(format!("glassbar-plasma-{}", std::process::id()));
        assert_eq!(Taken::read(&dir), None);
        for notices in [None, Some((None, "BottomRight".to_owned())), Some((Some("CloseToWidget".to_owned()), "TopRight".to_owned()))] {
            let t = Taken { panels: vec![(2, 0), (6, 1)], keys: vec![0, 1, 9], notices };
            t.write(&dir).expect("written");
            assert_eq!(Taken::read(&dir), Some(t));
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn colours_come_as_numbers_or_words() {
        let sent = Value::from(zbus::zvariant::StructureBuilder::new().add_field(0xff10_2030_u32).build().expect("a colour"));
        assert_eq!(color(&sent), Some([0x30, 0x20, 0x10]));
        assert_eq!(color(&"#102030".into()), Some([0x30, 0x20, 0x10]));
        assert_eq!(color(&"red".into()), None);
    }

    #[test]
    fn each_key_has_its_names() {
        assert_eq!((plasmas(0)[1].as_str(), plasmas(3)[1].as_str()), ("activate application launcher", "activate task manager entry 3"));
        assert_eq!((ours(0)[1].as_str(), ours(9)[1].as_str()), ("launcher", "app 9"));
    }
}
