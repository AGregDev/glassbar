//! What the shared code asks of the system, on Windows: windows moved, shown and put in front,
//! what is in front, the pointer, keys that open Windows' own things, its Settings pages, dates
//! in this user's words, and DWM's live previews. `linux/os.rs` answers the same on Linux.

use crate::draw::Rect;
use crate::glass;
use crate::ui::{App, Bar, Launcher, Popup};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub use windows::Win32::Foundation::RECT;

/// A window of ours.
pub type Win = HWND;

/// The number other threads name a window by (`crate::post`).
pub fn id(w: Win) -> isize {
    w.0 as isize
}

/// The menu line that starts an app as administrator.
pub const ADMIN: Option<&str> = Some("Run as administrator");
/// The name of the button that opens the launcher.
pub const LAUNCHER_NAME: &str = "Start";
/// The Start button has a menu of its own (Win+X).
pub const START_MENU: bool = true;
/// The calendar links to the system's notifications.
pub const NOTIFICATIONS: bool = true;
/// The dock page's switch for starting with the system, and its link to the system's own
/// settings for the taskbar.
pub const AUTOSTART: &str = "Start with Windows";
pub const TASKBAR_LINK: Option<&str> = Some("Windows taskbar settings");
/// The launcher's list is not there yet.
pub const READING_APPS: &str = "Reading the Start menu…";
/// The dock's menu opens this: its name, and what starts it.
pub const TASK_MANAGER: &str = "Task Manager";

pub fn task_manager() -> crate::pins::Launch {
    crate::pins::Launch::Open("taskmgr.exe".into())
}

// ---------- What is in front ----------

/// The screen covered by a program in front (a game, a video), and the screen whose dock steps
/// aside for a maximized window in front (when docks are always shown).
pub fn front_covers(app: &App) -> (Option<isize>, Option<isize>) {
    // The window in front now (the tracker's may lag behind a game taking the screen).
    // SAFETY: reads which window is in front.
    let now_fg = unsafe { GetForegroundWindow() }.0 as isize;
    let fg = if now_fg != 0 { now_fg } else { app.tracker.foreground };
    // Full screen as Windows sees it too (a game, a presentation), as the taskbar does.
    // (Not for Sofa, which Windows may also count as full screen: see covers_screen.)
    let sofa = fg != 0 && crate::tasks::class_of(HWND(fg as *mut _)) == "SofaNative";
    // Windows' own overlays (the input experience behind the emoji panel and the touch
    // keyboard, Start, search) can be in front as a screen-sized window that shows nothing:
    // Windows then reports full screen too, but no program is. The dock stays usable.
    let overlay = fg != 0 && shell_overlay(HWND(fg as *mut _));
    let busy = !app.qa && !sofa && !overlay && crate::platform::full_screen_busy();
    // With "Show over full-screen windows", only a game (or a presentation) puts the dock
    // away: a video or an app filling the screen keeps it, as if it were not full screen.
    let over = app.store.flag("overFullScreen");
    let full = fg != 0 && !app.qa && (busy || (covers_screen(HWND(fg as *mut _)) && !(over && !game_window(HWND(fg as *mut _)))));
    let on = if full { glass::screen_of_window(HWND(fg as *mut _)).map(|s| s.handle) } else { None };
    // A maximized program window in front, with the dock always shown: that screen's dock
    // steps aside and the window gets the whole screen.
    let always = !(app.store.flag("autoHide") && !app.qa);
    let zoomed = if always && !full && fg != 0 && maximized_program(HWND(fg as *mut _), app.qa) { glass::screen_of_window(HWND(fg as *mut _)).map(|s| s.handle) } else { None };
    (on, zoomed)
}

/// A program's maximized window with a title bar (not ours, not the desktop's, not hidden).
/// A QA run counts only its stand-ins.
fn maximized_program(h: HWND, qa: bool) -> bool {
    if shell_overlay(h) {
        return false;
    }
    let class = crate::tasks::class_of(h);
    let ours = if qa { class != "GlassbarStandin" } else { class.starts_with("Glassbar") };
    if ours || matches!(class.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "SofaNative") {
        return false;
    }
    // SAFETY: reads a window's state and style.
    unsafe { (GetWindowLongW(h, GWL_STYLE) as u32 & WS_CAPTION.0) == WS_CAPTION.0 && IsZoomed(h).as_bool() && IsWindowVisible(h).as_bool() }
}

/// Whether a window covers its whole screen (a full-screen game or video).
/// A window that sits over the screen without being a program's: hidden or cloaked (DWM keeps
/// it, but nothing of it shows), or an overlay of Windows' own shell (the input experience
/// behind the emoji panel and touch keyboard, Start, search: system apps' CoreWindows). A
/// Store game's CoreWindow is not one: it comes from elsewhere.
fn shell_overlay(h: HWND) -> bool {
    // SAFETY: reads a window's state.
    let visible = unsafe { IsWindowVisible(h) }.as_bool();
    if !visible || crate::tasks::cloaked(h) {
        return true;
    }
    if crate::tasks::class_of(h) != "Windows.UI.Core.CoreWindow" {
        return false;
    }
    let mut pid = 0u32;
    // SAFETY: writes the window's process ID into a local.
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    crate::tasks::exe_of(pid).contains("\\windows\\systemapps\\")
}

/// Whether a full-screen window is a game's: one Windows' Game Bar knows, or a program from a
/// game library's folder. (A Direct3D game that takes the screen for itself is found by
/// `full_screen_busy` too.)
fn game_window(h: HWND) -> bool {
    const LIBRARIES: [&str; 8] = ["\\steamapps\\", "\\epic games\\", "\\xboxgames\\", "\\gog galaxy\\games\\", "\\riot games\\", "\\ea games\\", "\\ubisoft game launcher\\games\\", "\\battle.net\\"];
    let mut pid = 0u32;
    // SAFETY: writes the window's process ID into a local.
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    let exe = crate::tasks::exe_of(pid);
    LIBRARIES.iter().any(|l| exe.contains(l)) || crate::platform::known_game(&exe)
}

fn covers_screen(h: HWND) -> bool {
    if shell_overlay(h) {
        return false;
    }
    let class = crate::tasks::class_of(h);
    // Sofa fills the screen but is a home screen, not a game: the dock comes out over it.
    if matches!(class.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "SofaNative") || class.starts_with("Glassbar") {
        return false;
    }
    // A maximized window with a title bar is not full screen, though it reaches past the
    // screen's edges (by its borders) when nothing reserves the bottom (auto-hide): the dock
    // still comes out over it. (Games maximize without one, and stay full screen.)
    // SAFETY: reads a window's state and style.
    let titled = unsafe { (GetWindowLongW(h, GWL_STYLE) as u32 & WS_CAPTION.0) == WS_CAPTION.0 };
    // SAFETY: reads a window's state.
    if titled && unsafe { IsZoomed(h) }.as_bool() {
        return false;
    }
    let mut r = RECT::default();
    // SAFETY: reads into a local.
    if unsafe { GetWindowRect(h, &mut r) }.is_err() {
        return false;
    }
    glass::screen_of_window(h).is_some_and(|s| r.left <= s.area.left && r.top <= s.area.top && r.right >= s.area.right && r.bottom >= s.area.bottom)
}

// ---------- Our windows ----------

/// Puts the edge strip over other topmost windows again.
pub fn raise(e: Win) {
    // SAFETY: restacks our own window without moving or activating it.
    unsafe {
        let _ = SetWindowPos(e, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE);
    }
}

/// Puts the strip that brings a dock out along the bottom edge (`y`: its top), there to be
/// reached or not.
pub fn place_edge(e: Win, x: i32, y: i32, w: i32, armed: bool) {
    // SAFETY: moves and shows our own window without activating it.
    unsafe {
        let _ = SetWindowPos(e, Some(HWND_TOPMOST), x, y, w, 2, SWP_NOACTIVATE);
        let _ = ShowWindow(e, if armed { SW_SHOWNA } else { SW_HIDE });
    }
}

pub fn show_edge(e: Win) {
    // SAFETY: shows our own window without activating it.
    unsafe {
        let _ = ShowWindow(e, SW_SHOWNA);
    }
}

/// Moves a dock's window, showing or hiding it.
pub fn move_bar(win: Win, x: i32, y: i32, w: i32, h: i32, visible: bool) {
    // SAFETY: moves and shows our own window without activating it.
    unsafe {
        let flags = SWP_NOACTIVATE | if visible { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW };
        let _ = SetWindowPos(win, Some(HWND_TOPMOST), x, y, w, h, flags);
    }
}

/// Shows the pop-up at its place and size, without taking the keyboard.
pub fn show_popup(p: &Popup) {
    // SAFETY: moves and shows our own window without activating it.
    unsafe {
        let _ = SetWindowPos(p.hwnd, Some(HWND_TOPMOST), p.x, p.y, p.w, p.h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
}

pub fn hide(w: Win) {
    // SAFETY: hides our own window.
    unsafe {
        let _ = ShowWindow(w, SW_HIDE);
    }
}

/// Where the pointer is, on the screen.
pub fn pointer() -> (i32, i32) {
    let mut p = POINT::default();
    // SAFETY: reads the pointer position into a local.
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    (p.x, p.y)
}

/// The dock on the screen in use: the one the pointer is on.
pub fn bar_in_use(bars: &[Bar]) -> usize {
    let (x, y) = pointer();
    bars.iter().position(|b| x >= b.screen.area.left && x < b.screen.area.right && y >= b.screen.area.top && y < b.screen.area.bottom).unwrap_or(0)
}

/// Before the launcher opens: the window in front, which gets the keyboard back when it closes.
pub fn remember_front(app: &mut App) {
    // SAFETY: reads which window is in front.
    let fg = unsafe { GetForegroundWindow() };
    if fg != app.launcher.hwnd && !app.bars.iter().any(|b| b.hwnd == fg) && fg != app.popup.hwnd {
        // Opened in Start's place: back to the program in front before it, not to Start.
        app.launcher.before = if shell_overlay(fg) {
            let real = app.last_active.iter().filter(|(w, _)| !shell_overlay(HWND(**w as *mut _)));
            real.max_by(|a, b| a.1.total_cmp(b.1)).map_or(0, |(w, _)| *w)
        } else {
            fg.0 as isize
        };
    }
}

/// Shows the launcher at its place and gives it the keyboard.
pub fn show_launcher(l: &Launcher) {
    // SAFETY: shows our own window and gives it the keyboard.
    unsafe {
        let _ = SetWindowPos(l.hwnd, Some(HWND_TOPMOST), l.x, l.y, l.w, l.h, SWP_SHOWWINDOW);
    }
    crate::platform::focus(l.hwnd);
    // In front is not enough: with no window holding the keyboard focus, keys arrive as
    // system keys (Alt+key) and the search box gets nothing.
    // SAFETY: our own window, on this thread.
    unsafe {
        let _ = SetFocus(Some(l.hwnd));
    }
}

/// Hides the launcher; the window in front before it gets the keyboard back.
pub fn hide_launcher(app: &mut App) {
    // SAFETY: reads which window is in front, then hides our own window.
    unsafe {
        if GetForegroundWindow() == app.launcher.hwnd && app.launcher.before != 0 && !app.qa {
            let before = HWND(app.launcher.before as *mut _);
            if IsWindowVisible(before).as_bool() && !IsIconic(before).as_bool() {
                crate::platform::focus(before);
            }
        }
        app.launcher.before = 0;
        let _ = ShowWindow(app.launcher.hwnd, SW_HIDE);
    }
}

/// Lets a picture be taken of a dock, and of the launcher and the pop-up over it (they are left
/// out of captures so the live glass never sees itself; `GLASSBAR_GLASS_SHOT`).
pub fn allow_capture(app: &App, i: usize) {
    // SAFETY: a property of our own windows.
    unsafe {
        let _ = SetWindowDisplayAffinity(app.bars[i].hwnd, WDA_NONE);
        // (Only those up now: one opened later waits for its own fresh picture.)
        if app.launcher.open {
            let _ = SetWindowDisplayAffinity(app.launcher.hwnd, WDA_NONE);
        }
        if app.popup.kind.is_some() {
            let _ = SetWindowDisplayAffinity(app.popup.hwnd, WDA_NONE);
        }
    }
}

/// Makes a window glass (dock, launcher, pop-up).
pub fn glass(hwnd: HWND, small: bool) {
    glass::make_glass(hwnd, crate::view::TINT, small);
}

/// The work area (the screen less app bars) of the screen a point is on.
pub fn work_area_at(x: i32, y: i32) -> RECT {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint};
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: fills a local struct of the size it is given.
    unsafe {
        let m = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let _ = GetMonitorInfoW(m, &mut info);
    }
    info.rcWork
}

// ---------- Live previews ----------

/// Live previews of windows, drawn by DWM into the pop-up, each fitted into its place.
pub fn place_thumbnails(app: &mut App, places: &[(isize, Rect)]) {
    let p = &mut app.popup;
    if p.thumbs.len() != places.len() {
        drop_thumbnails(p);
        for (hwnd, _) in places {
            // SAFETY: registers a thumbnail of another window into our own.
            if let Ok(t) = unsafe { DwmRegisterThumbnail(p.hwnd, HWND(*hwnd as *mut _)) } {
                p.thumbs.push(t);
            }
        }
    }
    for (t, (_, r)) in p.thumbs.iter().zip(places) {
        // SAFETY: asks DWM about a thumbnail we registered.
        let src = unsafe { DwmQueryThumbnailSourceSize(*t) }.unwrap_or_default();
        let (sw, sh) = (src.cx.max(1) as f32, src.cy.max(1) as f32);
        let k = (r.w / sw).min(r.h / sh);
        let (dw, dh) = (sw * k, sh * k);
        let d = RECT { left: (r.x + (r.w - dw) / 2.0) as i32, top: (r.y + (r.h - dh) / 2.0) as i32, right: (r.x + (r.w + dw) / 2.0) as i32, bottom: (r.y + (r.h + dh) / 2.0) as i32 };
        let props = DWM_THUMBNAIL_PROPERTIES { dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY | DWM_TNP_SOURCECLIENTAREAONLY, rcDestination: d, opacity: 255, fVisible: TRUE, fSourceClientAreaOnly: FALSE, ..Default::default() };
        // SAFETY: updates our own thumbnail.
        unsafe {
            let _ = DwmUpdateThumbnailProperties(*t, &props);
        }
    }
}

/// Unregisters the live window thumbnails.
pub fn drop_thumbnails(p: &mut Popup) {
    for t in p.thumbs.drain(..) {
        // SAFETY: a thumbnail Glassbar registered.
        unsafe {
            let _ = DwmUnregisterThumbnail(t);
        }
    }
}

// ---------- Windows' own things ----------

/// Windows' own shortcuts the dock's buttons stand for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Keys {
    /// The Start button's menu (Win+X).
    StartMenu,
    /// Win+Tab.
    TaskView,
    /// Win+D.
    Desktop,
    /// Win+Shift+S: Windows' own screen capture.
    Capture,
}

/// Presses one of Windows' own shortcuts (a QA run only logs it).
pub fn press(k: Keys) {
    send(match k {
        Keys::StartMenu => &[VK_LWIN, VIRTUAL_KEY(0x58)],
        Keys::TaskView => &[VK_LWIN, VK_TAB],
        Keys::Desktop => &[VK_LWIN, VIRTUAL_KEY(0x44)],
        Keys::Capture => &[VK_LWIN, VK_SHIFT, VIRTUAL_KEY(0x53)],
    });
}

fn send(keys: &[VIRTUAL_KEY]) {
    crate::log(&format!("action keys {:?}", keys.iter().map(|k| k.0).collect::<Vec<_>>()));
    if !crate::qa() {
        crate::platform::press(keys);
    }
}

/// The pages of Windows' Settings the panels link to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Page {
    Settings,
    Network,
    Wifi,
    Taskbar,
    Sound,
}

pub fn open_settings(p: Page) {
    crate::status::open(match p {
        Page::Settings => "ms-settings:",
        Page::Network => "ms-settings:network",
        Page::Wifi => "ms-settings:network-wifi",
        Page::Taskbar => "ms-settings:taskbar",
        Page::Sound => "ms-settings:sound",
    });
}

/// Opens Explorer with a program's file selected.
pub fn open_location(exe: &str) {
    crate::log(&format!("action location {exe}"));
    if !crate::qa() {
        crate::platform::shell("explorer.exe", Some(&format!("/select,\"{exe}\"")), false);
    }
}

/// The files an app opened lately (its jump list's Recent), as (name, path).
pub fn recent_documents(app_id: Option<&str>) -> Vec<(String, String)> {
    use windows::Win32::System::Com::*;
    use windows::Win32::UI::Shell::Common::IObjectArray;
    use windows::Win32::UI::Shell::*;
    let Some(id) = app_id else { return Vec::new() };
    if crate::qa() {
        return Vec::new();
    }
    let mut out = Vec::new();
    // SAFETY: COM objects created and released here; strings copied before they are freed.
    unsafe {
        let Ok(lists) = CoCreateInstance::<_, IApplicationDocumentLists>(&ApplicationDocumentLists, None, CLSCTX_INPROC_SERVER) else { return out };
        if lists.SetAppID(&windows::core::HSTRING::from(id)).is_err() {
            return out;
        }
        let Ok(arr) = lists.GetList::<IObjectArray>(ADLT_RECENT, 8) else { return out };
        let n = arr.GetCount().unwrap_or(0);
        for i in 0..n {
            let Ok(item) = arr.GetAt::<IShellItem>(i) else { continue };
            let text = |k: SIGDN| -> Option<String> {
                let p = item.GetDisplayName(k).ok()?;
                let s = p.to_string().ok();
                CoTaskMemFree(Some(p.0 as _));
                s
            };
            if let (Some(name), Some(path)) = (text(SIGDN_NORMALDISPLAY), text(SIGDN_DESKTOPABSOLUTEPARSING)) {
                out.push((name, path));
            }
        }
    }
    out
}

// ---------- Dates in this user's words ----------

/// The full date, as Windows writes it for this user ("Tuesday, December 15, 2026").
pub fn long_date() -> String {
    use windows::Win32::Globalization::{DATE_LONGDATE, GetDateFormatEx};
    let mut d = [0u16; 128];
    // SAFETY: writes into a local buffer of the given size.
    let n = unsafe { GetDateFormatEx(None, DATE_LONGDATE, None, None, Some(&mut d), None) };
    String::from_utf16_lossy(&d[..(n.max(1) - 1) as usize])
}

/// Today, as (year, month 1-12, day).
pub fn today() -> (i32, u32, u32) {
    // SAFETY: a plain read of the local time.
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    (i32::from(t.wYear), u32::from(t.wMonth), u32::from(t.wDay))
}

/// The first day of the week for this user, 0 for Sunday … 6 for Saturday.
pub fn first_weekday() -> u32 {
    use windows::Win32::Globalization::{GetLocaleInfoEx, LOCALE_IFIRSTDAYOFWEEK};
    let mut b = [0u16; 4];
    // SAFETY: writes into a local buffer of the given size; null means the user's locale.
    let n = unsafe { GetLocaleInfoEx(None, LOCALE_IFIRSTDAYOFWEEK, Some(&mut b)) };
    // Windows counts from Monday (0) to Sunday (6).
    let w = if n > 1 { u32::from(b[0].saturating_sub(u16::from(b'0'))) } else { 6 };
    (w + 1) % 7
}

/// A date in this user's words, with a format such as "MMMM yyyy" or "ddd".
pub fn date_text(y: i32, m: u32, d: u32, format: &str) -> String {
    use windows::Win32::Globalization::{ENUM_DATE_FORMATS_FLAGS, GetDateFormatEx};
    let st = SYSTEMTIME { wYear: y as u16, wMonth: m as u16, wDay: d as u16, wDayOfWeek: crate::panels::weekday(y, m, d) as u16, ..Default::default() };
    let f = windows::core::HSTRING::from(format);
    let mut b = [0u16; 128];
    // SAFETY: writes into a local buffer of the given size.
    let n = unsafe { GetDateFormatEx(None, ENUM_DATE_FORMATS_FLAGS(0), Some(&st), &f, Some(&mut b), None) };
    String::from_utf16_lossy(&b[..(n.max(1) - 1) as usize])
}

// ---------- In Start's place (`startwatch`) ----------

impl App {
    /// Windows' Start menu opened all the same (`startwatch`): the launcher takes its place.
    /// Windows lets nothing come in front of Start while it opens, so Start gets Esc and the
    /// launcher asks for the keyboard until it has it (`start_step`). False when that is not
    /// needed: this press already closed the launcher, and only Start is left to close.
    pub fn start_shown(&mut self) -> bool {
        crate::log("Windows' Start opened: the launcher takes its place");
        let closing = !self.launcher.open && crate::now() - self.launcher.toggled_at < 1000.0;
        self.close_start();
        if !self.launcher.open && !closing {
            self.launcher.toggled_at = crate::now();
            self.open_launcher(None);
        }
        !closing
    }

    /// Esc to Windows' Start, only while it (or another of Windows' own overlays) is in front.
    fn close_start(&self) {
        // SAFETY: reads which window is in front.
        let front = unsafe { GetForegroundWindow() };
        if front != self.launcher.hwnd && shell_overlay(front) {
            send(&[VK_ESCAPE]);
        }
    }

    /// Step `n` (every 40 ms) of putting the launcher in Start's place. True while not done.
    pub fn start_step(&mut self, n: u32, start_up: bool) -> bool {
        if !self.launcher.open || n > 25 {
            return false;
        }
        // SAFETY: reads which window is in front.
        let ours = unsafe { GetForegroundWindow() } == self.launcher.hwnd;
        if ours && !start_up {
            crate::log(&format!("the launcher has Start's place after {n} steps"));
            return false;
        }
        if start_up && n.is_multiple_of(5) {
            self.close_start();
        } else if !ours {
            crate::platform::focus(self.launcher.hwnd);
        }
        true
    }
}
