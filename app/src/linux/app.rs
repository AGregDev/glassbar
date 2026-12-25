//! Glassbar on Linux: the one loop everything passes through (Wayland, other threads, timers,
//! signals, a second start), a dock for each screen, single instance, the modes of the
//! executable (setup, uninstall, guard, scan, stand-in) and the steps a QA run asks for.
//!
//! Everything about windows happens on this one thread. Other threads `post` a number; nothing
//! runs between two events, so the loop sleeps until one comes.

use crate::draw::Rect;
use crate::frame::{draw_all, poll_behind};
use crate::glass::{self, Screen};
use crate::input::{self, Step};
use crate::linux::wake::{Bell, wait};
use crate::linux::wl::{self, Button, Event};
use crate::linux::{behind, bus, clock, desktop, plasma, scan, sound, standin};
use crate::os::{self, Win};
use crate::pins::Pin;
use crate::ui::{App, Bar, LSpot, Launcher, Popup, PopupKind, Spot, size};
use crate::{LOG, QA, START, VERSION, apps, controls, gfx, install, log, media, now, pad, pins, platform, status, store, tasks, tray};
use serde_json::Value as Json;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixDatagram;
use std::path::PathBuf;
use std::process::{Command, ExitCode};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use wayland_client::backend::WaylandError;
use zbus::zvariant::Value;

const FONT: &[u8] = include_bytes!("../../assets/fonts/figtree.ttf");

// What other threads tell the loop (each module has its own number too).
const WM_ICONS: u32 = 0x8000 + 22;
pub const WM_SCREENS: u32 = 0x8000 + 24;
const WM_SCANNED: u32 = 0x8000 + 25;

/// The shortest time between two frames (ms): a mouse reports many times more often.
const DRAW_EVERY: f64 = 8.0;

// ---------- Messages from other threads ----------

static POSTS: Mutex<VecDeque<(u32, usize)>> = Mutex::new(VecDeque::new());
static BELL: OnceLock<Bell> = OnceLock::new();

/// Tells the loop something. (There is one loop: the window does not matter.)
pub fn post(_: isize, msg: u32, w: usize) {
    if let Ok(mut p) = POSTS.lock() {
        p.push_back((msg, w));
    }
    if let Some(b) = BELL.get() {
        b.ring();
    }
}

pub fn notify(msg: u32) {
    post(0, msg, 0);
}

// ---------- Timers ----------

#[derive(Clone, Copy, Debug, PartialEq)]
enum Timer {
    /// Reads the open windows again.
    Refresh,
    Screens,
    Status,
    Hover,
    Leave,
    Autohide,
    Trim,
    Anim,
    Panel,
    Slide,
}

thread_local! {
    /// The timers that run, how often each comes (ms), and when next. One repeats until it is
    /// stopped.
    static TIMERS: RefCell<Vec<(Timer, f64, f64)>> = const { RefCell::new(Vec::new()) };
    /// The status is read every two seconds: a dock is up.
    static STATUS_ON: Cell<bool> = const { Cell::new(false) };
    static SCANNING: Cell<bool> = const { Cell::new(false) };
    static SCANNED_AT: Cell<f64> = const { Cell::new(-1e9) };
    /// The last press of the left button on a dock: when and where (two make a double click).
    static PRESSED: Cell<(f64, i32, i32)> = const { Cell::new((-1e9, 0, 0)) };
    /// This press closed a menu or a panel: letting go does nothing more.
    static SWALLOW: Cell<bool> = const { Cell::new(false) };
    /// The dock with the pointer on it at the very edge of the screen.
    static AT_EDGE: Cell<Option<usize>> = const { Cell::new(None) };
}

/// Starts a timer, from now (again, if it runs).
fn set_timer(t: Timer, ms: f64) {
    TIMERS.with_borrow_mut(|l| {
        l.retain(|x| x.0 != t);
        l.push((t, ms, now() + ms));
    });
}

fn stop_timer(t: Timer) {
    TIMERS.with_borrow_mut(|l| l.retain(|x| x.0 != t));
}

/// The timers whose time has come.
fn due() -> Vec<Timer> {
    let t = now();
    TIMERS.with_borrow_mut(|l| {
        let ready = l.iter_mut().filter(|x| x.2 <= t);
        ready.map(|x| {
            x.2 = t + x.1;
            x.0
        })
        .collect()
    })
}

fn next_due() -> f64 {
    TIMERS.with_borrow(|l| l.iter().map(|x| x.2).fold(f64::INFINITY, f64::min))
}

/// Auto-hide: checks soon whether the docks can go away (a panel or menu closed).
pub fn autohide_soon(_: Win) {
    set_timer(Timer::Autohide, 250.0);
}

/// Auto-hide: steps the docks' slide up or down.
pub fn start_slide_timer(_: Win) {
    set_timer(Timer::Slide, 10.0);
}

/// While a panel is open: the sound page's meters. (A click elsewhere takes the keyboard from
/// the panel, which closes it.)
pub fn start_panel_timer(_: Win) {
    set_timer(Timer::Panel, 200.0);
}

pub fn start_leave_timer(_: Win) {
    set_timer(Timer::Leave, 120.0);
}

pub fn trim_soon(_: Win) {
    set_timer(Timer::Trim, 4000.0);
}

/// Something on a dock still moves: draws again in 15 ms.
pub fn start_anim_timer(_: Win) {
    set_timer(Timer::Anim, 15.0);
}

/// The pointer rests on a dock button: its pop-up shows after 400 ms.
pub fn start_hover_timer(_: Win) {
    set_timer(Timer::Hover, 400.0);
}

pub fn stop_hover_timer(_: Win) {
    stop_timer(Timer::Hover);
}

/// (The `behind` thread says when there is a new picture.)
pub fn start_behind_timer(_: Win) {}

/// (KWin tells the strip along the edge at once when the pointer reaches it.)
pub fn watch_edge(_: Win, _: bool) {}

/// Reads the network, volume, battery and clock every two seconds while a dock is up, and not
/// while all are hidden. True when that starts now: they may be out of date.
pub fn watch_status(_: Win) -> bool {
    if STATUS_ON.replace(true) {
        return false;
    }
    set_timer(Timer::Status, 2000.0);
    true
}

/// Reads the installed apps again (in the `--scan` child) when the last read is over ten
/// minutes old.
pub fn refresh_scan(app: &App) {
    if SCANNING.get() || now() - SCANNED_AT.get() < 600_000.0 || (app.qa && std::env::args().any(|a| a == "--no-scan")) {
        return;
    }
    SCANNING.set(true);
    let cache = app.cache.clone();
    let _ = std::thread::Builder::new().name("scan".into()).spawn(move || {
        let exe = std::env::current_exe().unwrap_or_default();
        if let Err(e) = Command::new(exe).arg("--scan").arg(&cache).status() {
            log(&format!("scan: {e}"));
        }
        notify(WM_SCANNED);
    });
}

fn timer(app: &mut App, t: Timer) {
    match t {
        Timer::Refresh => {
            stop_timer(t);
            app.windows_changed();
        }
        Timer::Screens => {
            stop_timer(t);
            let what = |s: &Screen| (s.handle, s.area, (s.scale * 1000.0) as u32);
            let wanted: Vec<_> = wanted_screens(app).iter().map(what).collect();
            // (None at all: they are off or being changed, and come back.)
            if !wanted.is_empty() && wanted != app.bars.iter().map(|b| what(&b.screen)).collect::<Vec<_>>() {
                make_bars(app);
            }
        }
        Timer::Status => {
            platform::reap();
            // Every dock away: nobody sees the clock or the icons.
            if app.bars.iter().all(|b| b.shown <= 0.0) {
                stop_timer(t);
                STATUS_ON.set(false);
            } else {
                app.status_tick();
            }
        }
        Timer::Hover => {
            stop_timer(t);
            if let Some((bar, spot)) = app.hover {
                app.hover_popup(bar, spot);
            }
        }
        Timer::Panel => {
            app.sound_tick();
            if !app.popup.kind.as_ref().is_some_and(PopupKind::sticky) {
                stop_timer(t);
            }
        }
        Timer::Leave => {
            // No pop-up, or a panel (which stays until clicked off): nothing to watch.
            if app.popup.kind.as_ref().is_none_or(PopupKind::sticky) {
                stop_timer(t);
            } else if !app.qa && app.pointer_left() {
                app.hide_popup();
                stop_timer(t);
            }
        }
        Timer::Autohide => {
            if !app.put_away_check() {
                stop_timer(t);
            }
        }
        Timer::Trim => {
            stop_timer(t);
            if !app.launcher.open {
                // Every dock away (auto-hide, or covered): the glass's memory goes too.
                if app.popup.kind.is_none() && app.bars.iter().all(|b| b.shown <= 0.0 || b.covered) {
                    app.gfx.release_glass();
                }
                platform::trim_working_set();
            }
        }
        Timer::Slide => {
            if !app.slide_step() {
                stop_timer(t);
                // It went down over a pointer that is at the edge, and that may rest there: no
                // event would come from the strip.
                if let Some(i) = AT_EDGE.get()
                    && app.bars.get(i).is_some_and(|b| b.shown <= 0.0 && !b.out)
                    && app.hides(i)
                {
                    AT_EDGE.set(None);
                    at_edge(app, i);
                }
            }
        }
        Timer::Anim => {
            stop_timer(t);
            app.dirty_bars();
            if app.gfx.fading() {
                app.launcher.dirty = true;
                app.popup.dirty = true;
            }
        }
    }
}

// ---------- The docks ----------

fn wanted_screens(app: &App) -> Vec<Screen> {
    let mut screens = glass::screens();
    if app.qa || !app.store.flag("allDisplays") {
        screens.truncate(1);
    }
    screens
}

/// The pixels a dock takes along the bottom of its screen, with its gaps.
fn strip(screen: &Screen) -> i32 {
    ((size::BAR_H + 2.0 * size::GAP) * screen.scale) as i32
}

/// The docks: one per screen (or the main one only), with the space each reserves and the strip
/// along the bottom edge that brings it out.
fn make_bars(app: &mut App) {
    for (i, b) in app.bars.drain(..).enumerate() {
        os::set_reserved(b.screen.handle, 0);
        os::drop_bar(i);
    }
    let auto = app.store.flag("autoHide") && !app.qa;
    let appbar = !app.qa && !auto;
    for (i, screen) in wanted_screens(app).into_iter().enumerate() {
        let room = (size::ROOM * screen.scale) as i32;
        if appbar {
            reserve(os::bar(i), &screen, true);
        }
        app.bars.push(Bar { hwnd: os::bar(i), surface: None, screen, x: 0, y: 0, w: 0, h: 0, hits: Vec::new(), appbar, covered: false, out: false, maxed: false, edge: Some(os::edge(i)), dirty: true, backdrop: None, glass_at: (0, 0, 0, 0), shown: if auto { 0.0 } else { 1.0 }, slide_y: 0, slid_at: 0.0, behind: None, behind_tried: -1e9, maps_for: None, rest_maps: None, glass_seen: false, room, pointer: None, warp_at: (0.0, 0.0), warp_v: (0.0, 0.0), swell: 0.0, swell_v: 0.0, weight_on: 0.0, weight_t: 0.0 });
    }
    app.check_covered();
}

/// Keeps a dock's strip free of maximized windows (`on`), or gives it to them.
pub fn reserve(bar: Win, screen: &Screen, on: bool) {
    let Some(i) = os::index(bar, os::bar(0)) else { return };
    let px = if on { strip(screen) } else { 0 };
    os::set_reserved(screen.handle, px);
    if on {
        wl::reserve(os::space(i), screen.handle, px);
    } else {
        wl::hide(os::space(i));
    }
}

/// Tells KWin where each window's button is: a window that is minimized shrinks into it.
fn icon_places(app: &App) {
    for b in app.bars.iter().filter(|b| b.shown > 0.0) {
        for (spot, r) in &b.hits {
            let Spot::Item(n) = spot else { continue };
            for w in app.items.get(*n).map_or(&[][..], |it| &it.windows) {
                wl::set_icon_place(*w, b.hwnd, Rect { y: r.y + b.room as f32, ..*r });
            }
        }
    }
}

// ---------- Events ----------

/// What a point of a window of ours belongs to, with the point in it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum On {
    Bar(usize, i32, i32),
    /// The strip along the edge, while its dock is away or on its way.
    Edge(usize),
    Launcher(i32, i32),
    Popup(i32, i32),
}

/// The gap between a dock and the edge of the screen belongs to the button above it, and so does
/// the strip in it: the pointer thrown against the edge is on that button.
fn on(app: &App, win: Win, x: i32, y: i32) -> Option<On> {
    let bar = |i: usize| app.bars.get(i).map(|b| (i, b.h + b.room - 1));
    if let Some((i, low)) = os::index(win, os::bar(0)).and_then(bar) {
        return Some(On::Bar(i, x, y.min(low)));
    }
    if let Some((i, low)) = os::index(win, os::edge(0)).and_then(bar) {
        return Some(if app.bars[i].shown >= 1.0 { On::Bar(i, x, low) } else { On::Edge(i) });
    }
    match win {
        os::LAUNCHER => Some(On::Launcher(x, y)),
        os::POPUP => Some(On::Popup(x, y)),
        _ => None,
    }
}

/// The pointer is at the edge under a dock that is away.
fn at_edge(app: &mut App, i: usize) {
    // Not over a game or anything else full screen (looked at now: the strip may still be up from
    // before it took the screen).
    app.check_covered();
    app.bring_out(i);
    set_timer(Timer::Autohide, 250.0);
}

fn event(app: &mut App, e: Event) {
    match e {
        Event::Motion(win, x, y) => match on(app, win, x, y) {
            Some(On::Bar(i, x, y)) => {
                input::bar_move(app, i, x, y);
                behind::stir();
                let screen = &app.bars[i].screen;
                let low = os::pointer().1 >= screen.area.bottom - os::strip_height(screen.scale);
                AT_EDGE.set(low.then_some(i));
            }
            Some(On::Edge(i)) => at_edge(app, i),
            Some(On::Launcher(x, y)) => input::launcher_move(app, x, y),
            Some(On::Popup(x, y)) => input::popup_move(app, x, y),
            None => {}
        },
        Event::Leave(win) => {
            AT_EDGE.set(None);
            if let Some(i) = os::index(win, os::bar(0)).filter(|i| *i < app.bars.len()) {
                input::bar_leave(app, i);
            }
        }
        Event::Button { win, x, y, button, down } => {
            if let Some(at) = on(app, win, x, y) {
                button_event(app, at, button, down);
            }
        }
        Event::Wheel { win, x, y, delta } => match on(app, win, x, y) {
            Some(On::Bar(i, x, y)) => input::bar_wheel(app, i, x, y, delta),
            Some(On::Launcher(..)) => app.scroll_launcher(delta as f32),
            _ => {}
        },
        Event::Key { win, vk, text, ctrl, .. } => key(app, win, vk, &text, ctrl),
        Event::Focus(win, on) => {
            // (Which window counts as the one in front depends on this too.)
            set_timer(Timer::Refresh, 30.0);
            if !on && !app.qa {
                left_for_another(app, win);
            }
        }
        Event::Closed(win) => match win {
            os::LAUNCHER => app.close_launcher(),
            os::POPUP => app.hide_popup(),
            _ => set_timer(Timer::Screens, 100.0),
        },
        Event::Screens => {
            set_timer(Timer::Screens, 100.0);
            if !app.qa {
                plasma::screens_changed();
            }
        }
        Event::Windows => {
            set_timer(Timer::Refresh, 30.0);
            behind::stir();
        }
    }
}

/// The keyboard went from a window of ours to another program's (something else was clicked): a
/// panel, a menu and the launcher close, as Plasma's own do. A QA run is driven while other
/// windows are in front: there they close only when told.
fn left_for_another(app: &mut App, win: Win) {
    if win == os::POPUP && app.popup.kind.as_ref().is_some_and(PopupKind::sticky) {
        app.hide_popup();
    }
    if win == os::LAUNCHER && app.launcher.open && now() - app.launcher.opened_at > 150.0 {
        app.hide_popup();
        app.close_launcher();
    }
}

fn button_event(app: &mut App, at: On, button: Button, down: bool) {
    match (at, button, down) {
        (On::Bar(i, x, y), Button::Left, true) => {
            let (t, px, py) = PRESSED.replace((now(), x, y));
            let twice = now() - t < 400.0 && (x - px).abs() < 6 && (y - py).abs() < 6;
            if twice {
                PRESSED.set((-1e9, 0, 0));
            }
            if !twice || !input::bar_double(app, i, x, y) {
                input::bar_press(app, i, x, y);
            }
        }
        (On::Bar(i, x, y), Button::Left, false) => {
            let (shift, ctrl) = wl::modifiers();
            input::bar_release(app, i, x, y, shift, ctrl);
        }
        (On::Bar(i, x, y), Button::Right, false) => input::bar_right(app, i, x, y),
        (On::Bar(i, x, y), Button::Middle, false) => input::bar_middle(app, i, x, y),
        (On::Launcher(x, y), Button::Left | Button::Right, true) => {
            // A menu or panel over the launcher closes with a press beside it. (The power button
            // closes its own when it is let go.)
            let power = app.popup.kind == Some(PopupKind::Power { back: false }) && app.launcher.hits.iter().any(|(s, r)| *s == LSpot::Power && x as f32 >= r.x && (x as f32) < r.right() && y as f32 >= r.y && (y as f32) < r.bottom());
            let open = app.popup.kind.as_ref().is_some_and(PopupKind::sticky) && !power;
            SWALLOW.set(open);
            if open {
                app.hide_popup();
            }
        }
        (On::Launcher(x, y), Button::Left | Button::Right, false) => {
            if SWALLOW.replace(false) {
                return;
            }
            if button == Button::Left {
                input::launcher_release(app, x, y);
            } else {
                input::launcher_right(app, x, y);
            }
        }
        (On::Popup(x, y), Button::Left, true) => {
            input::popup_press(app, x, y);
        }
        (On::Popup(x, y), Button::Left, false) => input::popup_release(app, x, y),
        (On::Popup(x, y), Button::Right, false) => input::popup_right(app, x, y),
        _ => {}
    }
}

fn key(app: &mut App, win: Win, vk: Option<u16>, text: &str, ctrl: bool) {
    if win == os::POPUP {
        // A menu's rows with the arrows and Enter; Escape closes any panel.
        match vk {
            Some(k) if app.popup.kind == Some(PopupKind::Menu) => {
                app.launcher_key(k, ctrl);
            }
            Some(0x1B) => app.hide_popup(),
            _ => {}
        }
        return;
    }
    if win == os::LAUNCHER && app.launcher.open && !vk.is_some_and(|k| app.launcher_key(k, ctrl)) {
        for c in text.chars() {
            input::launcher_char(app, c);
        }
    }
}

/// The app at a place on the dock (Meta+1 to 9).
fn activate_number(app: &mut App, n: usize) {
    if n >= 1 && n <= app.items.len() {
        app.hide_popup();
        if app.launcher.open {
            app.close_launcher();
        }
        app.activate_item(n - 1);
    }
}

fn message(app: &mut App, msg: u32, w: usize) {
    match msg {
        gfx::WM_IMAGE => {
            if app.gfx.take_decoded() {
                app.dirty_bars();
                app.launcher.dirty = true;
                app.popup.dirty = true;
            }
        }
        WM_ICONS => app.icons_ready(),
        WM_SCREENS => make_bars(app),
        WM_SCANNED => {
            SCANNING.set(false);
            SCANNED_AT.set(now());
            app.entries = load_entries(app);
            log(&format!("start menu: {} apps", app.entries.len()));
            adopt_pins(app);
            // (An app that came or went may be some window's.)
            app.tracker.forget_apps();
            app.windows_changed();
            app.dirty_bars();
            if app.launcher.open {
                app.search();
            }
        }
        media::WM_MEDIA => app.media_changed(),
        controls::WM_CONTROLS => app.controls_changed(),
        sound::WM_SOUND => {
            app.status_tick();
            if let Some(t) = Instant::now().checked_sub(Duration::from_secs(1)) {
                app.mixer_at = t;
            }
            app.sound_tick();
        }
        tray::WM_TRAY => app.tray_changed(),
        tray::WM_TRAYMENU => tray::show_menu(app),
        pad::WM_PAD => app.pad_button(w as u32),
        plasma::WM_WALLPAPER => {
            for b in &mut app.bars {
                b.backdrop = None;
            }
            app.dirty_bars();
        }
        plasma::WM_KEY if w == 0 => app.toggle_launcher(None),
        plasma::WM_KEY => activate_number(app, w),
        behind::WM_BEHIND => {
            poll_behind(app);
            app.popup.dirty |= matches!(app.popup.kind, Some(PopupKind::Previews { .. }));
        }
        _ => {}
    }
}

// ---------- One Glassbar at a time ----------

/// Where this session's programs keep their sockets (gone when the person signs out).
fn runtime_file(ext: &str) -> PathBuf {
    let name = if crate::qa() { "glassbar-qa" } else { "glassbar" };
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| {
        // SAFETY: a plain read of this process's user.
        let me = unsafe { libc::getuid() };
        std::env::temp_dir().join(format!("glassbar-{me}"))
    });
    dir.join(format!("{name}.{ext}"))
}

struct Instance {
    /// Locked while this Glassbar runs; the process ID is in it.
    _lock: File,
    /// Where other starts of Glassbar are heard ("open", "quit", a QA run's steps).
    socket: UnixDatagram,
}

/// Becomes the one Glassbar of this session. None when another one runs.
fn claim() -> std::io::Result<Option<Instance>> {
    let path = runtime_file("lock");
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut lock = File::options().read(true).write(true).create(true).truncate(false).open(path)?;
    // (Tried a few times: someone may only be looking, `runs`.)
    let got = (0..5).any(|n| {
        if n > 0 {
            std::thread::sleep(Duration::from_millis(40));
        }
        lock.try_lock().is_ok()
    });
    if !got {
        return Ok(None);
    }
    lock.set_len(0)?;
    lock.write_all(std::process::id().to_string().as_bytes())?;
    let at = runtime_file("sock");
    let _ = std::fs::remove_file(&at);
    let socket = UnixDatagram::bind(at)?;
    socket.set_nonblocking(true)?;
    Ok(Some(Instance { _lock: lock, socket }))
}

/// Whether a Glassbar runs in this session (another process: it holds the lock).
pub fn runs() -> bool {
    File::options().read(true).write(true).open(runtime_file("lock")).is_ok_and(|f| matches!(f.try_lock(), Err(std::fs::TryLockError::WouldBlock)))
}

/// The process of the Glassbar that holds the lock.
pub fn running_pid() -> Option<u32> {
    std::fs::read_to_string(runtime_file("lock")).ok()?.trim().parse().ok()
}

/// Tells the running Glassbar something. False when none hears it.
pub fn tell(text: &str) -> bool {
    UnixDatagram::unbound().and_then(|s| s.send_to(text.as_bytes(), runtime_file("sock"))).is_ok()
}

/// What another start of Glassbar said. A QA run does what a person would, by number
/// (`input::qa_step`); the real one opens, quits and writes its state to the log.
fn heard(app: &mut App, text: &str) {
    log(&format!("told: {text}"));
    let (what, rest) = text.trim().split_once(' ').unwrap_or((text.trim(), ""));
    let mut numbers = rest.split_whitespace().map(|n| n.parse::<isize>().unwrap_or(0));
    let (a, b) = (numbers.next().unwrap_or(0), numbers.next().unwrap_or(0));
    let step = match what {
        "open" => return app.toggle_launcher(None),
        "quit" => {
            app.quit = true;
            return;
        }
        "state" => Step::State,
        _ if !app.qa => return,
        "win" => return app.toggle_launcher(None),
        "winnum" => return activate_number(app, a.max(0) as usize),
        "pad" => return app.pad_button(a as u32),
        "key" => {
            app.launcher_key(a as u16, b == 1);
            return;
        }
        "type" => {
            for c in rest.chars() {
                input::launcher_char(app, c);
            }
            return;
        }
        "click" => Step::Click,
        "point" => Step::Point,
        "hover" => Step::Hover,
        "cmd" => Step::Command,
        "drag" => Step::Drag,
        "popup" => Step::Popup,
        "wheel" => Step::Wheel,
        "row" => Step::Row,
        "desktop" => Step::Desktop,
        _ => return,
    };
    input::qa_step(app, step, a as usize, b);
}

// ---------- Telling the person ----------

/// Says something where the person sees it: in a notification, and on the terminal if there is
/// one. It never waits for them.
fn say(text: &str) {
    eprintln!("Glassbar: {text}");
    log(text);
    let (no_actions, no_hints): (&[&str], HashMap<&str, Value<'_>>) = (&[], HashMap::new());
    let _ = bus::call(bus::session(), "org.freedesktop.Notifications", "/org/freedesktop/Notifications", "org.freedesktop.Notifications", "Notify", &("Glassbar", 0u32, "glassbar", "Glassbar", text, no_actions, no_hints, -1i32));
}

/// Asks a question with KDE's or GNOME's dialog program. (Without either the answer is yes: the
/// person chose this themselves.)
fn ask(text: &str, yes: &str, no: &str) -> bool {
    let kde = ["--title", "Glassbar", "--yesno", text, "--yes-label", yes, "--no-label", no].map(str::to_owned).to_vec();
    let gnome = vec!["--question".into(), "--title=Glassbar".into(), format!("--text={text}"), format!("--ok-label={yes}"), format!("--cancel-label={no}")];
    for (program, args) in [("kdialog", kde), ("zenity", gnome)] {
        if let Some(status) = desktop::which(program).and_then(|p| Command::new(p).args(args).status().ok()) {
            return status.success();
        }
    }
    true
}

// ---------- Modes ----------

pub fn cache_dir() -> PathBuf {
    desktop::cache_home().join("glassbar")
}

pub fn main() -> ExitCode {
    // First: it must be the only thread.
    clock::start();
    let args: Vec<String> = std::env::args().collect();
    let has = |k: &str| args.iter().any(|a| a == k);
    let after = |k: &str| args.iter().position(|a| a == k).map(|i| &args[i + 1..]);
    let qa_run = has("--qa") || has("--standin");
    let _ = QA.set(qa_run);
    let _ = START.set(Instant::now());
    if has("--version") {
        println!("Glassbar {VERSION}");
        return ExitCode::SUCCESS;
    }
    if let Some(rest) = after("--scan") {
        let cache = rest.first().map_or_else(cache_dir, PathBuf::from);
        let _ = std::fs::create_dir_all(&cache);
        scan::scan(&cache);
        return ExitCode::SUCCESS;
    }
    if has("--standin") {
        return match standin::run(&args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        };
    }
    if let Some(rest) = after("--tell") {
        return if tell(&rest.join(" ")) { ExitCode::SUCCESS } else { ExitCode::FAILURE };
    }
    if let Some(rest) = after("--guard") {
        plasma::guard(rest.first().and_then(|p| p.parse().ok()).unwrap_or(0), has("--log"));
        return ExitCode::SUCCESS;
    }
    if has("--restore") {
        return if plasma::restore(&store::data_dir()) { ExitCode::SUCCESS } else { ExitCode::FAILURE };
    }
    if has("--uninstall") {
        return uninstall(has("--quiet"));
    }
    if install::is_setup() && !qa_run {
        return setup();
    }
    let signin = has("--signin");
    match run(qa_run, has("--log"), signin, has("--again")) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            log(&format!("error: {e}"));
            if !qa_run {
                plasma::restore(&store::data_dir());
                if !signin {
                    say(&e);
                }
            }
            ExitCode::FAILURE
        }
    }
}

/// The setup file: installs this program for the person who runs it, and starts it. It asks
/// nothing. An update keeps their choice about starting at sign-in.
fn setup() -> ExitCode {
    let autostart = store::Store::open(&store::data_dir()).flag("launchAtLogin");
    match install::install(autostart) {
        Ok(target) => {
            platform::run(&[target.to_string_lossy().into_owned()], None, "glassbar");
            // A service may have run this setup, and systemd ends with it whatever is still in
            // it: Glassbar has left it for a scope of its own once it runs.
            let started = Instant::now();
            while platform::reap() && !runs() && started.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(20));
            }
            println!("Glassbar {VERSION} is installed: {}", target.display());
            ExitCode::SUCCESS
        }
        Err(install::Failure::StillOpen) => {
            say("Glassbar is still open, and this setup can't close it. Quit it from its menu, then run the setup again.");
            ExitCode::FAILURE
        }
        Err(install::Failure::Error(e)) => {
            say(&e);
            ExitCode::FAILURE
        }
    }
}

fn uninstall(quiet: bool) -> ExitCode {
    if !quiet && !ask("Remove Glassbar from this computer? Plasma's own panel comes back. Your pinned apps and settings stay in case you install it again.", "Remove", "Keep") {
        return ExitCode::SUCCESS;
    }
    if !install::uninstall() {
        say("Glassbar is still open, and Uninstall can't close it. Quit it from its menu, then try again.");
        return ExitCode::FAILURE;
    }
    if !quiet {
        say("Glassbar was removed. Plasma's panel is back.");
    }
    ExitCode::SUCCESS
}

// ---------- The dock itself ----------

/// The signals that end Glassbar, as a descriptor to wait for: it gives everything back before
/// it goes. Before any other thread starts, so that none of them takes the signals.
fn signals() -> Option<OwnedFd> {
    // SAFETY: the set is a local; the descriptor is new and ours.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for s in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::sigaddset(&mut set, s);
        }
        libc::sigprocmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        let fd = libc::signalfd(-1, &set, libc::SFD_CLOEXEC | libc::SFD_NONBLOCK);
        (fd >= 0).then(|| OwnedFd::from_raw_fd(fd))
    }
}

/// Connects to the compositor. At sign-in, and after KWin restarted, it may not be there yet.
fn connect(signin: bool) -> Result<(), String> {
    let mut tries = if signin { 40 } else { 0 };
    while let Err(e) = wl::connect() {
        if tries == 0 {
            return Err(e);
        }
        tries -= 1;
        std::thread::sleep(Duration::from_millis(250));
    }
    // KWin (up to Plasma 6.7) gives its window list only to a program whose installed entry asks
    // for it, and right after installing it may not have read the entry yet. It decides once for
    // each connection.
    let kde = std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.split(':').any(|d| d == "KDE"));
    for _ in 0..12 {
        if wl::has_window_list() || !kde {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(300));
        wl::disconnect();
        wl::connect()?;
    }
    if !crate::qa() {
        say("KWin doesn't let Glassbar see your open windows. Install it with its setup file, or run it once with --install.");
    }
    Ok(())
}

fn load_entries(app: &App) -> Vec<pins::Entry> {
    let all = apps::load_entries(&app.cache);
    if app.qa { apps::only_built_in(all) } else { all }
}

/// The settings' key for pins from Windows whose apps are not here (yet).
const FROM_WINDOWS: &str = "windowsPins";

/// The saved pins. A settings file that comes from Windows names Windows' programs: its pins
/// wait under a key of their own until their apps are found here (`adopt_pins`).
fn load_pins(app: &mut App) {
    if !app.qa && app.store.data.get("system").and_then(Json::as_str) != Some("linux") {
        app.store.set_top("system", Json::from("linux"));
        let old = app.store.list("pins");
        if !old.is_empty() {
            log(&format!("{} pins from Windows", old.len()));
            app.store.set_list(FROM_WINDOWS, old);
            app.store.set_list("pins", Vec::new());
            app.store.set_top("imported", Json::Bool(true));
            // (Apps opened lately, by their names on Windows.)
            app.store.set_list("recent", Vec::new());
        }
        app.store.flush();
    }
    let saved: Vec<Pin> = app.store.list("pins").iter().filter_map(Pin::from_json).collect();
    let n = saved.len();
    // (QA's made-up programs have no files: only duplicates are dropped there.)
    let qa = app.qa;
    app.pins = pins::tidy_pins(saved, |p| qa || std::path::Path::new(p).exists());
    if app.pins.len() != n {
        log(&format!("dropped {} duplicate or missing pins", n - app.pins.len()));
        app.save_pins();
    }
    adopt_pins(app);
}

/// Once the installed apps are known: on the first start the pins of Plasma's own task bar, and
/// pins from Windows for the apps that are here now. The others wait: a new computer gets its
/// apps one by one.
fn adopt_pins(app: &mut App) {
    if app.qa || app.entries.is_empty() {
        return;
    }
    let before = app.pins.len();
    if !app.store.top_flag("imported") {
        app.pins = apps::plasma_pins(&app.entries);
        app.store.set_top("imported", Json::Bool(true));
        log(&format!("imported {} pins from the taskbar", app.pins.len()));
    }
    let waiting = app.store.list(FROM_WINDOWS);
    if !waiting.is_empty() {
        let mut left = Vec::new();
        for v in &waiting {
            match Pin::from_json(v).and_then(|p| apps::from_windows(&p, &app.entries)) {
                Some(p) => app.pins.push(p),
                None => left.push(v.clone()),
            }
        }
        if left.len() != waiting.len() {
            log(&format!("found {} apps pinned on Windows, {} are not here", waiting.len() - left.len(), left.len()));
            app.store.set_list(FROM_WINDOWS, left);
        }
        app.pins = pins::tidy_pins(std::mem::take(&mut app.pins), |_| true);
    }
    if app.pins.len() != before {
        app.save_pins();
        app.rebuild();
        app.dirty_bars();
    }
    app.store.flush();
}

/// `again`: the guard started it after a crash, and the log goes on where that one's ended.
fn run(qa: bool, log_on: bool, signin: bool, again: bool) -> Result<(), String> {
    let data = if qa { std::env::temp_dir().join("glassbar-qa") } else { store::data_dir() };
    let cache = if qa { data.join("cache") } else { cache_dir() };
    let _ = std::fs::create_dir_all(&cache);
    if (qa || log_on)
        && let Ok(mut g) = LOG.lock()
    {
        let path = if qa { data.join("qa.log") } else { cache.join("glassbar.log") };
        *g = if again { File::options().append(true).create(true).open(path) } else { File::create(path) }.ok();
    }
    log(&format!("Glassbar {VERSION}{}", if qa { " (QA)" } else { "" }));
    let signals = signals();
    // One Glassbar at a time: a second start opens the first one's launcher (not at sign-in).
    let Some(mine) = claim().map_err(|e| format!("{}: {e}", runtime_file("lock").display()))? else {
        if !signin {
            tell("open");
        }
        return Ok(());
    };
    let bell = match Bell::new() {
        Some(b) => BELL.get_or_init(|| b),
        None => return Err("no event descriptor".into()),
    };
    connect(signin)?;
    let mut rules = tray::RULES.to_vec();
    if !qa {
        rules.extend(media::RULES);
        rules.extend(plasma::RULES);
    }
    bus::listen(&rules, move |m| {
        tray::heard(m);
        if !qa {
            media::heard(m);
            plasma::heard(m);
        }
    });
    // Before anything slower: Plasma's panel and the Meta key (its thread starts the guard first).
    if !qa {
        plasma::start();
    }
    let gfx = gfx::Gfx::new(os::MAIN, FONT)?;
    let store = store::Store::open(&data);
    apps::drop_old_icons(&cache);
    let icons = apps::Icons::start(cache.clone(), os::id(os::MAIN), WM_ICONS);
    let mut tracker = tasks::Tracker::default();
    tracker.only_standins = qa;
    let mut app = App {
        qa,
        data,
        cache: cache.clone(),
        store,
        gfx,
        main: os::MAIN,
        bars: Vec::new(),
        launcher: Launcher { hwnd: os::LAUNCHER, surface: None, open: false, query: String::new(), rows: Vec::new(), sections: Vec::new(), sel: 0, scroll: 0.0, x: 0, y: 0, w: 0, h: 0, scale: 1.0, hits: Vec::new(), hover: None, dirty: false, opened_at: 0.0, before: 0, toggled_at: -1e9 },
        popup: Popup { hwnd: os::POPUP, surface: None, kind: None, bar: 0, x: 0, y: 0, w: 0, h: 0, scale: 1.0, hits: Vec::new(), hover: None, thumbs: Vec::new(), dirty: false, slide: None },
        tracker,
        entries: Vec::new(),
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
        media: media::Media::start(cache, os::id(os::MAIN), !qa),
        playing: None,
        controls: Default::default(),
        mixer: Default::default(),
        pad: None,
        mixer_at: Instant::now(),
        sofa: apps::sofa_exe(qa),
        sofa_windows: Vec::new(),
        page_spot: None,
    };
    app.entries = load_entries(&app);
    if qa {
        // A made-up track: a QA run never controls the real players.
        app.media.set(Some(media::NowPlaying { title: "Night Drive".into(), artist: "Glass Ensemble".into(), app: "Spotify".into(), playing: true, art: None }));
        app.playing = app.media.snapshot();
    }
    load_pins(&mut app);
    // System Settings can switch the start at sign-in on and off too: what is there counts.
    if !qa && install::installed_exe().exists() && app.store.flag("launchAtLogin") != install::autostart() {
        app.store.set("launchAtLogin", Json::Bool(install::autostart()));
        app.store.flush();
    }
    if !qa {
        pad::start(os::id(os::MAIN));
    }
    tray::start(qa);
    app.windows_changed();
    make_bars(&mut app);
    app.tray_changed();
    watch_status(os::MAIN);
    trim_soon(os::MAIN);
    refresh_scan(&app);

    let done = go(&mut app, bell, &mine, signals.as_ref());

    log("quitting");
    // Give everything back: the dock's place first, then Plasma's panel and keys.
    app.store.flush();
    os::drop_thumbnails(&mut app.popup);
    for i in 0..app.bars.len() {
        os::drop_bar(i);
    }
    wl::hide(os::LAUNCHER);
    wl::hide(os::POPUP);
    wl::flush();
    tray::stop();
    if done.is_err() && !qa {
        // The connection broke: KWin ended. The guard starts Glassbar again.
        plasma::mark_crashed();
    }
    if !qa {
        plasma::stop();
    }
    let mut threads = Vec::new();
    threads.extend(app.gfx.stop_decoder());
    threads.extend(app.icons.stop());
    threads.extend(app.media.stop());
    pad::stop();
    for t in threads {
        let _ = t.join();
    }
    drop(app);
    wl::disconnect();
    let _ = std::fs::remove_file(runtime_file("sock"));
    log("quit");
    done
}

/// The loop: ends when Glassbar quits (Ok) or the connection to KWin breaks.
fn go(app: &mut App, bell: &Bell, mine: &Instance, signals: Option<&OwnedFd>) -> Result<(), String> {
    let mut drawn = -1e9;
    loop {
        wl::dispatch()?;
        wl::repeat_key();
        for e in wl::take_events() {
            event(app, e);
        }
        let posts = POSTS.lock().map(|mut p| std::mem::take(&mut *p)).unwrap_or_default();
        for (msg, w) in posts {
            message(app, msg, w);
        }
        for t in due() {
            timer(app, t);
        }
        if app.quit {
            return Ok(());
        }
        let mut until = f64::INFINITY;
        if app.bars.iter().any(|b| b.dirty) || (app.launcher.open && app.launcher.dirty) || (app.popup.kind.is_some() && app.popup.dirty) {
            if now() >= drawn + DRAW_EVERY {
                draw_all(app);
                drawn = now();
                if app.gfx.fading() {
                    start_anim_timer(app.main);
                }
                if !app.animating {
                    icon_places(app);
                }
            } else {
                until = drawn + DRAW_EVERY;
            }
        }
        tray::menu_gone(app);
        if wl::pending() || POSTS.lock().is_ok_and(|p| !p.is_empty()) {
            continue;
        }
        let Some(guard) = wl::prepare()? else { continue };
        until = until.min(next_due()).min(wl::next_repeat().unwrap_or(f64::INFINITY));
        let ms = if until.is_finite() { (until - now()).max(0.0).ceil() as i32 } else { -1 };
        let ready = wait(&[guard.connection_fd().as_raw_fd(), bell.fd(), mine.socket.as_raw_fd(), signals.map_or(-1, AsRawFd::as_raw_fd)], ms);
        if ready[0] {
            match guard.read() {
                Ok(_) => {}
                Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e.to_string()),
            }
        } else {
            drop(guard);
        }
        if ready[1] {
            bell.hush();
        }
        let mut buf = [0u8; 4096];
        while ready[2] && let Ok(n) = mine.socket.recv(&mut buf) {
            heard(app, &String::from_utf8_lossy(&buf[..n]));
        }
        if ready[3] {
            log("asked to end");
            app.quit = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timers_come_when_due_and_repeat_until_stopped() {
        set_timer(Timer::Trim, 0.0);
        set_timer(Timer::Status, 60_000.0);
        assert_eq!(due(), [Timer::Trim]);
        assert_eq!(due(), [Timer::Trim], "again, until it is stopped");
        assert!(next_due() <= now());
        stop_timer(Timer::Trim);
        assert!(due().is_empty() && next_due() > now() + 50_000.0);
        set_timer(Timer::Status, 0.0);
        assert_eq!(due(), [Timer::Status], "started again: only the new time counts");
        stop_timer(Timer::Status);
        assert_eq!(next_due(), f64::INFINITY);
    }
}
