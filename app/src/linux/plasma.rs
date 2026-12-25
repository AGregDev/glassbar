//! Glassbar in Plasma's place, while it runs: Plasma's own panel is out of sight, and the keys
//! that open its launcher and switch between its tasks (Meta alone, Meta+1 to 9, unless the
//! person set others) are answered here. And always given back. Meta+S opens our launcher too,
//! unless something else has that key.
//!
//! The panel: Plasma's scripting interface moves it to a screen that does not exist. It keeps
//! its widgets and settings, and comes back the same way. Only a panel along the bottom or one
//! that lists windows goes: a bar along the top stays. Plasma makes a panel's widgets when the
//! panel first comes in sight, and some are needed without it (the tray has the notifications
//! and the clipboard in it): so it goes only when they are there.
//!
//! Its notifications: as they come, they show beside their icon in that panel, and without it
//! in the wrong corner. So Plasma is told the corner by name meanwhile, unless the person chose one.
//!
//! The keys: the shortcut service, a part of KWin, is told that Plasma's two uses of them are
//! not there at the moment, and ours are. The shortcuts saved in System Settings do not change.
//! Up to Plasma 6.6 a key belongs to a use that is not there too: there Plasma's two have no key
//! meanwhile, and get back the ones they had.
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
    /// A screen came or went: Plasma may have a panel there.
    Screens,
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

/// A screen came or went.
pub fn screens_changed() {
    tell(Job::Screens);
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
                && let Some(n) = if action == SEARCH[1] { Some(0) } else { (0..=9).find(|n| ours(*n)[1] == action) }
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
            Job::Shell | Job::Screens => {
                if matches!(job, Job::Screens) {
                    // (Plasma's own turn to see it first.)
                    std::thread::sleep(Duration::from_secs(1));
                }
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
    keys: Vec<(usize, Vec<Keys>)>,
    notices: Option<(Option<String>, String)>,
}

impl Taken {
    fn read(data: &Path) -> Option<Taken> {
        let v: Json = serde_json::from_str(&std::fs::read_to_string(data.join(FILE)).ok()?).ok()?;
        let list = |k: &str| v[k].as_array().cloned().unwrap_or_default();
        Some(Taken {
            panels: list("panels").iter().filter_map(|p| Some((p[0].as_i64()?, p[1].as_i64()?))).collect(),
            keys: list("keys").iter().filter_map(|k| Some((k[0].as_u64()? as usize, serde_json::from_value(k[1].clone()).ok()?))).filter(|k| k.0 <= 9).collect(),
            notices: v["notices"][1].as_str().map(|ours| (v["notices"][0].as_str().map(str::to_owned), ours.to_owned())),
        })
    }

    fn write(&self, data: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(data)?;
        std::fs::write(data.join(FILE), json!({ "panels": self.panels, "keys": self.keys, "notices": self.notices }).to_string())
    }
}

/// One of Plasma's panels.
#[derive(Debug, PartialEq)]
struct Panel {
    id: i64,
    /// The screen it belongs on.
    home: i64,
    /// "bottom", "top", "left" or "right".
    edge: String,
    widgets: Vec<String>,
}

/// The script that lists them, with the number of screens. (A panel that is not in sight says it
/// is on screen -1, up to Plasma 6.6: then what it saved tells where it belongs.)
const LIST: &str = "print(JSON.stringify([screenCount, panels().map(p => [p.id, p.screen, p.location, p.widgets().map(w => w.type), Number(p.readConfig('lastScreen', -1))])]))";

/// What that script printed. A panel whose screen is not connected is left out: Plasma keeps it
/// until the screen is back (`screens_changed`).
fn panels(list: &str) -> Vec<Panel> {
    let v: Json = serde_json::from_str(list.trim()).unwrap_or_default();
    let real = |n: &Json| n.as_i64().filter(|n| (0..NOWHERE).contains(n));
    let one = |p: &Json| {
        let home = real(&p[1]).or(real(&p[4])).unwrap_or(0);
        let widgets = p[3].as_array().into_iter().flatten().filter_map(|w| w.as_str().map(str::to_owned)).collect();
        Some(Panel { id: p[0].as_i64()?, home, edge: p[2].as_str()?.to_owned(), widgets }).filter(|p| p.home < v[0].as_i64().unwrap_or(0))
    };
    v[1].as_array().into_iter().flatten().filter_map(one).collect()
}

impl Panel {
    fn has(&self, widget: &str) -> bool {
        self.widgets.iter().any(|w| w == widget)
    }

    /// Glassbar takes the place of the panels along the bottom, and of any that lists windows.
    fn is_replaced(&self) -> bool {
        self.edge == "bottom" || self.has("org.kde.plasma.icontasks") || self.has("org.kde.plasma.taskmanager")
    }

    /// Plasma's notifications come from here.
    fn notifies(&self) -> bool {
        self.has(TRAY) || self.has("org.kde.plasma.notifications")
    }
}
const TRAY: &str = "org.kde.plasma.systemtray";

/// The script that puts panels out of sight. Plasma saves the screen they belong on all the
/// same, so should it start without Glassbar they are there.
fn away(panels: &[(i64, i64)]) -> String {
    format!("const home = {}; panels().forEach(p => {{ const h = home.find(h => h[0] == p.id); if (h) {{ p.screen = {NOWHERE}; p.writeConfig('lastScreen', h[1]) }} }})", json!(panels))
}

/// The script that brings them back. (To the first screen, when theirs went in the meantime.)
fn back(panels: &[(i64, i64)]) -> String {
    format!("const home = {}; panels().forEach(p => {{ const h = home.find(h => h[0] == p.id); if (h && (p.screen == {NOWHERE} || p.screen < 0)) p.screen = h[1] < screenCount ? h[1] : 0 }})", json!(panels))
}

/// Hides Plasma's panel and takes its keys, keeping what was there in `plasma.json` first. (The
/// panels and keys in that file already are from before Glassbar: they stay.)
fn take(data: &Path) {
    let Ok(_busy) = BUSY.lock() else { return };
    if QUITTING.load(SeqCst) {
        return;
    }
    let mut taken = Taken::read(data).unwrap_or_default();
    let all = script(LIST).map(|l| panels(&l)).unwrap_or_else(|e| {
        crate::log(&format!("panels: {e}"));
        Vec::new()
    });
    let replaced: Vec<&Panel> = all.iter().filter(|p| p.is_replaced()).collect();
    for p in &replaced {
        if !taken.panels.iter().any(|(id, _)| *id == p.id) {
            taken.panels.push((p.id, p.home));
        }
    }
    for n in 0..=9 {
        let now = keys_of(&plasmas(n));
        // (None now: the person set none, or we have them, and the file says which.)
        if !now.is_empty() {
            taken.keys.retain(|k| k.0 != n);
            taken.keys.push((n, now));
        }
    }
    let corner = corner(&all).filter(|_| desktop::kde_setting(NOTICES.0, NOTICES.1, NOTICES.2).is_none_or(|at| at == BY_THE_ICON));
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
    for (n, k) in &taken.keys {
        if let Err(e) = take_key(*n, k) {
            crate::log(&format!("key {n}: {e}"));
        }
    }
    let search: Keys = (vec![META_S, 0, 0, 0],);
    let free = accel("globalShortcutAvailable", &(&search, SEARCH[0])).ok().and_then(|m| m.body().deserialize::<bool>().ok()).unwrap_or(false);
    if free && let Err(e) = accel("doRegister", &(&SEARCH[..],)).and_then(|_| accel("setShortcutKeys", &(&SEARCH[..], &[search][..], PRESENT | AS_GIVEN))) {
        crate::log(&format!("Meta+S: {e}"));
    }
    crate::log(&format!("{} of Plasma's shortcuts are ours{}", taken.keys.len(), if free { ", and Meta+S" } else { "" }));
    if replaced.is_empty() {
        return;
    }
    let homes: Vec<(i64, i64)> = taken.panels.iter().filter(|(id, _)| replaced.iter().any(|p| p.id == *id)).copied().collect();
    let tray = replaced.iter().any(|p| p.has(TRAY));
    if replaced.iter().any(|p| p.notifies()) && !widgets_are_made(tray) {
        // A Plasma that ended while its panel was away starts with it away: it comes first.
        if let Err(e) = script(&back(&homes)) {
            crate::log(&format!("panels: {e}"));
        }
        wait_for_widgets(tray);
    }
    if QUITTING.load(SeqCst) {
        return;
    }
    let r = script(&away(&homes));
    crate::log(&format!("Plasma's panel hidden ({}){}", homes.len(), r.err().map_or(String::new(), |e| format!(": {e}"))));
}

const NOTIFICATIONS: &str = "org.freedesktop.Notifications";

/// Plasma's shell has made the widgets that are needed without the panel: its tray, by the name
/// that one takes on the bus, and the notifications.
fn widgets_are_made(tray: bool) -> bool {
    (!tray || tray_is_made()) && bus::has(NOTIFICATIONS)
}

fn tray_is_made() -> bool {
    let shell = bus::call(bus::session(), "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "GetConnectionUnixProcessID", &(SHELL,));
    let pid: Option<u32> = shell.ok().and_then(|m| m.body().deserialize().ok());
    pid.is_some_and(|pid| bus::has(&format!("org.kde.StatusNotifierHost-{pid}")))
}

/// Waits for that. (Not long once the tray is there: the person may have no notifications in it.)
fn wait_for_widgets(tray: bool) {
    let from = Instant::now();
    let mut tray_at = None;
    while !QUITTING.load(SeqCst) && from.elapsed() < Duration::from_secs(12) && tray_at.is_none_or(|at: Instant| at.elapsed() < Duration::from_secs(3)) {
        if widgets_are_made(tray) {
            // The rest of the tray's icons come right after.
            std::thread::sleep(Duration::from_millis(600));
            break;
        }
        if tray_at.is_none() && tray_is_made() {
            tray_at = Some(Instant::now());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    crate::log(&format!("Plasma's tray came after {} ms", from.elapsed().as_millis()));
}

/// Where Plasma's notifications come up: the file, group and key of that setting.
const NOTICES: (&str, &str, &str) = ("plasmanotifyrc", "[Notifications]", "PopupPosition");
/// Its value as Plasma comes: beside their icon in the panel.
const BY_THE_ICON: &str = "CloseToWidget";

/// The corner notifications come up in when the panel with their icon is in sight, for the time
/// it is not. None while such a panel stays (or there is none).
fn corner(all: &[Panel]) -> Option<&'static str> {
    let with_icon = || all.iter().filter(|p| p.notifies());
    if !with_icon().all(Panel::is_replaced) {
        return None;
    }
    Some(match with_icon().next()?.edge.as_str() {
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
    desktop::change_settings(name, |old| desktop::with_ini_value(old, group, key, place)).map_err(|e| e.to_string())?;
    let changed = std::collections::HashMap::from([(group.trim_matches(['[', ']']), vec![key.as_bytes()])]);
    bus::session().ok_or("no bus")?.emit_signal(None::<&str>, format!("/{name}"), "org.kde.kconfig.notify", "ConfigChanged", &(changed,)).map_err(|e| e.to_string())
}

/// Plasma's shell does not run (the session ends): when it ended it saved the panels as they
/// were, away. Its settings say where they belong again, for its next start.
fn back_in_its_settings(panels: &[(i64, i64)]) -> std::io::Result<()> {
    desktop::change_settings("plasma-org.kde.plasma.desktop-appletsrc", |old| settings_with_panels(old, panels))
}

fn settings_with_panels(old: &str, panels: &[(i64, i64)]) -> String {
    let mut text = old.to_owned();
    for (id, home) in panels {
        let group = format!("[Containments][{id}]");
        if desktop::ini_value(&text, &group, "lastScreen").is_some_and(|s| s == NOWHERE.to_string()) {
            text = desktop::with_ini_value(&text, &group, "lastScreen", Some(&home.to_string()));
        }
    }
    text
}

/// Gives Plasma's panel and keys back. Does nothing when there is no `plasma.json` (they were
/// given back already). False when Plasma's shell did not answer: the file stays, for another try.
pub fn restore(data: &Path) -> bool {
    let Ok(_busy) = BUSY.lock() else { return false };
    let Some(taken) = Taken::read(data) else { return true };
    let mut done = true;
    for (n, k) in &taken.keys {
        if let Err(e) = give_key(*n, k) {
            crate::log(&format!("key {n}: {e}"));
            // (KWin is gone. Where only this file knows the key, it stays for the next start.)
            done &= !blanked(*n);
        }
    }
    let _ = accel("setInactive", &(&SEARCH[..],)).and_then(|_| accel("unregister", &(SEARCH[0], SEARCH[1])));
    if !taken.panels.is_empty()
        && let Err(e) = script(&back(&taken.panels))
    {
        crate::log(&format!("panels: {e}"));
        let ended = !bus::has(SHELL);
        done &= ended;
        if ended && let Err(e) = back_in_its_settings(&taken.panels) {
            crate::log(&format!("Plasma's settings: {e}"));
        }
    }
    // (Unless the person chose another place in the meantime.)
    if let Some((was, ours)) = &taken.notices
        && notices_at().as_ref() == Some(ours)
        && let Err(e) = show_notices_at(was.as_deref())
    {
        crate::log(&format!("notifications: {e}"));
    }
    if done {
        let _ = std::fs::remove_file(data.join(FILE));
        crate::log("Plasma's panel and keys given back");
    }
    done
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

/// Ours for a key Plasma has no use for: the launcher opens with it as Windows' search does.
const SEARCH: [&str; 4] = ["glassbar", "search", "Glassbar", "Open the launcher to search"];
/// As Qt numbers it.
const META_S: i32 = 0x1000_0000 | 0x53;

/// Makes a key of Plasma's ours.
fn take_key(n: usize, keys: &[Keys]) -> Result<(), String> {
    let (theirs, mine) = (plasmas(n), ours(n));
    let none: &[Keys] = &[];
    accel("setInactive", &(&theirs[..],))?;
    accel("doRegister", &(&mine[..],))?;
    accel("setShortcutKeys", &(&mine[..], keys, PRESENT | AS_GIVEN))?;
    if keys_of(&mine).len() < keys.len() {
        // (Plasma 6.6: still Plasma's.)
        accel("setShortcutKeys", &(&theirs[..], none, AS_GIVEN))?;
        accel("setShortcutKeys", &(&mine[..], keys, PRESENT | AS_GIVEN))?;
    }
    Ok(())
}

/// Gives it back: with what is saved for it, or with `keys` where Plasma's use of it was left
/// without any.
fn give_key(n: usize, keys: &[Keys]) -> Result<(), String> {
    let (theirs, mine) = (plasmas(n), ours(n));
    let none: &[Keys] = &[];
    accel("setInactive", &(&mine[..],))?;
    accel("unregister", &(mine[0].as_str(), mine[1].as_str()))?;
    accel("setShortcutKeys", &(&theirs[..], none, PRESENT))?;
    if keys_of(&theirs).is_empty() {
        accel("setShortcutKeys", &(&theirs[..], keys, PRESENT | AS_GIVEN))?;
    }
    Ok(())
}

/// Whether the saved shortcuts have no key for Plasma's use of this one (`take_key`).
fn blanked(n: usize) -> bool {
    let file = std::fs::read_to_string(desktop::config_home().join("kglobalshortcutsrc")).unwrap_or_default();
    desktop::ini_value(&file, "[plasmashell]", &plasmas(n)[1]).is_some_and(|v| v.starts_with("none,") || v.starts_with(','))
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
        if crate::LOG.lock().is_ok_and(|l| l.is_some()) {
            c.arg("--log");
        }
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
/// (not when it crashed within a minute: it would go on crashing), with a log if it kept one.
/// Otherwise Plasma has its panel and keys back, unless a new Glassbar took over (an update, a
/// restart).
pub fn guard(pid: u32, log: bool) {
    let (from, data) = (Instant::now(), store::data_dir());
    let _ = std::fs::remove_file(data.join(CRASHED));
    let end = proc::end_of(pid);
    // Who started us waits for this (`start_guard`).
    let mut out = std::io::stdout();
    let _ = out.write_all(b"!").and_then(|_| out.flush());
    while proc::alive(pid) {
        wake::wait(&[end.as_ref().map_or(-1, |e| e.as_raw_fd())], if end.is_some() { -1 } else { 500 });
    }
    let ran = from.elapsed();
    let crashed = std::fs::remove_file(data.join(CRASHED)).is_ok();
    std::thread::sleep(Duration::from_millis(800));
    if app::runs() {
        return;
    }
    if crashed
        && ran > Duration::from_secs(60)
        && let Ok(exe) = std::env::current_exe()
    {
        let mut line = vec![exe.to_string_lossy().into_owned(), "--signin".into()];
        if log {
            line.extend(["--log".into(), "--again".into()]);
        }
        if platform::run(&line, None, "glassbar") {
            std::thread::sleep(Duration::from_secs(5));
            if app::runs() {
                return;
            }
        }
    }
    // (While KWin starts again Plasma's shell may be there and not answer.)
    while !restore(&data) && from.elapsed() < Duration::from_secs(60) + ran && !app::runs() {
        std::thread::sleep(Duration::from_secs(2));
    }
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
        let list = r#"[2,[[2,0,"bottom",["org.kde.plasma.kickoff","org.kde.plasma.icontasks"],0],[5,1,"top",["org.kde.plasma.appmenu"],1],[6,1,"left",["org.kde.plasma.taskmanager"],1]]]"#;
        let replaced: Vec<i64> = panels(list).iter().filter(|p| p.is_replaced()).map(|p| p.id).collect();
        assert_eq!(replaced, [2, 6]);
        assert!(panels("").is_empty() && panels("Error: locked").is_empty());
    }

    #[test]
    fn a_panel_belongs_where_it_was_before_glassbar() {
        // As Plasma 6.7 tells it, and as those before do: in sight, away, away since its start,
        // and on a screen that is not connected.
        let list = r#"[2,[[1,1,"bottom",[],1],[2,77,"bottom",[],1],[3,77,"bottom",[],77],[4,3,"bottom",[],3],
            [5,1,"bottom",[],1],[6,-1,"bottom",[],1],[7,-1,"bottom",[],77],[8,-1,"bottom",[],3]]]"#;
        let homes: Vec<(i64, i64)> = panels(list).iter().map(|p| (p.id, p.home)).collect();
        assert_eq!(homes, [(1, 1), (2, 1), (3, 0), (5, 1), (6, 1), (7, 0)]);
    }

    #[test]
    fn plasmas_settings_say_where_its_panels_belong() {
        let old = "[Containments][2]\nlastScreen=77\nlocation=4\n\n[Containments][2][Applets][3]\nplugin=x\n\n[Containments][5]\nlastScreen=1\n";
        let new = settings_with_panels(old, &[(2, 1), (5, 0), (9, 0)]);
        assert_eq!(new, old.replace("lastScreen=77", "lastScreen=1"));
        assert_eq!(settings_with_panels(&new, &[(2, 1)]), new);
    }

    #[test]
    fn notifications_keep_their_corner() {
        let one = |id, edge: &str, widgets: &[&str]| Panel { id, home: 0, edge: edge.into(), widgets: widgets.iter().map(|w| format!("org.kde.plasma.{w}")).collect() };
        assert_eq!(["bottom", "top", "left", "right"].map(|e| corner(&[one(2, e, &["icontasks", "systemtray"])])), [Some("BottomRight"), Some("TopRight"), Some("BottomLeft"), Some("BottomRight")]);
        assert_eq!(corner(&[one(2, "bottom", &["icontasks"]), one(5, "top", &["systemtray"])]), None, "their icon is on the bar that stays");
        assert_eq!(corner(&[]), None);
    }

    #[test]
    fn what_was_taken_is_kept_in_a_file() {
        let dir = std::env::temp_dir().join(format!("glassbar-plasma-{}", std::process::id()));
        assert_eq!(Taken::read(&dir), None);
        for notices in [None, Some((None, "BottomRight".to_owned())), Some((Some("CloseToWidget".to_owned()), "TopRight".to_owned()))] {
            let t = Taken { panels: vec![(2, 0), (6, 1)], keys: vec![(0, vec![(vec![0x1000_0022, 0, 0, 0],), (vec![0x0900_0030, 0, 0, 0],)]), (9, vec![])], notices };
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
