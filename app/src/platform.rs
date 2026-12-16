//! Small things Glassbar asks of Windows: bringing a window forward, opening things, shortcut
//! targets, keys sent as if typed, the clipboard, power, processes.

use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;
use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

/// Marks input Glassbar sends itself, so its own keyboard hook lets it through untouched.
pub const GLASSBAR_MARK: usize = 0x6C61_7373;
const NO_WINDOW: u32 = 0x0800_0000;

/// Brings a window to the front, restoring it when minimized.
/// Whether Windows says something full screen is running (a Direct3D game, a presentation,
/// a full-screen app): its taskbar stays away then, and so does the dock.
pub fn full_screen_busy() -> bool {
    use windows::Win32::UI::Shell::*;
    // SAFETY: writes into a local.
    match unsafe { SHQueryUserNotificationState() } {
        // Not QUNS_BUSY: Windows also says that for a screen-sized window of its own that shows
        // nothing (the input experience), with the desktop in front. A full-screen window in
        // front is found by its size (`covers_screen`).
        Ok(s) => s == QUNS_RUNNING_D3D_FULL_SCREEN || s == QUNS_PRESENTATION_MODE,
        Err(_) => false,
    }
}

pub fn focus(h: HWND) {
    // SAFETY: Win32 calls on window handles; AttachThreadInput is undone before returning.
    unsafe {
        if !IsWindow(Some(h)).as_bool() {
            return;
        }
        if IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
        let fg = GetForegroundWindow();
        if fg == h {
            let _ = BringWindowToTop(h);
            return;
        }
        let fg_thread = GetWindowThreadProcessId(fg, None);
        let me = GetCurrentThreadId();
        // Tapping Alt lets a background process take the foreground. An unassigned key (0xE8)
        // pressed while Alt is down keeps the window in front from opening its menu bar on the
        // release (a lone Alt would, and its next key would then ring the alert sound).
        keybd_event(VK_MENU.0 as u8, 0, Default::default(), GLASSBAR_MARK);
        keybd_event(0xE8, 0, Default::default(), GLASSBAR_MARK);
        keybd_event(0xE8, 0, KEYEVENTF_KEYUP, GLASSBAR_MARK);
        keybd_event(VK_MENU.0 as u8, 0, KEYEVENTF_KEYUP, GLASSBAR_MARK);
        // The tap is normally enough. Only if Windows still refuses is our input joined to the
        // front window's for the one call, and never while a mouse button is down (joined input
        // shares the pointer's capture: the pointer could stay with the other program).
        let _ = SetForegroundWindow(h);
        let buttons = [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].iter().any(|b| GetAsyncKeyState(b.0 as i32) < 0);
        let attach = GetForegroundWindow() != h && fg_thread != 0 && fg_thread != me && !buttons && std::env::var_os("GLASSBAR_BISECT_C").is_none();
        if attach && AttachThreadInput(me, fg_thread, true).as_bool() {
            let _ = SetForegroundWindow(h);
            let _ = AttachThreadInput(me, fg_thread, false);
        }
        let _ = BringWindowToTop(h);
        // A minimized window can be the foreground window and still not show: restore it
        // once more now that it may be activated.
        if IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
    }
}

/// Opens a file, folder, shortcut, program or URI as Explorer would (as administrator with
/// `admin`, which shows Windows' consent prompt). `args` go to a program.
pub fn shell(target: &str, args: Option<&str>, admin: bool) -> bool {
    let file = HSTRING::from(target);
    let params = args.map(HSTRING::from);
    let verb = if admin { w!("runas") } else { PCWSTR::null() };
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: verb,
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: params.as_ref().map_or(PCWSTR::null(), |p| PCWSTR(p.as_ptr())),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: the strings live until the call returns.
    unsafe { ShellExecuteExW(&mut info) }.is_ok()
}

/// The screens' mode, as Win+P names it: 0 PC screen only, 1 duplicate, 2 extend, 3 second
/// screen only. None when Windows does not say.
pub fn display_mode() -> Option<u8> {
    use windows::Win32::Devices::Display::*;
    let (mut paths, mut modes) = (0u32, 0u32);
    // SAFETY: sizes first, then buffers of those sizes; the topology is written into a local.
    unsafe {
        if GetDisplayConfigBufferSizes(QDC_DATABASE_CURRENT, &mut paths, &mut modes).is_err() {
            return None;
        }
        let mut p = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
        let mut m = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
        let mut topology = DISPLAYCONFIG_TOPOLOGY_ID(0);
        if QueryDisplayConfig(QDC_DATABASE_CURRENT, &mut paths, p.as_mut_ptr(), &mut modes, m.as_mut_ptr(), Some(&mut topology)).is_err() {
            return None;
        }
        match topology {
            DISPLAYCONFIG_TOPOLOGY_INTERNAL => Some(0),
            DISPLAYCONFIG_TOPOLOGY_CLONE => Some(1),
            DISPLAYCONFIG_TOPOLOGY_EXTEND => Some(2),
            DISPLAYCONFIG_TOPOLOGY_EXTERNAL => Some(3),
            _ => None,
        }
    }
}

/// Whether Windows shows apps in dark mode (Personalize, `AppsUseLightTheme` 0).
pub fn dark_mode() -> bool {
    use windows::Win32::System::Registry::*;
    let (mut v, mut size) = (1u32, 4u32);
    // SAFETY: reads a DWORD into a local of the given size.
    let ok = unsafe { RegGetValueW(HKEY_CURRENT_USER, w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"), w!("AppsUseLightTheme"), RRF_RT_REG_DWORD, None, Some((&mut v as *mut u32).cast()), Some(&mut size)) }.is_ok();
    ok && v == 0
}

/// Turns dark mode on or off for apps and Windows, as Personalize > Colors does, and tells
/// open programs (on a short thread: a hung window would hold the broadcast).
pub fn set_dark_mode(on: bool) {
    use windows::Win32::System::Registry::*;
    let light: u32 = if on { 0 } else { 1 };
    for name in [w!("AppsUseLightTheme"), w!("SystemUsesLightTheme")] {
        // SAFETY: writes a DWORD from a local of the given size.
        unsafe {
            let _ = RegSetKeyValueW(HKEY_CURRENT_USER, w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"), name, REG_DWORD.0, Some((&light as *const u32).cast()), 4);
        }
    }
    std::thread::spawn(|| {
        let what = w!("ImmersiveColorSet");
        // SAFETY: the string is a static wide string; the result is not needed.
        unsafe {
            let _ = SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, WPARAM(0), LPARAM(what.as_ptr() as isize), SMTO_ABORTIFHUNG, 1000, None);
        }
    });
}

/// Runs a program as administrator with no window (Windows' consent prompt shows first) and
/// waits for it, at most 30 s. True when it ran and finished with exit code 0. Called on a
/// worker thread: it waits.
pub fn run_admin_hidden(exe: &str, args: &str) -> bool {
    use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    let file = HSTRING::from(exe);
    let params = HSTRING::from(args);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: the strings live until the call returns; the process handle it gives back is
    // waited on and closed here.
    unsafe {
        if ShellExecuteExW(&mut info).is_err() || info.hProcess.is_invalid() {
            return false;
        }
        let _ = WaitForSingleObject(info.hProcess, 30_000);
        let mut code = 1u32;
        let _ = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        code == 0
    }
}

/// Keeps the PC and its screens awake (`on`) or lets them sleep again as set in Windows. It
/// holds for the UI thread, so it ends when Glassbar quits.
pub fn stay_awake(on: bool) {
    use windows::Win32::System::Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
    let flags = if on { ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED } else { ES_CONTINUOUS };
    // SAFETY: a plain power request for this thread.
    unsafe {
        SetThreadExecutionState(flags);
    }
}

/// A shortcut's program (lower case) and app ID.
pub fn read_link(path: &Path) -> (Option<String>, Option<String>) {
    use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
    use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
    use windows::Win32::System::Com::*;
    use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
    // SAFETY: COM objects created and released here; strings copied before they are freed.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let Ok(link) = CoCreateInstance::<_, IShellLinkW>(&ShellLink, None, CLSCTX_INPROC_SERVER) else { return (None, None) };
        let Ok(file) = link.cast::<IPersistFile>() else { return (None, None) };
        if file.Load(&HSTRING::from(path.as_os_str()), STGM_READ).is_err() {
            return (None, None);
        }
        let mut buf = [0u16; 1024];
        let exe = link.GetPath(&mut buf, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32).ok().map(|_| {
            let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            String::from_utf16_lossy(&buf[..n])
        });
        let exe = exe.filter(|e| e.to_lowercase().ends_with(".exe")).map(|e| expand(&e).to_lowercase());
        let aumid = link.cast::<IPropertyStore>().ok().and_then(|store| {
            let v = store.GetValue(&PKEY_AppUserModel_ID).ok()?;
            let p = PropVariantToStringAlloc(&v).ok()?;
            let s = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as _));
            s.filter(|s| !s.is_empty())
        });
        (exe, aumid)
    }
}

/// Expands `%VARIABLES%` in a path.
fn expand(s: &str) -> String {
    use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
    let src = HSTRING::from(s);
    let mut buf = [0u16; 1024];
    // SAFETY: writes into a local buffer of the given size.
    let n = unsafe { ExpandEnvironmentStringsW(&src, Some(&mut buf)) } as usize;
    if n == 0 || n > buf.len() { s.to_owned() } else { String::from_utf16_lossy(&buf[..n - 1]) }
}

/// Presses a key combination as if typed (`keys` go down in order, then up in reverse).
/// Marked as Glassbar's, so its own keyboard hook lets it through.
pub fn press(keys: &[VIRTUAL_KEY]) {
    let ext = |k: VIRTUAL_KEY| matches!(k, VK_LWIN | VK_RWIN | VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN | VK_DELETE);
    let mut inputs: Vec<INPUT> = Vec::new();
    let key = |k: VIRTUAL_KEY, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: k,
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) } | if ext(k) { KEYEVENTF_EXTENDEDKEY } else { KEYBD_EVENT_FLAGS(0) },
                time: 0,
                dwExtraInfo: GLASSBAR_MARK,
            },
        },
    };
    for k in keys {
        inputs.push(key(*k, false));
    }
    for k in keys.iter().rev() {
        inputs.push(key(*k, true));
    }
    // SAFETY: the array lives on the stack for the call.
    unsafe {
        SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

/// The clipboard's text (empty when it holds none).
pub fn clipboard_text() -> String {
    use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
    const CF_UNICODETEXT: u32 = 13;
    let mut out = String::new();
    // SAFETY: the clipboard is opened and closed here; the locked text is NUL-terminated and
    // copied before the lock is released.
    unsafe {
        if OpenClipboard(None).is_err() {
            return out;
        }
        if let Ok(h) = GetClipboardData(CF_UNICODETEXT) {
            let g = HGLOBAL(h.0);
            let p = GlobalLock(g) as *const u16;
            if !p.is_null() {
                let mut n = 0;
                while n < 8192 && *p.add(n) != 0 {
                    n += 1;
                }
                out = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
                let _ = GlobalUnlock(g);
            }
        }
        let _ = CloseClipboard();
    }
    out
}

/// Puts text on the clipboard.
pub fn set_clipboard_text(text: &str) {
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    const CF_UNICODETEXT: u32 = 13;
    let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    // SAFETY: the buffer is sized for the text and its NUL; once set, the clipboard owns it.
    unsafe {
        if OpenClipboard(None).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2) {
            let p = GlobalLock(g) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
                let _ = GlobalUnlock(g);
                let _ = SetClipboardData(CF_UNICODETEXT, Some(HANDLE(g.0)));
            }
        }
        let _ = CloseClipboard();
    }
}

/// Hands unused memory pages back to Windows.
pub fn trim_working_set() {
    use windows::Win32::System::ProcessStatus::EmptyWorkingSet;
    use windows::Win32::System::Threading::GetCurrentProcess;
    // SAFETY: plain call on our own process.
    unsafe {
        let _ = EmptyWorkingSet(GetCurrentProcess());
    }
}

/// A process's file name ("remotemouse.exe", lower case), also for one run as administrator,
/// whose full path a limited query cannot read. Empty when it is gone.
pub fn file_name_of(pid: u32) -> String {
    use windows::Win32::System::Diagnostics::ToolHelp::*;
    // SAFETY: a process snapshot read into a local entry, closed before returning.
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return String::new() };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut name = String::new();
        if Process32FirstW(snap, &mut e).is_ok() {
            loop {
                if e.th32ProcessID == pid {
                    let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
                    name = String::from_utf16_lossy(&e.szExeFile[..len]).to_lowercase();
                    break;
                }
                if Process32NextW(snap, &mut e).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        name
    }
}

/// Whether a program with this file name runs in a process other than `except`.
pub fn running_except(name: &str, except: u32) -> bool {
    use windows::Win32::System::Diagnostics::ToolHelp::*;
    // SAFETY: a process snapshot read into a local entry, closed before returning.
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return false };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut found = false;
        if Process32FirstW(snap, &mut e).is_ok() {
            loop {
                let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
                if e.th32ProcessID != except && String::from_utf16_lossy(&e.szExeFile[..len]).eq_ignore_ascii_case(name) {
                    found = true;
                    break;
                }
                if Process32NextW(snap, &mut e).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        found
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

/// Locks, signs out, sleeps, restarts or shuts down. A QA run only logs it.
pub fn power(p: Power) {
    crate::log(&format!("action power {}", p.name()));
    if crate::qa() {
        return;
    }
    use windows::Win32::System::Power::SetSuspendState;
    use windows::Win32::System::Shutdown::{EWX_LOGOFF, ExitWindowsEx, LockWorkStation, SHUTDOWN_REASON};
    // SAFETY: plain calls; Windows decides whether each is allowed.
    unsafe {
        match p {
            Power::Lock => {
                let _ = LockWorkStation();
            }
            Power::SignOut => {
                let _ = ExitWindowsEx(EWX_LOGOFF, SHUTDOWN_REASON(0));
            }
            Power::Sleep => {
                let _ = SetSuspendState(false, false, false);
            }
            Power::Restart | Power::ShutDown => {
                // As Start does: shutting down keeps fast startup (/hybrid), restarting does not.
                let args: &[&str] = if p == Power::ShutDown { &["/s", "/hybrid", "/t", "0"] } else { &["/r", "/t", "0"] };
                let _ = Command::new("shutdown.exe").args(args).creation_flags(NO_WINDOW).spawn();
            }
        }
    }
}
