//! Installing, starting with Windows and uninstalling (from Sofa). Glassbar is one
//! executable: running `Glassbar-Setup-<version>.exe` copies it to
//! `%LOCALAPPDATA%\Programs\Glassbar\Glassbar.exe`, adds a Start menu shortcut and an entry in
//! Installed apps, and starts it. `Glassbar.exe --uninstall` undoes it all except the settings,
//! and gives Windows' taskbar back.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows::Win32::System::Com::*;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::core::*;

const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const APPROVED: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run";
const UNINSTALL: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Glassbar";
const NO_WINDOW: u32 = 0x0800_0000;

pub fn install_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default().join("Programs").join("Glassbar")
}

pub fn installed_exe() -> PathBuf {
    install_dir().join("Glassbar.exe")
}

fn this_exe() -> PathBuf {
    std::env::current_exe().unwrap_or_default()
}

/// Why installing or uninstalling stopped.
pub enum Failure {
    /// A Glassbar that could not be stopped is still open: most likely one started as
    /// administrator, which Windows does not let a program that is not stop. Nothing changed.
    StillOpen,
    Error(String),
}

/// Whether a running program holds `file`: a program's own file cannot be opened for writing
/// while it runs. False when there is no such file.
fn held(file: &Path) -> bool {
    std::fs::OpenOptions::new().write(true).open(file).is_err_and(|e| e.raw_os_error() == Some(32))
}

/// Stops every other running Glassbar, then waits up to three seconds for `gone` to say so. False
/// when one is still there: it was started as administrator, and this program was not. A
/// running Glassbar is asked to quit first, so it gives the taskbar back itself; what is left
/// (its guard process, one that does not answer) is ended.
fn stop_others(gone: impl Fn() -> bool) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, WM_CLOSE};
    // SAFETY: a lookup and a message to Glassbar's own main window.
    unsafe {
        if let Ok(h) = FindWindowW(crate::winapp::MAIN_CLASS, None)
            && !h.is_invalid()
        {
            let _ = PostMessageW(Some(h), WM_CLOSE, Default::default(), Default::default());
            for _ in 0..30 {
                std::thread::sleep(std::time::Duration::from_millis(100));
                if FindWindowW(crate::winapp::MAIN_CLASS, None).is_err() {
                    break;
                }
            }
        }
    }
    let _ = Command::new("taskkill").args(["/F", "/IM", "Glassbar.exe", "/FI", &format!("PID ne {}", std::process::id())]).creation_flags(NO_WINDOW).status();
    for _ in 0..15 {
        if gone() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    gone()
}

/// Started as the setup file (its name contains "setup"), not as the installed app.
pub fn is_setup() -> bool {
    this_exe().file_name().is_some_and(|n| n.to_string_lossy().to_lowercase().contains("setup"))
}

fn set_string(key: HKEY, name: &str, value: &str) {
    let wide: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
    // SAFETY: the byte slice covers the whole NUL-terminated string.
    unsafe {
        let bytes = std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * 2);
        let _ = RegSetValueExW(key, &HSTRING::from(name), None, REG_SZ, Some(bytes));
    }
}

fn set_dword(key: HKEY, name: &str, value: u32) {
    // SAFETY: four bytes for a DWORD.
    unsafe {
        let _ = RegSetValueExW(key, &HSTRING::from(name), None, REG_DWORD, Some(&value.to_le_bytes()));
    }
}

fn open_key(path: &str, write: bool) -> Option<HKEY> {
    let mut key = HKEY::default();
    // SAFETY: creates or opens a key under the current user; the caller closes it.
    let r = unsafe {
        if write {
            RegCreateKeyExW(HKEY_CURRENT_USER, &HSTRING::from(path), None, None, REG_OPTION_NON_VOLATILE, KEY_WRITE | KEY_READ, None, &mut key, None)
        } else {
            RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(path), None, KEY_READ, &mut key)
        }
    };
    r.is_ok().then_some(key)
}

fn close(key: HKEY) {
    // SAFETY: closing a key we opened.
    unsafe {
        let _ = RegCloseKey(key);
    }
}

/// The script that registers the sign-in task; a readable copy sits next to the installed program.
const SIGNIN: &str = include_str!("../assets/signin.ps1");

/// Start Glassbar with Windows, two ways. A sign-in task (`signin.ps1`) starts it at once. The Run
/// key under the current user, which Windows reads some seconds later, covers a PC where
/// tasks are not allowed; when the task was first, that second start ends at once (`--signin`).
/// PowerShell takes a second or so: not for the UI thread.
pub fn set_autostart(on: bool) {
    set_run_key(on);
    let dir = install_dir();
    if !installed_exe().exists() {
        return;
    }
    let script = dir.join("signin.ps1");
    if std::fs::write(&script, SIGNIN).is_err() {
        return;
    }
    let mut ps = Command::new("powershell.exe");
    ps.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"]).arg(&script);
    if on {
        ps.arg("-Exe").arg(installed_exe());
    } else {
        ps.arg("-Off");
    }
    match ps.creation_flags(NO_WINDOW).output() {
        Ok(o) if o.status.success() => crate::log(&format!("sign-in task {}", if on { "set" } else { "removed" })),
        Ok(o) => crate::log(&format!("sign-in task: {}", String::from_utf8_lossy(&o.stdout).trim())),
        Err(e) => crate::log(&format!("sign-in task: {e}")),
    }
}

/// Whether Glassbar was switched off in Task Manager's or Settings' list of start-up apps. The
/// list knows only the Run key, so the sign-in task asks here.
pub fn switched_off() -> bool {
    let Some(key) = open_key(APPROVED, false) else { return false };
    let mut v = [0u8; 12];
    let mut size = v.len() as u32;
    // SAFETY: reads into a local buffer of the given size.
    let ok = unsafe { RegQueryValueExW(key, w!("Glassbar"), None, None, Some(v.as_mut_ptr()), Some(&mut size)) }.is_ok();
    close(key);
    // The first byte is odd when it is off.
    ok && v[0] & 1 == 1
}

fn set_run_key(on: bool) {
    let Some(key) = open_key(RUN, true) else { return };
    if on {
        let exe = if installed_exe().exists() { installed_exe() } else { this_exe() };
        set_string(key, "Glassbar", &format!("\"{}\" --signin", exe.display()));
    } else {
        // SAFETY: deleting our own value.
        unsafe {
            let _ = RegDeleteValueW(key, w!("Glassbar"));
        }
    }
    close(key);
}

pub fn autostart() -> bool {
    let Some(key) = open_key(RUN, false) else { return false };
    let mut size = 0u32;
    // SAFETY: a size query.
    let ok = unsafe { RegQueryValueExW(key, w!("Glassbar"), None, None, None, Some(&mut size)) }.is_ok();
    close(key);
    ok
}

fn shortcut(target: &Path, link: &Path) -> Result<()> {
    // SAFETY: COM shell link creation; objects released on drop.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let sl: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        sl.SetPath(&HSTRING::from(target.as_os_str()))?;
        sl.SetDescription(w!("Glassbar: a fast glass dock for Windows"))?;
        sl.SetIconLocation(&HSTRING::from(target.as_os_str()), 0)?;
        if let Some(dir) = target.parent() {
            sl.SetWorkingDirectory(&HSTRING::from(dir.as_os_str()))?;
        }
        let file: IPersistFile = sl.cast()?;
        file.Save(&HSTRING::from(link.as_os_str()), true)
    }
}

fn start_menu_link() -> PathBuf {
    std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_default().join(r"Microsoft\Windows\Start Menu\Programs\Glassbar.lnk")
}

/// Installs this executable and returns the installed copy's path. `autostart` is the
/// person's "Start Glassbar with Windows" (on for a first install).
pub fn install(version: &str, autostart: bool) -> std::result::Result<PathBuf, Failure> {
    let dir = install_dir();
    let target = installed_exe();
    // A running Glassbar holds its file: stop it first. One started as administrator cannot be
    // stopped from here; the person quits it and tries again.
    if !stop_others(|| !held(&target)) {
        return Err(Failure::StillOpen);
    }
    // The old uninstaller may still be removing its folder: try a few times.
    let mut copied = Err(String::new());
    for _ in 0..10 {
        copied = std::fs::create_dir_all(&dir).and_then(|_| std::fs::copy(this_exe(), &target)).map(|_| ()).map_err(|e| format!("Couldn't copy Glassbar: {e}"));
        if copied.is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(700));
    }
    copied.map_err(Failure::Error)?;
    let _ = shortcut(&target, &start_menu_link());
    if let Some(key) = open_key(UNINSTALL, true) {
        set_string(key, "DisplayName", "Glassbar");
        set_string(key, "DisplayVersion", version);
        set_string(key, "Publisher", "AGregDev");
        set_string(key, "DisplayIcon", &target.display().to_string());
        set_string(key, "InstallLocation", &dir.display().to_string());
        set_string(key, "UninstallString", &format!("\"{}\" --uninstall", target.display()));
        set_string(key, "URLInfoAbout", "https://github.com/AGregDev/glassbar");
        let size = std::fs::metadata(&target).map(|m| (m.len() / 1024) as u32).unwrap_or(0);
        set_dword(key, "EstimatedSize", size);
        set_dword(key, "NoModify", 1);
        set_dword(key, "NoRepair", 1);
        close(key);
    }
    set_autostart(autostart);
    Ok(target)
}

/// Removes Glassbar: shortcut, start with Windows, Installed apps entry and the program
/// folder. Settings in `%APPDATA%\glassbar` stay, so a reinstall picks up where it left off.
pub fn uninstall() -> std::result::Result<(), Failure> {
    // A running Glassbar holds its file: stop it (not this process). Nothing is removed while one
    // started as administrator stays open.
    if !stop_others(|| !crate::platform::running_except("Glassbar.exe", std::process::id())) {
        return Err(Failure::StillOpen);
    }
    set_autostart(false);
    let _ = std::fs::remove_file(start_menu_link());
    // SAFETY: deleting our own key.
    unsafe {
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(UNINSTALL));
    }
    // The running file cannot delete itself: a detached shell finishes after it exits.
    let dir = install_dir();
    // cmd.exe does not understand the `\"` quoting Rust gives arguments, so the line goes in
    // as written. `timeout` needs a console; ping waits without one.
    let _ = Command::new("cmd.exe")
        .raw_arg(format!("/C ping -n 4 127.0.0.1 >nul & rmdir /s /q \"{}\"", dir.display()))
        .creation_flags(NO_WINDOW | 0x0000_0008)
        .spawn();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    #[test]
    fn a_running_program_holds_its_file() {
        assert!(held(&this_exe()), "this test's own executable");
        let file = std::env::temp_dir().join(format!("glassbar-held-{}.bin", std::process::id()));
        std::fs::write(&file, b"glassbar").unwrap();
        assert!(!held(&file), "a file nothing has open");
        // As Windows keeps a running program's file: readable, not writable.
        let open = std::fs::OpenOptions::new().read(true).share_mode(1).open(&file).unwrap();
        assert!(held(&file));
        drop(open);
        assert!(!held(&file));
        std::fs::remove_file(&file).unwrap();
        assert!(!held(&file), "no file at all (a first install)");
    }
}
