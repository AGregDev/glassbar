//! Windows' own taskbar: hidden while Glassbar runs, and always given back.
//!
//! Hiding: the taskbar is set to auto-hide (so it no longer keeps screen space for itself) and
//! its windows are hidden. Its earlier auto-hide setting is written to `taskbar.txt` in
//! Glassbar's data folder first. Giving it back (`restore`) puts that setting back, shows the
//! windows and removes the file: on quitting, from `--restore` and Uninstall, and from the
//! `--guard` process, which outlives a Glassbar that crashed or was ended from Task Manager.
//! At sign-out, when Glassbar starts with Windows, it is not given back (`KEEP_TASKBAR` in
//! main.rs): Windows then signs in with the taskbar already on auto-hide, so it never flashes up.

use std::path::Path;
use windows::Win32::Foundation::*;
use windows::Win32::UI::Shell::{ABM_GETSTATE, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA, SHAppBarMessage};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

const STATE_FILE: &str = "taskbar.txt";

/// Explorer's taskbar windows: the main one, and one per other screen.
pub fn windows() -> Vec<HWND> {
    let me = std::process::id();
    let mut out = Vec::new();
    for class in [w!("Shell_TrayWnd"), w!("Shell_SecondaryTrayWnd")] {
        let mut after: Option<HWND> = None;
        // SAFETY: walks top-level windows of a class; plain reads.
        unsafe {
            while let Ok(h) = FindWindowExW(None, after, class, None) {
                if h.is_invalid() {
                    break;
                }
                let mut pid = 0u32;
                GetWindowThreadProcessId(h, Some(&mut pid));
                if pid != me {
                    out.push(h);
                }
                after = Some(h);
            }
        }
    }
    out
}

fn state(tray: HWND) -> u32 {
    let mut d = APPBARDATA { cbSize: std::mem::size_of::<APPBARDATA>() as u32, hWnd: tray, ..Default::default() };
    // SAFETY: a struct of the size it is given.
    unsafe { SHAppBarMessage(ABM_GETSTATE, &mut d) as u32 }
}

fn set_state(tray: HWND, s: u32) {
    let mut d = APPBARDATA { cbSize: std::mem::size_of::<APPBARDATA>() as u32, hWnd: tray, lParam: LPARAM(s as isize), ..Default::default() };
    // SAFETY: a struct of the size it is given.
    unsafe {
        SHAppBarMessage(ABM_SETSTATE, &mut d);
    }
}

/// Waits until Explorer's taskbar exists, at most `limit`: at sign-in Glassbar can start before
/// it. False when it never came.
pub fn wait(limit: std::time::Duration) -> bool {
    let from = std::time::Instant::now();
    while windows().is_empty() {
        if from.elapsed() > limit {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    true
}

/// Hides the taskbar, keeping its auto-hide setting in `data\taskbar.txt` (only the first time:
/// a file already there holds the setting from before Glassbar).
pub fn hide(data: &Path) {
    let all = windows();
    let Some(&main) = all.first() else { return };
    let file = data.join(STATE_FILE);
    if !file.exists() {
        let _ = std::fs::create_dir_all(data);
        let _ = std::fs::write(&file, format!("{}", state(main)));
    }
    set_state(main, ABS_AUTOHIDE);
    for h in all {
        // SAFETY: hides another program's window; it can be shown again the same way.
        unsafe {
            let _ = ShowWindow(h, SW_HIDE);
        }
    }
}

/// Hides the taskbar's windows again (Explorer shows them on some changes).
pub fn hide_again() {
    for h in windows() {
        // SAFETY: as in `hide`.
        unsafe {
            if IsWindowVisible(h).as_bool() {
                let _ = ShowWindow(h, SW_HIDE);
            }
        }
    }
}

/// Gives the taskbar back as it was. Does nothing when there is no `taskbar.txt` (it was
/// given back already).
pub fn restore(data: &Path) {
    let file = data.join(STATE_FILE);
    let Ok(text) = std::fs::read_to_string(&file) else { return };
    let before: u32 = text.trim().parse().unwrap_or(0);
    let all = windows();
    if let Some(&main) = all.first() {
        set_state(main, before);
    }
    for h in all {
        // SAFETY: shows Explorer's window again.
        unsafe {
            let _ = ShowWindow(h, SW_SHOWNA);
        }
    }
    let _ = std::fs::remove_file(&file);
    crate::tray::announce();
}

/// Whether a program that ended with this code crashed, rather than quit (0), failed to start (1)
/// or was ended by someone: Task Manager and taskkill give 1, Stop-Process gives -1.
fn crashed(code: u32) -> bool {
    // 101: a Rust panic. 0xC...: Windows' own errors, but not Ctrl+C or signing out.
    code == 101 || (code >= 0xC000_0000 && !matches!(code, 0xFFFF_FFFF | 0xC000_013A | 0xC000_0142))
}

/// `--guard <pid>`: waits for Glassbar's process to end. After a crash it starts Glassbar again,
/// with the taskbar still hidden (not when it crashed within a minute: it would go on crashing).
/// Otherwise it gives the taskbar back, unless a new Glassbar took over (an update, a restart).
pub fn guard(pid: u32, data: &Path, main_class: PCWSTR) {
    use windows::Win32::System::Threading::{GetExitCodeProcess, INFINITE, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, WaitForSingleObject};
    let from = std::time::Instant::now();
    let mut code = 0u32;
    // SAFETY: a handle to wait on and read the exit code from, closed after that.
    unsafe {
        let Ok(p) = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return };
        WaitForSingleObject(p, INFINITE);
        let _ = GetExitCodeProcess(p, &mut code);
        let _ = CloseHandle(p);
    }
    if crashed(code)
        && from.elapsed().as_secs() >= 60
        && let Ok(exe) = std::env::current_exe()
        && std::process::Command::new(exe).arg("--signin").spawn().is_ok()
    {
        // The new one has its own guard. This one looks once more, in case it could not start.
        std::thread::sleep(std::time::Duration::from_secs(5));
    }
    std::thread::sleep(std::time::Duration::from_millis(800));
    // SAFETY: a plain lookup.
    let taken_over = unsafe { FindWindowW(main_class, None) }.is_ok_and(|h| !h.is_invalid());
    if !taken_over {
        restore(data);
    }
}

#[cfg(test)]
mod tests {
    use super::crashed;

    #[test]
    fn only_a_crash_starts_glassbar_again() {
        for code in [101, 0xC000_0005, 0xC000_0409] {
            assert!(crashed(code), "{code:#x}");
        }
        for code in [0, 1, 0xFFFF_FFFF, 0xC000_013A, 0xC000_0142, 0x4001_0004] {
            assert!(!crashed(code), "{code:#x}");
        }
    }
}
