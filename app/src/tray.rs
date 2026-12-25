//! The notification area: the icons programs add with `Shell_NotifyIcon`.
//!
//! `Shell_NotifyIcon` finds the window of class `Shell_TrayWnd` and sends it the icon in a
//! WM_COPYDATA. Glassbar makes a window of that class, above Explorer's, so the first one found
//! is Glassbar's (the way RetroBar and Cairo do). Then it broadcasts "TaskbarCreated", and
//! every running program adds its icons again, to Glassbar. Each message is passed on to
//! Explorer as well, so Explorer stays in step (it keeps the icons' shown/hidden settings, and
//! has them back the moment Glassbar quits). Everything else sent to `Shell_TrayWnd` (app bars,
//! `Shell_NotifyIconGetRect`, commands) goes to Explorer as it would have.
//!
//! A QA run makes a window of its own class (`GlassbarQATray`), takes nothing from Explorer,
//! and its stand-in programs send their icons straight to it.

use std::cell::RefCell;
use windows::Win32::Foundation::*;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

pub const NIM_ADD: u32 = 0;
pub const NIM_MODIFY: u32 = 1;
pub const NIM_DELETE: u32 = 2;
pub const NIM_SETFOCUS: u32 = 3;
pub const NIM_SETVERSION: u32 = 4;
const NIF_MESSAGE: u32 = 0x01;
const NIF_ICON: u32 = 0x02;
const NIF_TIP: u32 = 0x04;
const NIF_STATE: u32 = 0x08;
const NIF_GUID: u32 = 0x20;
const NIF_SHOWTIP: u32 = 0x80;
const NIS_HIDDEN: u32 = 0x01;
/// `SHELLTRAYDATA`'s signature.
pub const SIGNATURE: u32 = 0x3475_3423;
const NIN_SELECT: u32 = WM_USER;
const NIN_POPUPOPEN: u32 = WM_USER + 6;
const NIN_POPUPCLOSE: u32 = WM_USER + 7;

/// One `Shell_NotifyIcon` call, read from its WM_COPYDATA bytes.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Notify {
    pub message: u32,
    pub owner: u32,
    pub uid: u32,
    pub flags: u32,
    pub callback: u32,
    pub icon: u32,
    pub tip: String,
    pub state: u32,
    pub state_mask: u32,
    /// The version (with NIM_SETVERSION).
    pub version: u32,
    pub guid: Option<GUID>,
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn text_at(b: &[u8], at: usize, chars: usize) -> String {
    let Some(s) = b.get(at..at + chars * 2) else { return String::new() };
    let wide: Vec<u16> = s.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).take_while(|&c| c != 0).collect();
    String::from_utf16_lossy(&wide)
}

/// Reads a `SHELLTRAYDATA`: signature, message, then the 32-bit-handle `NOTIFYICONDATAW` (the
/// same layout from 32- and 64-bit programs). Programs written for Windows 2000 send the short
/// form, with a 64-character tip and nothing after it.
pub fn parse(b: &[u8]) -> Option<Notify> {
    if u32_at(b, 0)? != SIGNATURE {
        return None;
    }
    let message = u32_at(b, 4)?;
    let d = 8;
    let size = u32_at(b, d)? as usize;
    let mut n = Notify { message, owner: u32_at(b, d + 4)?, uid: u32_at(b, d + 8)?, flags: u32_at(b, d + 12)?, callback: u32_at(b, d + 16)?, icon: u32_at(b, d + 20)?, ..Default::default() };
    if size <= 152 {
        n.tip = text_at(b, d + 24, 64);
        return Some(n);
    }
    n.tip = text_at(b, d + 24, 128);
    n.state = u32_at(b, d + 280).unwrap_or(0);
    n.state_mask = u32_at(b, d + 284).unwrap_or(0);
    n.version = u32_at(b, d + 800).unwrap_or(0);
    if n.flags & NIF_GUID != 0
        && let Some(g) = b.get(d + 936..d + 952)
    {
        let mut a = [0u8; 16];
        a.copy_from_slice(g);
        n.guid = Some(GUID::from_u128(u128::from_be_bytes(guid_bytes(&a))));
    }
    Some(n)
}

/// A GUID's in-memory bytes (little-endian fields) in the big-endian order `from_u128` reads.
fn guid_bytes(a: &[u8; 16]) -> [u8; 16] {
    [a[3], a[2], a[1], a[0], a[5], a[4], a[7], a[6], a[8], a[9], a[10], a[11], a[12], a[13], a[14], a[15]]
}

/// Builds a `SHELLTRAYDATA` (the stand-in programs of a QA run, and the tests).
pub fn build(message: u32, owner: u32, uid: u32, callback: u32, icon: u32, tip: &str) -> Vec<u8> {
    let mut b = vec![0u8; 8 + 956];
    let put = |b: &mut Vec<u8>, at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_le_bytes());
    put(&mut b, 0, SIGNATURE);
    put(&mut b, 4, message);
    put(&mut b, 8, 956);
    put(&mut b, 12, owner);
    put(&mut b, 16, uid);
    put(&mut b, 20, NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP);
    put(&mut b, 24, callback);
    put(&mut b, 28, icon);
    for (i, c) in tip.encode_utf16().take(127).enumerate() {
        b[32 + i * 2..34 + i * 2].copy_from_slice(&c.to_le_bytes());
    }
    put(&mut b, 808, 4);
    b
}

/// An icon in the notification area.
#[derive(Clone, Debug)]
pub struct Icon {
    pub owner: isize,
    pub uid: u32,
    pub guid: Option<GUID>,
    pub callback: u32,
    pub version: u32,
    pub tip: String,
    /// Glassbar's own copy of the icon (the program may destroy its handle).
    pub hicon: isize,
    /// Changes with each new picture, so the drawn copy is replaced.
    pub picture: u32,
    pub hidden: bool,
    pub show_tip: bool,
    pub pid: u32,
    pub exe: String,
    /// Shown in the dock; otherwise behind the overflow button (Windows' own setting).
    pub promoted: bool,
}

impl Icon {
    /// The key its picture is kept under in the renderer.
    pub fn picture_key(&self) -> String {
        format!("tray:{}:{}:{}", self.owner, self.uid, self.picture)
    }
    /// Its picture as premultiplied BGRA (for the renderer).
    pub fn pixels(&self) -> Option<(u32, u32, Vec<u8>)> {
        pixels(self.hicon)
    }
    fn same(&self, n: &Notify) -> bool {
        match (self.guid, n.guid) {
            (Some(a), Some(b)) => a == b,
            _ => self.owner == n.owner as isize && self.uid == n.uid,
        }
    }
}

#[derive(Default)]
struct Tray {
    host: isize,
    /// Explorer's own `Shell_TrayWnd`, which everything is passed on to.
    explorer: isize,
    notify: isize,
    notify_msg: u32,
    icons: Vec<Icon>,
    picture: u32,
    /// A QA run: nothing is passed on to Explorer.
    qa: bool,
}

thread_local! {
    static TRAY: RefCell<Tray> = RefCell::new(Tray::default());
}

fn copy_icon(h: u32) -> isize {
    if h == 0 {
        return 0;
    }
    // SAFETY: icons are shared by every program in the session; CopyIcon makes our own.
    unsafe { CopyIcon(HICON(h as usize as *mut _)).map(|c| c.0 as isize).unwrap_or(0) }
}

fn destroy_icon(h: isize) {
    if h != 0 {
        // SAFETY: a copy Glassbar made.
        unsafe {
            let _ = DestroyIcon(HICON(h as *mut _));
        }
    }
}

/// Applies one call. Returns what Windows would answer.
fn apply(t: &mut Tray, n: &Notify) -> bool {
    let at = t.icons.iter().position(|i| i.same(n));
    match n.message {
        NIM_ADD | NIM_MODIFY => {
            if n.message == NIM_ADD && at.is_some() {
                return false;
            }
            let Some(i) = (match at {
                Some(i) => Some(i),
                None if n.message == NIM_ADD => {
                    let mut pid = 0u32;
                    // SAFETY: writes the owner's process ID into a local.
                    unsafe { GetWindowThreadProcessId(HWND(n.owner as usize as *mut _), Some(&mut pid)) };
                    // A program run as administrator hides its path: its file name still finds
                    // its setting.
                    let exe = crate::tasks::exe_of(pid);
                    let exe = if exe.is_empty() { crate::platform::file_name_of(pid) } else { exe };
                    let promoted = promoted(&exe);
                    t.icons.push(Icon { owner: n.owner as isize, uid: n.uid, guid: n.guid, callback: 0, version: 0, tip: String::new(), hicon: 0, picture: 0, hidden: false, show_tip: true, pid, exe, promoted });
                    Some(t.icons.len() - 1)
                }
                None => None,
            }) else {
                return false;
            };
            let icon = &mut t.icons[i];
            if n.flags & NIF_MESSAGE != 0 {
                icon.callback = n.callback;
            }
            if n.flags & NIF_ICON != 0 {
                destroy_icon(icon.hicon);
                icon.hicon = copy_icon(n.icon);
                t.picture += 1;
                icon.picture = t.picture;
            }
            if n.flags & NIF_TIP != 0 {
                icon.tip = n.tip.clone();
            }
            if n.flags & NIF_STATE != 0 && n.state_mask & NIS_HIDDEN != 0 {
                icon.hidden = n.state & NIS_HIDDEN != 0;
            }
            icon.show_tip = icon.version < 4 || n.flags & NIF_SHOWTIP != 0;
            true
        }
        NIM_DELETE => match at {
            Some(i) => {
                destroy_icon(t.icons.remove(i).hicon);
                true
            }
            None => false,
        },
        NIM_SETVERSION => match at {
            Some(i) => {
                t.icons[i].version = n.version;
                true
            }
            None => false,
        },
        NIM_SETFOCUS => at.is_some(),
        _ => false,
    }
}

/// Reads Windows' setting of which icons show on the taskbar again (it may have been changed
/// in Settings since each icon came). The registry is read once for all the icons.
pub fn refresh_promoted() {
    let shown = shown_programs();
    TRAY.with(|t| {
        for i in &mut t.borrow_mut().icons {
            i.promoted = is_promoted(&i.exe, &shown);
        }
    });
}

/// Whether Windows shows this program's icons on the taskbar rather than behind the overflow
/// button (`shown_programs`). As in Windows 11, an icon is shown only when that setting is on:
/// without one (a new program, or a setting never touched) it waits behind the arrow.
fn promoted(exe: &str) -> bool {
    exe.is_empty() || is_promoted(exe, &shown_programs())
}

/// `exe` is among the programs shown. A program can have several entries (one per icon it
/// ever showed): any one shown shows it. `exe` is a bare file name when the program runs as
/// administrator.
fn is_promoted(exe: &str, shown: &[String]) -> bool {
    exe.is_empty() || shown.iter().any(|p| p == exe || (!exe.contains('\\') && p.rsplit('\\').next() == Some(exe)))
}

/// The programs whose icons Windows shows on the taskbar: Settings, Personalization, Taskbar,
/// "Other system tray icons" (`HKCU\Control Panel\NotifyIconSettings\*`, `IsPromoted` on),
/// as lower-case paths.
fn shown_programs() -> Vec<String> {
    use windows::Win32::System::Registry::*;
    let mut out = Vec::new();
    let mut root = HKEY::default();
    // SAFETY: registry reads into local buffers of the given sizes; every key opened is closed.
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, w!("Control Panel\\NotifyIconSettings"), None, KEY_READ, &mut root).is_err() {
            return out;
        }
        let mut i = 0u32;
        loop {
            let mut name = [0u16; 64];
            let mut len = name.len() as u32;
            if RegEnumKeyExW(root, i, Some(PWSTR(name.as_mut_ptr())), &mut len, None, None, None, None).is_err() {
                break;
            }
            i += 1;
            let mut key = HKEY::default();
            if RegOpenKeyExW(root, PCWSTR(name.as_ptr()), None, KEY_READ, &mut key).is_err() {
                continue;
            }
            let (mut v, mut vs) = (0u32, 4u32);
            let on = RegQueryValueExW(key, w!("IsPromoted"), None, None, Some((&mut v as *mut u32).cast()), Some(&mut vs)).is_ok() && v != 0;
            let mut path = [0u16; 520];
            let mut size = (path.len() * 2) as u32;
            if on && RegQueryValueExW(key, w!("ExecutablePath"), None, None, Some(path.as_mut_ptr().cast()), Some(&mut size)).is_ok() {
                let n = path.iter().position(|&c| c == 0).unwrap_or(path.len());
                let p = String::from_utf16_lossy(&path[..n]);
                out.push(crate::apps::path_of_app_id(&p).unwrap_or_else(|| p.to_lowercase()));
            }
            let _ = RegCloseKey(key);
        }
        let _ = RegCloseKey(root);
    }
    out
}

/// Takes WM_COPYDATA sent to the host. Some(answer) when it was a `Shell_NotifyIcon` call.
fn on_copydata(cds: &COPYDATASTRUCT) -> Option<bool> {
    if cds.dwData != 1 || cds.lpData.is_null() {
        return None;
    }
    // SAFETY: Windows hands the sender's bytes over for the duration of the message.
    let bytes = unsafe { std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize) };
    let n = parse(bytes)?;
    let (answer, notify, msg) = TRAY.with(|t| {
        let mut t = t.borrow_mut();
        let a = apply(&mut t, &n);
        (a, t.notify, t.notify_msg)
    });
    crate::post(notify, msg, 0);
    Some(answer)
}

/// Passes a message on to Explorer's `Shell_TrayWnd`, waiting at most a second.
fn to_explorer(msg: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
    // Explorer's window is looked up again when it is not known yet (messages can come before
    // `start`, from Glassbar's own `taskbar::hide`) or Explorer restarted.
    let explorer = TRAY.with(|t| {
        let mut t = t.borrow_mut();
        if t.qa {
            return 0;
        }
        // SAFETY: a plain check of a window handle.
        if t.explorer == 0 || !unsafe { IsWindow(Some(HWND(t.explorer as *mut _))) }.as_bool() {
            t.explorer = explorer_tray();
        }
        t.explorer
    });
    if explorer == 0 {
        return None;
    }
    let mut r = 0usize;
    // SAFETY: the same message, sent on; WM_COPYDATA's data is copied by Windows again.
    let ok = unsafe { SendMessageTimeoutW(HWND(explorer as *mut _), msg, w, l, SMTO_ABORTIFHUNG, 1000, Some(&mut r)) };
    (ok.0 != 0).then_some(LRESULT(r as isize))
}

/// The host window's procedure.
pub extern "system" fn host_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_COPYDATA && l.0 != 0 {
        // SAFETY: WM_COPYDATA's lParam is a COPYDATASTRUCT for the message's duration.
        let cds = unsafe { &*(l.0 as *const COPYDATASTRUCT) };
        if let Some(answer) = on_copydata(cds) {
            if cds.dwData == 1 {
                let _ = to_explorer(msg, w, l);
            }
            return LRESULT(isize::from(answer));
        }
        return to_explorer(msg, w, l).unwrap_or(LRESULT(0));
    }
    if (msg == WM_COMMAND || msg >= WM_USER) && msg < 0xC000 {
        return to_explorer(msg, w, l).unwrap_or(LRESULT(0));
    }
    // SAFETY: default handling for our own window.
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

/// Explorer's `Shell_TrayWnd` (not Glassbar's).
pub fn explorer_tray() -> isize {
    let me = std::process::id();
    let mut found = 0isize;
    let mut after: Option<HWND> = None;
    // SAFETY: walks top-level windows of that class; plain reads.
    unsafe {
        while let Ok(h) = FindWindowExW(None, after, w!("Shell_TrayWnd"), None) {
            if h.is_invalid() {
                break;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(h, Some(&mut pid));
            if pid != me {
                found = h.0 as isize;
                break;
            }
            after = Some(h);
        }
    }
    found
}

/// Starts hosting the icons in `host` (a window of class `Shell_TrayWnd`, or `GlassbarQATray`
/// in a QA run), telling `notify` (`msg`) when they change. Outside QA runs, puts the host
/// above Explorer's and asks every program to add its icons again.
pub fn start(host: isize, notify: isize, msg: u32, qa: bool) {
    let explorer = if qa { 0 } else { explorer_tray() };
    TRAY.with(|t| {
        let mut t = t.borrow_mut();
        t.host = host;
        t.explorer = explorer;
        t.notify = notify;
        t.notify_msg = msg;
        t.qa = qa;
    });
    if !qa {
        raise();
        announce();
    }
}

/// Keeps the host first among `Shell_TrayWnd` windows (Explorer raises its own now and then).
pub fn raise() {
    let host = TRAY.with(|t| t.borrow().host);
    if host == 0 {
        return;
    }
    // SAFETY: changes our own window's z-order.
    unsafe {
        let _ = SetWindowPos(HWND(host as *mut _), Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER);
    }
}

/// "TaskbarCreated", to every program: add your icons again (to whichever tray is first).
pub fn announce() {
    // SAFETY: a registered message broadcast without waiting.
    unsafe {
        let m = RegisterWindowMessageW(w!("TaskbarCreated"));
        let _ = SendNotifyMessageW(HWND_BROADCAST, m, WPARAM(0), LPARAM(0));
    }
}

/// Explorer restarted: find its new tray window.
pub fn explorer_restarted() {
    let explorer = explorer_tray();
    TRAY.with(|t| t.borrow_mut().explorer = explorer);
    raise();
}

/// Stops hosting (quitting): forgets the icons. The caller destroys the host window, then
/// calls `announce` so programs add their icons to Explorer's again.
pub fn stop() {
    TRAY.with(|t| {
        let mut t = t.borrow_mut();
        for i in t.icons.drain(..) {
            destroy_icon(i.hicon);
        }
        t.host = 0;
    });
}

/// The icons to show (programs' hidden ones left out), dropping those whose program is gone.
pub fn icons() -> Vec<Icon> {
    TRAY.with(|t| {
        let mut t = t.borrow_mut();
        let gone: Vec<usize> = t.icons.iter().enumerate().filter(|(_, i)| !crate::tasks::alive(i.owner)).map(|(n, _)| n).collect();
        for n in gone.into_iter().rev() {
            destroy_icon(t.icons.remove(n).hicon);
        }
        t.icons.iter().filter(|i| !i.hidden && i.hicon != 0).cloned().collect()
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Press {
    Left,
    Double,
    Right,
}

/// Tells an icon's program it was clicked, as Explorer does, and lets it come forward (its
/// menu or window). `x`, `y`: where, on the screen.
pub fn click(icon: &Icon, press: Press, x: i32, y: i32) {
    crate::log(&format!("action tray {:?} {}", press, icon.tip));
    // SAFETY: lets the icon's program take the foreground (Glassbar got the click), then posts
    // the messages it expects to its window; nothing waits on it.
    unsafe {
        let _ = AllowSetForegroundWindow(icon.pid);
        let msgs: &[u32] = match press {
            Press::Left => &[WM_LBUTTONDOWN, WM_LBUTTONUP, NIN_SELECT],
            Press::Double => &[WM_LBUTTONDBLCLK, WM_LBUTTONUP, NIN_SELECT],
            Press::Right => &[WM_RBUTTONDOWN, WM_RBUTTONUP, WM_CONTEXTMENU],
        };
        for &m in msgs {
            if (m == NIN_SELECT || m == WM_CONTEXTMENU) && icon.version < 3 {
                continue;
            }
            send(icon, m, x, y);
        }
    }
}

/// The pointer moved over an icon, or left it.
pub fn hover(icon: &Icon, over: bool, x: i32, y: i32) {
    if over {
        send(icon, WM_MOUSEMOVE, x, y);
    }
    if icon.version >= 4 && !icon.show_tip {
        send(icon, if over { NIN_POPUPOPEN } else { NIN_POPUPCLOSE }, x, y);
    }
}

fn send(icon: &Icon, m: u32, x: i32, y: i32) {
    if icon.callback == 0 {
        return;
    }
    let (w, l) = if icon.version >= 4 { (((y as u32 & 0xffff) << 16 | (x as u32 & 0xffff)) as usize, ((icon.uid & 0xffff) << 16 | (m & 0xffff)) as isize) } else { (icon.uid as usize, m as isize) };
    // SAFETY: posted to the icon's own window; nothing waits on it.
    unsafe {
        let _ = SendNotifyMessageW(HWND(icon.owner as *mut _), icon.callback, WPARAM(w), LPARAM(l));
    }
}

/// An icon's picture as premultiplied BGRA.
fn pixels(hicon: isize) -> Option<(u32, u32, Vec<u8>)> {
    use windows::Win32::Graphics::Imaging::*;
    use windows::Win32::System::Com::*;
    // SAFETY: WIC objects created and released here; the buffer is sized from the reported size.
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let bmp = wic.CreateBitmapFromHICON(HICON(hicon as *mut _)).ok()?;
        let conv = wic.CreateFormatConverter().ok()?;
        conv.Initialize(&bmp, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeMedianCut).ok()?;
        let (mut w, mut h) = (0, 0);
        conv.GetSize(&mut w, &mut h).ok()?;
        let mut buf = vec![0u8; (w * h * 4) as usize];
        conv.CopyPixels(std::ptr::null(), w * 4, &mut buf).ok()?;
        Some((w, h, buf))
    }
}

/// A stand-in program's icon (QA runs): sent straight to the QA host.
pub fn send_to(host: isize, data: &[u8]) -> bool {
    let cds = COPYDATASTRUCT { dwData: 1, cbData: data.len() as u32, lpData: data.as_ptr() as *mut _ };
    let mut r = 0usize;
    // SAFETY: the data lives until SendMessageTimeout returns.
    let ok = unsafe { SendMessageTimeoutW(HWND(host as *mut _), WM_COPYDATA, WPARAM(0), LPARAM(&cds as *const COPYDATASTRUCT as isize), SMTO_ABORTIFHUNG, 2000, Some(&mut r)) };
    ok.0 != 0 && r != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notify_icon_data_is_read_as_explorer_reads_it() {
        let b = build(NIM_ADD, 0x1234, 7, WM_USER + 5, 0x99, "Discord");
        let n = parse(&b).unwrap();
        assert_eq!((n.message, n.owner, n.uid, n.callback, n.icon), (NIM_ADD, 0x1234, 7, WM_USER + 5, 0x99));
        assert_eq!(n.tip, "Discord");
        assert_eq!(n.flags & NIF_SHOWTIP, NIF_SHOWTIP);
        assert_eq!(n.version, 4);
        assert_eq!(n.guid, None);
        // Not a tray call.
        let mut bad = b.clone();
        bad[0] = 0;
        assert_eq!(parse(&bad), None);
        assert_eq!(parse(&b[..10]), None, "cut short");
    }

    #[test]
    fn the_short_form_has_a_64_character_tip() {
        let mut b = build(NIM_MODIFY, 1, 2, 3, 4, "");
        b[8..12].copy_from_slice(&152u32.to_le_bytes());
        let long: String = "x".repeat(100);
        for (i, c) in long.encode_utf16().enumerate().take(100) {
            b[32 + i * 2..34 + i * 2].copy_from_slice(&c.to_le_bytes());
        }
        let n = parse(&b[..8 + 152]).unwrap();
        assert_eq!(n.tip.len(), 64);
        assert_eq!(n.version, 0);
    }

    #[test]
    fn icons_with_a_guid_are_known_by_it() {
        let mut b = build(NIM_ADD, 1, 2, 3, 4, "x");
        let flags = u32_at(&b, 20).unwrap() | NIF_GUID;
        b[20..24].copy_from_slice(&flags.to_le_bytes());
        let g = GUID::from_u128(0x0011_2233_4455_6677_8899_aabb_ccdd_eeff);
        let raw = [g.data1.to_le_bytes().to_vec(), g.data2.to_le_bytes().to_vec(), g.data3.to_le_bytes().to_vec(), g.data4.to_vec()].concat();
        b[8 + 936..8 + 952].copy_from_slice(&raw);
        assert_eq!(parse(&b).unwrap().guid, Some(g));
    }

    #[test]
    fn add_modify_hide_and_delete() {
        let mut t = Tray::default();
        let add = parse(&build(NIM_ADD, 0, 1, 5, 0, "One")).unwrap();
        assert!(apply(&mut t, &add));
        assert!(!apply(&mut t, &add), "adding the same icon twice fails, as in Explorer");
        let mut m = add.clone();
        m.message = NIM_MODIFY;
        m.tip = "Two".into();
        assert!(apply(&mut t, &m));
        assert_eq!(t.icons[0].tip, "Two");
        let mut hide = m.clone();
        hide.flags = NIF_STATE;
        hide.state = NIS_HIDDEN;
        hide.state_mask = NIS_HIDDEN;
        assert!(apply(&mut t, &hide));
        assert!(t.icons[0].hidden);
        let mut v = m.clone();
        v.message = NIM_SETVERSION;
        v.version = 4;
        assert!(apply(&mut t, &v));
        assert_eq!(t.icons[0].version, 4);
        let mut d = m.clone();
        d.message = NIM_DELETE;
        assert!(apply(&mut t, &d));
        assert!(t.icons.is_empty());
        assert!(!apply(&mut t, &d));
        let mut stray = m;
        stray.uid = 99;
        assert!(!apply(&mut t, &stray), "modifying an icon never added fails");
    }
}
