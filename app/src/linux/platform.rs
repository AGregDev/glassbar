//! Small things Glassbar asks of Linux: starting programs (each in a unit of its own, so none
//! ends with the dock), opening files, folders and addresses, the clipboard, power.

use crate::linux::{bus, desktop, wl};
use crate::os;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;

/// Programs we started that have not ended yet: each is waited for (`reap`).
static STARTED: Mutex<Vec<Child>> = Mutex::new(Vec::new());

/// Starts a program for the person: away from us, in the folder `dir`, as the app `app` (its
/// desktop entry's ID, "" for none), with KWin's leave to come to the front.
pub fn run(args: &[String], dir: Option<&str>, app: &str) -> bool {
    let Some(program) = args.first().and_then(|a| desktop::which(a)) else {
        crate::log(&format!("can't run {}: not found", args.first().map_or("nothing", String::as_str)));
        return false;
    };
    let mut c = match scope(app) {
        Some(mut c) => {
            c.arg(&program);
            c
        }
        None => Command::new(&program),
    };
    c.args(&args[1..]);
    c.current_dir(dir.map(Path::new).filter(|d| d.is_dir()).unwrap_or(&desktop::home()));
    if let Some(t) = wl::activation_token(app) {
        c.env("XDG_ACTIVATION_TOKEN", &t).env("DESKTOP_STARTUP_ID", t);
    }
    start(c)
}

/// Has a command run away from us when it starts: no terminal, a group of its own, and nothing
/// of ours that is open. (The setup file stays mounted for as long as anyone has the descriptor
/// its starter gave it: a stick it is on could not be ejected while Glassbar runs.)
pub fn away(c: &mut Command) {
    use std::os::unix::process::CommandExt;
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0);
    // What an AppImage's starter set for us is not for others.
    for k in ["APPIMAGE", "APPDIR", "ARGV0", "OWD"] {
        c.env_remove(k);
    }
    // SAFETY: only async-signal-safe calls between fork and exec: the signals we take through a
    // file descriptor (`linux/app.rs`) are let through again, and what is open closes at the exec.
    unsafe {
        c.pre_exec(|| {
            let mut none: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut none);
            libc::sigprocmask(libc::SIG_SETMASK, &none, std::ptr::null_mut());
            // (Linux before 5.11 cannot do that in one go.)
            if libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, libc::CLOSE_RANGE_CLOEXEC) != 0 {
                for fd in 3..1024 {
                    libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
                }
            }
            Ok(())
        });
    }
}

/// Starts a command away from us; it is waited for when it ends.
pub fn start(mut c: Command) -> bool {
    away(&mut c);
    reap();
    match c.spawn() {
        Ok(child) => {
            if let Ok(mut g) = STARTED.lock() {
                g.push(child);
            }
            true
        }
        Err(e) => {
            crate::log(&format!("can't run {}: {e}", c.get_program().to_string_lossy()));
            false
        }
    }
}

/// Clears away programs we started that have ended. Returns whether one still runs.
pub fn reap() -> bool {
    let Ok(mut g) = STARTED.lock() else { return false };
    g.retain_mut(|c| matches!(c.try_wait(), Ok(None)));
    !g.is_empty()
}

/// A command that runs what follows in a systemd scope of its own, as Plasma starts apps: they
/// outlive the dock, and the system's limits see one app each. None without systemd.
pub fn scope(app: &str) -> Option<Command> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")?;
    if !Path::new(&runtime).join("systemd/private").exists() {
        return None;
    }
    let mut c = Command::new(desktop::which("systemd-run")?);
    c.args(["--user", "--scope", "-q", "--collect", "--slice=app.slice"]).arg(format!("--unit={}", unit(app))).arg("--");
    Some(c)
}

/// The name of an app's unit: "app-<ID>-<number>.scope", with the ID as systemd escapes it.
fn unit(app: &str) -> String {
    let mut name = String::new();
    for b in app.bytes().take(120) {
        if b.is_ascii_alphanumeric() || b"_.:".contains(&b) {
            name.push(b as char);
        } else {
            name.push_str(&format!("\\x{b:02x}"));
        }
    }
    let when = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    format!("app-{}-{when:x}.scope", if name.is_empty() { "glassbar\\x2drun" } else { &name })
}

/// Opens a file, a folder, an address or a command line, as KRunner would.
pub fn shell(target: &str) -> bool {
    let t = target.trim();
    let open = |what: String| run(&["xdg-open".into(), what], None, "");
    if let Some(which) = t.strip_prefix("folder:") {
        return open(folder(which));
    }
    if t == "terminal:" {
        let mut args = terminal();
        // (The last one says that a command follows.)
        if args.len() > 1 {
            args.pop();
        }
        return run(&args, None, "");
    }
    if t.starts_with("filenamesearch:") && desktop::which("dolphin").is_some() {
        return run(&["dolphin".into(), "--new-window".into(), t.into()], None, "org.kde.dolphin");
    }
    if t.to_lowercase().starts_with("www.") {
        return open(format!("https://{t}"));
    }
    let full = match t.strip_prefix("~/") {
        Some(rest) => desktop::home().join(rest).to_string_lossy().into_owned(),
        None => t.to_owned(),
    };
    let file = Path::new(&full);
    if full.starts_with('/') && file.exists() {
        // A program runs; anything else opens with its app.
        return if file.is_file() && desktop::which(&full).is_some() { run(&[full], None, "") } else { open(full) };
    }
    let line = desktop::exec_args(&full.replace('%', "%%"), &desktop::Entry::default());
    if line.first().is_some_and(|p| desktop::which(p).is_some()) {
        let app = if line[0] == "systemsettings" { "systemsettings" } else { "" };
        return run(&line, None, app);
    }
    open(full)
}

/// One of the person's folders ("DOWNLOAD"), as `user-dirs.dirs` names it.
fn folder(which: &str) -> String {
    let home = desktop::home().to_string_lossy().into_owned();
    let text = std::fs::read_to_string(desktop::config_home().join("user-dirs.dirs")).unwrap_or_default();
    user_dir(&text, which, &home).filter(|d| Path::new(d).is_dir()).unwrap_or(home)
}

fn user_dir(dirs: &str, which: &str, home: &str) -> Option<String> {
    let key = format!("XDG_{which}_DIR=");
    let v = dirs.lines().find_map(|l| l.trim().strip_prefix(&key))?;
    Some(v.trim_matches('"').replace("$HOME", home))
}

/// The person's terminal, with what tells it that a command follows.
pub fn terminal() -> Vec<String> {
    let globals = std::fs::read_to_string(desktop::config_home().join("kdeglobals")).unwrap_or_default();
    let chosen = desktop::ini_value(&globals, "[General]", "TerminalApplication").unwrap_or_default();
    let mut args: Vec<String> = chosen.split_whitespace().map(str::to_owned).collect();
    if args.first().is_none_or(|p| desktop::which(p).is_none()) {
        let known = ["konsole", "xdg-terminal-exec", "alacritty", "kitty", "foot", "ghostty", "wezterm", "gnome-terminal", "xterm"];
        args = vec![known.iter().find(|p| desktop::which(p).is_some()).unwrap_or(&"konsole").to_string()];
    }
    match args[0].rsplit('/').next().unwrap_or("") {
        "gnome-terminal" | "ptyxis" | "kgx" => args.push("--".into()),
        "wezterm" => args.push("start".into()),
        "xdg-terminal-exec" | "foot" | "kitty" => {}
        _ => args.push("-e".into()),
    }
    args
}

/// The clipboard's text (empty when it holds none).
pub fn clipboard_text() -> String {
    wl::clipboard().unwrap_or_default()
}

pub fn set_clipboard_text(text: &str) {
    wl::set_clipboard(text);
}

/// Hands unused memory back to the system.
pub fn trim_working_set() {
    #[cfg(target_env = "gnu")]
    // SAFETY: a plain call of the C library on our own heap.
    unsafe {
        libc::malloc_trim(0);
    }
}

// ---------- Power ----------

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Power {
    Lock,
    SignOut,
    Sleep,
    Restart,
    ShutDown,
}

impl Power {
    pub fn name(self) -> &'static str {
        match self {
            Power::Lock => "Lock",
            Power::SignOut => "Sign out",
            Power::Sleep => "Sleep",
            Power::Restart => "Restart",
            Power::ShutDown => "Shut down",
        }
    }
}

/// Locks, signs out, sleeps, restarts or shuts down, as Plasma's own menu does (its session
/// asks open programs to save and close). A QA run only logs it.
pub fn power(p: Power) {
    crate::log(&format!("action power {}", p.name()));
    if crate::qa() {
        return;
    }
    std::thread::spawn(move || {
        let plasma = |what: &str| bus::call(bus::session(), "org.kde.Shutdown", "/Shutdown", "org.kde.Shutdown", what, &());
        let (done, instead): (_, &[&str]) = match p {
            Power::Lock => (bus::call(bus::session(), "org.freedesktop.ScreenSaver", "/ScreenSaver", "org.freedesktop.ScreenSaver", "Lock", &()), &["loginctl", "lock-session"]),
            Power::SignOut => (plasma("logout"), &[]),
            // (true: the system may ask for a password if its rules want one.)
            Power::Sleep => (bus::call(bus::system(), "org.freedesktop.login1", "/org/freedesktop/login1", "org.freedesktop.login1.Manager", "Suspend", &(true,)), &["systemctl", "suspend"]),
            Power::Restart => (plasma("logoutAndReboot"), &["systemctl", "reboot"]),
            Power::ShutDown => (plasma("logoutAndShutdown"), &["systemctl", "poweroff"]),
        };
        if let Err(e) = done {
            crate::log(&format!("{}: {e}", p.name()));
            if let [program, args @ ..] = instead {
                let mut c = Command::new(program);
                c.args(args);
                start(c);
            }
        }
    });
}

/// Selects a program's file in the file manager (`linux/os.rs`), away from the UI thread.
pub fn show_file(path: String) {
    let token = wl::activation_token("org.kde.dolphin").unwrap_or_default();
    std::thread::spawn(move || {
        let shown = bus::call(bus::session(), "org.freedesktop.FileManager1", "/org/freedesktop/FileManager1", "org.freedesktop.FileManager1", "ShowItems", &(vec![os::file_uri(&path)], token));
        if shown.is_err()
            && let Some(dir) = Path::new(&path).parent()
        {
            run(&["xdg-open".into(), dir.to_string_lossy().into_owned()], None, "");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units_are_named_as_systemd_wants() {
        let u = unit("org.kde.kate");
        assert!(u.starts_with("app-org.kde.kate-") && u.ends_with(".scope"), "{u}");
        assert!(unit("google-chrome").starts_with(r"app-google\x2dchrome-"));
        assert!(unit("Portal 2").starts_with(r"app-Portal\x202-"));
        assert_ne!(unit("a"), unit("a"));
    }

    #[test]
    fn folders_are_found_by_their_names() {
        let t = "# comment\nXDG_DESKTOP_DIR=\"$HOME/Desktop\"\nXDG_DOWNLOAD_DIR=\"$HOME/Downloads\"\nXDG_MUSIC_DIR=\"/data/Music\"\n";
        assert_eq!(user_dir(t, "DOWNLOAD", "/home/me").as_deref(), Some("/home/me/Downloads"));
        assert_eq!(user_dir(t, "MUSIC", "/home/me").as_deref(), Some("/data/Music"));
        assert_eq!(user_dir(t, "VIDEOS", "/home/me"), None);
    }

    #[test]
    fn what_is_not_there_does_not_start() {
        assert!(!run(&["/no/such/program".into()], None, "") && !run(&[], None, ""));
    }
}
