//! Glassbar's state and behaviour: the dock on each screen, its buttons (pinned and open apps),
//! the launcher, the pop-ups (window previews, names, hidden tray icons), the menus, and what
//! each click, key and Windows event does. Drawing is in `view.rs`.

use crate::apps::{self, Entry, IconSource, Icons, Launch, Pin};
use crate::draw::Rect;
use crate::gfx::{Gfx, Surface};
use crate::glass::{self, Screen};
use crate::search::{self, Found, Kind};
use crate::status::{self, Status};
use crate::store::Store;
use crate::tasks::Tracker;
use crate::tray::{self, Press};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use windows::Win32::Foundation::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// The dock's measures in device-independent pixels (scaled by each screen's DPI).
pub mod size {
    pub const BAR_H: f32 = 64.0;
    pub const GAP: f32 = 8.0;
    pub const PAD: f32 = 8.0;
    pub const SLOT: f32 = 52.0;
    pub const ICON: f32 = 38.0;
    /// The room above the dock its glass swells into under the pointer.
    pub const ROOM: f32 = 12.0;
    pub const SMALL_SLOT: f32 = 34.0;
    pub const SEP: f32 = 16.0;
    pub const LAUNCHER_W: f32 = 620.0;
    pub const LAUNCHER_H: f32 = 600.0;
    pub const ROW_H: f32 = 42.0;
    pub const HEADER_H: f32 = 30.0;
    pub const THUMB_W: f32 = 220.0;
    pub const THUMB_H: f32 = 132.0;
}

/// A place on the dock.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Spot {
    Launcher,
    TaskView,
    Item(usize),
    Chevron,
    Tray(usize),
    Net,
    Volume,
    Battery,
    Clock,
    /// What is playing: its art and title (opens the control center).
    Media,
    /// Play or pause what is playing.
    MediaPlay,
    /// Sofa, the couch home screen (when it is installed): opens it or brings it forward.
    Sofa,
    /// The control center's own button (the network and speaker open their pages).
    Control,
}

impl Spot {
    /// The number a QA run names it by.
    pub fn code(self) -> usize {
        match self {
            Spot::Item(i) => i,
            Spot::Launcher => 1000,
            Spot::TaskView => 1001,
            Spot::Chevron => 1002,
            Spot::Net => 1003,
            Spot::Volume => 1004,
            Spot::Battery => 1005,
            Spot::Clock => 1006,
            Spot::Media => 1007,
            Spot::MediaPlay => 1008,
            Spot::Sofa => 1009,
            Spot::Control => 1010,
            Spot::Tray(i) => 2000 + i,
        }
    }
    pub fn from_code(c: usize) -> Option<Spot> {
        Some(match c {
            0..=999 => Spot::Item(c),
            1000 => Spot::Launcher,
            1001 => Spot::TaskView,
            1002 => Spot::Chevron,
            1003 => Spot::Net,
            1004 => Spot::Volume,
            1005 => Spot::Battery,
            1006 => Spot::Clock,
            1007 => Spot::Media,
            1008 => Spot::MediaPlay,
            1009 => Spot::Sofa,
            1010 => Spot::Control,
            2000..=2999 => Spot::Tray(c - 2000),
            _ => return None,
        })
    }
}

pub struct Bar {
    pub hwnd: HWND,
    pub surface: Option<Surface>,
    pub screen: Screen,
    /// The window's place on the screen, in pixels.
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    /// Where each button was drawn (window pixels).
    pub hits: Vec<(Spot, Rect)>,
    pub appbar: bool,
    /// A program covers this screen (a game, a video): the dock steps aside.
    pub covered: bool,
    /// Auto-hide: the dock is out (the pointer reached the bottom edge).
    pub out: bool,
    /// A maximized window is in front on this screen while the dock is always shown: the dock
    /// steps aside as with auto-hide (the pointer at the bottom edge brings it out) and gives
    /// its reserved space to the window.
    pub maxed: bool,
    /// The invisible strip along the bottom edge that brings an auto-hidden dock out.
    pub edge: Option<HWND>,
    pub dirty: bool,
    /// The blurred wallpaper behind the dock's strip, and where the glass picture made from
    /// it was last made for (x, y, w, h).
    pub backdrop: Option<crate::liquid::Backdrop>,
    pub glass_at: (i32, i32, i32, i32),
    /// Auto-hide's slide: 0 down out of sight, 1 up; how far down the window is now (pixels),
    /// and when the slide last stepped.
    pub shown: f32,
    pub slide_y: i32,
    pub slid_at: f64,
    /// The live picture of what is behind the dock (desktop duplication), when Windows gives
    /// one (it also holds the launcher's and the panel's part of the screen while they are
    /// open); when it last failed to open; the shape its glass maps were made for.
    pub behind: Option<crate::gfx::Behind>,
    pub behind_tried: f64,
    pub maps_for: Option<crate::liquid::Shape>,
    /// The maps of the pane at rest, kept so a swell only redoes the columns it reaches.
    pub rest_maps: Option<(crate::liquid::Shape, crate::liquid::Maps)>,
    /// Whether the live glass has had a picture yet (logged once).
    pub glass_seen: bool,
    /// The room above the pane (pixels) the liquid swells into: the window is that much taller
    /// than the dock, which sits at its bottom.
    pub room: i32,
    /// The pointer's weight on the glass: where the pointer is (window pixels, None when off the
    /// dock); where the thick spot under it has got to and how fast it moves (a spring: it lags,
    /// and wobbles when the pointer stops); how high the top edge swells (a spring too); how far
    /// it is all shown (0..1); and when it last moved.
    pub pointer: Option<(f32, f32)>,
    pub warp_at: (f32, f32),
    pub warp_v: (f32, f32),
    pub swell: f32,
    pub swell_v: f32,
    pub weight_on: f32,
    pub weight_t: f64,
}

/// A dock button: a pinned app, an open app, or both.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub key: String,
    pub name: String,
    pub pin: Option<usize>,
    pub entry: Option<usize>,
    pub windows: Vec<isize>,
    pub exe: Option<String>,
    pub aumid: Option<String>,
    pub icon_key: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PopupSpot {
    /// A menu's row (`menu_rows`).
    Menu(usize),
    /// The network page: a wired adapter's switch.
    Wired(usize),
    /// The network page: a Wi-Fi network.
    Wlan(usize),
    /// The dock page: a switch (`setting::…`).
    Setting(u8),
    /// The dock page: a web search engine (`WEB`, then off).
    Engine(usize),
    Window(usize),
    Close(usize),
    Tray(usize),
    /// A button of the control center or the calendar (`tile::…`).
    Tile(u8),
    /// A slider of the control center (`slider::…`).
    Slider(u8),
    /// The calendar's previous (-1) or next (1) month.
    Month(i32),
    /// The sound page: an output to play the sound on.
    Output(usize),
    /// The sound page: an app's mute button.
    AppMute(usize),
    /// The power panel: lock, sign out, sleep, restart, shut down.
    Power(usize),
}

/// The control center's and calendar's buttons.
pub mod tile {
    pub const WIFI: u8 = 0;
    pub const BLUETOOTH: u8 = 1;
    pub const MUTE: u8 = 2;
    pub const CAPTURE: u8 = 3;
    pub const SETTINGS: u8 = 4;
    pub const POWER: u8 = 5;
    pub const PREVIOUS: u8 = 7;
    pub const PLAY: u8 = 8;
    pub const NEXT: u8 = 9;
    pub const NOTIFICATIONS: u8 = 10;
    pub const TODAY: u8 = 11;
    /// The dock and power pages' back arrow.
    pub const BACK: u8 = 14;
    /// The sound page's link to Settings' sound page.
    pub const MORE_SOUND: u8 = 15;
    /// The network page's link to Settings' network page.
    pub const MORE_NETWORK: u8 = 21;
    /// The dock page's link to Settings' taskbar page.
    pub const MORE_TASKBAR: u8 = 22;
    /// The network page's Wi-Fi switch.
    pub const WIFI_SWITCH: u8 = 23;
}

/// The dock page's switches.
pub mod setting {
    pub const ALWAYS_SHOW: u8 = 0;
    pub const ALL_DISPLAYS: u8 = 1;
    pub const AUTOSTART: u8 = 2;
    pub const OVER_FULL_SCREEN: u8 = 3;
}

pub mod slider {
    pub const VOLUME: u8 = 0;
    pub const BRIGHTNESS: u8 = 1;
    /// The sound page's app sliders: `APP + n` for the n-th app.
    pub const APP: u8 = 16;
}

#[derive(Clone, Debug, PartialEq)]
pub enum PopupKind {
    Label(String),
    Previews { item: usize, windows: Vec<(isize, String)> },
    Overflow,
    /// Wi-Fi, Bluetooth, sound, brightness, what is playing, power.
    Control,
    /// The month (`month` months from this one), today's date and time.
    Calendar { month: i32 },
    /// The control center's second page: the outputs and each app's volume.
    Sound,
    /// Lock, sign out, sleep, restart, shut down: a page of the control center (`back`), or a
    /// panel of its own over the launcher's power button.
    Power { back: bool },
    /// The control center's network page: wired adapters and Wi-Fi networks.
    Network,
    /// The control center's dock page: the dock's few settings.
    Dock,
    /// A menu (`App::menu`), drawn as glass like the panels.
    Menu,
}

impl PopupKind {
    /// A panel stays open until clicked off, not just pointed off.
    pub fn sticky(&self) -> bool {
        matches!(self, PopupKind::Control | PopupKind::Calendar { .. } | PopupKind::Sound | PopupKind::Power { .. } | PopupKind::Network | PopupKind::Dock | PopupKind::Menu)
    }
    /// A page of the control center (it keeps its bottom edge when it changes size).
    pub fn page(&self) -> bool {
        matches!(self, PopupKind::Control | PopupKind::Sound | PopupKind::Power { back: true } | PopupKind::Network | PopupKind::Dock)
    }
}

pub struct Popup {
    pub hwnd: HWND,
    pub surface: Option<Surface>,
    pub kind: Option<PopupKind>,
    pub bar: usize,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub scale: f32,
    pub hits: Vec<(PopupSpot, Rect)>,
    pub hover: Option<PopupSpot>,
    pub thumbs: Vec<isize>,
    pub dirty: bool,
    /// The slider being dragged.
    pub slide: Option<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LSpot {
    Row(usize),
    Power,
}

pub struct Launcher {
    pub hwnd: HWND,
    pub surface: Option<Surface>,
    pub open: bool,
    pub query: String,
    pub rows: Vec<Found>,
    /// Where each section starts, and its title (the empty launcher: Recent, All apps).
    pub sections: Vec<(usize, &'static str)>,
    pub sel: usize,
    pub scroll: f32,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub scale: f32,
    pub hits: Vec<(LSpot, Rect)>,
    pub hover: Option<LSpot>,
    pub dirty: bool,
    pub opened_at: f64,
    /// The window in front before the launcher opened: it gets the keyboard back when the
    /// launcher closes with the keyboard still in it (Esc, Win again), instead of whichever
    /// window Windows picks next.
    pub before: isize,
    /// When the Windows key last opened or closed it (ms).
    pub toggled_at: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum IconState {
    Pending,
    Ready(PathBuf),
    Failed,
}

/// What a menu was opened on.
#[derive(Clone, Debug, PartialEq)]
pub enum MenuOn {
    Item(usize),
    Bar,
    LauncherRow(usize),
}

/// Menu command numbers.
pub mod cmd {
    pub const OPEN_NEW: u32 = 1;
    pub const PIN: u32 = 2;
    pub const CLOSE: u32 = 3;
    pub const ADMIN: u32 = 4;
    pub const LOCATION: u32 = 5;
    pub const TASK_MANAGER: u32 = 20;
    pub const TASKBAR_SETTINGS: u32 = 21;
    pub const AUTO_HIDE: u32 = 22;
    pub const ALL_DISPLAYS: u32 = 23;
    pub const AUTOSTART: u32 = 24;
    pub const WEB_BING: u32 = 25;
    pub const WEB_GOOGLE: u32 = 26;
    pub const WEB_DDG: u32 = 27;
    pub const WEB_OFF: u32 = 28;
    pub const QUIT: u32 = 29;
    /// The dock page of the control center.
    pub const DOCK_SETTINGS: u32 = 30;
    /// Show the dock over full-screen windows (videos, apps), not over games.
    pub const OVER_FULL_SCREEN: u32 = 31;

    pub const RECENT: u32 = 1000;
}

pub const WEB: [(u32, &str, &str); 3] = [
    (cmd::WEB_BING, "Bing", "https://www.bing.com/search?q=%s"),
    (cmd::WEB_GOOGLE, "Google", "https://www.google.com/search?q=%s"),
    (cmd::WEB_DDG, "DuckDuckGo", "https://duckduckgo.com/?q=%s"),
];

/// A menu line: command (0: a separator), text, a check mark, and what is drawn before the text:
/// a line icon, or a picture (an app's icon).
#[derive(Clone, Debug, PartialEq)]
pub struct MenuLine {
    pub cmd: u32,
    pub text: String,
    pub checked: bool,
    pub icon: Option<&'static str>,
    pub image: Option<PathBuf>,
    /// An on/off setting: drawn with a switch (on: `checked`).
    pub toggle: bool,
}

fn line(cmd: u32, text: &str) -> MenuLine {
    MenuLine { cmd, text: text.into(), checked: false, icon: None, image: None, toggle: false }
}

fn with_icon(cmd: u32, text: &str, icon: &'static str) -> MenuLine {
    MenuLine { icon: Some(icon), ..line(cmd, text) }
}

fn toggle(cmd: u32, text: &str, icon: &'static str, on: bool) -> MenuLine {
    MenuLine { checked: on, toggle: true, ..with_icon(cmd, text, icon) }
}

fn sep() -> MenuLine {
    line(0, "")
}

pub struct App {
    pub qa: bool,
    pub data: PathBuf,
    pub cache: PathBuf,
    pub store: Store,
    pub gfx: Gfx,
    pub main: HWND,
    pub bars: Vec<Bar>,
    pub launcher: Launcher,
    pub popup: Popup,
    pub tracker: Tracker,
    pub entries: Vec<Entry>,
    pub pins: Vec<Pin>,
    pub items: Vec<Item>,
    pub icons: Icons,
    pub icon_files: HashMap<String, IconState>,
    pub status: Status,
    pub tray: Vec<tray::Icon>,
    /// The spot under the pointer, and on which dock.
    pub hover: Option<(usize, Spot)>,
    /// A press on a dock button, waiting to become a click or a drag: (dock, spot, x).
    pub press: Option<(usize, Spot, i32)>,
    /// A pinned button being dragged: its pin index.
    pub drag: Option<usize>,
    pub menu: Vec<MenuLine>,
    pub menu_on: Option<MenuOn>,
    /// When each window was last in front (cycling through an app's windows).
    pub last_active: HashMap<isize, f64>,
    pub recent_docs: Vec<(String, String)>,
    pub quit: bool,
    pub frames: u64,
    /// Each button's magnification (1.0 at rest), and when it was last stepped.
    pub mag: Vec<f32>,
    pub mag_at: f64,
    /// Something is still moving: draw again next frame.
    pub animating: bool,
    pub media: crate::media::Media,
    pub playing: Option<crate::media::NowPlaying>,
    pub controls: crate::controls::Controls,
    /// The sound page's outputs and apps, read while it is open.
    pub mixer: crate::mixer::Mixer,
    /// A controller is driving the dock: the spot its focus ring is on (`pad_button`).
    pub pad: Option<Spot>,
    pub mixer_at: std::time::Instant,
    /// Sofa's program, when it is installed (QA: a made-up path), and its open windows.
    pub sofa: Option<std::path::PathBuf>,
    pub sofa_windows: Vec<isize>,
    /// The dock button that opened the control center's page in view (it alone shows as on).
    pub page_spot: Option<Spot>,
}

pub fn now() -> f64 {
    crate::now()
}

impl App {
    pub fn scale(&self, bar: usize) -> f32 {
        self.bars.get(bar).map_or(1.0, |b| b.screen.scale)
    }

    // ---------- Settings ----------

    pub fn web_search(&self) -> String {
        self.store.setting("webSearch").and_then(Value::as_str).unwrap_or("").to_owned()
    }

    pub fn recent(&self) -> Vec<String> {
        self.store.list("recent").iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()
    }

    fn remember(&mut self, app_id: &str) {
        let mut r = self.recent();
        r.retain(|x| x != app_id);
        r.insert(0, app_id.to_owned());
        r.truncate(12);
        self.store.set_list("recent", r.into_iter().map(Value::from).collect());
        self.store.flush();
    }

    pub fn save_pins(&mut self) {
        let list = self.pins.iter().map(Pin::to_json).collect();
        self.store.set_list("pins", list);
        self.store.flush();
    }

    // ---------- Dock buttons ----------

    /// Builds the buttons from the pins and the open windows. Returns true when they changed.
    pub fn rebuild(&mut self) -> bool {
        let mut items: Vec<Item> = Vec::new();
        for (i, p) in self.pins.iter().enumerate() {
            let entry = self.entries.iter().position(|e| p.app_id.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(&e.app_id)) || (p.app_id.is_none() && p.exe.is_some() && e.exe == p.exe));
            items.push(Item { key: format!("pin:{i}"), name: p.name.clone(), pin: Some(i), entry, windows: Vec::new(), exe: p.exe.clone(), aumid: p.app_id.clone(), icon_key: format!("pin:{}", Launch::of_pin(p).map(|l| l.describe()).unwrap_or_default()) });
        }
        // Sofa's windows belong to its own button, not to a button of their own.
        self.sofa_windows = self.tracker.tasks.iter().filter(|t| self.sofa.is_some() && apps::is_sofa(&t.exe)).map(|t| t.hwnd).collect();
        for t in self.tracker.tasks.iter().filter(|t| !self.sofa_windows.contains(&t.hwnd)) {
            // Several pins can match one program's window (each with its own app ID): the best
            // match wins, the window's own app ID first, then a pin that names only the program.
            let rank = |it: &Item| -> Option<u8> {
                match it.pin {
                    Some(pi) => {
                        let p = &self.pins[pi];
                        if !apps::belongs(p.app_id.as_deref(), p.exe.as_deref(), t) {
                            return None;
                        }
                        Some(match (p.app_id.as_deref(), t.aumid.as_deref()) {
                            (Some(a), Some(w)) if a.eq_ignore_ascii_case(w) => 0,
                            (None, _) => 1,
                            (Some(a), _) if apps::path_like(a) => 1,
                            _ => 2,
                        })
                    }
                    None => (it.key == t.group()).then_some(0),
                }
            };
            let owner = items.iter().enumerate().filter_map(|(i, it)| rank(it).map(|r| (r, i))).min().map(|(_, i)| i);
            match owner {
                Some(o) => items[o].windows.push(t.hwnd),
                None => {
                    let entry = self.entries.iter().position(|e| apps::belongs(Some(&e.app_id), e.exe.as_deref(), t));
                    let name = entry.map(|e| self.entries[e].name.clone()).unwrap_or_else(|| if t.exe.is_empty() || self.qa { t.title.clone() } else { apps::program_name(&t.exe) });
                    items.push(Item { key: t.group(), name, pin: None, entry, windows: vec![t.hwnd], exe: (!t.exe.is_empty()).then(|| t.exe.clone()), aumid: t.aumid.clone(), icon_key: t.group() });
                }
            }
        }
        for it in &items {
            self.want_icon(it);
        }
        let changed = items != self.items;
        self.items = items;
        changed
    }

    /// Asks the `icons` thread for a button's icon if it has none yet.
    fn want_icon(&mut self, it: &Item) {
        if let Some(e) = it.entry.and_then(|e| self.entries.get(e))
            && let Some(png) = &e.icon
            && png.exists()
        {
            self.icon_files.insert(it.icon_key.clone(), IconState::Ready(png.clone()));
            return;
        }
        if self.icon_files.contains_key(&it.icon_key) {
            return;
        }
        let saved = apps::icon_file(&self.cache, &it.icon_key);
        if saved.exists() {
            self.icon_files.insert(it.icon_key.clone(), IconState::Ready(saved));
            return;
        }
        let mut sources = Vec::new();
        if let Some(pi) = it.pin {
            let p = &self.pins[pi];
            if let Some(l) = &p.link {
                sources.push(IconSource::Shell(l.clone()));
            }
            if let Some(a) = &p.app_id {
                sources.push(IconSource::Shell(format!("shell:AppsFolder\\{a}")));
            }
        } else if let Some(a) = &it.aumid {
            sources.push(IconSource::Shell(format!("shell:AppsFolder\\{a}")));
        }
        // QA's stand-ins are all glassbar.exe; the icon they were given is on the window.
        if self.qa
            && let Some(&w) = it.windows.first()
        {
            sources.push(IconSource::Window(crate::tasks::window_icon(w)));
        }
        if let Some(e) = &it.exe {
            sources.push(IconSource::Exe(e.clone()));
            sources.push(IconSource::Shell(e.clone()));
        }
        if let Some(&w) = it.windows.first() {
            sources.push(IconSource::Window(crate::tasks::window_icon(w)));
        }
        self.icon_files.insert(it.icon_key.clone(), IconState::Pending);
        self.icons.ask(&it.icon_key, sources);
    }

    /// Icons the `icons` thread saved.
    pub fn icons_ready(&mut self) {
        for (key, file) in self.icons.take() {
            self.icon_files.insert(key, file.map_or(IconState::Failed, IconState::Ready));
        }
        self.dirty_bars();
    }

    pub fn icon_of(&self, key: &str) -> Option<&PathBuf> {
        match self.icon_files.get(key) {
            Some(IconState::Ready(p)) => Some(p),
            _ => None,
        }
    }

    /// The window of an item that is in front, if any.
    pub fn active_window(&self, i: usize) -> Option<isize> {
        self.items.get(i)?.windows.iter().copied().find(|w| *w == self.tracker.foreground)
    }

    pub fn flashing(&self, i: usize) -> bool {
        self.items.get(i).is_some_and(|it| it.windows.iter().any(|w| self.tracker.flashing.contains(w)))
    }

    /// Windows changed (the shell hook, a foreground or minimize event).
    pub fn windows_changed(&mut self) {
        let fg_before = self.tracker.foreground;
        let changed = self.tracker.refresh();
        if self.tracker.foreground != fg_before {
            self.last_active.insert(self.tracker.foreground, now());
        }
        let rebuilt = self.rebuild();
        if changed || rebuilt {
            self.dirty_bars();
            if let Some(PopupKind::Previews { item, .. }) = self.popup.kind.clone() {
                self.show_previews(item);
            }
        }
        self.check_covered();
    }

    pub fn dirty_bars(&mut self) {
        for b in &mut self.bars {
            b.dirty = true;
        }
    }

    // ---------- Screens ----------

    /// Whether the program in front covers a whole screen (a game, a video): the dock on that
    /// screen steps aside until it does not.
    pub fn check_covered(&mut self) {
        // The window in front now (the tracker's may lag behind a game taking the screen).
        // SAFETY: reads which window is in front.
        let now_fg = unsafe { GetForegroundWindow() }.0 as isize;
        let fg = if now_fg != 0 { now_fg } else { self.tracker.foreground };
        // Full screen as Windows sees it too (a game, a presentation), as the taskbar does.
        // (Not for Sofa, which Windows may also count as full screen: see covers_screen.)
        let sofa = fg != 0 && crate::tasks::class_of(HWND(fg as *mut _)) == "SofaNative";
        // Windows' own overlays (the input experience behind the emoji panel and the touch
        // keyboard, Start, search) can be in front as a screen-sized window that shows nothing:
        // Windows then reports full screen too, but no program is. The dock stays usable.
        let overlay = fg != 0 && shell_overlay(HWND(fg as *mut _));
        let busy = !self.qa && !sofa && !overlay && crate::platform::full_screen_busy();
        // With "Show over full-screen windows", only a game (or a presentation) puts the dock
        // away: a video or an app filling the screen keeps it, as if it were not full screen.
        let over = self.store.flag("overFullScreen");
        let full = fg != 0 && !self.qa && (busy || (covers_screen(HWND(fg as *mut _)) && !(over && !game_window(HWND(fg as *mut _)))));
        let on = if full { glass::screen_of_window(HWND(fg as *mut _)).map(|s| s.handle) } else { None };
        // A maximized program window in front, with the dock always shown: that screen's dock
        // steps aside and the window gets the whole screen.
        let always = !(self.store.flag("autoHide") && !self.qa);
        let zoomed = if always && !full && fg != 0 && maximized_program(HWND(fg as *mut _), self.qa) { glass::screen_of_window(HWND(fg as *mut _)).map(|s| s.handle) } else { None };
        let mut edges = false;
        for i in 0..self.bars.len() {
            let maxed = zoomed == Some(self.bars[i].screen.handle);
            if maxed != self.bars[i].maxed {
                crate::log(&format!("dock {i} {}", if maxed { "steps aside for a maximized window" } else { "back: no maximized window in front" }));
                let b = &mut self.bars[i];
                b.maxed = maxed;
                b.out = false;
                if b.appbar {
                    crate::reserve(b.hwnd, &b.screen, !maxed);
                }
                self.place_bar(i);
            }
            edges |= self.hides(i);
        }
        crate::watch_edge(self.main, edges);
        for i in 0..self.bars.len() {
            // A program that came forward may have put its topmost window over the edge strip.
            if let Some(e) = self.bars[i].edge {
                // SAFETY: restacks our own window without moving or activating it.
                unsafe {
                    let _ = SetWindowPos(e, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE);
                }
            }
            let covered = on == Some(self.bars[i].screen.handle);
            if covered != self.bars[i].covered {
                self.bars[i].covered = covered;
                self.place_bar(i);
            }
        }
    }

    /// Whether a dock hides until the pointer brings it out: auto-hide, or a maximized window
    /// in front on its screen.
    pub fn hides(&self, i: usize) -> bool {
        (self.store.flag("autoHide") && !self.qa) || self.bars.get(i).is_some_and(|b| b.maxed)
    }

    /// Whether any dock hides until the pointer brings it out.
    pub fn any_hides(&self) -> bool {
        (0..self.bars.len()).any(|i| self.hides(i))
    }

    /// Whether a dock should be up: always, or with auto-hide while the pointer brought it out,
    /// the launcher is open, or a panel or menu of it is. The launcher, a panel or a menu bring
    /// it up even over a full-screen program: they belong to it and would float alone.
    fn bar_wanted(&self, i: usize) -> bool {
        let auto = self.hides(i);
        let b = &self.bars[i];
        let panel = self.popup.bar == i && self.popup.kind.as_ref().is_some_and(PopupKind::sticky);
        let asked = self.launcher.open || panel || self.menu_on.is_some() || (i == 0 && self.pad.is_some());
        asked || (!b.covered && (!auto || b.out))
    }

    /// Puts a dock where it belongs and shows or hides it. With auto-hide it slides up from the
    /// bottom edge and back down (`slide_step`); otherwise it just shows.
    pub fn place_bar(&mut self, i: usize) {
        let auto = self.hides(i);
        let show = self.bar_wanted(i);
        let b = &mut self.bars[i];
        if !auto || b.covered {
            b.shown = if show { 1.0 } else { 0.0 };
        }
        let target = if show { 1.0 } else { 0.0 };
        let moving = (b.shown - target).abs() > 0.001;
        if moving || (b.shown > 0.0) != show {
            crate::log(&format!("dock {i} {} (launcher {}, covered {}, out {})", if show { "up" } else { "down" }, self.launcher.open, b.covered, b.out));
        }
        let b = &self.bars[i];
        // SAFETY: moves and shows our own window without activating it.
        unsafe {
            if let Some(e) = b.edge {
                // The strip that brings the dock out: the bottom edge under the dock only.
                let a = b.screen.area;
                let (ex, ew) = if b.w > 0 { (b.x, b.w) } else { (a.left + (a.right - a.left) / 3, (a.right - a.left) / 3) };
                let _ = SetWindowPos(e, Some(HWND_TOPMOST), ex, a.bottom - 2, ew, 2, SWP_NOACTIVATE);
                let _ = ShowWindow(e, if auto && !b.covered && !show { SW_SHOWNA } else { SW_HIDE });
            }
        }
        self.bars[i].dirty = true;
        if show && crate::watch_status(self.main) {
            self.status_tick();
        }
        if moving {
            crate::start_slide_timer(self.main);
        }
        self.move_bar(i);
    }

    /// Moves a dock window to where its slide has got to, showing or hiding it.
    fn move_bar(&mut self, i: usize) {
        let b = &mut self.bars[i];
        let t = b.shown.clamp(0.0, 1.0);
        // Ease out going up, ease in going down.
        let e = 1.0 - (1.0 - t).powi(3);
        let drop = ((1.0 - e) * (b.h as f32 + size::GAP * b.screen.scale + 4.0)).round() as i32;
        b.slide_y = drop;
        let visible = t > 0.0;
        // SAFETY: moves and shows our own window without activating it.
        unsafe {
            let flags = SWP_NOACTIVATE | if visible { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW };
            let _ = SetWindowPos(b.hwnd, Some(HWND_TOPMOST), b.x, b.y + drop - b.room, b.w, b.h + b.room, flags);
        }
        if !visible {
            // A hidden dock costs nothing: no screen duplication kept open (it can also keep a
            // full-screen game from going straight to the screen).
            if self.bars[i].behind.take().is_some() {
                crate::trim_soon(self.main);
            }
            let b = &mut self.bars[i];
            b.behind_tried = -1e9;
            b.rest_maps = None;
            b.maps_for = None;
            b.pointer = None;
        }
        if !visible {
            // Down: the strip at the bottom edge brings it out again (it was hidden while up).
            let auto = self.hides(i);
            if let Some(e) = self.bars[i].edge
                && auto
                && !self.bars[i].covered
            {
                // SAFETY: shows our own window without activating it.
                unsafe {
                    let _ = ShowWindow(e, SW_SHOWNA);
                }
            }
            // Its pop-up goes with it, unless the dock is about to slide up for that pop-up (a
            // panel open while the docks were made again).
            if self.popup.bar == i && self.popup.kind.is_some() && !self.bar_wanted(i) {
                self.hide_popup();
            }
        }
    }

    /// One step of the docks' slides (about 150 ms each way). True while any still moves.
    pub fn slide_step(&mut self) -> bool {
        let t = now();
        let mut moving = false;
        for i in 0..self.bars.len() {
            let target = if self.bar_wanted(i) { 1.0 } else { 0.0 };
            let b = &mut self.bars[i];
            let dt = ((t - b.slid_at) as f32).clamp(0.0, 40.0);
            b.slid_at = t;
            if b.shown == target {
                continue;
            }
            let step = dt / 150.0;
            b.shown = if target > b.shown { (b.shown + step).min(target) } else { (b.shown - step).max(target) };
            // Ends exactly at its end: a dock left a hair above hidden stays a shown window just
            // off the screen, over the strip at the bottom edge, and the pointer can't bring it out.
            if (b.shown - target).abs() <= 0.001 {
                b.shown = target;
            }
            moving |= b.shown != target;
            self.move_bar(i);
        }
        moving
    }

    /// The pointer reached the bottom edge of an auto-hidden dock's screen.
    pub fn bring_out(&mut self, i: usize) {
        // (Over something full screen the pointer at the bottom belongs to it, as with the taskbar.)
        if i < self.bars.len() && !self.bars[i].out && !self.bars[i].covered {
            self.bars[i].out = true;
            self.place_bar(i);
        }
    }

    /// Auto-hide: puts docks away once the pointer is off them (and their pop-up).
    pub fn put_away_check(&mut self) -> bool {
        if !self.any_hides() || self.launcher.open {
            return self.bars.iter().any(|b| b.out);
        }
        let mut p = POINT::default();
        // SAFETY: reads the pointer position into a local.
        unsafe {
            let _ = GetCursorPos(&mut p);
        }
        let mut any = false;
        for i in 0..self.bars.len() {
            let hides = self.hides(i);
            let b = &self.bars[i];
            if !b.out || !hides {
                continue;
            }
            let near = p.x >= b.x - 8 && p.x < b.x + b.w + 8 && p.y >= b.y - 8;
            let on_popup = self.popup.kind.is_some() && self.popup.bar == i && p.x >= self.popup.x && p.x < self.popup.x + self.popup.w && p.y >= self.popup.y && p.y < self.popup.y + self.popup.h;
            let panel = self.popup.bar == i && self.popup.kind.as_ref().is_some_and(PopupKind::sticky);
            if near || on_popup || panel || self.menu_on.is_some() || self.press.is_some() || (i == 0 && self.pad.is_some()) {
                any = true;
                continue;
            }
            self.bars[i].out = false;
            self.place_bar(i);
        }
        any
    }

    // ---------- Clicks on the dock ----------

    /// The spot at window point (`x`, `y`) of a dock (its window has room above the dock).
    pub fn spot_at(&self, bar: usize, x: f32, y: f32) -> Option<Spot> {
        let b = self.bars.get(bar)?;
        let y = y - b.room as f32;
        b.hits.iter().find(|(_, r)| x >= r.x && x < r.right() && y >= r.y && y < r.bottom()).map(|(s, _)| *s)
    }

    /// The middle of a spot, on the screen (menus and tray icons open there).
    pub fn spot_screen(&self, bar: usize, spot: Spot) -> (i32, i32) {
        let Some(b) = self.bars.get(bar) else { return (0, 0) };
        let r = b.hits.iter().find(|(s, _)| *s == spot).map_or(Rect::default(), |(_, r)| *r);
        (b.x + (r.x + r.w / 2.0) as i32, b.y + r.y as i32)
    }

    /// A click on the dock. `shift`, `ctrl`: the keys held.
    pub fn click(&mut self, bar: usize, spot: Spot, press: Press, middle: bool, shift: bool, ctrl: bool) {
        crate::log(&format!("click {:?} {:?}{}", spot, press, if middle { " middle" } else { "" }));
        // A second click on what opened a panel closes it; another status button turns the
        // open control center to its own page in place.
        let was = self.popup.kind.clone();
        if press != Press::Right
            && let Some(target) = self.page_of(spot)
            && was.as_ref().is_some_and(PopupKind::page)
            && was.as_ref() != Some(&target)
        {
            self.page_spot = Some(spot);
            self.go_page(target);
            self.dirty_bars();
            return;
        }
        self.hide_popup();
        match spot {
            Spot::Launcher => match press {
                Press::Right => self.press_keys(&[VK_LWIN, VIRTUAL_KEY(0x58)]),
                _ => self.toggle_launcher(Some(bar)),
            },
            // A right click is the dock's menu alone.
            Spot::TaskView if press == Press::Right => {}
            Spot::Sofa if press == Press::Right => {}
            Spot::TaskView => self.press_keys(&[VK_LWIN, VK_TAB]),
            Spot::Sofa => {
                // Sofa runs once: starting it again brings the running one forward.
                if let Some(exe) = &self.sofa {
                    apps::launch(&apps::Launch::Open(exe.to_string_lossy().into_owned()), false);
                }
            }
            Spot::Item(i) => {
                if press == Press::Right {
                    self.item_menu(bar, i);
                } else if middle || (shift && press == Press::Left) {
                    self.open_new(i, ctrl && shift);
                } else {
                    self.activate_item(i);
                }
            }
            Spot::Chevron => self.show_overflow(bar),
            Spot::Tray(n) => {
                let icons: Vec<tray::Icon> = self.tray.iter().filter(|t| t.promoted).cloned().collect();
                if let Some(icon) = icons.get(n) {
                    let (x, y) = self.spot_screen(bar, spot);
                    tray::click(icon, press, x, y);
                }
            }
            Spot::Net | Spot::Volume | Spot::Battery | Spot::Media | Spot::Control => {
                if press != Press::Right && !matches!(was, Some(k) if k.page()) {
                    self.page_spot = Some(spot);
                    // The network and the speaker open their own pages; the control center's
                    // button, the battery and what is playing open the quick settings. The page
                    // opens as itself: never a frame of the quick settings first.
                    let kind = self.page_of(spot).unwrap_or(PopupKind::Control);
                    self.open_panel(bar, kind, spot);
                }
            }
            Spot::Clock => {
                if press != Press::Right && !matches!(was, Some(PopupKind::Calendar { .. })) {
                    self.open_panel(bar, PopupKind::Calendar { month: 0 }, spot);
                }
            }
            Spot::MediaPlay => {
                if press != Press::Right {
                    self.media_command(crate::media::Cmd::Toggle);
                }
            }
        }
        if press == Press::Right && !matches!(spot, Spot::Item(_) | Spot::Tray(_) | Spot::Launcher) {
            self.bar_menu(bar, spot);
        }
        self.dirty_bars();
    }

    fn press_keys(&self, keys: &[VIRTUAL_KEY]) {
        crate::log(&format!("action keys {:?}", keys.iter().map(|k| k.0).collect::<Vec<_>>()));
        if !self.qa {
            crate::platform::press(keys);
        }
    }

    /// Shows the desktop (Win+D), from the corner of the screen.
    pub fn show_desktop(&self) {
        self.press_keys(&[VK_LWIN, VIRTUAL_KEY(0x44)]);
    }

    /// Left click on a button: start the app, bring its window forward, minimize it when it is
    /// in front already, or go to its next window.
    pub fn activate_item(&mut self, i: usize) {
        let Some(it) = self.items.get(i).cloned() else { return };
        if it.windows.is_empty() {
            self.open_new(i, false);
            return;
        }
        let fg = self.tracker.foreground;
        if let Some(pos) = it.windows.iter().position(|w| *w == fg) {
            if it.windows.len() == 1 {
                crate::log(&format!("action minimize {}", it.name));
                crate::tasks::minimize(fg);
            } else {
                let next = it.windows[(pos + 1) % it.windows.len()];
                crate::log(&format!("action activate {} {}", it.name, (pos + 1) % it.windows.len()));
                crate::tasks::activate(next);
            }
        } else {
            // The window used last.
            let w = it.windows.iter().copied().max_by(|a, b| self.last_active.get(a).unwrap_or(&0.0).total_cmp(self.last_active.get(b).unwrap_or(&0.0))).unwrap_or(it.windows[0]);
            let n = it.windows.iter().position(|x| *x == w).unwrap_or(0);
            crate::log(&format!("action activate {} {}", it.name, n));
            crate::tasks::activate(w);
        }
        self.tracker.flashing.retain(|w| !it.windows.contains(w));
    }

    /// What starts a button's app again (a new window).
    pub fn launch_of(&self, i: usize) -> Option<Launch> {
        let it = self.items.get(i)?;
        if let Some(p) = it.pin.and_then(|p| self.pins.get(p)) {
            return Launch::of_pin(p);
        }
        if let Some(e) = it.entry.and_then(|e| self.entries.get(e)) {
            return Some(Launch::AppId(e.app_id.clone()));
        }
        it.exe.clone().map(Launch::Open)
    }

    pub fn open_new(&mut self, i: usize, admin: bool) {
        if let Some(l) = self.launch_of(i) {
            apps::launch(&l, admin);
        }
    }

    /// Pins a button's app, or unpins it.
    pub fn toggle_pin(&mut self, i: usize) {
        let Some(it) = self.items.get(i).cloned() else { return };
        match it.pin {
            Some(p) => {
                crate::log(&format!("action unpin {}", it.name));
                self.pins.remove(p);
            }
            None => {
                crate::log(&format!("action pin {}", it.name));
                let pin = match it.entry.and_then(|e| self.entries.get(e)) {
                    Some(e) => Pin::from_entry(e),
                    None => Pin { name: it.name.clone(), app_id: it.aumid.clone(), exe: it.exe.clone(), link: None },
                };
                self.pins.push(pin);
            }
        }
        self.save_pins();
        self.rebuild();
        self.dirty_bars();
    }

    /// Moves a pinned button (dragging).
    pub fn move_pin(&mut self, from: usize, to: usize) {
        if from >= self.pins.len() || to >= self.pins.len() || from == to {
            return;
        }
        let p = self.pins.remove(from);
        self.pins.insert(to, p);
        self.rebuild();
        self.dirty_bars();
    }

    /// The pinned button under a point of the dock while dragging (the nearest one).
    pub fn pin_slot_at(&self, bar: usize, x: f32) -> Option<usize> {
        let b = self.bars.get(bar)?;
        let mut best: Option<(f32, usize)> = None;
        for (s, r) in &b.hits {
            if let Spot::Item(i) = s
                && let Some(p) = self.items.get(*i).and_then(|it| it.pin)
            {
                let d = (r.x + r.w / 2.0 - x).abs();
                if best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, p));
                }
            }
        }
        best.map(|(_, p)| p)
    }

    pub fn close_item(&mut self, i: usize) {
        if let Some(it) = self.items.get(i) {
            crate::log(&format!("action close {} {}", it.name, it.windows.len()));
            for w in &it.windows {
                crate::tasks::close(*w);
            }
        }
    }

    // ---------- Menus ----------

    fn item_menu(&mut self, bar: usize, i: usize) {
        let Some(it) = self.items.get(i).cloned() else { return };
        let mut m = Vec::new();
        self.recent_docs = recent_documents(it.pin.and_then(|p| self.pins[p].app_id.clone()).or(it.aumid.clone()).or_else(|| it.entry.map(|e| self.entries[e].app_id.clone())).as_deref());
        if !self.recent_docs.is_empty() {
            m.push(line(0, "Recent"));
            for (n, (name, _)) in self.recent_docs.iter().enumerate() {
                m.push(with_icon(cmd::RECENT + n as u32, name, "file"));
            }
            m.push(sep());
        }
        if self.launch_of(i).is_some() {
            let image = self.icon_of(&it.icon_key).cloned();
            m.push(MenuLine { image, ..with_icon(cmd::OPEN_NEW, &it.name, "app") });
            m.push(with_icon(cmd::ADMIN, "Run as administrator", "shield"));
        }
        if it.exe.is_some() {
            m.push(with_icon(cmd::LOCATION, "Open file location", "folderOpen"));
        }
        m.push(if it.pin.is_some() { with_icon(cmd::PIN, "Unpin from dock", "pinOff") } else { with_icon(cmd::PIN, "Pin to dock", "pin") });
        match it.windows.len() {
            0 => {}
            1 => m.extend([sep(), with_icon(cmd::CLOSE, "Close window", "close")]),
            _ => m.extend([sep(), with_icon(cmd::CLOSE, "Close all windows", "close")]),
        }
        self.show_menu(bar, Spot::Item(i), m, MenuOn::Item(i));
    }

    fn bar_menu(&mut self, bar: usize, spot: Spot) {
        let m = vec![
            with_icon(cmd::TASK_MANAGER, "Task Manager", "activity"),
            sep(),
            toggle(cmd::AUTO_HIDE, "Always show the dock", "dock", !self.store.flag("autoHide")),
            with_icon(cmd::DOCK_SETTINGS, "Dock settings", "settings"),
            sep(),
            with_icon(cmd::QUIT, "Quit Glassbar", "quit"),
        ];
        self.show_menu(bar, spot, m, MenuOn::Bar);
    }

    /// Shows a menu just above a dock spot.
    fn show_menu(&mut self, bar: usize, spot: Spot, m: Vec<MenuLine>, on: MenuOn) {
        let (x, top) = self.spot_screen(bar, spot);
        let top = self.bars.get(bar).map_or(top, |b| top.min(b.y + b.room));
        let s = self.scale(bar);
        self.popup.bar = bar;
        self.open_menu(x, top, true, s, m, on);
    }

    /// Shows a menu: centred above (`above`) or hanging from the point (`x`, `y`) on the
    /// screen, kept on that screen. It is glass like the panels, stays until a row is picked or
    /// it is clicked off, and Start or a click on the dock puts it away.
    pub fn open_menu(&mut self, x: i32, y: i32, above: bool, s: f32, m: Vec<MenuLine>, on: MenuOn) {
        self.hide_popup();
        self.menu = m;
        self.menu_on = Some(on);
        crate::log(&format!("menu {:?}", self.menu.iter().map(|l| l.text.as_str()).collect::<Vec<_>>()));
        let kind = PopupKind::Menu;
        let (w, h) = crate::view::popup_size(self, &kind, s);
        let (w, h) = (w.ceil() as i32, h.ceil() as i32);
        let area = work_area_at(x, y);
        let gap = (8.0 * s) as i32;
        let (mut px, mut py) = if above { (x - w / 2, y - h - gap) } else { (x + 2, y + 2) };
        if !above && py + h > area.bottom - gap {
            py = y - h - 2;
        }
        px = px.clamp(area.left + gap, (area.right - gap - w).max(area.left));
        py = py.clamp(area.top + gap, (area.bottom - gap - h).max(area.top));
        self.popup.kind = Some(kind);
        self.popup.scale = s;
        self.popup.hover = None;
        (self.popup.x, self.popup.y, self.popup.w, self.popup.h) = (px, py, w, h);
        // Drawn before it shows: never a frame of the last pop-up's picture.
        crate::draw_popup_now(self);
        // SAFETY: moves and shows our own window without activating it.
        unsafe {
            let _ = SetWindowPos(self.popup.hwnd, Some(HWND_TOPMOST), px, py, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
        crate::start_panel_timer(self.main);
    }

    /// The menu's rows that can be picked, in order (keyboard moves through these).
    fn menu_picks(&self) -> Vec<usize> {
        self.menu.iter().enumerate().filter(|(_, l)| l.cmd != 0).map(|(n, _)| n).collect()
    }

    /// Keys while a menu is open over the launcher: up and down move, Enter picks, Esc closes.
    fn menu_key(&mut self, vk: u16) {
        let picks = self.menu_picks();
        let at = match self.popup.hover {
            Some(PopupSpot::Menu(n)) => picks.iter().position(|p| *p == n),
            _ => None,
        };
        match vk {
            0x1B => self.hide_popup(),
            0x0D => {
                if let Some(n) = at.map(|a| picks[a]) {
                    self.popup_click(PopupSpot::Menu(n), Press::Left);
                }
            }
            0x26 | 0x28 | 0x09 if !picks.is_empty() => {
                let next = match (at, vk) {
                    (None, 0x26) => picks.len() - 1,
                    (None, _) => 0,
                    (Some(a), 0x26) => (a + picks.len() - 1) % picks.len(),
                    (Some(a), _) => (a + 1) % picks.len(),
                };
                self.popup.hover = Some(PopupSpot::Menu(picks[next]));
                self.popup.dirty = true;
            }
            _ => {}
        }
    }

    /// Runs a menu's command on what the menu was opened on.
    pub fn run_command(&mut self, c: u32) {
        // The glass menu goes first (a command may open a panel in its place).
        if self.popup.kind == Some(PopupKind::Menu) {
            let on = self.menu_on.take();
            self.hide_popup();
            self.menu_on = on;
        }
        let on = self.menu_on.take();
        self.menu.clear();
        crate::log(&format!("command {c} on {on:?}"));
        match (on, c) {
            (Some(MenuOn::Item(i)), cmd::OPEN_NEW) => self.open_new(i, false),
            (Some(MenuOn::Item(i)), cmd::ADMIN) => self.open_new(i, true),
            (Some(MenuOn::Item(i)), cmd::PIN) => self.toggle_pin(i),
            (Some(MenuOn::Item(i)), cmd::CLOSE) => self.close_item(i),
            (Some(MenuOn::Item(i)), cmd::LOCATION) => {
                if let Some(exe) = self.items.get(i).and_then(|it| it.exe.clone()) {
                    open_location(&exe);
                }
            }
            (Some(MenuOn::Item(_)), n) if n >= cmd::RECENT => {
                if let Some((_, path)) = self.recent_docs.get((n - cmd::RECENT) as usize).cloned() {
                    apps::launch(&Launch::Open(path), false);
                }
            }
            (Some(MenuOn::LauncherRow(r)), cmd::PIN) => {
                if let Some(e) = self.launcher.rows.get(r).and_then(|f| f.entry) {
                    let pin = Pin::from_entry(&self.entries[e]);
                    match self.pins.iter().position(|p| p.app_id == pin.app_id) {
                        Some(at) => {
                            crate::log(&format!("action unpin {}", pin.name));
                            self.pins.remove(at);
                        }
                        None => {
                            crate::log(&format!("action pin {}", pin.name));
                            self.pins.push(pin);
                        }
                    }
                    self.save_pins();
                    self.rebuild();
                    self.dirty_bars();
                }
            }
            (Some(MenuOn::LauncherRow(r)), cmd::ADMIN) => {
                if let Some(f) = self.launcher.rows.get(r).cloned() {
                    self.close_launcher();
                    apps::launch(&f.launch, true);
                }
            }
            (Some(MenuOn::LauncherRow(r)), cmd::LOCATION) => {
                if let Some(exe) = self.launcher.rows.get(r).and_then(|f| f.entry).and_then(|e| self.entries[e].exe.clone()) {
                    self.close_launcher();
                    open_location(&exe);
                }
            }
            (_, cmd::TASK_MANAGER) => {
                apps::launch(&Launch::Open("taskmgr.exe".into()), false);
            }
            (_, cmd::TASKBAR_SETTINGS) => {
                apps::launch(&Launch::Open("ms-settings:taskbar".into()), false);
            }
            (_, cmd::AUTO_HIDE) => {
                let on = !self.store.flag("autoHide");
                self.store.set("autoHide", Value::Bool(on));
                self.store.flush();
                crate::post(self.main.0 as isize, crate::WM_SCREENS, 0);
            }
            (_, cmd::OVER_FULL_SCREEN) => {
                let on = !self.store.flag("overFullScreen");
                self.store.set("overFullScreen", Value::Bool(on));
                self.store.flush();
                self.check_covered();
            }
            (_, cmd::ALL_DISPLAYS) => {
                let on = !self.store.flag("allDisplays");
                self.store.set("allDisplays", Value::Bool(on));
                self.store.flush();
                crate::post(self.main.0 as isize, crate::WM_SCREENS, 0);
            }
            (_, cmd::AUTOSTART) => {
                let on = !self.store.flag("launchAtLogin");
                self.store.set("launchAtLogin", Value::Bool(on));
                self.store.flush();
                if !self.qa {
                    std::thread::spawn(move || crate::install::set_autostart(on));
                }
            }
            (_, cmd::WEB_OFF) => {
                self.store.set("webSearch", Value::from(""));
                self.store.flush();
            }
            (_, n) if WEB.iter().any(|(c, _, _)| *c == n) => {
                if let Some((_, _, url)) = WEB.iter().find(|(c, _, _)| *c == n) {
                    self.store.set("webSearch", Value::from(*url));
                    self.store.flush();
                }
            }
            (_, cmd::DOCK_SETTINGS) => {
                let bar = self.popup.bar.min(self.bars.len().saturating_sub(1));
                self.page_spot = Some(Spot::Control);
                self.open_panel(bar, PopupKind::Dock, Spot::Control);
            }
            (_, cmd::QUIT) => {
                self.quit = true;
            }
            _ => {}
        }
        self.dirty_bars();
    }

    // ---------- Pop-ups ----------

    /// The pointer rested on a dock spot: its windows' previews, or its name.
    pub fn hover_popup(&mut self, bar: usize, spot: Spot) {
        if self.drag.is_some() || self.launcher.open {
            return;
        }
        if self.popup.kind.as_ref().is_some_and(|k| *k == PopupKind::Overflow || k.sticky()) {
            return;
        }
        match spot {
            Spot::Item(i) => {
                if self.items.get(i).is_some_and(|it| !it.windows.is_empty()) {
                    self.popup.bar = bar;
                    self.show_previews(i);
                } else if let Some(it) = self.items.get(i) {
                    let name = it.name.clone();
                    self.show_label(bar, spot, name);
                }
            }
            Spot::Launcher => self.show_label(bar, spot, "Start".into()),
            Spot::TaskView => self.show_label(bar, spot, "Task view".into()),
            Spot::Sofa => self.show_label(bar, spot, "Sofa".into()),
            Spot::Control => self.show_label(bar, spot, "Quick settings".into()),
            Spot::Chevron => self.show_label(bar, spot, "Show hidden icons".into()),
            Spot::Tray(n) => {
                let icons: Vec<tray::Icon> = self.tray.iter().filter(|t| t.promoted).cloned().collect();
                if let Some(icon) = icons.get(n) {
                    let (x, y) = self.spot_screen(bar, spot);
                    tray::hover(icon, true, x, y);
                    if icon.show_tip && !icon.tip.is_empty() {
                        self.show_label(bar, spot, icon.tip.clone());
                    }
                }
            }
            Spot::Net | Spot::Volume | Spot::Battery => {
                let tip = self.status.tip();
                self.show_label(bar, spot, tip);
            }
            Spot::Clock => {
                let tip = long_date();
                self.show_label(bar, spot, tip);
            }
            Spot::Media => {
                if let Some(p) = &self.playing {
                    let tip = if p.artist.is_empty() { p.title.clone() } else { format!("{} · {}", p.title, p.artist) };
                    self.show_label(bar, spot, tip);
                }
            }
            Spot::MediaPlay => {
                let tip = if self.playing.as_ref().is_some_and(|p| p.playing) { "Pause" } else { "Play" };
                self.show_label(bar, spot, tip.into());
            }
        }
    }

    // ---------- Panels: the control center and the calendar ----------

    /// Opens a panel above a dock spot. It stays until clicked off (`T_PANEL` in main).
    pub fn open_panel(&mut self, bar: usize, kind: PopupKind, spot: Spot) {
        self.load_page(&kind);
        crate::log(&format!("panel {kind:?}"));
        self.popup.bar = bar;
        self.set_popup(Some(kind), Some(spot));
        crate::start_panel_timer(self.main);
    }

    pub fn media_command(&mut self, c: crate::media::Cmd) {
        let name = match c {
            crate::media::Cmd::Toggle => "toggle",
            crate::media::Cmd::Next => "next",
            crate::media::Cmd::Previous => "previous",
            _ => "refresh",
        };
        crate::log(&format!("action media {name}"));
        if self.qa {
            if let Some(p) = self.playing.as_mut()
                && name == "toggle"
            {
                p.playing = !p.playing;
            }
        } else {
            self.media.send(c);
        }
        self.dirty_bars();
        self.popup.dirty = true;
    }

    /// What is playing changed (the `media` thread).
    pub fn media_changed(&mut self) {
        let now = self.media.snapshot();
        if now != self.playing {
            self.playing = now;
            self.dirty_bars();
            self.popup.dirty = true;
            self.fit_panel();
        }
    }

    /// The radios, network name or brightness changed (`controls`).
    pub fn controls_changed(&mut self) {
        let c = crate::controls::snapshot();
        if c != self.controls {
            self.controls = c;
            self.popup.dirty = true;
            self.fit_panel();
        }
    }

    /// The control center grows or shrinks (brightness found, a track started), keeping its
    /// bottom edge where it is.
    fn fit_panel(&mut self) {
        let Some(kind) = self.popup.kind.clone().filter(PopupKind::page) else { return };
        let (w, h) = crate::view::popup_size(self, &kind, self.popup.scale);
        let (w, h) = (w.ceil() as i32, h.ceil() as i32);
        if (w, h) == (self.popup.w, self.popup.h) {
            return;
        }
        self.popup.y += self.popup.h - h;
        (self.popup.w, self.popup.h) = (w, h);
        // The new page drawn at its size first, then the window moved: no stretched frame.
        crate::draw_popup_now(self);
        // SAFETY: moves our own window without activating it.
        unsafe {
            let _ = SetWindowPos(self.popup.hwnd, Some(HWND_TOPMOST), self.popup.x, self.popup.y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
    }

    /// A slider moved to `frac` (0 to 1) of its width.
    pub fn slide(&mut self, which: u8, frac: f32) {
        let v = (frac.clamp(0.0, 1.0) * 100.0).round() as u32;
        match which {
            slider::VOLUME => {
                if let Some(now) = status::set_volume(v) {
                    self.status.volume = Some(now);
                }
                self.dirty_bars();
            }
            n if n >= slider::APP => {
                let Some(a) = self.mixer.apps.get_mut((n - slider::APP) as usize) else { return };
                if self.qa {
                    crate::log(&format!("action app-volume {} {v}", a.name));
                } else {
                    crate::mixer::set_app_volume(&a.key, v);
                }
                a.volume = v;
                if v > 0 {
                    a.muted = false;
                }
            }
            _ => {
                crate::controls::set_brightness(v, self.main.0 as isize);
                self.controls.brightness = Some(v);
            }
        }
        self.popup.dirty = true;
    }

    fn panel_tile(&mut self, t: u8) {
        let main = self.main.0 as isize;
        match t {
            tile::WIFI => {
                if let Some(on) = self.controls.wifi {
                    crate::controls::set_radio(crate::controls::Radio::Wifi, !on, main);
                } else {
                    status::open("ms-settings:network");
                }
            }
            tile::BLUETOOTH => {
                if let Some(on) = self.controls.bluetooth {
                    crate::controls::set_radio(crate::controls::Radio::Bluetooth, !on, main);
                }
            }
            tile::WIFI_SWITCH => {
                if let Some(on) = self.controls.wifi {
                    crate::controls::set_radio(crate::controls::Radio::Wifi, !on, main);
                }
            }
            tile::MORE_NETWORK => {
                self.hide_popup();
                status::open("ms-settings:network");
            }
            tile::MORE_TASKBAR => {
                self.hide_popup();
                status::open("ms-settings:taskbar");
            }
            // Back from the dock or power page.
            tile::BACK => self.go_page(PopupKind::Control),
            tile::MORE_SOUND => {
                self.hide_popup();
                status::open("ms-settings:sound");
            }
            tile::MUTE => {
                if let Some(v) = status::toggle_mute(self.status.volume) {
                    self.status.volume = Some(v);
                }
                self.dirty_bars();
            }
            tile::CAPTURE => {
                self.hide_popup();
                // Win+Shift+S: Windows' own screen capture.
                self.press_keys(&[VK_LWIN, VK_SHIFT, VIRTUAL_KEY(0x53)]);
            }
            tile::SETTINGS => {
                self.hide_popup();
                status::open("ms-settings:");
            }
            tile::POWER => {
                crate::log("panel Power");
                self.popup.kind = Some(PopupKind::Power { back: true });
                self.popup.hover = None;
                self.fit_panel();
            }
            tile::PREVIOUS => self.media_command(crate::media::Cmd::Previous),
            tile::PLAY => self.media_command(crate::media::Cmd::Toggle),
            tile::NEXT => self.media_command(crate::media::Cmd::Next),
            tile::NOTIFICATIONS => {
                self.hide_popup();
                status::open_notifications();
            }
            tile::TODAY => {
                if let Some(PopupKind::Calendar { .. }) = self.popup.kind {
                    self.popup.kind = Some(PopupKind::Calendar { month: 0 });
                }
            }
            _ => {}
        }
    }

    /// The control center's page a dock button opens.
    fn page_of(&self, spot: Spot) -> Option<PopupKind> {
        match spot {
            Spot::Net => Some(PopupKind::Network),
            Spot::Volume => Some(PopupKind::Sound),
            Spot::Battery | Spot::Media | Spot::Control => Some(PopupKind::Control),
            _ => None,
        }
    }

    /// Turns the open control center to one of its pages, its data read first. The panel keeps
    /// its bottom edge where it is.
    fn go_page(&mut self, kind: PopupKind) {
        self.load_page(&kind);
        crate::log(&format!("panel {kind:?}"));
        self.popup.kind = Some(kind);
        self.popup.hover = None;
        self.fit_panel();
        self.popup.dirty = true;
    }

    /// Reads what a page shows before it is drawn: the radios and the network name (quick
    /// settings, network page), the adapters and Wi-Fi networks, or the sound outputs and apps.
    /// What the threads find later redraws it (`controls_changed`).
    fn load_page(&mut self, kind: &PopupKind) {
        match kind {
            PopupKind::Control | PopupKind::Network => {
                crate::controls::refresh(self.main.0 as isize);
                if *kind == PopupKind::Network {
                    crate::controls::refresh_network(self.main.0 as isize);
                } else {
                    self.status_tick();
                }
                self.controls = crate::controls::snapshot();
            }
            PopupKind::Sound => {
                self.mixer = if self.qa { crate::mixer::Mixer::qa() } else { crate::mixer::Mixer::read() };
                self.mixer_at = std::time::Instant::now();
                self.want_mixer_icons();
            }
            _ => {}
        }
    }

    /// The dock page's switches.
    fn dock_setting(&mut self, n: u8) {
        let c = match n {
            setting::ALWAYS_SHOW => cmd::AUTO_HIDE,
            setting::ALL_DISPLAYS => cmd::ALL_DISPLAYS,
            setting::OVER_FULL_SCREEN => cmd::OVER_FULL_SCREEN,
            _ => cmd::AUTOSTART,
        };
        crate::log(&format!("action dock-setting {n}"));
        // The same as the dock's menu, without closing the page.
        let kind = self.popup.kind.clone();
        self.menu_on = Some(MenuOn::Bar);
        self.run_command(c);
        self.popup.kind = kind;
        self.popup.dirty = true;
    }

    /// The network page: a wired adapter's switch (Windows asks for consent).
    fn network_wired(&mut self, n: usize) {
        let Some(w) = self.controls.wired.get(n).cloned() else { return };
        crate::controls::set_wired(&w.name, !w.enabled, self.main.0 as isize);
        self.controls = crate::controls::snapshot();
    }

    /// The network page: a Wi-Fi network picked. A saved one is joined here; a new one needs
    /// its password typed in Settings.
    fn network_wlan(&mut self, n: usize) {
        let Some(net) = self.controls.wlans.get(n).cloned() else { return };
        if net.connected {
            return;
        }
        if net.saved || !net.secure {
            crate::controls::join_wlan(&net, self.main.0 as isize);
            self.controls = crate::controls::snapshot();
        } else {
            self.hide_popup();
            status::open("ms-settings:network-wifi");
        }
    }

    /// While the sound page is open: outputs and apps that came, went or changed elsewhere
    /// (read every half second, drawn only when something changed).
    pub fn sound_tick(&mut self) {
        if self.qa || self.popup.kind != Some(PopupKind::Sound) || self.popup.slide.is_some() || self.mixer_at.elapsed() < std::time::Duration::from_millis(500) {
            return;
        }
        self.mixer_at = std::time::Instant::now();
        let now = crate::mixer::Mixer::read();
        if now != self.mixer {
            self.mixer = now;
            self.want_mixer_icons();
            self.popup.dirty = true;
            self.fit_panel();
        }
    }

    /// The icons of the programs on the sound page, through the `icons` thread.
    fn want_mixer_icons(&mut self) {
        let exes: Vec<String> = self.mixer.apps.iter().filter_map(|a| a.exe.clone()).collect();
        for exe in exes {
            let key = format!("sound:{exe}");
            if self.icon_files.contains_key(&key) {
                continue;
            }
            let saved = apps::icon_file(&self.cache, &key);
            if saved.exists() {
                self.icon_files.insert(key, IconState::Ready(saved));
                continue;
            }
            self.icon_files.insert(key.clone(), IconState::Pending);
            self.icons.ask(&key, vec![IconSource::Exe(exe.clone()), IconSource::Shell(exe)]);
        }
    }

    fn show_label(&mut self, bar: usize, spot: Spot, text: String) {
        self.popup.bar = bar;
        self.set_popup(Some(PopupKind::Label(text)), Some(spot));
    }

    pub fn show_previews(&mut self, i: usize) {
        let Some(it) = self.items.get(i) else { return };
        if it.windows.is_empty() {
            self.hide_popup();
            return;
        }
        let windows: Vec<(isize, String)> = it.windows.iter().map(|w| (*w, self.tracker.tasks.iter().find(|t| t.hwnd == *w).map(|t| t.title.clone()).unwrap_or_default())).collect();
        let bar = self.popup.bar;
        self.set_popup(Some(PopupKind::Previews { item: i, windows }), Some(Spot::Item(i)));
        let _ = bar;
    }

    fn show_overflow(&mut self, bar: usize) {
        if self.popup.kind == Some(PopupKind::Overflow) {
            self.hide_popup();
            return;
        }
        tray::refresh_promoted();
        self.tray = tray::icons();
        self.dirty_bars();
        self.popup.bar = bar;
        self.set_popup(Some(PopupKind::Overflow), Some(Spot::Chevron));
    }

    /// Sizes and places the pop-up above `spot`, then shows it (drawing happens in `view`).
    fn set_popup(&mut self, kind: Option<PopupKind>, spot: Option<Spot>) {
        let bar = self.popup.bar.min(self.bars.len().saturating_sub(1));
        let s = self.scale(bar);
        let Some(kind) = kind else {
            self.hide_popup();
            return;
        };
        let (w, h) = crate::view::popup_size(self, &kind, s);
        let (cx, top) = match spot {
            Some(sp) => {
                let (x, y) = self.spot_screen(bar, sp);
                (x, y)
            }
            None => (0, 0),
        };
        let Some(b) = self.bars.get(bar) else { return };
        let area = b.screen.area;
        let (w, h) = (w.ceil() as i32, h.ceil() as i32);
        let x = (cx - w / 2).clamp(area.left + 8, (area.right - 8 - w).max(area.left));
        let top = if top == 0 { b.y } else { b.y.min(top) };
        let y = top - h - (10.0 * s) as i32;
        let same = self.popup.kind.as_ref() == Some(&kind) && (self.popup.x, self.popup.y, self.popup.w, self.popup.h) == (x, y, w, h);
        self.popup.kind = Some(kind);
        self.popup.scale = s;
        if !same {
            self.popup.x = x;
            self.popup.y = y;
            self.popup.w = w;
            self.popup.h = h;
            self.popup.hover = None;
            // Drawn before it shows or moves: never a frame of the last pop-up's picture.
            crate::draw_popup_now(self);
            // SAFETY: moves and shows our own window without activating it.
            unsafe {
                let _ = SetWindowPos(self.popup.hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            }
        } else {
            self.popup.dirty = true;
        }
        crate::start_leave_timer(self.main);
    }

    pub fn hide_popup(&mut self) {
        if self.popup.kind.is_none() {
            return;
        }
        if let (Some((bar, Spot::Tray(n))), false) = (self.hover, self.qa) {
            let icons: Vec<tray::Icon> = self.tray.iter().filter(|t| t.promoted).cloned().collect();
            if let Some(icon) = icons.get(n) {
                let (x, y) = self.spot_screen(bar, Spot::Tray(n));
                tray::hover(icon, false, x, y);
            }
        }
        if self.popup.kind == Some(PopupKind::Menu) {
            self.menu.clear();
            self.menu_on = None;
        }
        self.popup.kind = None;
        self.popup.hover = None;
        crate::view::drop_thumbnails(&mut self.popup);
        if self.any_hides() {
            crate::autohide_soon(self.main);
        }
        // SAFETY: hides our own window.
        unsafe {
            let _ = ShowWindow(self.popup.hwnd, SW_HIDE);
        }
    }

    /// A click in the pop-up.
    pub fn popup_click(&mut self, spot: PopupSpot, press: Press) {
        crate::log(&format!("popup click {spot:?} {press:?}"));
        match (self.popup.kind.clone(), spot) {
            (Some(PopupKind::Menu), PopupSpot::Menu(n)) => {
                if let Some(c) = self.menu.get(n).map(|l| l.cmd).filter(|c| *c != 0) {
                    self.run_command(c);
                }
                return;
            }
            (Some(PopupKind::Network), PopupSpot::Wired(n)) => self.network_wired(n),
            (Some(PopupKind::Network), PopupSpot::Wlan(n)) => self.network_wlan(n),
            (Some(PopupKind::Dock), PopupSpot::Setting(n)) => self.dock_setting(n),
            (Some(PopupKind::Dock), PopupSpot::Engine(n)) => {
                let url = WEB.get(n).map_or("", |(_, _, u)| *u);
                crate::log(&format!("action web-search {}", WEB.get(n).map_or("off", |(_, name, _)| *name)));
                self.store.set("webSearch", Value::from(url));
                self.store.flush();
            }
            (Some(PopupKind::Previews { windows, .. }), PopupSpot::Window(n)) => {
                if let Some((w, _)) = windows.get(n) {
                    crate::log(&format!("action activate-window {n}"));
                    crate::tasks::activate(*w);
                    self.hide_popup();
                }
            }
            (Some(PopupKind::Previews { windows, .. }), PopupSpot::Close(n)) => {
                if let Some((w, _)) = windows.get(n) {
                    crate::log(&format!("action close-window {n}"));
                    crate::tasks::close(*w);
                }
            }
            (Some(PopupKind::Overflow), PopupSpot::Tray(n)) => {
                let hidden: Vec<tray::Icon> = self.tray.iter().filter(|t| !t.promoted).cloned().collect();
                if let Some(icon) = hidden.get(n) {
                    let r = self.popup.hits.iter().find(|(s, _)| *s == spot).map_or(Rect::default(), |(_, r)| *r);
                    let (x, y) = (self.popup.x + (r.x + r.w / 2.0) as i32, self.popup.y + (r.y + r.h / 2.0) as i32);
                    tray::click(icon, press, x, y);
                    self.hide_popup();
                }
            }
            (Some(_), PopupSpot::Tile(t)) => self.panel_tile(t),
            (Some(PopupKind::Calendar { month }), PopupSpot::Month(d)) => {
                self.popup.kind = Some(PopupKind::Calendar { month: month + d });
            }
            (Some(PopupKind::Sound), PopupSpot::Output(n)) => {
                if let Some(o) = self.mixer.outputs.get(n).cloned()
                    && self.mixer.default.as_deref() != Some(&o.id)
                {
                    crate::log(&format!("action output {}", o.name));
                    if self.qa {
                        self.mixer.default = Some(o.id);
                    } else {
                        crate::mixer::set_output(&o.id);
                        self.mixer_at = std::time::Instant::now() - std::time::Duration::from_secs(1);
                        self.sound_tick();
                        self.status_tick();
                    }
                }
            }
            (Some(PopupKind::Power { .. }), PopupSpot::Power(n)) => {
                use crate::platform::Power;
                if let Some(p) = [Power::Lock, Power::SignOut, Power::Sleep, Power::Restart, Power::ShutDown].get(n).copied() {
                    self.put_everything_away();
                    crate::platform::power(p);
                }
            }
            (Some(PopupKind::Sound), PopupSpot::AppMute(n)) => {
                if let Some(a) = self.mixer.apps.get_mut(n) {
                    a.muted = !a.muted;
                    crate::log(&format!("action app-mute {} {}", a.name, if a.muted { "on" } else { "off" }));
                    if !self.qa {
                        crate::mixer::set_app_mute(&a.key, a.muted);
                    }
                }
            }
            _ => {}
        }
        self.popup.dirty = true;
    }

    /// Whether the pointer is off the dock it belongs to and off the pop-up.
    pub fn pointer_left(&self) -> bool {
        let mut p = POINT::default();
        // SAFETY: reads the pointer position into a local.
        unsafe {
            let _ = GetCursorPos(&mut p);
        }
        let inside = |x: i32, y: i32, w: i32, h: i32, m: i32| p.x >= x - m && p.x < x + w + m && p.y >= y - m && p.y < y + h + m;
        let on_popup = inside(self.popup.x, self.popup.y, self.popup.w, self.popup.h + 14, 0);
        let on_bar = self.bars.get(self.popup.bar).is_some_and(|b| inside(b.x, b.y, b.w, b.h, 0));
        !on_popup && !on_bar
    }

    // ---------- Notification area and status ----------

    pub fn tray_changed(&mut self) {
        self.tray = tray::icons();
        for icon in &self.tray {
            let key = icon.picture_key();
            if !self.gfx.has_raw(&key)
                && let Some((w, h, px)) = tray::pixels(icon.hicon)
            {
                self.gfx.put_raw(&key, w, h, &px);
            }
        }
        self.dirty_bars();
        if self.popup.kind == Some(PopupKind::Overflow) {
            self.set_popup(Some(PopupKind::Overflow), Some(Spot::Chevron));
        }
    }

    pub fn status_tick(&mut self) {
        // QA: the made-up status keeps the volume and mute the run set (C5, C7).
        let s = if self.qa { Status { volume: self.status.volume, ..Status::qa() } } else { Status::read() };
        if s != self.status {
            self.status = s;
            self.dirty_bars();
        }
    }

    pub fn wheel(&mut self, spot: Spot, delta: i32) {
        if spot == Spot::Volume
            && let Some(v) = status::nudge_volume(if delta > 0 { 2 } else { -2 })
        {
            self.status.volume = Some(v);
            self.dirty_bars();
        }
    }

    // ---------- Launcher ----------

    pub fn toggle_launcher(&mut self, bar: Option<usize>) {
        // Presses quicker than anyone means them (the key held down, or mashed) are dropped:
        // each one would move the keyboard and make the glass again for a frame.
        let t = now();
        if t - self.launcher.toggled_at < 150.0 {
            return;
        }
        self.launcher.toggled_at = t;
        // A panel or menu of the dock is open: Start puts all of it away, as Windows' Start
        // closes its flyouts, instead of opening the search over them.
        let panel = self.popup.kind.as_ref().is_some_and(PopupKind::sticky);
        if !self.launcher.open && (panel || self.menu_on.is_some()) {
            self.put_everything_away();
            return;
        }
        if self.launcher.open {
            self.close_launcher();
        } else {
            self.open_launcher(bar);
        }
    }

    /// Windows' Start menu opened all the same (`startwatch`): the launcher takes its place.
    /// Windows lets nothing come in front of Start while it opens, so Start gets Esc and the
    /// launcher asks for the keyboard until it has it (`start_step`). False when that is not
    /// needed: this press already closed the launcher, and only Start is left to close.
    pub fn start_shown(&mut self) -> bool {
        crate::log("Windows' Start opened: the launcher takes its place");
        let closing = !self.launcher.open && now() - self.launcher.toggled_at < 1000.0;
        self.close_start();
        if !self.launcher.open && !closing {
            self.launcher.toggled_at = now();
            self.open_launcher(None);
        }
        !closing
    }

    /// Esc to Windows' Start, only while it (or another of Windows' own overlays) is in front.
    fn close_start(&self) {
        // SAFETY: reads which window is in front.
        let front = unsafe { GetForegroundWindow() };
        if front != self.launcher.hwnd && shell_overlay(front) {
            self.press_keys(&[VK_ESCAPE]);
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

    /// A controller button (`pad::…`). The PS or Guide button brings the first dock out with a
    /// focus ring on its first button, or puts everything away; the d-pad moves the ring, ✕ / A
    /// presses what it is on, ○ / B goes back. The launcher and the panels answer first.
    pub fn pad_button(&mut self, b: u32) {
        use crate::pad::*;
        crate::log(&format!("pad {b}"));
        if self.launcher.open {
            match b {
                UP => {
                    self.launcher_key(0x26, false);
                }
                DOWN => {
                    self.launcher_key(0x28, false);
                }
                A => {
                    self.launcher_key(0x0D, false);
                }
                B => self.close_launcher(),
                GUIDE => self.put_everything_away(),
                _ => {}
            }
            return;
        }
        if self.popup.kind.as_ref().is_some_and(PopupKind::sticky) {
            match b {
                B => {
                    self.hide_popup();
                    self.dirty_bars();
                }
                GUIDE => self.put_everything_away(),
                _ => {}
            }
            return;
        }
        if b == GUIDE {
            if self.pad.is_some() {
                self.put_everything_away();
                return;
            }
            // Over a game or anything else full screen the button belongs to it.
            if self.bars.is_empty() || self.bars[0].covered {
                return;
            }
            self.pad = self.pad_spots().first().copied();
            self.bars[0].out = true;
            self.place_bar(0);
            self.dirty_bars();
            return;
        }
        let Some(at) = self.pad else {
            if b == MENU {
                self.open_launcher(Some(0));
            }
            return;
        };
        match b {
            LEFT | RIGHT => {
                let spots = self.pad_spots();
                let n = spots.iter().position(|s| *s == at).unwrap_or(0);
                let n = if b == LEFT { n.saturating_sub(1) } else { (n + 1).min(spots.len().saturating_sub(1)) };
                self.pad = spots.get(n).copied();
                self.dirty_bars();
            }
            A => {
                self.click(0, at, tray::Press::Left, false, false, false);
                // An app opened or came forward: the dock's work is done. A panel or the launcher
                // opened: the ring stays for when it closes.
                let opened = self.launcher.open || self.popup.kind.as_ref().is_some_and(PopupKind::sticky);
                if !opened {
                    self.put_everything_away();
                }
            }
            B => self.put_everything_away(),
            MENU => self.open_launcher(Some(0)),
            _ => {}
        }
    }

    /// The first dock's buttons, left to right: where the focus ring can go.
    fn pad_spots(&self) -> Vec<Spot> {
        let Some(b) = self.bars.first() else { return Vec::new() };
        let mut hits: Vec<(Spot, Rect)> = b.hits.clone();
        hits.sort_by(|a, b| a.1.x.total_cmp(&b.1.x));
        hits.dedup_by_key(|h| h.0);
        hits.into_iter().map(|(s, _)| s).collect()
    }

    /// Closes the pop-up, the menu and the launcher, and puts auto-hidden docks away.
    pub fn put_everything_away(&mut self) {
        crate::log("put everything away");
        self.menu.clear();
        self.menu_on = None;
        self.pad = None;
        self.dirty_bars();
        self.hide_popup();
        if self.launcher.open {
            self.close_launcher();
        }
        for i in 0..self.bars.len() {
            if self.bars[i].out {
                self.bars[i].out = false;
                self.place_bar(i);
            }
        }
    }

    pub fn open_launcher(&mut self, bar: Option<usize>) {
        self.hide_popup();
        let bar = bar.unwrap_or_else(|| self.bar_under_pointer());
        let Some(b) = self.bars.get(bar) else { return };
        let s = b.screen.scale;
        let (w, h) = ((size::LAUNCHER_W * s) as i32, (size::LAUNCHER_H * s) as i32);
        let area = b.screen.area;
        let x = area.left + (area.right - area.left - w) / 2;
        let y = (b.y - h - (12.0 * s) as i32).max(area.top + 8);
        self.launcher.query.clear();
        self.launcher.scroll = 0.0;
        self.launcher.sel = 0;
        self.launcher.scale = s;
        (self.launcher.x, self.launcher.y, self.launcher.w, self.launcher.h) = (x, y, w, h);
        self.launcher.open = true;
        self.launcher.opened_at = now();
        // SAFETY: reads which window is in front.
        let fg = unsafe { GetForegroundWindow() };
        if fg != self.launcher.hwnd && !self.bars.iter().any(|b| b.hwnd == fg) && fg != self.popup.hwnd {
            // Opened in Start's place: back to the program in front before it, not to Start.
            self.launcher.before = if shell_overlay(fg) {
                let real = self.last_active.iter().filter(|(w, _)| !shell_overlay(HWND(**w as *mut _)));
                real.max_by(|a, b| a.1.total_cmp(b.1)).map_or(0, |(w, _)| *w)
            } else {
                fg.0 as isize
            };
        }
        self.search();
        for i in 0..self.bars.len() {
            self.place_bar(i);
        }
        crate::log("launcher open");
        // Drawn before it shows: never a frame of the last search.
        crate::draw_launcher_now(self);
        // SAFETY: shows our own window and gives it the keyboard.
        unsafe {
            let _ = SetWindowPos(self.launcher.hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_SHOWWINDOW);
        }
        crate::platform::focus(self.launcher.hwnd);
        // In front is not enough: with no window holding the keyboard focus, keys arrive as
        // system keys (Alt+key) and the search box gets nothing.
        // SAFETY: our own window, on this thread.
        unsafe {
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(self.launcher.hwnd));
        }
        self.launcher.dirty = true;
        crate::refresh_scan(self);
    }

    pub fn close_launcher(&mut self) {
        if !self.launcher.open {
            return;
        }
        self.launcher.open = false;
        crate::log("launcher closed");
        if matches!(self.menu_on, Some(MenuOn::LauncherRow(_))) {
            self.hide_popup();
        }
        // SAFETY: reads which window is in front, then hides our own window.
        unsafe {
            if GetForegroundWindow() == self.launcher.hwnd && self.launcher.before != 0 && !self.qa {
                let before = HWND(self.launcher.before as *mut _);
                if IsWindowVisible(before).as_bool() && !IsIconic(before).as_bool() {
                    crate::platform::focus(before);
                }
            }
            self.launcher.before = 0;
            let _ = ShowWindow(self.launcher.hwnd, SW_HIDE);
        }
        for i in 0..self.bars.len() {
            self.place_bar(i);
        }
        crate::trim_soon(self.main);
    }

    fn bar_under_pointer(&self) -> usize {
        let mut p = POINT::default();
        // SAFETY: reads the pointer position into a local.
        unsafe {
            let _ = GetCursorPos(&mut p);
        }
        self.bars.iter().position(|b| p.x >= b.screen.area.left && p.x < b.screen.area.right && p.y >= b.screen.area.top && p.y < b.screen.area.bottom).unwrap_or(0)
    }

    /// The launcher's rows for what is typed: search results, or (nothing typed) the apps
    /// opened lately and then every app.
    pub fn search(&mut self) {
        let q = self.launcher.query.clone();
        self.launcher.sections.clear();
        if q.trim().is_empty() {
            let mut rows = Vec::new();
            let recent = self.recent();
            for id in &recent {
                if let Some(i) = self.entries.iter().position(|e| &e.app_id == id) {
                    rows.push(app_row(&self.entries, i));
                }
                if rows.len() >= 6 {
                    break;
                }
            }
            if !rows.is_empty() {
                self.launcher.sections.push((0, "Recent"));
            }
            self.launcher.sections.push((rows.len(), "All apps"));
            for i in 0..self.entries.len() {
                rows.push(app_row(&self.entries, i));
            }
            self.launcher.rows = rows;
        } else {
            self.launcher.rows = search::find(&q, &self.entries, &self.recent(), &self.web_search());
        }
        self.launcher.sel = 0;
        self.launcher.scroll = 0.0;
        self.launcher.dirty = true;
    }

    pub fn type_text(&mut self, c: char) {
        if c.is_control() {
            return;
        }
        self.launcher.query.push(c);
        self.search();
    }

    /// A key in the launcher. True when it was the launcher's.
    pub fn launcher_key(&mut self, vk: u16, ctrl: bool) -> bool {
        // A row's menu is open: the keys move through it.
        if self.popup.kind == Some(PopupKind::Menu) && matches!(vk, 0x1B | 0x0D | 0x26 | 0x28 | 0x09) {
            self.menu_key(vk);
            return true;
        }
        let n = self.launcher.rows.len();
        match vk {
            0x1B => self.close_launcher(),
            0x0D => self.run_row(self.launcher.sel, false),
            0x26 => {
                if self.launcher.sel > 0 {
                    self.launcher.sel -= 1;
                } else if n > 0 {
                    self.launcher.sel = n - 1;
                }
                self.keep_selection_in_view();
            }
            0x28 | 0x09 => {
                if n > 0 {
                    self.launcher.sel = (self.launcher.sel + 1) % n;
                }
                self.keep_selection_in_view();
            }
            0x08 => {
                if ctrl {
                    let t = self.launcher.query.trim_end().to_owned();
                    let cut = t.rfind(' ').map_or(0, |i| i + 1);
                    self.launcher.query.truncate(cut);
                } else {
                    self.launcher.query.pop();
                }
                self.search();
            }
            0x56 if ctrl => {
                let text = crate::platform::clipboard_text();
                let line = text.lines().next().unwrap_or("").to_owned();
                self.launcher.query.push_str(&line);
                self.search();
            }
            _ => return false,
        }
        self.launcher.dirty = true;
        true
    }

    fn keep_selection_in_view(&mut self) {
        let s = self.launcher.scale;
        let (top, bottom) = crate::view::row_span(&self.launcher, self.launcher.sel, s);
        let list_h = crate::view::list_height(&self.launcher, s);
        if top < self.launcher.scroll {
            self.launcher.scroll = top;
        } else if bottom > self.launcher.scroll + list_h {
            self.launcher.scroll = bottom - list_h;
        }
    }

    pub fn scroll_launcher(&mut self, delta: f32) {
        let s = self.launcher.scale;
        let max = (crate::view::content_height(&self.launcher, s) - crate::view::list_height(&self.launcher, s)).max(0.0);
        self.launcher.scroll = (self.launcher.scroll - delta * 0.6 * s).clamp(0.0, max);
        self.launcher.dirty = true;
    }

    /// Opens a launcher row (Enter or a click).
    pub fn run_row(&mut self, r: usize, admin: bool) {
        let Some(f) = self.launcher.rows.get(r).cloned() else { return };
        crate::log(&format!("launcher run {} ({})", f.name, f.kind.label()));
        if f.kind == Kind::Sum {
            let value = f.name.rsplit("= ").next().unwrap_or("").to_owned();
            crate::log(&format!("action copy {value}"));
            if !self.qa {
                crate::platform::set_clipboard_text(&value);
            }
            self.close_launcher();
            return;
        }
        self.close_launcher();
        if f.kind == Kind::App
            && let Launch::AppId(id) = &f.launch
        {
            self.remember(id);
        }
        apps::launch(&f.launch, admin);
    }

    pub fn launcher_menu(&mut self, r: usize, x: i32, y: i32) {
        let Some(f) = self.launcher.rows.get(r).cloned() else { return };
        let mut m = vec![with_icon(cmd::ADMIN, "Run as administrator", "shield")];
        if let Some(e) = f.entry {
            let pinned = self.pins.iter().any(|p| p.app_id.as_deref() == Some(self.entries[e].app_id.as_str()));
            m.insert(0, if pinned { with_icon(cmd::PIN, "Unpin from dock", "pinOff") } else { with_icon(cmd::PIN, "Pin to dock", "pin") });
            if self.entries[e].exe.is_some() {
                m.push(with_icon(cmd::LOCATION, "Open file location", "folderOpen"));
            }
        }
        let s = self.launcher.scale;
        self.open_menu(x, y, false, s, m, MenuOn::LauncherRow(r));
    }

    /// The launcher's power button: the power panel just above it, its right edge on the
    /// button's (`x`, `y`: the button's top right corner on the screen).
    pub fn power_menu(&mut self, x: i32, y: i32) {
        if self.popup.kind == Some(PopupKind::Power { back: false }) {
            self.hide_popup();
            return;
        }
        let s = self.launcher.scale;
        let kind = PopupKind::Power { back: false };
        let (w, h) = crate::view::popup_size(self, &kind, s);
        let (w, h) = (w.ceil() as i32, h.ceil() as i32);
        crate::log("panel Power");
        self.popup.kind = Some(kind);
        self.popup.scale = s;
        self.popup.hover = None;
        (self.popup.x, self.popup.y, self.popup.w, self.popup.h) = (x - w, y - h - (8.0 * s) as i32, w, h);
        crate::draw_popup_now(self);
        // SAFETY: moves and shows our own window without activating it.
        unsafe {
            let _ = SetWindowPos(self.popup.hwnd, Some(HWND_TOPMOST), self.popup.x, self.popup.y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
        crate::start_panel_timer(self.main);
    }

    // ---------- QA ----------

    /// What the QA run reads after each step.
    pub fn state(&self) -> Value {
        let items: Vec<Value> = self
            .items
            .iter()
            .enumerate()
            .map(|(i, it)| json!({ "name": it.name, "pinned": it.pin.is_some(), "windows": it.windows.len(), "active": self.active_window(i).is_some(), "flashing": self.flashing(i), "icon": self.icon_of(&it.icon_key).is_some() }))
            .collect();
        let tray: Vec<Value> = self.tray.iter().map(|t| json!({ "tip": t.tip, "shown": t.promoted })).collect();
        let rows: Vec<Value> = self.launcher.rows.iter().take(12).map(|r| json!({ "name": r.name, "kind": r.kind.label() })).collect();
        let popup = match &self.popup.kind {
            None => Value::Null,
            Some(PopupKind::Label(t)) => json!({ "label": t }),
            Some(PopupKind::Previews { windows, .. }) => json!({ "previews": windows.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>() }),
            Some(PopupKind::Overflow) => json!({ "overflow": self.tray.iter().filter(|t| !t.promoted).count() }),
            Some(PopupKind::Control) => json!({ "control": {
                "wifi": self.controls.wifi, "bluetooth": self.controls.bluetooth, "network": self.controls.network,
                "brightness": self.controls.brightness, "volume": self.status.volume.map(|v| v.0), "muted": self.status.volume.map(|v| v.1),
                "tiles": self.popup.hits.iter().filter_map(|(s, _)| match s { PopupSpot::Tile(t) => Some(*t), _ => None }).collect::<Vec<_>>(),
            } }),
            Some(PopupKind::Calendar { month }) => json!({ "calendar": { "month": month, "title": crate::panels::month_title(*month) } }),
            Some(PopupKind::Power { back }) => json!({ "power": { "back": back, "rows": self.popup.hits.iter().filter(|(s, _)| matches!(s, PopupSpot::Power(_))).count() } }),
            Some(PopupKind::Menu) => json!({ "menu": self.menu.iter().map(|m| m.text.clone()).collect::<Vec<_>>() }),
            Some(PopupKind::Dock) => json!({ "dock": {
                "switches": self.popup.hits.iter().filter(|(s, _)| matches!(s, PopupSpot::Setting(_))).count(),
                "engines": self.popup.hits.iter().filter(|(s, _)| matches!(s, PopupSpot::Engine(_))).count(),
            } }),
            Some(PopupKind::Network) => json!({ "network": {
                "wifi": self.controls.wifi,
                "wired": self.controls.wired.iter().map(|w| json!({ "name": w.name, "enabled": w.enabled, "connected": w.connected })).collect::<Vec<_>>(),
                "wlans": self.controls.wlans.iter().map(|w| json!({ "ssid": w.ssid, "connected": w.connected, "saved": w.saved, "secure": w.secure })).collect::<Vec<_>>(),
            } }),
            Some(PopupKind::Sound) => json!({ "sound": {
                "volume": self.status.volume.map(|v| v.0), "muted": self.status.volume.map(|v| v.1),
                "outputs": self.mixer.outputs.iter().map(|o| o.name.clone()).collect::<Vec<_>>(),
                "default": self.mixer.outputs.iter().find(|o| self.mixer.default.as_deref() == Some(&o.id)).map(|o| o.name.clone()),
                "apps": self.mixer.apps.iter().map(|a| json!({ "name": a.name, "volume": a.volume, "muted": a.muted })).collect::<Vec<_>>(),
            } }),
        };
        let playing = self.playing.as_ref().map(|p| json!({ "title": p.title, "artist": p.artist, "playing": p.playing }));
        let menu: Vec<Value> = self.menu.iter().map(|m| json!({ "cmd": m.cmd, "text": m.text, "checked": m.checked })).collect();
        json!({
            "spots": self.bars.first().map(|b| b.hits.iter().map(|(s, _)| s.code()).collect::<Vec<_>>()).unwrap_or_default(),
            "popupBack": self.popup.hits.iter().any(|(s, _)| *s == PopupSpot::Tile(tile::BACK)),
            "pageSpot": self.page_spot.filter(|_| self.popup.kind.as_ref().is_some_and(PopupKind::page)).map(Spot::code),
            "docks": self.bars.iter().map(|b| json!({ "shown": b.shown > 0.0, "maxed": b.maxed })).collect::<Vec<_>>(),
            "items": items,
            "tray": tray,
            "launcher": { "open": self.launcher.open, "query": self.launcher.query, "sel": self.launcher.sel, "rows": rows, "sections": self.launcher.sections.iter().map(|(_, t)| *t).collect::<Vec<_>>() },
            "popup": popup,
            "playing": playing,
            "menu": menu,
            "bars": self.bars.len(),
            "sofa": { "shown": self.sofa.is_some(), "windows": self.sofa_windows.len() },
            "weight": self.bars.first().map(|b| json!({ "on": (b.weight_on * 100.0).round() / 100.0, "x": b.warp_at.0.round(), "swell": (b.swell * 10.0).round() / 10.0, "room": b.room })),
            "frames": self.frames,
            "pad": self.pad.map(Spot::code),
            "settings": self.store.data.get("settings").cloned().unwrap_or(Value::Null),
        })
    }
}

fn app_row(entries: &[Entry], i: usize) -> Found {
    Found { name: entries[i].name.clone(), kind: Kind::App, launch: Launch::AppId(entries[i].app_id.clone()), entry: Some(i), glyph: "app" }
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

/// The full date, as Windows writes it for this user ("Tuesday, December 15, 2026").
fn long_date() -> String {
    use windows::Win32::Globalization::{DATE_LONGDATE, GetDateFormatEx};
    let mut d = [0u16; 128];
    // SAFETY: writes into a local buffer of the given size.
    let n = unsafe { GetDateFormatEx(None, DATE_LONGDATE, None, None, Some(&mut d), None) };
    String::from_utf16_lossy(&d[..(n.max(1) - 1) as usize])
}

/// Opens Explorer with a program's file selected.
fn open_location(exe: &str) {
    crate::log(&format!("action location {exe}"));
    if !crate::qa() {
        crate::platform::shell("explorer.exe", Some(&format!("/select,\"{exe}\"")), false);
    }
}

/// The files an app opened lately (its jump list's Recent), as (name, path).
fn recent_documents(app_id: Option<&str>) -> Vec<(String, String)> {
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

/// The work area (the screen less app bars) of the screen a point is on.
fn work_area_at(x: i32, y: i32) -> RECT {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint};
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: fills a local struct of the size it is given.
    unsafe {
        let m = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let _ = GetMonitorInfoW(m, &mut info);
    }
    info.rcWork
}
