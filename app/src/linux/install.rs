//! Installing, starting at sign-in and uninstalling, on Linux. Glassbar is one file: run as
//! `Glassbar-Setup-<version>-x86_64.AppImage` (or, as any build, with `--install`) it copies
//! itself to `~/.local/bin/glassbar`, adds its desktop entry (with an Uninstall action) and its
//! icon, and starts the installed copy. Starting at sign-in is an entry in `~/.config/autostart`.
//! `glassbar --uninstall` undoes it all except the settings in `~/.config/glassbar`. Nothing
//! needs root.
//!
//! It has to be installed to work: up to Plasma 6.7, KWin tells only a program whose installed
//! desktop entry asks for it about the open windows, and compares the entry's `Exec` with the
//! file that runs. An AppImage runs from a folder of its own that comes and goes, so its
//! program is copied out of it.

use crate::linux::{app, desktop, plasma, proc};
use crate::store;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const ICON: &[u8] = include_bytes!("../../../assets/icon.png");

pub fn installed_exe() -> PathBuf {
    desktop::home().join(".local/bin/glassbar")
}

fn this_exe() -> PathBuf {
    std::env::current_exe().unwrap_or_default()
}

fn entry_file() -> PathBuf {
    desktop::data_home().join("applications/glassbar.desktop")
}

fn autostart_file() -> PathBuf {
    desktop::config_home().join("autostart/glassbar.desktop")
}

fn icon_file() -> PathBuf {
    desktop::data_home().join("icons/hicolor/256x256/apps/glassbar.png")
}

/// Why installing stopped.
pub enum Failure {
    /// A Glassbar that could not be stopped is still open. Nothing changed.
    StillOpen,
    Error(String),
}

/// Started as the setup file: from an AppImage, by a name with "setup" in it, or with
/// `--install`; and not already the installed copy.
pub fn is_setup() -> bool {
    let me = this_exe();
    let name = me.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let packed = std::env::var_os("APPDIR").is_some_and(|d| !d.is_empty() && me.starts_with(d));
    let asked = std::env::args().any(|a| a == "--install");
    (packed || asked || name.contains("setup")) && std::fs::canonicalize(&me).ok() != std::fs::canonicalize(installed_exe()).ok()
}

/// Asks a running Glassbar to quit (it gives Plasma its panel back itself), and ends one that
/// does not answer. False when it is still there.
fn stop_others() -> bool {
    let gone = |tries: u32| {
        (0..tries).any(|n| {
            if n > 0 {
                std::thread::sleep(Duration::from_millis(100));
            }
            !app::runs()
        })
    };
    if !app::runs() {
        return true;
    }
    app::tell("quit");
    if gone(40) {
        return true;
    }
    if let Some(pid) = app::running_pid().filter(|p| proc::is_program(*p, "glassbar")) {
        // SAFETY: ends a process of this person's that is Glassbar.
        unsafe {
            libc::kill(pid as i32, libc::SIGKILL);
        }
    }
    gone(20)
}

/// A path as the first word of an `Exec` line.
fn quoted(path: &Path) -> String {
    let p = path.to_string_lossy();
    if p.bytes().all(|b| b.is_ascii_alphanumeric() || b"/._-+".contains(&b) || b >= 0x80) {
        return p.into_owned();
    }
    let mut out = String::from("\"");
    for c in p.chars() {
        match c {
            // (Escaped once for the quotes and once more for the file.)
            '\\' => out.push_str("\\\\\\\\"),
            '"' | '$' | '`' => {
                out.push_str("\\\\");
                out.push(c);
            }
            '%' => out.push_str("%%"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The desktop entry: what the menus show, and what gives Glassbar KWin's window list and
/// pictures of the screen.
fn entry(exe: &Path) -> String {
    let exe = quoted(exe);
    format!(
        "[Desktop Entry]\nType=Application\nName=Glassbar\nGenericName=Dock\nComment=A fast glass dock for KDE Plasma\nExec={exe}\nIcon=glassbar\nTerminal=false\nCategories=Utility;\nKeywords=dock;panel;taskbar;launcher;\nStartupNotify=false\n\
         X-KDE-Wayland-Interfaces=org_kde_plasma_window_management\nX-KDE-DBUS-Restricted-Interfaces=org.kde.KWin.ScreenShot2\nActions=uninstall;\n\n[Desktop Action uninstall]\nName=Uninstall Glassbar\nExec={exe} --uninstall\n"
    )
}

/// The entry that starts Glassbar at sign-in.
fn autostart_entry(exe: &Path) -> String {
    format!("[Desktop Entry]\nType=Application\nName=Glassbar\nComment=A fast glass dock for KDE Plasma\nExec={} --signin\nIcon=glassbar\nTerminal=false\nOnlyShowIn=KDE;\n", quoted(exe))
}

fn write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(path, bytes)
}

/// Has the menus and KWin read the desktop entries again.
fn entries_changed() {
    if let Some(p) = desktop::which("update-desktop-database") {
        let _ = Command::new(p).arg(desktop::data_home().join("applications")).output();
    }
    // KDE's list of programs, which its whole session shares. Without the menu's name, which
    // Plasma sets for its session, that list comes out empty and is kept so: it is given here.
    // Outside a session (a script at the first start of a computer) the next one makes its own.
    if std::env::var_os("WAYLAND_DISPLAY").is_some()
        && let Some(p) = desktop::which("kbuildsycoca6")
    {
        let menu = std::env::var_os("XDG_MENU_PREFIX").filter(|m| !m.is_empty()).unwrap_or_else(|| "plasma-".into());
        let _ = Command::new(p).env("XDG_MENU_PREFIX", menu).output();
    }
}

/// Installs this program and returns the installed copy's path. `autostart` is the person's
/// "Start when you sign in" (on for a first install).
pub fn install(autostart: bool) -> Result<PathBuf, Failure> {
    if !stop_others() {
        return Err(Failure::StillOpen);
    }
    let target = installed_exe();
    // Copied beside it, then renamed over it: never half a program, and a running one keeps its
    // old file.
    let new = target.with_extension("new");
    let copy = || -> std::io::Result<()> {
        if let Some(d) = target.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::copy(this_exe(), &new)?;
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755))?;
        std::fs::rename(&new, &target)
    };
    if let Err(e) = copy() {
        let _ = std::fs::remove_file(&new);
        return Err(Failure::Error(format!("Couldn't copy Glassbar to {}: {e}", target.display())));
    }
    write(&icon_file(), ICON).and_then(|_| write(&entry_file(), entry(&target).as_bytes())).map_err(|e| Failure::Error(format!("Couldn't add Glassbar to the menu: {e}")))?;
    set_autostart(autostart);
    entries_changed();
    Ok(target)
}

/// Removes Glassbar: its program, desktop entry, icon, start at sign-in and cache, and gives
/// Plasma its panel back. The settings in `~/.config/glassbar` stay, so a reinstall picks up
/// where it left off. False when a Glassbar that could not be stopped is still open.
pub fn uninstall() -> bool {
    if !stop_others() {
        return false;
    }
    plasma::restore(&store::data_dir());
    set_autostart(false);
    for f in [entry_file(), icon_file(), installed_exe()] {
        let _ = std::fs::remove_file(f);
    }
    let _ = std::fs::remove_dir_all(app::cache_dir());
    entries_changed();
    true
}

/// Start Glassbar at sign-in, or not.
pub fn set_autostart(on: bool) {
    let r = if on {
        let exe = if installed_exe().exists() { installed_exe() } else { this_exe() };
        write(&autostart_file(), autostart_entry(&exe).as_bytes())
    } else {
        std::fs::remove_file(autostart_file())
    };
    match r {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => crate::log(&format!("start at sign-in: {e}")),
        _ => crate::log(&format!("start at sign-in: {}", if on { "on" } else { "off" })),
    }
}

/// Whether Glassbar starts at sign-in. (System Settings' Autostart page can switch it off too.)
pub fn autostart() -> bool {
    std::fs::read_to_string(autostart_file()).is_ok_and(|t| starts(&t))
}

fn starts(entry: &str) -> bool {
    desktop::ini_value(entry, "[Desktop Entry]", "Hidden").is_none_or(|v| v != "true")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_entry_runs_the_installed_copy_and_asks_kwin_for_the_windows() {
        let e = entry(Path::new("/home/me/.local/bin/glassbar"));
        assert!(e.contains("\nExec=/home/me/.local/bin/glassbar\n"));
        assert!(e.contains("\nExec=/home/me/.local/bin/glassbar --uninstall\n"));
        assert!(e.contains("\nX-KDE-Wayland-Interfaces=org_kde_plasma_window_management\n"));
        assert!(e.contains("\nX-KDE-DBUS-Restricted-Interfaces=org.kde.KWin.ScreenShot2\n"));
        assert!(e.lines().all(|l| l.trim_start() == l), "no line starts with a space");
        assert!(autostart_entry(Path::new("/home/me/.local/bin/glassbar")).contains("\nExec=/home/me/.local/bin/glassbar --signin\n"));
    }

    #[test]
    fn unusual_folders_are_quoted() {
        assert_eq!(quoted(Path::new("/home/me/.local/bin/glassbar")), "/home/me/.local/bin/glassbar");
        assert_eq!(quoted(Path::new("/home/a b/glassbar")), "\"/home/a b/glassbar\"");
        assert_eq!(quoted(Path::new("/home/a$b/100%/glassbar")), r#""/home/a\\$b/100%%/glassbar""#);
    }

    #[test]
    fn a_hidden_entry_does_not_start() {
        assert!(starts("[Desktop Entry]\nExec=x\n"));
        assert!(!starts("[Desktop Entry]\nExec=x\nHidden=true\n"));
        assert!(starts("[Desktop Entry]\nHidden=false\n"));
    }
}
