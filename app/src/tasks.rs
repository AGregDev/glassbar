//! The open windows the dock shows, as Windows' taskbar picks them, and what can be done to
//! them. A full pass over the top-level windows is cheap (a few hundred handles), so every
//! change Windows reports (the shell hook, foreground, minimize and cloak events) asks for
//! one, batched by `main`. What never changes for a window (its process, program and app ID)
//! is read once and kept by handle.

use std::collections::HashMap;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

/// A window the dock shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub hwnd: isize,
    pub title: String,
    pub pid: u32,
    /// The program's full path, lower case ("" when the process can't be read).
    pub exe: String,
    /// The window's app ID, when it or its program set one (`PKEY_AppUserModel_ID`).
    pub aumid: Option<String>,
    pub minimized: bool,
}

impl Task {
    /// The key windows are grouped under: their app ID, or their program.
    pub fn group(&self) -> String {
        group_key(self.aumid.as_deref(), &self.exe)
    }
}

pub fn group_key(aumid: Option<&str>, exe: &str) -> String {
    match aumid {
        Some(id) if !id.is_empty() => format!("id:{}", id.to_lowercase()),
        _ => format!("exe:{}", exe.to_lowercase()),
    }
}

#[derive(Clone)]
struct Fixed {
    pid: u32,
    exe: String,
    aumid: Option<String>,
}

#[derive(Default)]
pub struct Tracker {
    fixed: HashMap<isize, Fixed>,
    /// Windows in the order they first appeared (the dock keeps that order).
    pub tasks: Vec<Task>,
    /// Windows asking for attention (flashing), until they are brought forward.
    pub flashing: Vec<isize>,
    pub foreground: isize,
    /// QA runs list only their own stand-in windows.
    pub only_class: Option<&'static str>,
}

fn text_of(h: HWND) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: reads into a local buffer of the given size.
    let n = unsafe { GetWindowTextW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

pub fn class_of(h: HWND) -> String {
    let mut buf = [0u16; 128];
    // SAFETY: reads into a local buffer of the given size.
    let n = unsafe { GetClassNameW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// The full path of a process's program, lower case.
pub fn exe_of(pid: u32) -> String {
    // SAFETY: a limited query handle, closed before returning; the path is read into a local
    // buffer of the given size.
    unsafe {
        let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return String::new() };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(p);
        if ok { String::from_utf16_lossy(&buf[..len as usize]).to_lowercase() } else { String::new() }
    }
}

/// The app ID Windows' taskbar gives a program's windows when they set none: File Explorer's
/// folder windows are "Microsoft.Windows.Explorer", which is also what its pin names.
pub fn implicit_app_id(exe: &str) -> Option<&'static str> {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into()).to_lowercase();
    (exe.eq_ignore_ascii_case(&format!(r"{windir}\explorer.exe"))).then_some("Microsoft.Windows.Explorer")
}

fn aumid_of(h: HWND) -> Option<String> {
    // SAFETY: COM on the UI thread (initialized by main); the string is freed after copying.
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(h).ok()?;
        let v = store.GetValue(&PKEY_AppUserModel_ID).ok()?;
        let p = PropVariantToStringAlloc(&v).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as _));
        s.filter(|s| !s.is_empty())
    }
}

pub fn cloaked(h: HWND) -> bool {
    let mut c = 0u32;
    // SAFETY: reads a DWORD attribute into a local.
    unsafe { DwmGetWindowAttribute(h, DWMWA_CLOAKED, (&mut c as *mut u32).cast(), 4) }.is_ok() && c != 0
}

/// Whether the taskbar would show this window: visible, not cloaked (another desktop, a
/// suspended app), and an app window (no owner and not a tool window, or marked as an app
/// window).
fn shown(h: HWND, only_class: Option<&str>) -> bool {
    // SAFETY: plain reads of a window's state.
    unsafe {
        if !IsWindowVisible(h).as_bool() || cloaked(h) {
            return false;
        }
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
        let app = ex & WS_EX_APPWINDOW.0 != 0;
        if !app {
            let owned = GetWindow(h, GW_OWNER).is_ok_and(|o| !o.is_invalid());
            if owned || ex & WS_EX_TOOLWINDOW.0 != 0 || ex & WS_EX_NOACTIVATE.0 != 0 {
                return false;
            }
        }
        let class = class_of(h);
        match only_class {
            Some(c) => class == c,
            None => !matches!(class.as_str(), "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Progman" | "WorkerW" | "Windows.UI.Core.CoreWindow") && !class.starts_with("Glassbar"),
        }
    }
}

unsafe extern "system" fn collect(h: HWND, data: LPARAM) -> BOOL {
    // SAFETY: `data` is the Vec passed by `refresh`, alive for the enumeration.
    let list = unsafe { &mut *(data.0 as *mut Vec<HWND>) };
    list.push(h);
    TRUE
}

impl Tracker {
    /// Reads the windows again. Returns true when what the dock shows changed.
    pub fn refresh(&mut self) -> bool {
        let mut all: Vec<HWND> = Vec::new();
        // SAFETY: the callback writes into `all`, which outlives the call.
        unsafe {
            let _ = EnumWindows(Some(collect), LPARAM((&mut all as *mut Vec<HWND>) as isize));
        }
        let me = std::process::id();
        let mut now: Vec<Task> = Vec::new();
        for h in all {
            if !shown(h, self.only_class) {
                continue;
            }
            let key = h.0 as isize;
            let fixed = match self.fixed.get(&key) {
                Some(f) => f.clone(),
                None => {
                    let mut pid = 0u32;
                    // SAFETY: writes the process ID into a local.
                    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
                    let exe = exe_of(pid);
                    let aumid = aumid_of(h).or_else(|| implicit_app_id(&exe).map(str::to_owned));
                    let f = Fixed { pid, exe, aumid };
                    // Some programs set their app ID a moment after the window shows: keep
                    // asking until they have one.
                    if f.aumid.is_some() || !f.exe.is_empty() {
                        self.fixed.insert(key, f.clone());
                    }
                    f
                }
            };
            if fixed.pid == me && self.only_class.is_none() {
                continue;
            }
            // SAFETY: a plain read.
            let minimized = unsafe { IsIconic(h).as_bool() };
            now.push(Task { hwnd: key, title: text_of(h), pid: fixed.pid, exe: fixed.exe, aumid: fixed.aumid, minimized });
        }
        // Keep the order windows first appeared in; new ones go last (EnumWindows lists in
        // z-order, which changes on every switch).
        let mut ordered: Vec<Task> = Vec::with_capacity(now.len());
        for old in &self.tasks {
            if let Some(t) = now.iter().find(|t| t.hwnd == old.hwnd) {
                ordered.push(t.clone());
            }
        }
        let mut fresh: Vec<Task> = now.into_iter().filter(|t| !self.tasks.iter().any(|o| o.hwnd == t.hwnd)).collect();
        fresh.reverse();
        ordered.extend(fresh);
        self.fixed.retain(|h, _| ordered.iter().any(|t| t.hwnd == *h));
        self.flashing.retain(|h| ordered.iter().any(|t| t.hwnd == *h));
        // SAFETY: a plain read.
        let fg = unsafe { GetForegroundWindow() }.0 as isize;
        let changed = ordered != self.tasks || fg != self.foreground;
        self.foreground = fg;
        if self.flashing.contains(&fg) {
            self.flashing.retain(|h| *h != fg);
        }
        self.tasks = ordered;
        changed
    }

    /// A window started flashing (HSHELL_FLASH) or was brought forward.
    pub fn flash(&mut self, hwnd: isize) {
        if hwnd != self.foreground && !self.flashing.contains(&hwnd) {
            self.flashing.push(hwnd);
        }
    }

    /// A window's app ID changed (programs set it after their window shows): read it again.
    pub fn forget(&mut self, hwnd: isize) {
        self.fixed.remove(&hwnd);
    }
}

fn h(hwnd: isize) -> HWND {
    HWND(hwnd as *mut _)
}

/// Brings a window forward, restoring it when minimized.
pub fn activate(hwnd: isize) {
    crate::platform::focus(h(hwnd));
}

pub fn minimize(hwnd: isize) {
    // SAFETY: asks the window's own thread to minimize it; never waits on it.
    unsafe {
        let _ = ShowWindowAsync(h(hwnd), SW_MINIMIZE);
    }
}

/// Asks a window to close, as its close button would.
pub fn close(hwnd: isize) {
    // SAFETY: posting to another program's window; it decides what to do.
    unsafe {
        let _ = PostMessageW(Some(h(hwnd)), WM_SYSCOMMAND, WPARAM(SC_CLOSE as usize), LPARAM(0));
    }
}

/// Whether the window is still there.
pub fn alive(hwnd: isize) -> bool {
    // SAFETY: a plain check.
    unsafe { IsWindow(Some(h(hwnd))).as_bool() }
}

/// The window's icon (what its title bar shows), for programs without a better one.
pub fn window_icon(hwnd: isize) -> isize {
    // SAFETY: asks the window for its icon with a short timeout, so a hung program can't stop
    // the dock; falls back to its class icon.
    unsafe {
        let mut r = 0usize;
        for kind in [ICON_BIG, ICON_SMALL2, ICON_SMALL] {
            if SendMessageTimeoutW(h(hwnd), WM_GETICON, WPARAM(kind as usize), LPARAM(0), SMTO_ABORTIFHUNG | SMTO_BLOCK, 100, Some(&mut r)).0 != 0 && r != 0 {
                return r as isize;
            }
        }
        let c = GetClassLongPtrW(h(hwnd), GCLP_HICON);
        if c != 0 { c as isize } else { GetClassLongPtrW(h(hwnd), GCLP_HICONSM) as isize }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_group_by_app_id_then_by_program() {
        let a = Task { hwnd: 1, title: "a".into(), pid: 1, exe: r"c:\apps\chrome.exe".into(), aumid: Some("Chrome".into()), minimized: false };
        let b = Task { hwnd: 2, title: "b".into(), pid: 2, exe: r"c:\apps\chrome.exe".into(), aumid: Some("chrome".into()), minimized: false };
        let pwa = Task { hwnd: 3, title: "c".into(), pid: 2, exe: r"c:\apps\chrome.exe".into(), aumid: Some("Chrome._crx_abc".into()), minimized: false };
        let plain = Task { hwnd: 4, title: "d".into(), pid: 3, exe: r"C:\Tools\Thing.exe".into(), aumid: None, minimized: false };
        assert_eq!(a.group(), b.group(), "app IDs compare without case");
        assert_ne!(a.group(), pwa.group(), "a web app has its own button");
        assert_eq!(plain.group(), r"exe:c:\tools\thing.exe");
        assert_eq!(group_key(Some(""), r"C:\x.exe"), r"exe:c:\x.exe", "an empty app ID is no app ID");
    }
}
