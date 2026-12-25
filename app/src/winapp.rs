//! Glassbar on Windows: its windows, message loop, routing, timers, single instance, app bars,
//! modes (setup, uninstall, guard, scan, stand-in) and QA messages.

use crate::frame::{draw_all, live_glass, poll_behind};
use crate::input::{self, Step};
use crate::ui::{App, Bar, Launcher, Popup, PopupKind, size};
use crate::{LOG, QA, START, VERSION, apps, controls, gfx, glass, install, log, media, now, os, pad, pins, platform, startmenu, startwatch, status, store, taskbar, tasks, tray, winkey};
use std::cell::{Cell, RefCell};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::HBRUSH;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

pub const MAIN_CLASS: PCWSTR = w!("Glassbar");

// Messages Glassbar posts itself (WM_APP + n).
const WM_REFRESH: u32 = 0x8000 + 20;
const WM_DRAW: u32 = 0x8000 + 21;
const WM_ICONS: u32 = 0x8000 + 22;
const WM_TRAY: u32 = 0x8000 + 23;
pub const WM_SCREENS: u32 = 0x8000 + 24;
const WM_SCANNED: u32 = 0x8000 + 25;
const WM_TASKBAR_SHOWN: u32 = 0x8000 + 26;
const WM_APPBAR: u32 = 0x8000 + 27;
const WM_SECOND: u32 = 0x8000 + 28;
/// Start pressed while a menu was open: the menu, pop-up and dock go away.
const WM_PUT_AWAY: u32 = 0x8000 + 29;
// QA only.
const WM_QA_WIN: u32 = 0x8000 + 60;
const WM_QA_CLICK: u32 = 0x8000 + 61;
const WM_QA_HOVER: u32 = 0x8000 + 62;
const WM_QA_CMD: u32 = 0x8000 + 63;
const WM_QA_DRAG: u32 = 0x8000 + 64;
const WM_QA_POPUP: u32 = 0x8000 + 65;
const WM_QA_STATE: u32 = 0x8000 + 66;
const WM_QA_WHEEL: u32 = 0x8000 + 67;
const WM_QA_ROW: u32 = 0x8000 + 68;
const WM_QA_WINNUM: u32 = 0x8000 + 69;
const WM_QA_DESKTOP: u32 = 0x8000 + 70;
/// QA: a button held down on the first dock (w = 1) or let go (w = 0): the liquid drop
/// squashes.
const WM_QA_POINT: u32 = 0x8000 + 71;
/// Stand-in programs: their tray icon's callback, and "flash now".
const WM_STANDIN_TRAY: u32 = 0x8000 + 80;
const WM_STANDIN_FLASH: u32 = 0x8000 + 81;

const WM_MOUSELEAVE: u32 = 0x02A3;

const T_REFRESH: usize = 1;
const T_STATUS: usize = 2;
const T_HOVER: usize = 3;
const T_LEAVE: usize = 4;
const T_AUTOHIDE: usize = 5;
const T_TRIM: usize = 6;
const T_RAISE: usize = 7;
const T_ANIM: usize = 8;
const T_PANEL: usize = 9;
const T_SLIDE: usize = 10;
const T_BEHIND: usize = 11;
const T_EDGE: usize = 12;
const T_START: usize = 13;

static MAIN: AtomicIsize = AtomicIsize::new(0);
/// The `--guard` process, ended at sign-out so it does not give the taskbar back then.
static GUARD: Mutex<Option<std::process::Child>> = Mutex::new(None);
/// The session is ending and Glassbar starts with Windows: the taskbar stays on auto-hide.
static KEEP_TASKBAR: AtomicBool = AtomicBool::new(false);

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static DRAW_PENDING: Cell<bool> = const { Cell::new(false) };
    static BEHIND_TIMER: Cell<bool> = const { Cell::new(false) };
    static SCANNING: Cell<bool> = const { Cell::new(false) };
    static SCANNED_AT: Cell<f64> = const { Cell::new(-1e9) };
    static SHELLHOOK: Cell<u32> = const { Cell::new(0) };
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
    /// Since when the pointer has rested at the bottom edge under a hidden dock (ms; < 0: not).
    static EDGE_SINCE: Cell<f64> = const { Cell::new(-1.0) };
    /// How often the edge is looked at now (ms).
    static EDGE_EVERY: Cell<u32> = const { Cell::new(0) };
    /// `T_STATUS` runs: a dock is up.
    static STATUS_ON: Cell<bool> = const { Cell::new(false) };
    /// The hook on Explorer showing its taskbar (`watch_taskbar`).
    static SHOW_HOOK: Cell<isize> = const { Cell::new(0) };
    /// Steps taken to put the launcher in Start's place (`T_START`).
    static START_STEP: Cell<u32> = const { Cell::new(0) };
    static START_WATCH: RefCell<Option<startwatch::Watch>> = const { RefCell::new(None) };
    /// Our messages that came while the app was busy, posted again when it is free.
    static HELD: std::cell::RefCell<Vec<(isize, u32, usize, isize)>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub fn post(hwnd: isize, msg: u32, w: usize) {
    if hwnd != 0 {
        // SAFETY: posting to a window; a closed one just drops it.
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as *mut _)), msg, WPARAM(w), LPARAM(0));
        }
    }
}

fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

fn set_timer(hwnd: HWND, id: usize, ms: u32) {
    // SAFETY: a timer on our own window.
    unsafe {
        SetTimer(Some(hwnd), id, ms, None);
    }
}

fn kill_timer(hwnd: HWND, id: usize) {
    // SAFETY: a timer on our own window.
    unsafe {
        let _ = KillTimer(Some(hwnd), id);
    }
}

/// Auto-hide: checks soon whether the docks can go away (a panel or menu closed).
pub fn autohide_soon(main: HWND) {
    set_timer(main, T_AUTOHIDE, 250);
}

/// Auto-hide: steps the docks' slide up or down.
pub fn start_slide_timer(main: HWND) {
    set_timer(main, T_SLIDE, 10);
}

/// While a panel is open: watches for a click anywhere else, which closes it.
pub fn start_panel_timer(main: HWND) {
    set_timer(main, T_PANEL, 40);
}

pub fn start_leave_timer(main: HWND) {
    set_timer(main, T_LEAVE, 120);
}

pub fn trim_soon(main: HWND) {
    set_timer(main, T_TRIM, 4000);
}

/// Reads the Start menu again (in the `--scan` child) when the last read is over ten
/// minutes old.
pub fn refresh_scan(app: &App) {
    if SCANNING.get() || now() - SCANNED_AT.get() < 600_000.0 || (app.qa && std::env::args().any(|a| a == "--no-scan")) {
        return;
    }
    SCANNING.set(true);
    let cache = app.cache.clone();
    let main = app.main.0 as isize;
    let _ = std::thread::Builder::new().name("scan".into()).spawn(move || {
        use std::os::windows::process::CommandExt;
        let exe = std::env::current_exe().unwrap_or_default();
        let _ = std::process::Command::new(exe).arg("--scan").arg(&cache).creation_flags(0x0800_0000).status();
        post(main, WM_SCANNED, 0);
    });
}

fn request_draw(app: &App) {
    let dirty = app.bars.iter().any(|b| b.dirty) || (app.launcher.open && app.launcher.dirty) || (app.popup.kind.is_some() && app.popup.dirty);
    if dirty && !DRAW_PENDING.get() {
        DRAW_PENDING.set(true);
        post(app.main.0 as isize, WM_DRAW, 0);
    }
}

// ---------- Timers of the shared code ----------

/// While a dock with live glass is up: looks for a new picture of what is behind it.
pub fn start_behind_timer(main: HWND) {
    if !BEHIND_TIMER.get() {
        BEHIND_TIMER.set(true);
        set_timer(main, T_BEHIND, 66);
    }
}

/// Something on a dock still moves: draws again in 15 ms.
pub fn start_anim_timer(main: HWND) {
    set_timer(main, T_ANIM, 15);
}

/// The pointer rests on a dock button: its pop-up shows after 400 ms.
pub fn start_hover_timer(main: HWND) {
    set_timer(main, T_HOVER, 400);
}

pub fn stop_hover_timer(main: HWND) {
    kill_timer(main, T_HOVER);
}

// ---------- Windows ----------

struct Classes {
    main: PCWSTR,
    bar: PCWSTR,
    launcher: PCWSTR,
    popup: PCWSTR,
    edge: PCWSTR,
    tray: PCWSTR,
}

fn classes(qa: bool) -> Classes {
    if qa {
        Classes { main: w!("GlassbarQA"), bar: w!("GlassbarBarQA"), launcher: w!("GlassbarLauncherQA"), popup: w!("GlassbarPopupQA"), edge: w!("GlassbarEdgeQA"), tray: w!("GlassbarQATray") }
    } else {
        Classes { main: MAIN_CLASS, bar: w!("GlassbarBar"), launcher: w!("GlassbarLauncher"), popup: w!("GlassbarPopup"), edge: w!("GlassbarEdge"), tray: w!("Shell_TrayWnd") }
    }
}

fn register(class: PCWSTR, proc_: WNDPROC, dbl: bool) {
    // SAFETY: registers a window class with a static name and our procedure.
    unsafe {
        let inst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: if dbl { CS_DBLCLKS } else { WNDCLASS_STYLES(0) },
            lpfnWndProc: proc_,
            hInstance: inst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH::default(),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    }
}

fn create(class: PCWSTR, ex: WINDOW_EX_STYLE, title: PCWSTR) -> HWND {
    // SAFETY: creates a top-level window of a class registered above.
    unsafe {
        let inst = GetModuleHandleW(None).unwrap_or_default();
        CreateWindowExW(ex, class, title, WS_POPUP, 0, 0, 1, 1, None, None, Some(inst.into()), None).unwrap_or_default()
    }
}

fn glass_ex(activate: bool) -> WINDOW_EX_STYLE {
    WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP | if activate { WINDOW_EX_STYLE(0) } else { WS_EX_NOACTIVATE }
}

/// The docks: one per screen (or the main one only), with their app bar space and, for
/// auto-hide, the strip along the bottom edge that brings them out.
fn make_bars(app: &mut App) {
    for b in app.bars.drain(..) {
        if b.appbar {
            appbar(b.hwnd, None);
        }
        // SAFETY: destroys our own windows.
        unsafe {
            let _ = DestroyWindow(b.hwnd);
            if let Some(e) = b.edge {
                let _ = DestroyWindow(e);
            }
        }
    }
    let c = classes(app.qa);
    let auto = app.store.flag("autoHide") && !app.qa;
    let mut screens = glass::screens();
    if app.qa || !app.store.flag("allDisplays") {
        screens.truncate(1);
    }
    for screen in screens {
        let hwnd = create(c.bar, glass_ex(false), w!("Glassbar"));
        // The dock draws its own glass (`liquid`): no system blur, no DWM corners or border.
        glass::plain(hwnd);
        let reserve = ((size::BAR_H + 2.0 * size::GAP) * screen.scale) as i32;
        let room = (size::ROOM * screen.scale) as i32;
        let a = screen.area;
        // The strip that brings a hidden dock out (auto-hide, or stepped aside for a maximized
        // window); shown only while the dock is down.
        let edge = {
            let e = create(c.edge, WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_LAYERED, w!(""));
            // SAFETY: our own layered window: almost transparent, but still under the pointer.
            unsafe {
                let _ = SetLayeredWindowAttributes(e, COLORREF(0), 1, LWA_ALPHA);
                let _ = SetWindowPos(e, Some(HWND_TOPMOST), a.left, a.bottom - 2, a.right - a.left, 2, SWP_NOACTIVATE);
            }
            Some(e)
        };
        let appbar_on = !app.qa && !auto;
        if appbar_on {
            appbar(hwnd, Some(RECT { left: a.left, top: a.bottom - reserve, right: a.right, bottom: a.bottom }));
        }
        app.bars.push(Bar { hwnd, surface: None, screen, x: 0, y: 0, w: 0, h: 0, hits: Vec::new(), appbar: appbar_on, covered: false, out: false, maxed: false, edge, dirty: true, backdrop: None, glass_at: (0, 0, 0, 0), shown: if auto { 0.0 } else { 1.0 }, slide_y: 0, slid_at: 0.0, behind: None, behind_tried: -1e9, maps_for: None, rest_maps: None, glass_seen: false, room, pointer: None, warp_at: (0.0, 0.0), warp_v: (0.0, 0.0), swell: 0.0, swell_v: 0.0, weight_on: 0.0, weight_t: 0.0 });
        // The dock is left out of screen captures, its own included: its glass shows what is
        // behind it, not itself. (So screenshots don't show the dock either.)
        if live_glass(app.qa) {
            // SAFETY: a display setting on our own window.
            unsafe {
                let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
            }
        }
    }
    watch_zoom(!(app.store.flag("autoHide") && !app.qa));
    app.check_covered();
    watch_edge(app.main, app.any_hides());
}

/// Watches the bottom edge (`edge_poll`) while a dock hides, and only then.
pub fn watch_edge(main: HWND, on: bool) {
    if on {
        set_timer(main, T_EDGE, 50);
        EDGE_EVERY.set(50);
    } else {
        kill_timer(main, T_EDGE);
    }
}

/// Reads the network, volume, battery and clock every two seconds while a dock is up, and not
/// while all are hidden. True when that starts now: they may be out of date.
pub fn watch_status(main: HWND) -> bool {
    if STATUS_ON.replace(true) {
        return false;
    }
    set_timer(main, T_STATUS, 2000);
    true
}

/// Keeps a dock's strip free of maximized windows (`on`), or gives it to them.
pub fn reserve(hwnd: HWND, screen: &glass::Screen, on: bool) {
    if on {
        let a = screen.area;
        let reserve = ((size::BAR_H + 2.0 * size::GAP) * screen.scale) as i32;
        appbar(hwnd, Some(RECT { left: a.left, top: a.bottom - reserve, right: a.right, bottom: a.bottom }));
    } else {
        appbar(hwnd, None);
    }
}

/// Auto-hide: the pointer resting at the bottom edge under a hidden dock for 150 ms brings it out.
/// The strip along the edge does it at once, but another program's topmost window can end up above
/// the strip (Sofa and games re-assert topmost when they come forward): looking at the pointer
/// itself works whatever is stacked there. Twenty quick looks a second while the pointer is in the
/// lower quarter of a screen, five while it is anywhere else; no drawing.
fn edge_poll(app: &mut App) {
    let mut p = POINT::default();
    // SAFETY: reads the pointer position into a local.
    if unsafe { GetCursorPos(&mut p) }.is_err() {
        return;
    }
    let near = app.bars.iter().any(|b| {
        let a = b.screen.area;
        p.x >= a.left && p.x < a.right && p.y < a.bottom && p.y >= a.bottom - (a.bottom - a.top) / 4
    });
    let every = if near { 50 } else { 200 };
    if EDGE_EVERY.replace(every) != every {
        set_timer(app.main, T_EDGE, every);
    }
    let under = app.bars.iter().position(|b| {
        let a = b.screen.area;
        let (x0, x1) = if b.w > 0 { (b.x, b.x + b.w) } else { (a.left + (a.right - a.left) / 3, a.right - (a.right - a.left) / 3) };
        !b.out && b.shown <= 0.0 && p.y >= a.bottom - 1 && p.y < a.bottom && p.x >= x0 && p.x < x1
    });
    let Some(i) = under else {
        EDGE_SINCE.set(-1.0);
        return;
    };
    let t = now();
    if EDGE_SINCE.get() < 0.0 {
        EDGE_SINCE.set(t);
    } else if t - EDGE_SINCE.get() >= 150.0 {
        EDGE_SINCE.set(-1.0);
        app.check_covered();
        app.bring_out(i);
        set_timer(app.main, T_AUTOHIDE, 250);
    }
}

/// Registers a dock as an app bar keeping `rc` (the bottom strip) free of maximized windows,
/// or removes it (`None`).
fn appbar(hwnd: HWND, rc: Option<RECT>) {
    let mut d = APPBARDATA { cbSize: std::mem::size_of::<APPBARDATA>() as u32, hWnd: hwnd, uCallbackMessage: WM_APPBAR, uEdge: ABE_BOTTOM, ..Default::default() };
    // SAFETY: a struct of the size it is given, for our own window.
    unsafe {
        match rc {
            None => {
                SHAppBarMessage(ABM_REMOVE, &mut d);
            }
            Some(rc) => {
                let new = SHAppBarMessage(ABM_NEW, &mut d);
                let h = rc.bottom - rc.top;
                d.rc = rc;
                let q = SHAppBarMessage(ABM_QUERYPOS, &mut d);
                let asked = (d.rc.top, d.rc.bottom);
                d.rc.top = d.rc.bottom - h;
                let s = SHAppBarMessage(ABM_SETPOS, &mut d);
                log(&format!("appbar new {new} query {q} {asked:?} set {s} -> {}..{}", d.rc.top, d.rc.bottom));
            }
        }
    }
}

// ---------- Window procedure ----------

#[derive(Clone, Copy, PartialEq)]
enum Role {
    Main,
    Bar(usize),
    Launcher,
    Popup,
    Edge(usize),
}

fn role(app: &App, hwnd: HWND) -> Option<Role> {
    if hwnd == app.main {
        return Some(Role::Main);
    }
    if hwnd == app.launcher.hwnd {
        return Some(Role::Launcher);
    }
    if hwnd == app.popup.hwnd {
        return Some(Role::Popup);
    }
    if let Some(i) = app.bars.iter().position(|b| b.hwnd == hwnd) {
        return Some(Role::Bar(i));
    }
    app.bars.iter().position(|b| b.edge == Some(hwnd)).map(Role::Edge)
}

fn xy(l: LPARAM) -> (i32, i32) {
    ((l.0 & 0xffff) as i16 as i32, ((l.0 >> 16) & 0xffff) as i16 as i32)
}

fn keys_held() -> (bool, bool) {
    // SAFETY: plain reads of key state.
    unsafe { (GetKeyState(VK_SHIFT.0 as i32) < 0, GetKeyState(VK_CONTROL.0 as i32) < 0) }
}

fn track_leave(hwnd: HWND) {
    let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
    // SAFETY: a struct of the size it is given, for our own window.
    unsafe {
        let _ = TrackMouseEvent(&mut t);
    }
}

fn handle(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
    let shellhook = SHELLHOOK.get();
    let created = TASKBAR_CREATED.get();
    let r = with_app(|app| {
        let r = match role(app, hwnd)? {
            Role::Main => main_message(app, msg, w, l, shellhook, created),
            Role::Bar(i) => bar_message(app, i, hwnd, msg, w, l),
            Role::Launcher => launcher_message(app, msg, w, l),
            Role::Popup => popup_message(app, hwnd, msg, w, l),
            Role::Edge(i) => {
                if msg == WM_MOUSEMOVE {
                    // Not over a game or anything else full screen (looked at now: the edge may
                    // still be up from before it took the screen).
                    app.check_covered();
                    app.bring_out(i);
                    set_timer(app.main, T_AUTOHIDE, 250);
                }
                None
            }
        };
        if app.quit {
            // SAFETY: ends the message loop.
            unsafe { PostQuitMessage(0) };
        }
        request_draw(app);
        r
    });
    // Done, and not inside another action: messages held meanwhile go out now.
    if r.is_some() {
        for (h, m, hw, hl) in HELD.with(|h| std::mem::take(&mut *h.borrow_mut())) {
            // SAFETY: posting to our own window.
            unsafe {
                let _ = PostMessageW(Some(HWND(h as *mut _)), m, WPARAM(hw), LPARAM(hl));
            }
        }
    }
    r.flatten()
}

fn main_message(app: &mut App, msg: u32, w: WPARAM, l: LPARAM, shellhook: u32, created: u32) -> Option<LRESULT> {
    if msg == shellhook && shellhook != 0 {
        match w.0 as u32 {
            0x8006 => {
                app.tracker.flash(l.0);
                app.dirty_bars();
            }
            // Created, destroyed, activated, title changed, ...: read the windows again soon.
            _ => set_timer(app.main, T_REFRESH, 30),
        }
        return Some(LRESULT(0));
    }
    if msg == created && created != 0 {
        // Explorer started again (or a program said so): take the tray back if it is a new
        // Explorer, and hide its taskbar again.
        if !app.qa && tray::explorer_tray() != 0 {
            let before = EXPLORER.with(Cell::get);
            let now_tray = tray::explorer_tray();
            if now_tray != before {
                EXPLORER.with(|c| c.set(now_tray));
                log("explorer restarted");
                taskbar::hide(&app.data);
                // Both watches belonged to the Explorer that is gone.
                watch_taskbar();
                watch_start(app.main);
                hide_taskbar_later(app.main.0 as isize);
                tray::explorer_restarted();
                tray::announce();
                make_bars(app);
            }
        }
        return Some(LRESULT(0));
    }
    // QA messages drive only a QA run: any program on the desktop can post to our window.
    if !app.qa && (WM_QA_WIN..=WM_QA_POINT).contains(&msg) {
        return Some(LRESULT(0));
    }
    match msg {
        WM_TIMER => {
            match w.0 {
                T_REFRESH => {
                    kill_timer(app.main, T_REFRESH);
                    app.windows_changed();
                }
                T_STATUS => {
                    // Every dock away: nobody sees the clock or the icons.
                    if app.bars.iter().all(|b| b.shown <= 0.0) {
                        kill_timer(app.main, T_STATUS);
                        STATUS_ON.set(false);
                    } else {
                        app.status_tick();
                    }
                }
                T_HOVER => {
                    kill_timer(app.main, T_HOVER);
                    if let Some((bar, spot)) = app.hover {
                        app.hover_popup(bar, spot);
                    }
                }
                T_PANEL => {
                    app.sound_tick();
                    if !app.popup.kind.as_ref().is_some_and(PopupKind::sticky) {
                        kill_timer(app.main, T_PANEL);
                        PANEL_DOWN.set(true);
                    } else if !app.qa {
                        // A press anywhere but the panel (or the dock, whose own click handles
                        // it) closes the panel.
                        // SAFETY: reads the buttons' and the pointer's state.
                        let (down, p) = unsafe {
                            let down = GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0 || GetAsyncKeyState(VK_RBUTTON.0 as i32) < 0;
                            let mut p = POINT::default();
                            let _ = GetCursorPos(&mut p);
                            (down, p)
                        };
                        let inside = |x: i32, y: i32, w: i32, h: i32| p.x >= x && p.x < x + w && p.y >= y && p.y < y + h;
                        let on_panel = inside(app.popup.x, app.popup.y, app.popup.w, app.popup.h);
                        let on_dock = app.bars.iter().any(|b| inside(b.x, b.y, b.w, b.h));
                        if down && !PANEL_DOWN.get() && !on_panel && !on_dock {
                            app.hide_popup();
                        }
                        PANEL_DOWN.set(down);
                    }
                }
                T_LEAVE => {
                    // No pop-up, or a panel (which stays until clicked off): nothing to watch.
                    if app.popup.kind.as_ref().is_none_or(PopupKind::sticky) {
                        kill_timer(app.main, T_LEAVE);
                    } else if !app.qa && app.pointer_left() {
                        app.hide_popup();
                        kill_timer(app.main, T_LEAVE);
                    }
                }
                T_AUTOHIDE => {
                    if !app.put_away_check() {
                        kill_timer(app.main, T_AUTOHIDE);
                    }
                }
                T_TRIM => {
                    kill_timer(app.main, T_TRIM);
                    if !app.launcher.open {
                        // Every dock away (auto-hide, or covered): the graphics memory goes too.
                        if app.popup.kind.is_none() && app.bars.iter().all(|b| b.shown <= 0.0 || b.covered) {
                            app.gfx.release_glass();
                        }
                        platform::trim_working_set();
                    }
                }
                T_RAISE => tray::raise(),
                T_SLIDE => {
                    if !app.slide_step() {
                        kill_timer(app.main, T_SLIDE);
                    }
                }
                T_EDGE => edge_poll(app),
                T_START => {
                    let n = START_STEP.get() + 1;
                    START_STEP.set(n);
                    let up = START_WATCH.with_borrow(|w| w.as_ref().is_some_and(startwatch::Watch::shown));
                    if !app.start_step(n, up) {
                        kill_timer(app.main, T_START);
                    }
                }
                T_BEHIND => {
                    if !poll_behind(app) {
                        kill_timer(app.main, T_BEHIND);
                        BEHIND_TIMER.set(false);
                    }
                }
                T_ANIM => {
                    kill_timer(app.main, T_ANIM);
                    app.dirty_bars();
                }
                _ => {}
            }
            Some(LRESULT(0))
        }
        WM_REFRESH => {
            set_timer(app.main, T_REFRESH, 30);
            Some(LRESULT(0))
        }
        WM_DRAW => {
            DRAW_PENDING.set(false);
            draw_all(app);
            Some(LRESULT(0))
        }
        gfx::WM_IMAGE => {
            if app.gfx.take_decoded() {
                app.dirty_bars();
                app.launcher.dirty = true;
                app.popup.dirty = true;
            }
            Some(LRESULT(0))
        }
        WM_ICONS => {
            app.icons_ready();
            Some(LRESULT(0))
        }
        media::WM_MEDIA => {
            app.media_changed();
            Some(LRESULT(0))
        }
        controls::WM_CONTROLS => {
            app.controls_changed();
            Some(LRESULT(0))
        }
        WM_TRAY => {
            app.tray_changed();
            Some(LRESULT(0))
        }
        WM_SCREENS => {
            make_bars(app);
            Some(LRESULT(0))
        }
        WM_DISPLAYCHANGE => {
            post(app.main.0 as isize, WM_SCREENS, 0);
            Some(LRESULT(0))
        }
        WM_SETTINGCHANGE => {
            // A new wallpaper (SPI_SETDESKWALLPAPER): the docks' glass is made from it.
            if w.0 == 0x14 {
                for b in &mut app.bars {
                    b.backdrop = None;
                }
                app.dirty_bars();
            }
            // The screens' layout or scale changed (not just the work area, which our own app
            // bars change).
            let now: Vec<(isize, RECT, u32)> = glass::screens().iter().map(|s| (s.handle, s.area, (s.scale * 100.0) as u32)).collect();
            let had: Vec<(isize, RECT, u32)> = app.bars.iter().map(|b| (b.screen.handle, b.screen.area, (b.screen.scale * 100.0) as u32)).collect();
            let wanted = if app.qa || !app.store.flag("allDisplays") { now.into_iter().take(1).collect::<Vec<_>>() } else { now };
            if wanted != had {
                post(app.main.0 as isize, WM_SCREENS, 0);
            }
            app.status_tick();
            None
        }
        WM_SCANNED => {
            SCANNING.set(false);
            SCANNED_AT.set(now());
            app.entries = apps::load_entries(&app.cache);
            if app.qa {
                app.entries = apps::only_built_in(std::mem::take(&mut app.entries));
            }
            log(&format!("start menu: {} apps", app.entries.len()));
            app.rebuild();
            app.dirty_bars();
            if app.launcher.open {
                app.search();
            }
            Some(LRESULT(0))
        }
        WM_TASKBAR_SHOWN => {
            if !app.qa {
                taskbar::hide_again();
            }
            Some(LRESULT(0))
        }
        winkey::WM_WINKEY | WM_QA_WIN | WM_SECOND => {
            app.toggle_launcher(None);
                Some(LRESULT(0))
        }
        startwatch::WM_START_SHOWN => {
            winkey::rearm();
            if app.start_shown() {
                START_STEP.set(0);
                set_timer(app.main, T_START, 40);
            }
            Some(LRESULT(0))
        }
        pad::WM_PAD => {
            app.pad_button(w.0 as u32);
            Some(LRESULT(0))
        }
        WM_PUT_AWAY => {
            app.put_everything_away();
            Some(LRESULT(0))
        }
        winkey::WM_WINNUM | WM_QA_WINNUM => {
            let n = w.0.saturating_sub(1);
            if n < app.items.len() {
                app.hide_popup();
                if app.launcher.open {
                    app.close_launcher();
                }
                app.activate_item(n);
            }
                Some(LRESULT(0))
        }
        WM_POWERBROADCAST => {
            app.status_tick();
            // Back from sleep (PBT_APMRESUMESUSPEND, PBT_APMRESUMEAUTOMATIC): screens may have
            // come back in another order or size, and the edge strips lost their place on top.
            if matches!(w.0, 0x7 | 0x12) {
                post(app.main.0 as isize, WM_SCREENS, 0);
            }
            None
        }
        WM_CLOSE | WM_ENDSESSION => {
            // Signing out or shutting down: when Glassbar starts again at sign-in, leave the
            // taskbar on auto-hide (`taskbar.txt` keeps the setting from before), so Windows
            // does not show it for a moment before Glassbar hides it again.
            if msg == WM_ENDSESSION && w.0 != 0 && !app.qa && install::autostart() {
                KEEP_TASKBAR.store(true, Ordering::SeqCst);
                if let Some(mut g) = GUARD.lock().ok().and_then(|mut g| g.take()) {
                    let _ = g.kill();
                }
                log("session ending: the taskbar stays hidden");
            }
            app.quit = true;
            Some(LRESULT(0))
        }
        // QA: what a person would do, by message.
        WM_QA_CLICK..=WM_QA_POINT => {
            let step = match msg {
                WM_QA_CLICK => Step::Click,
                WM_QA_POINT => Step::Point,
                WM_QA_HOVER => Step::Hover,
                WM_QA_CMD => Step::Command,
                WM_QA_DRAG => Step::Drag,
                WM_QA_POPUP => Step::Popup,
                WM_QA_WHEEL => Step::Wheel,
                WM_QA_ROW => Step::Row,
                WM_QA_DESKTOP => Step::Desktop,
                WM_QA_STATE => Step::State,
                _ => return None,
            };
            input::qa_step(app, step, w.0, l.0);
            Some(LRESULT(0))
        }
        _ => None,
    }
}

thread_local! {
    static EXPLORER: Cell<isize> = const { Cell::new(0) };
    /// A mouse button was down at the panel timer's last look (a press counts once).
    static PANEL_DOWN: Cell<bool> = const { Cell::new(true) };
}

fn bar_message(app: &mut App, i: usize, hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
    let (x, y) = xy(l);
    match msg {
        WM_MOUSEMOVE => {
            track_leave(hwnd);
            input::bar_move(app, i, x, y);
            Some(LRESULT(0))
        }
        WM_MOUSELEAVE => {
            input::bar_leave(app, i);
            Some(LRESULT(0))
        }
        WM_LBUTTONDOWN => {
            if input::bar_press(app, i, x, y) {
                // SAFETY: captures the pointer for our own window until the button is let go.
                unsafe { SetCapture(hwnd) };
            }
            Some(LRESULT(0))
        }
        WM_LBUTTONUP => {
            // SAFETY: lets go of the capture taken on the press.
            unsafe {
                let _ = ReleaseCapture();
            }
            let (shift, ctrl) = keys_held();
            input::bar_release(app, i, x, y, shift, ctrl);
            Some(LRESULT(0))
        }
        WM_LBUTTONDBLCLK => {
            if !input::bar_double(app, i, x, y) {
                return bar_message(app, i, hwnd, WM_LBUTTONDOWN, w, l);
            }
            Some(LRESULT(0))
        }
        WM_RBUTTONUP => {
            input::bar_right(app, i, x, y);
            Some(LRESULT(0))
        }
        WM_MBUTTONUP => {
            input::bar_middle(app, i, x, y);
            Some(LRESULT(0))
        }
        WM_MOUSEWHEEL => {
            let mut p = POINT { x, y };
            // SAFETY: converts a point for our own window.
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut p);
            }
            input::bar_wheel(app, i, p.x, p.y, ((w.0 >> 16) & 0xffff) as i16 as i32);
            Some(LRESULT(0))
        }
        WM_APPBAR => {
            match w.0 as u32 {
                ABN_POSCHANGED if !app.bars[i].maxed => {
                    let a = app.bars[i].screen.area;
                    let reserve = ((size::BAR_H + 2.0 * size::GAP) * app.scale(i)) as i32;
                    appbar(hwnd, Some(RECT { left: a.left, top: a.bottom - reserve, right: a.right, bottom: a.bottom }));
                }
                ABN_FULLSCREENAPP => app.check_covered(),
                _ => {}
            }
            Some(LRESULT(0))
        }
        WM_MOUSEACTIVATE => Some(LRESULT(MA_NOACTIVATE as isize)),
        _ => None,
    }
}

fn launcher_message(app: &mut App, msg: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
    let (x, y) = xy(l);
    match msg {
        WM_CHAR => {
            if let Some(c) = char::from_u32(w.0 as u32) {
                input::launcher_char(app, c);
            }
            Some(LRESULT(0))
        }
        WM_KEYDOWN => {
            let (_, ctrl) = keys_held();
            app.launcher_key(w.0 as u16, ctrl).then_some(LRESULT(0))
        }
        WM_MOUSEMOVE => {
            input::launcher_move(app, x, y);
            None
        }
        WM_LBUTTONUP => {
            input::launcher_release(app, x, y);
            Some(LRESULT(0))
        }
        WM_RBUTTONUP => {
            input::launcher_right(app, x, y);
            Some(LRESULT(0))
        }
        WM_MOUSEWHEEL => {
            app.scroll_launcher(((w.0 >> 16) & 0xffff) as i16 as f32);
            Some(LRESULT(0))
        }
        WM_ACTIVATE => {
            // Clicking anywhere else closes the launcher, as Start does. A QA run is driven by
            // messages while other windows are in front: it closes only when told.
            if (w.0 & 0xffff) as u32 == WA_INACTIVE && !app.qa && app.launcher.open && app.menu_on.is_none() && now() - app.launcher.opened_at > 150.0 {
                app.close_launcher();
            }
            None
        }
        _ => None,
    }
}

fn popup_message(app: &mut App, hwnd: HWND, msg: u32, _w: WPARAM, l: LPARAM) -> Option<LRESULT> {
    let (x, y) = xy(l);
    match msg {
        WM_MOUSEMOVE => {
            track_leave(hwnd);
            input::popup_move(app, x, y);
            Some(LRESULT(0))
        }
        WM_LBUTTONDOWN => {
            if input::popup_press(app, x, y) {
                // SAFETY: captures the pointer for our own window while the slider is dragged.
                unsafe { SetCapture(hwnd) };
            }
            Some(LRESULT(0))
        }
        WM_LBUTTONUP => {
            if app.popup.slide.is_some() {
                // SAFETY: lets go of the capture taken on the press.
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            input::popup_release(app, x, y);
            Some(LRESULT(0))
        }
        WM_RBUTTONUP => {
            input::popup_right(app, x, y);
            Some(LRESULT(0))
        }
        WM_MOUSEACTIVATE => Some(LRESULT(MA_NOACTIVATE as isize)),
        _ => None,
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_GETMINMAXINFO {
        // Our windows take the sizes they are given: without this Windows keeps each at least its
        // minimum tracking size (160 x 28), which made the 2-pixel strip at the bottom edge 28
        // tall and moved it off the edge (the dock stopped coming out). Answered here, not
        // through the app: it arrives inside SetWindowPos, while the app is busy.
        // SAFETY: for WM_GETMINMAXINFO, lparam points to a MINMAXINFO.
        let mm = unsafe { &mut *(l.0 as *mut MINMAXINFO) };
        mm.ptMinTrackSize = POINT { x: 1, y: 1 };
        return LRESULT(0);
    }
    if msg == WM_PAINT {
        // Nothing to paint through GDI (frames come from Direct2D), but the paint must be taken:
        // BeginPaint and EndPaint clear what asked for it. (ValidateRect alone left the hidden
        // edge strip asking again and again, and each ask redrew everything: the stream of paints
        // and draws starved the timers, the edge poll among them, so the dock stopped coming out.)
        let mut ps = windows::Win32::Graphics::Gdi::PAINTSTRUCT::default();
        // SAFETY: a paint cycle on our own window.
        unsafe {
            windows::Win32::Graphics::Gdi::BeginPaint(hwnd, &mut ps);
            let _ = windows::Win32::Graphics::Gdi::EndPaint(hwnd, &ps);
        }
        // Only the windows that draw are drawn again (not the main window or the edge strips).
        with_app(|app| {
            match role(app, hwnd) {
                Some(Role::Bar(i)) => app.bars[i].dirty = true,
                Some(Role::Launcher) => app.launcher.dirty = true,
                Some(Role::Popup) => app.popup.dirty = true,
                _ => return,
            }
            request_draw(app);
        });
        return LRESULT(0);
    }
    if let Some(r) = handle(hwnd, msg, w, l) {
        return r;
    }
    // Messages that came while Glassbar was busy (a call inside an action pumps messages, such
    // as a menu waiting for a pick): ours are held and posted once the action is done (posting
    // them again at once would go round the inner loop at full speed until it ends), everything
    // else gets the default.
    if (0x8000..0xC000).contains(&msg) && APP.with(|a| a.try_borrow_mut().is_err()) {
        HELD.with(|h| h.borrow_mut().push((hwnd.0 as isize, msg, w.0, l.0)));
        return LRESULT(0);
    }
    // SAFETY: default handling for our own window.
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

/// Explorer applies the auto-hide change a moment after `taskbar::hide`, and a guard that is
/// still giving the taskbar back (a restart) can show it too, before our event hook is in
/// place: look again after 0.3, 1 and 3 s (`WM_TASKBAR_SHOWN` hides only what is visible).
fn hide_taskbar_later(main: isize) {
    std::thread::spawn(move || {
        for ms in [300, 700, 2000] {
            std::thread::sleep(std::time::Duration::from_millis(ms));
            post(main, WM_TASKBAR_SHOWN, 0);
        }
    });
}

// ---------- Windows events ----------

unsafe extern "system" fn win_event(_h: HWINEVENTHOOK, event: u32, hwnd: HWND, id_object: i32, id_child: i32, _thread: u32, _time: u32) {
    if id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 || hwnd.is_invalid() {
        return;
    }
    let main = MAIN.load(Ordering::SeqCst);
    if event == EVENT_OBJECT_LOCATIONCHANGE {
        // Only the window in front being maximized or restored matters (`watch_zoom`).
        // SAFETY: reads which window is in front and its state.
        let (front, zoomed) = unsafe { (GetForegroundWindow() == hwnd, IsZoomed(hwnd).as_bool()) };
        if front && ZOOMED.swap(zoomed, Ordering::Relaxed) != zoomed {
            post(main, WM_REFRESH, 0);
        }
        return;
    }
    if event == EVENT_OBJECT_SHOW {
        let class = tasks::class_of(hwnd);
        if class == "Shell_TrayWnd" || class == "Shell_SecondaryTrayWnd" {
            post(main, WM_TASKBAR_SHOWN, 0);
        }
        return;
    }
    post(main, WM_REFRESH, 0);
}

/// The window in front was maximized when last seen (`watch_zoom`).
static ZOOMED: AtomicBool = AtomicBool::new(false);
/// The hook on windows moving, while the dock is always shown.
static ZOOM_HOOK: AtomicIsize = AtomicIsize::new(0);

/// With the dock always shown, watches for the window in front being maximized or restored
/// (the dock steps aside for it). Windows moving is a busy event: watched only then.
fn watch_zoom(on: bool) {
    let hook = ZOOM_HOOK.load(Ordering::Relaxed);
    // SAFETY: an out-of-context hook calling a static function on this thread's message loop,
    // removed with the handle it gave.
    unsafe {
        if on && hook == 0 {
            let h = SetWinEventHook(EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE, None, Some(win_event), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
            ZOOM_HOOK.store(h.0 as isize, Ordering::Relaxed);
        } else if !on && hook != 0 {
            let _ = UnhookWinEvent(HWINEVENTHOOK(hook as *mut _));
            ZOOM_HOOK.store(0, Ordering::Relaxed);
        }
    }
}

fn hook_events(qa: bool) {
    // SAFETY: out-of-context hooks calling a static function on this thread's message loop.
    unsafe {
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(win_event), 0, 0, flags);
        SetWinEventHook(EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND, None, Some(win_event), 0, 0, flags);
        SetWinEventHook(EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED, None, Some(win_event), 0, 0, flags);
    }
    if !qa {
        watch_taskbar();
    }
}

/// Watches for Explorer showing its taskbar again: only Explorer's own windows. Called again when
/// Explorer restarts, for the new one.
fn watch_taskbar() {
    // SAFETY: an out-of-context hook calling a static function on this thread's message loop,
    // removed with the handle it gave.
    unsafe {
        let old = SHOW_HOOK.replace(0);
        if old != 0 {
            let _ = UnhookWinEvent(HWINEVENTHOOK(old as *mut _));
        }
        let tray = tray::explorer_tray();
        if tray != 0 {
            let mut pid = 0u32;
            GetWindowThreadProcessId(HWND(tray as *mut _), Some(&mut pid));
            let h = SetWinEventHook(EVENT_OBJECT_SHOW, EVENT_OBJECT_SHOW, None, Some(win_event), pid, 0, WINEVENT_OUTOFCONTEXT);
            SHOW_HOOK.set(h.0 as isize);
        }
    }
}

/// Watches for Windows' Start menu opening (`startwatch`).
fn watch_start(main: HWND) {
    let watch = startwatch::Watch::new(main.0 as isize);
    if let Err(e) = &watch {
        log(&format!("startwatch: {e}"));
    }
    START_WATCH.set(watch.ok());
}

// ---------- Modes ----------

/// `--standin <name> [--aumid <id>] [--tray]`: a made-up program for QA runs. Its window is of
/// class `GlassbarStandin` (the only windows a QA dock lists), it can carry an app ID, add a
/// tray icon to the QA tray host, and flash when told. What reaches it is written to
/// `%TEMP%\glassbar-qa\standin-<name>.log`.
fn standin(args: &[String]) {
    let arg = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1)).cloned();
    let name = arg("--standin").unwrap_or_else(|| "Stand-in".into());
    let log_file = std::env::temp_dir().join("glassbar-qa").join(format!("standin-{name}.log"));
    let _ = std::fs::write(&log_file, "");
    STANDIN_LOG.with(|l| *l.borrow_mut() = Some(log_file));
    register(w!("GlassbarStandin"), Some(standin_proc), false);
    let title = HSTRING::from(name.as_str());
    let at = (args.iter().position(|a| a == "--standin").unwrap_or(0) as i32) * 7 + (name.len() as i32 * 37) % 200;
    // SAFETY: a normal top-level window of our class; a message loop until it is closed.
    unsafe {
        let inst = GetModuleHandleW(None).unwrap_or_default();
        let Ok(hwnd) = CreateWindowExW(WINDOW_EX_STYLE(0), w!("GlassbarStandin"), &title, WS_OVERLAPPEDWINDOW, 40 + at, 40 + at, 420, 260, None, None, Some(inst.into()), None) else { return };
        if let Some(id) = arg("--aumid") {
            set_window_app_id(hwnd, &id);
        }
        // `--icon <file>`: the window's icon, taken from a real program (the README pictures).
        if let Some(file) = arg("--icon") {
            let mut path = [0u16; 260];
            for (d, s) in path.iter_mut().zip(file.encode_utf16().take(259)) {
                *d = s;
            }
            let mut icons = [HICON::default(); 1];
            if PrivateExtractIconsW(&path, 0, 256, 256, Some(&mut icons), None, 0) == 1 && !icons[0].is_invalid() {
                SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_BIG as usize)), Some(LPARAM(icons[0].0 as isize)));
                SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_SMALL as usize)), Some(LPARAM(icons[0].0 as isize)));
            }
        }
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        if args.iter().any(|a| a == "--tray") {
            let icon = LoadIconW(None, IDI_INFORMATION).unwrap_or_default();
            if let Ok(host) = FindWindowW(w!("GlassbarQATray"), None) {
                let data = tray::build(tray::NIM_ADD, hwnd.0 as usize as u32, 1, WM_STANDIN_TRAY, icon.0 as usize as u32, &format!("{name} tray"));
                standin_log(&format!("tray added {}", tray::send_to(host.0 as isize, &data)));
            }
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

thread_local! {
    static STANDIN_LOG: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

fn standin_log(line: &str) {
    STANDIN_LOG.with(|l| {
        if let Some(p) = l.borrow().as_ref()
            && let Ok(mut f) = std::fs::OpenOptions::new().append(true).create(true).open(p)
        {
            let _ = writeln!(f, "{line}");
        }
    });
}

extern "system" fn standin_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_STANDIN_TRAY => {
            standin_log(&format!("tray message {:#x}", l.0 & 0xffff));
            LRESULT(0)
        }
        WM_STANDIN_FLASH => {
            let f = FLASHWINFO { cbSize: std::mem::size_of::<FLASHWINFO>() as u32, hwnd, dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG, uCount: 0, dwTimeout: 0 };
            // SAFETY: flashes our own window.
            unsafe {
                let _ = FlashWindowEx(&f);
            }
            standin_log("flash");
            LRESULT(0)
        }
        WM_CLOSE => {
            standin_log("close");
            // SAFETY: our own window.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            // SAFETY: ends the stand-in's loop.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (w.0 & 0xffff) as u32 != WA_INACTIVE {
                standin_log("activated");
            }
            // SAFETY: default handling.
            unsafe { DefWindowProcW(hwnd, msg, w, l) }
        }
        WM_SIZE => {
            if w.0 as u32 == SIZE_MINIMIZED {
                standin_log("minimized");
            }
            // SAFETY: default handling.
            unsafe { DefWindowProcW(hwnd, msg, w, l) }
        }
        // SAFETY: default handling.
        _ => unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
}

/// Gives a window an app ID, as programs that group their windows do.
fn set_window_app_id(hwnd: HWND, id: &str) {
    use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
    use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
    // SAFETY: COM on this thread; the property store is our own window's.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let Ok(store) = SHGetPropertyStoreForWindow::<IPropertyStore>(hwnd) else { return };
        let pv = windows::Win32::System::Com::StructuredStorage::PROPVARIANT::from(id);
        let _ = store.SetValue(&PKEY_AppUserModel_ID, &pv);
        let _ = store.Commit();
    }
}

fn message_box(title: &str, text: &str, question: bool) -> bool {
    let flags = if question { MB_YESNO | MB_ICONQUESTION } else { MB_OK | MB_ICONINFORMATION };
    // SAFETY: a plain modal box.
    unsafe { MessageBoxW(None, &HSTRING::from(text), &HSTRING::from(title), flags) == IDYES }
}

fn retry_box(title: &str, text: &str) -> bool {
    // SAFETY: a plain modal box.
    unsafe { MessageBoxW(None, &HSTRING::from(text), &HSTRING::from(title), MB_RETRYCANCEL | MB_ICONWARNING) == IDRETRY }
}

pub fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let has = |k: &str| args.iter().any(|a| a == k);
    let qa_run = has("--qa") || has("--standin");
    let _ = QA.set(qa_run);
    let _ = START.set(std::time::Instant::now());
    // SAFETY: process-wide settings made once, before any window.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    if let Some(i) = args.iter().position(|a| a == "--scan") {
        let cache = args.get(i + 1).map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join("glassbar-scan"));
        let _ = std::fs::create_dir_all(&cache);
        startmenu::scan(&cache);
        return std::process::ExitCode::SUCCESS;
    }
    if has("--standin") {
        standin(&args);
        return std::process::ExitCode::SUCCESS;
    }
    if let Some(i) = args.iter().position(|a| a == "--guard") {
        let pid = args.get(i + 1).and_then(|p| p.parse().ok()).unwrap_or(0);
        taskbar::guard(pid, &store::data_dir(), MAIN_CLASS);
        return std::process::ExitCode::SUCCESS;
    }
    if has("--restore") {
        taskbar::restore(&store::data_dir());
        return std::process::ExitCode::SUCCESS;
    }
    if has("--uninstall") {
        let quiet = has("--quiet");
        if !quiet && !message_box("Uninstall Glassbar", "Remove Glassbar from this PC? Windows' own taskbar comes back. Your pinned apps and settings stay in case you install it again.", true) {
            return std::process::ExitCode::SUCCESS;
        }
        loop {
            match install::uninstall() {
                Ok(()) => break,
                Err(install::Failure::StillOpen) if !quiet && retry_box("Uninstall Glassbar", "Glassbar is still open, and Uninstall can't close it (it was probably started as administrator). Quit Glassbar from its menu, then choose Retry.") => continue,
                Err(_) => return std::process::ExitCode::FAILURE,
            }
        }
        taskbar::restore(&store::data_dir());
        if !quiet {
            message_box("Glassbar", "Glassbar was removed. Windows' taskbar is back.", false);
        }
        return std::process::ExitCode::SUCCESS;
    }
    if install::is_setup() && !qa_run {
        loop {
            match install::install(VERSION, true) {
                Ok(target) => {
                    let _ = std::process::Command::new(&target).spawn();
                    return std::process::ExitCode::SUCCESS;
                }
                Err(install::Failure::StillOpen) if retry_box("Glassbar setup", "Glassbar is still open, and this setup can't close it (it was probably started as administrator). Quit Glassbar from its menu, then choose Retry.") => continue,
                Err(install::Failure::Error(e)) => {
                    message_box("Glassbar setup", &e, false);
                    return std::process::ExitCode::FAILURE;
                }
                Err(_) => return std::process::ExitCode::FAILURE,
            }
        }
    }
    let signin = has("--signin");
    if signin && install::switched_off() {
        // Switched off in Task Manager's start-up list: Windows' taskbar stays as it was.
        taskbar::restore(&store::data_dir());
        return std::process::ExitCode::SUCCESS;
    }
    match run(qa_run, has("--log"), signin) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            log(&format!("error: {e}"));
            if !qa_run {
                taskbar::restore(&store::data_dir());
            }
            std::process::ExitCode::FAILURE
        }
    }
}

/// The graphics. This early at sign-in the driver may not be ready: tried again for five seconds.
fn make_gfx(main: HWND, qa: bool) -> Result<gfx::Gfx> {
    let mut tries = if qa { 0 } else { 20 };
    loop {
        match gfx::Gfx::new(main, include_bytes!("../assets/fonts/figtree.woff2")) {
            Err(e) if tries > 0 => {
                log(&format!("graphics not ready: {e}"));
                tries -= 1;
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            r => return r,
        }
    }
}

fn run(qa: bool, log_on: bool, signin: bool) -> Result<()> {
    let data = if qa { std::env::temp_dir().join("glassbar-qa") } else { store::data_dir() };
    let cache = if qa { data.join("cache") } else { std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default().join("glassbar").join("cache") };
    let _ = std::fs::create_dir_all(&cache);
    if qa || log_on {
        let path = if qa { data.join("qa.log") } else { std::env::temp_dir().join("glassbar.log") };
        if let Ok(mut g) = LOG.lock() {
            *g = std::fs::File::create(path).ok();
        }
    }
    log(&format!("Glassbar {VERSION}{}", if qa { " (QA)" } else { "" }));
    let c = classes(qa);
    // One Glassbar at a time: a second start opens the first one's launcher (not at sign-in, where
    // the task and the Run key both start it).
    // SAFETY: a named mutex owned until the process ends.
    let _mutex = unsafe {
        let m = windows::Win32::System::Threading::CreateMutexW(None, true, if qa { w!("Local\\GlassbarQA") } else { w!("Local\\Glassbar") })?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if !signin && let Ok(h) = FindWindowW(c.main, None) {
                let _ = PostMessageW(Some(h), WM_SECOND, WPARAM(0), LPARAM(0));
            }
            return Ok(());
        }
        m
    };
    for (class, dbl) in [(c.main, false), (c.bar, true), (c.launcher, false), (c.popup, false), (c.edge, false)] {
        register(class, Some(wndproc), dbl);
    }
    register(c.tray, Some(tray::host_proc), false);
    let main = create(c.main, WS_EX_TOOLWINDOW, w!("Glassbar"));
    MAIN.store(main.0 as isize, Ordering::SeqCst);
    // First, before anything slower: the Windows key (a press now waits in the queue until the
    // launcher can open), the guard, and Windows' taskbar, on screen until now. The guard comes
    // before the hiding: should the rest fail, it gives the taskbar back.
    let mut winkey_thread = None;
    let mut hidden = false;
    if !qa {
        winkey_thread = winkey::start(main.0 as isize);
        use std::os::windows::process::CommandExt;
        let exe = std::env::current_exe().unwrap_or_default();
        let guard = std::process::Command::new(exe).args(["--guard", &std::process::id().to_string()]).creation_flags(0x0800_0000 | 0x0000_0008).spawn();
        if let (Ok(g), Ok(mut slot)) = (guard, GUARD.lock()) {
            *slot = Some(g);
        }
        hidden = !taskbar::windows().is_empty();
        taskbar::hide(&data);
        log("keyboard, guard and taskbar taken");
    }
    let launcher = create(c.launcher, glass_ex(true), w!("Glassbar launcher"));
    os::glass(launcher, false);
    let popup = create(c.popup, glass_ex(false), w!(""));
    os::glass(popup, false);
    if live_glass(qa) {
        // Their glass shows what is behind them too, so captures leave them out (as the dock).
        // SAFETY: a display setting on our own windows.
        unsafe {
            let _ = SetWindowDisplayAffinity(launcher, WDA_EXCLUDEFROMCAPTURE);
            let _ = SetWindowDisplayAffinity(popup, WDA_EXCLUDEFROMCAPTURE);
        }
    }
    let gfx = make_gfx(main, qa)?;
    let store = store::Store::open(&data);
    let entries = if qa { apps::only_built_in(apps::load_entries(&cache)) } else { apps::load_entries(&cache) };
    apps::drop_old_icons(&cache);
    let icons = apps::Icons::start(cache.clone(), main.0 as isize, WM_ICONS);
    let cache_for_media = cache.clone();
    let mut tracker = tasks::Tracker::default();
    if qa {
        tracker.only_class = Some("GlassbarStandin");
    }
    let mut app = App {
        qa,
        data: data.clone(),
        cache,
        store,
        gfx,
        main,
        bars: Vec::new(),
        launcher: Launcher { hwnd: launcher, surface: None, open: false, query: String::new(), rows: Vec::new(), sections: Vec::new(), sel: 0, scroll: 0.0, x: 0, y: 0, w: 0, h: 0, scale: 1.0, hits: Vec::new(), hover: None, dirty: false, opened_at: 0.0, before: 0, toggled_at: -1e9 },
        popup: Popup { hwnd: popup, surface: None, kind: None, bar: 0, x: 0, y: 0, w: 0, h: 0, scale: 1.0, hits: Vec::new(), hover: None, thumbs: Vec::new(), dirty: false, slide: None },
        tracker,
        entries,
        pins: Vec::new(),
        items: Vec::new(),
        icons,
        icon_files: Default::default(),
        status: if qa { status::Status::qa() } else { status::Status::read() },
        tray: Vec::new(),
        hover: None,
        press: None,
        drag: None,
        menu: Vec::new(),
        menu_on: None,
        last_active: Default::default(),
        recent_docs: Vec::new(),
        quit: false,
        frames: 0,
        mag: Vec::new(),
        mag_at: 0.0,
        animating: false,
        media: media::Media::start(cache_for_media, main.0 as isize, !qa),
        playing: None,
        controls: Default::default(),
        mixer: Default::default(),
        pad: None,
        mixer_at: std::time::Instant::now(),
        sofa: apps::sofa_exe(qa),
        sofa_windows: Vec::new(),
        page_spot: None,
    };
    if qa {
        // A made-up track: a QA run never controls the real players.
        app.media.set(Some(media::NowPlaying { title: "Night Drive".into(), artist: "Glass Ensemble".into(), app: "Spotify".into(), playing: true, art: None }));
        app.playing = app.media.snapshot();
    }
    // Pins: saved ones, or on the first start Windows' own taskbar's.
    if !app.store.top_flag("imported") && !qa {
        app.pins = apps::windows_taskbar_pins(&app.entries);
        app.store.set_top("imported", serde_json::Value::Bool(true));
        app.save_pins();
        log(&format!("imported {} pins from the taskbar", app.pins.len()));
    } else {
        let saved: Vec<pins::Pin> = app.store.list("pins").iter().filter_map(pins::Pin::from_json).collect();
        let n = saved.len();
        // QA's made-up programs have no files: only duplicates are dropped there.
        app.pins = pins::tidy_pins(saved, |p| qa || std::path::Path::new(p).exists());
        if app.pins.len() != n {
            log(&format!("dropped {} duplicate or missing pins", n - app.pins.len()));
            app.save_pins();
        }
    }
    if !qa && app.store.flag("launchAtLogin") != install::autostart() && install::installed_exe().exists() {
        let on = app.store.flag("launchAtLogin");
        std::thread::spawn(move || install::set_autostart(on));
    }
    // The sign-in task can start Glassbar before Explorer has its taskbar. Glassbar's tray window
    // must come after it, and there is nothing to hide until then.
    if !qa && !hidden {
        log(&format!("waited for Explorer's taskbar: {}", taskbar::wait(std::time::Duration::from_secs(30))));
        taskbar::hide(&data);
    }
    // Take over from Windows' taskbar (never in a QA run).
    let tray_host = create(c.tray, WS_EX_TOOLWINDOW | WS_EX_TOPMOST, w!(""));
    if !qa {
        hide_taskbar_later(main.0 as isize);
        EXPLORER.with(|e| e.set(tray::explorer_tray()));
        pad::start(main.0 as isize);
    }
    tray::start(tray_host.0 as isize, main.0 as isize, WM_TRAY, qa);
    // SAFETY: registers our main window for shell and Explorer notifications.
    unsafe {
        let _ = RegisterShellHookWindow(main);
        SHELLHOOK.set(RegisterWindowMessageW(w!("SHELLHOOK")));
        TASKBAR_CREATED.set(RegisterWindowMessageW(w!("TaskbarCreated")));
        let _ = ChangeWindowMessageFilterEx(main, TASKBAR_CREATED.get(), MSGFLT_ALLOW, None);
    }
    hook_events(qa);
    app.windows_changed();
    make_bars(&mut app);
    app.tray_changed();
    watch_status(main);
    if !qa {
        watch_start(main);
        set_timer(main, T_RAISE, 10_000);
    }
    trim_soon(main);
    refresh_scan(&app);
    request_draw(&app);
    APP.with(|a| *a.borrow_mut() = Some(app));
    // SAFETY: the message loop of the UI thread.
    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    log("quitting");
    // Give everything back: the tray to Explorer, the taskbar, the keyboard.
    let mut app = APP.with(|a| a.borrow_mut().take());
    if let Some(app) = app.as_mut() {
        app.store.flush();
        for b in &app.bars {
            if b.appbar {
                appbar(b.hwnd, None);
            }
        }
        os::drop_thumbnails(&mut app.popup);
    }
    START_WATCH.set(None);
    winkey::stop();
    if let Some(t) = winkey_thread {
        let _ = t.join();
    }
    tray::stop();
    // SAFETY: our own window.
    unsafe {
        let _ = DestroyWindow(tray_host);
    }
    if !qa && !KEEP_TASKBAR.load(Ordering::SeqCst) {
        taskbar::restore(&data);
    }
    if let Some(app) = app.as_mut() {
        let mut threads = Vec::new();
        threads.extend(app.gfx.stop_decoder());
        threads.extend(app.icons.stop());
        threads.extend(app.media.stop());
        pad::stop();
        for t in threads {
            let _ = t.join();
        }
    }
    drop(app);
    log("quit");
    Ok(())
}
