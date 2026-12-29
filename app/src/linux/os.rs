//! What the shared code asks of the system, on Linux: our windows placed and shown (layer
//! surfaces, `linux/wl.rs`), what is in front, the pointer, Plasma's own things (its overview,
//! Spectacle, System Settings), dates in this person's words, and window previews from KWin's
//! pictures. The Windows build's `os.rs` answers the same.

use crate::draw::{Fit, Rect};
use crate::glass;
use crate::linux::wl::{self, Layer, Place, state};
use crate::linux::{behind, bus, clock, desktop, proc};
use crate::ui::{App, Bar, Launcher, Popup, PopupKind, size};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

/// A window of ours, by number (Wayland has none that programs could name windows by).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct Win(pub u32);

pub const MAIN: Win = Win(1);
pub const LAUNCHER: Win = Win(2);
pub const POPUP: Win = Win(3);

/// The dock on the `i`-th screen.
pub fn bar(i: usize) -> Win {
    Win(10 + i as u32)
}

/// Its strip along the bottom edge, which brings it out.
pub fn edge(i: usize) -> Win {
    Win(100 + i as u32)
}

/// What keeps its space free of maximized windows.
pub fn space(i: usize) -> Win {
    Win(200 + i as u32)
}

/// The dock, strip or space a window number stands for.
pub fn index(w: Win, first: Win) -> Option<usize> {
    w.0.checked_sub(first.0).map(|n| n as usize).filter(|n| *n < 90)
}

/// (Named as on Windows, for the shared code.)
#[allow(clippy::upper_case_acronyms)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RECT {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// The number other threads name a window by (`crate::post`).
pub fn id(w: Win) -> isize {
    w.0 as isize
}

/// Programs are not started as root from a dock: they ask for a password themselves.
pub const ADMIN: Option<&str> = None;
pub const LAUNCHER_NAME: &str = "Applications";
pub const START_MENU: bool = false;
/// (Plasma opens its list of notifications only from its own panel.)
pub const NOTIFICATIONS: bool = false;
pub const AUTOSTART: &str = "Start when you sign in";
pub const TASKBAR_LINK: Option<&str> = None;
pub const READING_APPS: &str = "Reading the installed apps…";
pub const TASK_MANAGER: &str = "System Monitor";

pub fn task_manager() -> crate::pins::Launch {
    crate::pins::Launch::AppId("org.kde.plasma-systemmonitor".into())
}

thread_local! {
    /// A full-screen window is in front: what comes out over it goes into the layer above.
    static OVER: Cell<bool> = const { Cell::new(false) };
    /// The screen of a full-screen window no dock may cover.
    static COVERED: Cell<Option<isize>> = const { Cell::new(None) };
    /// Where the docks and their edge strips were last put.
    static PLACED: RefCell<HashMap<Win, Place>> = RefCell::new(HashMap::new());
    static LAUNCHER_UP: Cell<bool> = const { Cell::new(false) };
    /// The pixels a dock keeps free along the bottom, by screen.
    static RESERVED: RefCell<HashMap<isize, i32>> = RefCell::new(HashMap::new());
    /// The previews drawn: each window's picture, by its number.
    static PREVIEWS: RefCell<HashMap<isize, u64>> = RefCell::new(HashMap::new());
}

// ---------- What is in front ----------

/// The screen covered by a program in front (a game, a video), and the screen whose dock steps
/// aside for a maximized window in front (when docks are always shown).
pub fn front_covers(app: &App) -> (Option<isize>, Option<isize>) {
    // A QA run looks at its own stand-ins alone.
    let front = crate::tasks::front().and_then(wl::window).filter(|w| !app.qa || crate::tasks::standin(w.pid));
    let on = front.as_ref().and_then(|w| wl::screen_at(w.geometry));
    // Sofa fills the screen but is a home screen, not a game: the dock comes out over it.
    let full = front.as_ref().filter(|w| !app.qa && !crate::apps::is_sofa(&w.app) && covers_screen(w, on));
    set_over(full.is_some());
    // With "Show over full-screen windows", only a game puts the dock away: a video or an app
    // filling the screen keeps it, as if it were not full screen.
    let over = app.store.flag("overFullScreen");
    let covered = full.filter(|w| !(over && !game(w))).and(on);
    COVERED.set(covered);
    // A maximized window in front, with the dock always shown: that screen's dock steps aside
    // and the window gets the whole screen.
    let always = !(app.store.flag("autoHide") && !app.qa);
    let zoomed = front.as_ref().filter(|w| always && full.is_none() && w.flags & state::MAXIMIZED != 0 && !crate::apps::is_sofa(&w.app)).and(on);
    (covered, zoomed)
}

/// Whether a window fills its whole screen: full screen by its own word, or a borderless one of
/// the screen's size. A maximized one does not count, though nothing may be reserved beside it.
fn covers_screen(w: &wl::Window, on: Option<isize>) -> bool {
    if w.flags & state::FULLSCREEN != 0 {
        return true;
    }
    if w.flags & state::MAXIMIZED != 0 {
        return false;
    }
    let area = glass::screens().into_iter().find(|s| Some(s.handle) == on).and_then(|s| wl::to_desktop(s.area));
    let (x, y, right, bottom) = (w.geometry.0, w.geometry.1, w.geometry.0 + w.geometry.2, w.geometry.1 + w.geometry.3);
    area.is_some_and(|a| x <= a.0 && y <= a.1 && right >= a.0 + a.2 && bottom >= a.1 + a.3)
}

/// Whether a full-screen window is a game's: started by Steam, Heroic, Lutris or Wine, or from a
/// game library's folder.
fn game(w: &wl::Window) -> bool {
    const LIBRARIES: [&str; 6] = ["/steamapps/", "/games/heroic/", "/epic games/", "/gog galaxy/games/", "/battle.net/", "/itch/apps/"];
    let app = w.app.to_lowercase();
    if app.starts_with("steam_app_") || app == "gamescope" || app.ends_with(".exe") {
        return true;
    }
    let exe = proc::exe(w.pid).to_lowercase();
    LIBRARIES.iter().any(|l| exe.contains(l)) || ["SteamAppId", "SteamGameId", "HEROIC_APP_NAME", "LUTRIS_GAME_UUID"].iter().any(|k| proc::env(w.pid, k).is_some())
}

/// A full-screen window came to the front or left it: docks and strips go into the layer that
/// shows over it, or back into the one it covers.
fn set_over(on: bool) {
    if OVER.replace(on) == on {
        return;
    }
    for (win, p) in PLACED.with_borrow(Clone::clone) {
        if wl::is_up(win) {
            wl::place(win, Place { layer: layer(), ..p });
        }
    }
}

fn layer() -> Layer {
    if OVER.get() { Layer::Overlay } else { Layer::Top }
}

// ---------- Our windows ----------

/// (KWin keeps the strip above other windows by itself.)
pub fn raise(_: Win) {}

/// The strip's top and height in pixels, above the screen's bottom: two logical pixels. The
/// pointer goes no lower than one logical pixel from the edge, which at 150 % is above the last
/// whole one.
fn strip_rows(bottom: i32, scale: f32) -> (i32, i32) {
    let h = (2.0 * scale).ceil().max(2.0) as i32;
    (bottom - h, h)
}

/// Puts the strip that brings a dock out along the bottom edge (`y`: its top), there to be
/// reached or not.
pub fn place_edge(e: Win, x: i32, y: i32, w: i32, armed: bool) {
    let (y, h) = strip_rows(y + 2, wl::scale_at(x));
    PLACED.with_borrow_mut(|p| p.insert(e, Place { x, y, w, h, blank: true, scope: "dock", ..Default::default() }));
    if armed {
        show_edge(e);
    } else if COVERED.get().is_some_and(|c| glass::screens().iter().any(|s| s.handle == c && x >= s.area.left && x < s.area.right)) {
        // (The bottom edge is the game's.)
        wl::hide(e);
    } else {
        // The dock comes out over it: until then the strip knows that the pointer is there.
        wl::hide_when_left(e);
    }
}

pub fn show_edge(e: Win) {
    if let Some(p) = PLACED.with_borrow(|p| p.get(&e).copied()) {
        wl::place(e, Place { layer: layer(), ..p });
    }
}

/// Moves a dock's window, showing or hiding it.
pub fn move_bar(win: Win, x: i32, y: i32, w: i32, h: i32, visible: bool) {
    if !visible || w <= 0 {
        PLACED.with_borrow_mut(|p| p.remove(&win));
        return wl::hide(win);
    }
    let s = wl::scale_at(x);
    // (The pointer against the edge of the screen is still on the dock, as it is on Windows'
    // own taskbar.)
    let p = Place { x, y, w, h, above: (size::ROOM * s) as i32, below: (size::GAP * s) as i32, layer: layer(), scope: "dock", ..Default::default() };
    PLACED.with_borrow_mut(|l| l.insert(win, p));
    wl::place(win, p);
}

/// Forgets a dock that is made again.
pub fn drop_bar(i: usize) {
    for w in [bar(i), edge(i), space(i)] {
        PLACED.with_borrow_mut(|p| p.remove(&w));
        wl::hide(w);
    }
}

/// Shows the pop-up at its place and size. A panel or a menu takes the keyboard (losing it tells
/// us that something else was clicked), unless the launcher has it.
pub fn show_popup(p: &Popup) {
    let s = p.scale;
    let panel = p.kind.as_ref().is_some_and(PopupKind::sticky);
    let label = matches!(p.kind, Some(PopupKind::Label(_)));
    let below = if panel || label { 0 } else { (10.0 * s) as i32 };
    wl::place(p.hwnd, Place { x: p.x, y: p.y, w: p.w, h: p.h, below, keyboard: panel && !LAUNCHER_UP.get(), input: !label, blur: crate::view::POPUP_R * s, scope: "dock", ..Default::default() });
}

pub fn hide(w: Win) {
    wl::hide(w);
}

/// Where the pointer is while it is over a window of ours; else far from all of them (Wayland
/// tells no more).
pub fn pointer() -> (i32, i32) {
    wl::pointer().unwrap_or((-1_000_000, -1_000_000))
}

/// The dock on the screen in use: the one the pointer is on, or the one KWin calls active.
pub fn bar_in_use(bars: &[Bar]) -> usize {
    if bars.len() < 2 {
        return 0;
    }
    let (x, _) = pointer();
    if let Some(i) = bars.iter().position(|b| x >= b.screen.area.left && x < b.screen.area.right) {
        return i;
    }
    let name = bus::call(bus::session(), "org.kde.KWin", "/KWin", "org.kde.KWin", "activeOutputName", &()).ok().and_then(|m| m.body().deserialize::<String>().ok());
    bars.iter().position(|b| name.is_some() && wl::screen_name(b.screen.handle) == name).unwrap_or(0)
}

/// (KWin gives the keyboard back to the window that had it when the launcher goes.)
pub fn remember_front(app: &mut App) {
    app.launcher.before = 0;
}

/// Shows the launcher at its place; KWin gives it the keyboard. It goes in the layer below the
/// pop-ups': in one layer KWin puts the window with the keyboard on top, over the launcher's own
/// menus. (A full-screen window loses its place above that layer with the keyboard.)
pub fn show_launcher(l: &Launcher) {
    LAUNCHER_UP.set(true);
    wl::place(l.hwnd, Place { x: l.x, y: l.y, w: l.w, h: l.h, layer: Layer::Top, keyboard: true, blur: crate::view::PANEL_R * l.scale, scope: "dock", ..Default::default() });
}

pub fn hide_launcher(app: &mut App) {
    LAUNCHER_UP.set(false);
    wl::hide(app.launcher.hwnd);
}

/// Whether the launcher is open: no other window counts as the one in front then.
pub fn launcher_up() -> bool {
    LAUNCHER_UP.get()
}

/// (Our windows are only left out of our own pictures: anyone else's show them.)
pub fn allow_capture(_: &App, _: usize) {}

/// Keeps in mind what a dock reserves along the bottom of its screen (`work_area_at`).
pub fn set_reserved(screen: isize, px: i32) {
    RESERVED.with_borrow_mut(|r| if px > 0 { r.insert(screen, px) } else { r.remove(&screen) });
}

/// The screen a point is on, less what our dock reserves there.
pub fn work_area_at(x: i32, y: i32) -> RECT {
    let screens = glass::screens();
    let on = screens.iter().find(|s| x >= s.area.left && x < s.area.right && y >= s.area.top && y < s.area.bottom);
    let Some(s) = on.or_else(|| screens.iter().find(|s| x >= s.area.left && x < s.area.right)).or(screens.first()) else { return RECT::default() };
    let kept = RESERVED.with_borrow(|r| r.get(&s.handle).copied().unwrap_or(0));
    RECT { bottom: s.area.bottom - kept, ..s.area }
}

// ---------- Previews ----------

fn preview_key(window: isize) -> String {
    format!("thumb:{window}")
}

/// Previews of windows in the pop-up, each fitted into its place: KWin's pictures of them, taken
/// again every second while they are on show; the app's icon until the first is there.
pub fn place_thumbnails(app: &mut App, places: &[(isize, Rect)]) {
    let asked: Vec<_> = places.iter().filter_map(|(w, r)| Some((*w, wl::window(*w)?.uuid, (r.w.max(1.0) as usize, r.h.max(1.0) as usize)))).collect();
    behind::preview(&asked);
    let gone: Vec<isize> = PREVIEWS.with_borrow(|p| p.keys().copied().filter(|w| !places.iter().any(|(x, _)| x == w)).collect());
    for w in gone {
        app.gfx.drop_raw(&preview_key(w));
        PREVIEWS.with_borrow_mut(|p| p.remove(&w));
    }
    let icon = match &app.popup.kind {
        Some(PopupKind::Previews { item, .. }) => app.items.get(*item).and_then(|it| app.icon_of(&it.icon_key).cloned()),
        _ => None,
    };
    for (w, r) in places {
        let key = preview_key(*w);
        if let Some((n, shot)) = behind::previewed(*w)
            && PREVIEWS.with_borrow_mut(|p| p.insert(*w, n)) != Some(n)
        {
            app.gfx.put_raw(&key, shot.w as u32, shot.h as u32, &shot.px);
        }
        if let Some((pw, ph)) = app.gfx.raw_size(&key) {
            let k = (r.w / pw as f32).min(r.h / ph as f32).min(1.0);
            let (dw, dh) = ((pw as f32 * k).round(), (ph as f32 * k).round());
            app.gfx.raw(&key, Rect { x: (r.x + (r.w - dw) / 2.0).round(), y: (r.y + (r.h - dh) / 2.0).round(), w: dw, h: dh }, 1.0);
        } else if let Some(i) = &icon {
            let n = (48.0 * app.popup.scale).min(r.h * 0.6);
            app.gfx.image(i, Rect { x: r.x + (r.w - n) / 2.0, y: r.y + (r.h - n) / 2.0, w: n, h: n }, Fit::Contain, 0.0, 1.0);
        }
    }
    app.popup.thumbs = places.iter().map(|(w, _)| *w).collect();
}

/// No previews are on show any more: no more pictures are taken.
pub fn drop_thumbnails(p: &mut Popup) {
    if !p.thumbs.is_empty() {
        p.thumbs.clear();
        behind::preview(&[]);
    }
}

// ---------- Plasma's own things ----------

/// The shortcuts the dock's buttons stand for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Keys {
    /// (Windows' Start button menu: Plasma has none.)
    StartMenu,
    /// KWin's overview (Meta+W): every window and virtual desktop.
    TaskView,
    /// Meta+D.
    Desktop,
    /// Spectacle, to pick a part of the screen.
    Capture,
}

/// Does what one of Plasma's shortcuts does (a QA run only logs it).
pub fn press(k: Keys) {
    crate::log(&format!("action keys {k:?}"));
    if crate::qa() {
        return;
    }
    match k {
        Keys::StartMenu => {}
        Keys::TaskView => bus::send("org.kde.kglobalaccel", "/component/kwin", "org.kde.kglobalaccel.Component", "invokeShortcut", ("Overview",)),
        Keys::Desktop => wl::toggle_desktop(),
        Keys::Capture => {
            crate::platform::run(&["spectacle".into(), "--region".into()], None, "org.kde.spectacle");
        }
    }
}

/// The pages of System Settings the panels link to.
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
        Page::Settings | Page::Taskbar => "systemsettings",
        Page::Network | Page::Wifi => "systemsettings kcm_networkmanagement",
        Page::Sound => "systemsettings kcm_pulseaudio",
    });
}

/// Opens the file manager with a program's file selected.
pub fn open_location(exe: &str) {
    crate::log(&format!("action location {exe}"));
    if crate::qa() {
        return;
    }
    crate::platform::show_file(exe.to_owned());
}

/// A file's address, as D-Bus services and drops name files.
pub fn file_uri(path: &str) -> String {
    let mut out = String::from("file://");
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The file an address names, on this computer.
pub fn file_of(uri: &str) -> Option<String> {
    let path = uri.strip_prefix("file://")?;
    let path = &path[path.find('/')?..];
    let b = path.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| path.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())).flatten();
        out.push(hex.unwrap_or(b[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8(out).ok()
}

/// The files an app opened lately, as (name, path): the list KDE's and GNOME's programs share.
pub fn recent_documents(app_id: Option<&str>) -> Vec<(String, String)> {
    let Some(id) = app_id.filter(|_| !crate::qa()) else { return Vec::new() };
    let Ok(text) = std::fs::read_to_string(desktop::data_home().join("recently-used.xbel")) else { return Vec::new() };
    let program = desktop::by_id(id).map(|e| e.program()).unwrap_or_default();
    let mut found = recent_of(&text, id, &program);
    found.retain(|(_, path)| std::path::Path::new(path).exists());
    found.truncate(8);
    found
}

/// The files `recently-used.xbel` lists for an app, the latest first.
fn recent_of(xbel: &str, id: &str, program: &str) -> Vec<(String, String)> {
    let Ok(doc) = resvg::usvg::roxmltree::Document::parse(xbel) else { return Vec::new() };
    let last = id.rsplit('.').next().unwrap_or(id);
    let mut out: Vec<(&str, String)> = Vec::new();
    for b in doc.descendants().filter(|n| n.tag_name().name() == "bookmark") {
        let by = b.descendants().any(|a| {
            // (KDE's programs name their desktop entry, GTK's themselves and their command line.)
            let name = a.attribute("name").unwrap_or("");
            let exec = a.attribute("exec").unwrap_or("").trim_matches('\'').split_whitespace().next().unwrap_or("");
            let exec = exec.rsplit('/').next().unwrap_or("");
            a.tag_name().name() == "application" && (name.eq_ignore_ascii_case(id) || name.eq_ignore_ascii_case(last) || (!program.is_empty() && exec.eq_ignore_ascii_case(program)))
        });
        if by && let Some(path) = b.attribute("href").and_then(file_of) {
            out.push((b.attribute("modified").or(b.attribute("visited")).unwrap_or(""), path));
        }
    }
    out.sort_by(|a, b| b.0.cmp(a.0));
    out.into_iter().map(|(_, p)| (p.rsplit('/').next().unwrap_or(&p).to_owned(), p)).collect()
}

// ---------- Dates in this person's words ----------

pub fn long_date() -> String {
    clock::long_date()
}

/// Today, as (year, month 1-12, day).
pub fn today() -> (i32, u32, u32) {
    clock::today()
}

/// The first day of the week, 0 for Sunday … 6 for Saturday.
pub fn first_weekday() -> u32 {
    clock::first_weekday()
}

/// A date, with a format as Windows writes them ("MMMM yyyy", "ddd").
pub fn date_text(y: i32, m: u32, d: u32, format: &str) -> String {
    clock::date_text(y, m, d, format)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pointer_reaches_the_strip_at_every_scale() {
        for (bottom, scale) in [(900, 1.0f32), (900, 1.5), (1440, 1.25), (1440, 1.1), (2160, 1.75), (2160, 2.0)] {
            let (top, _) = strip_rows(bottom, scale);
            let k = f64::from(scale);
            // Its place in logical pixels, moved by KWin to a whole pixel of the screen.
            let top = ((f64::from(top) / k).round() * k).round() / k;
            assert!(top <= f64::from(bottom) / k - 1.0, "{scale}: {top}");
        }
    }

    #[test]
    fn addresses_name_files_and_back() {
        assert_eq!(file_uri("/home/me/a b.txt"), "file:///home/me/a%20b.txt");
        assert_eq!(file_of("file:///home/me/a%20b.txt").as_deref(), Some("/home/me/a b.txt"));
        assert_eq!(file_of("file:///x%zz").as_deref(), Some("/x%zz"), "not an escape: kept");
        assert_eq!(file_of("https://example.com/a"), None);
    }

    #[test]
    fn recent_files_belong_to_the_app_that_opened_them() {
        let x = r#"<?xml version="1.0" encoding="UTF-8"?>
<xbel version="1.0" xmlns:bookmark="http://www.freedesktop.org/standards/desktop-bookmarks" xmlns:mime="http://www.freedesktop.org/standards/shared-mime-info">
<bookmark href="file:///d/old.txt" modified="2026-01-01T00:00:00Z"><info><metadata owner="http://freedesktop.org"><bookmark:applications><bookmark:application name="org.kde.kate" exec="kate %u" count="1"/></bookmark:applications></metadata></info></bookmark>
<bookmark href="file:///d/new%20one.txt" modified="2026-02-01T00:00:00Z"><info><metadata owner="http://freedesktop.org"><bookmark:applications><bookmark:application name="Kate" exec="'/usr/bin/kate %u'" count="1"/></bookmark:applications></metadata></info></bookmark>
<bookmark href="file:///d/other.png" modified="2026-03-01T00:00:00Z"><info><metadata owner="http://freedesktop.org"><bookmark:applications><bookmark:application name="Image Viewer" exec="'eog %u'" count="1"/></bookmark:applications></metadata></info></bookmark>
</xbel>"#;
        let names: Vec<String> = recent_of(x, "org.kde.kate", "kate").into_iter().map(|(n, _)| n).collect();
        assert_eq!(names, ["new one.txt", "old.txt"]);
        assert_eq!(recent_of(x, "org.gnome.eog", "eog"), [("other.png".into(), "/d/other.png".into())]);
        assert!(recent_of(x, "firefox", "").is_empty());
    }

    #[test]
    fn window_numbers_tell_docks_strips_and_spaces_apart() {
        assert_eq!((index(bar(2), bar(0)), index(edge(1), edge(0)), index(space(0), space(0))), (Some(2), Some(1), Some(0)));
        assert_eq!((index(LAUNCHER, bar(0)), index(edge(0), bar(0)), index(space(3), edge(0))), (None, None, None));
    }
}
