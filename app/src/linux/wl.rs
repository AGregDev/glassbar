//! Glassbar's side of Wayland: the connection to KWin, our windows as layer surfaces (docks,
//! launcher, pop-ups, the strips along the bottom edge), the pointer and the keyboard, the
//! screens, the open windows and virtual desktops, and the clipboard.
//!
//! It all lives on the UI thread. What happens is kept as plain events (`take_events`) and
//! answered by `linux/app.rs` once the connection is free again, so shared code may ask for
//! anything at any time.
//!
//! Places are in pixels, as everywhere in Glassbar: every screen has its own part of one wide
//! plane (`Output::origin`), so screens of different scales never overlap. Wayland's own units
//! (whole logical pixels) are made here.

use super::keys::{Keys, virtual_key};
use crate::glass::Screen;
use crate::os::{RECT, Win};
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::FileExt;
use wayland_client::backend::ReadEventsGuard;
use wayland_client::globals::{GlobalList, GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_buffer, wl_compositor, wl_data_device, wl_data_device_manager, wl_data_offer, wl_data_source, wl_keyboard, wl_output, wl_pointer, wl_region, wl_registry, wl_seat, wl_shm, wl_shm_pool, wl_surface, wl_touch};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop, event_created_child};
use wayland_protocols::ext::background_effect::v1::client::{ext_background_effect_manager_v1, ext_background_effect_surface_v1};
use wayland_protocols::wp::cursor_shape::v1::client::{wp_cursor_shape_device_v1, wp_cursor_shape_manager_v1};
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
use wayland_protocols::xdg::activation::v1::client::{xdg_activation_token_v1, xdg_activation_v1};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1};
use wayland_protocols_plasma::blur::client::{org_kde_kwin_blur, org_kde_kwin_blur_manager};
use wayland_protocols_plasma::output_order::v1::client::kde_output_order_v1;
use wayland_protocols_plasma::plasma_virtual_desktop::client::{org_kde_plasma_virtual_desktop, org_kde_plasma_virtual_desktop_management};
use wayland_protocols_plasma::plasma_window_management::client::{org_kde_plasma_window, org_kde_plasma_window_management};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};

pub use zwlr_layer_shell_v1::Layer;

/// How far apart the screens' parts of the plane start.
const APART: i32 = 100_000;
/// Frames of one window the compositor can hold at a time.
const BUFFERS: i32 = 3;

/// Window states (`org_kde_plasma_window_management.state`).
pub mod state {
    pub const ACTIVE: u32 = 0x1;
    pub const MINIMIZED: u32 = 0x2;
    pub const MAXIMIZED: u32 = 0x4;
    pub const FULLSCREEN: u32 = 0x8;
    pub const ALL_DESKTOPS: u32 = 0x40;
    pub const ATTENTION: u32 = 0x80;
    pub const SKIP_TASKBAR: u32 = 0x1000;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Left,
    Right,
    Middle,
}

/// What happened, for the app: points are in window pixels.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Motion(Win, i32, i32),
    Leave(Win),
    Button { win: Win, x: i32, y: i32, button: Button, down: bool },
    /// The wheel, 120 to a notch, up is positive (as on Windows).
    Wheel { win: Win, x: i32, y: i32, delta: i32 },
    /// A key, by its Windows number when the launcher has a use for it, and the text it types.
    Key { win: Win, vk: Option<u16>, text: String, shift: bool, ctrl: bool },
    /// The keyboard came to one of our windows, or left it.
    Focus(Win, bool),
    /// The compositor closed a window of ours (its screen is gone).
    Closed(Win),
    /// The screens changed.
    Screens,
    /// The open windows, or the virtual desktop in use, changed.
    Windows,
}

/// Where a window of ours goes and how it behaves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    /// The picture's place and size.
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    /// Clear pixels under the picture that still take the pointer (the dock's gap to the edge, a
    /// pop-up's gap to the dock).
    pub below: i32,
    /// Rows at the top that leave the pointer to what is behind them (the dock's room).
    pub above: i32,
    pub layer: Layer,
    /// It can have the keyboard.
    pub keyboard: bool,
    /// It takes the pointer.
    pub input: bool,
    /// The corner radius of the compositor's blur behind it (none: 0).
    pub blur: f32,
    /// Nothing to see: only there for the pointer.
    pub blank: bool,
    /// The kind of window (KWin knows "dock" and "notification" by this).
    pub scope: &'static str,
}

impl Default for Place {
    fn default() -> Place {
        Place { x: 0, y: 0, w: 1, h: 1, below: 0, above: 0, layer: Layer::Overlay, keyboard: false, input: true, blur: 0.0, blank: false, scope: "glassbar" }
    }
}

/// An open window, as KWin describes it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Window {
    /// Our number for it.
    pub id: isize,
    /// KWin's name for it.
    pub uuid: String,
    pub title: String,
    /// Its desktop entry's name, or what it calls itself.
    pub app: String,
    pub icon: String,
    pub pid: u32,
    /// `state::…`
    pub flags: u32,
    /// On the desktop, in logical pixels (x, y, w, h).
    pub geometry: (i32, i32, i32, i32),
    pub desktops: Vec<String>,
    /// A dialog of another window.
    pub parent: bool,
}

// ---------- State ----------

struct Output {
    id: u32,
    /// Its part of the plane.
    slot: i32,
    handle: wl_output::WlOutput,
    xdg: Option<zxdg_output_v1::ZxdgOutputV1>,
    name: String,
    sideways: bool,
    mode: (i32, i32),
    factor: i32,
    /// In logical pixels.
    pos: (i32, i32),
    size: (i32, i32),
}

impl Output {
    /// Its size in pixels, as it stands.
    fn px(&self) -> (i32, i32) {
        if self.sideways { (self.mode.1, self.mode.0) } else { self.mode }
    }
    fn scale(&self) -> f64 {
        scale_of(self.px().0, self.size.0, self.factor)
    }
    fn origin(&self) -> (i32, i32) {
        (self.slot * APART, 0)
    }
}

/// A screen's scale from its width in pixels and in logical pixels, in steps of 1/120 (Wayland's
/// own steps for fractional scales).
fn scale_of(px: i32, logical: i32, factor: i32) -> f64 {
    if px <= 0 || logical <= 0 {
        return f64::from(factor.max(1));
    }
    ((f64::from(px) / f64::from(logical) * 120.0).round() / 120.0).clamp(0.5, 8.0)
}

/// Pixels to whole logical pixels, never smaller.
fn cover(px: i32, scale: f64) -> i32 {
    ((f64::from(px) / scale - 1e-6).ceil() as i32).max(1)
}

struct Picture {
    w: i32,
    h: i32,
    px: Vec<u8>,
}

/// The frames of one window, in memory shared with the compositor.
struct Pool {
    w: i32,
    h: i32,
    file: File,
    pool: wl_shm_pool::WlShmPool,
    /// Each frame, and whether the compositor still has it.
    made: Vec<(wl_buffer::WlBuffer, bool)>,
    serial: u32,
}

impl Pool {
    fn new(shm: &wl_shm::WlShm, qh: &QueueHandle<State>, serial: u32, w: i32, h: i32) -> Result<Pool, String> {
        let size = w.checked_mul(h).and_then(|n| n.checked_mul(4 * BUFFERS)).ok_or("a window too large")?;
        let file = memory(size as u64)?;
        let pool = shm.create_pool(file.as_fd(), size, qh, ());
        Ok(Pool { w, h, file, pool, made: Vec::new(), serial })
    }

    /// A frame the compositor is done with.
    fn free(&mut self, qh: &QueueHandle<State>, win: Win) -> Option<usize> {
        if let Some(i) = self.made.iter().position(|(_, held)| !held) {
            return Some(i);
        }
        let n = self.made.len();
        if n as i32 >= BUFFERS {
            return None;
        }
        let b = self.pool.create_buffer(n as i32 * self.w * self.h * 4, self.w, self.h, self.w * 4, wl_shm::Format::Argb8888, qh, (win, self.serial, n));
        self.made.push((b, false));
        Some(n)
    }

    /// Puts a picture at the top left of frame `i`; the rest stays clear.
    fn write(&self, i: usize, w: i32, h: i32, px: &[u8]) -> std::io::Result<()> {
        let start = i as u64 * (self.w * self.h * 4) as u64;
        if w == self.w {
            return self.file.write_all_at(&px[..(w * h * 4) as usize], start);
        }
        for (y, row) in px.chunks_exact((w * 4) as usize).take(h as usize).enumerate() {
            self.file.write_all_at(row, start + y as u64 * (self.w * 4) as u64)?;
        }
        Ok(())
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        for (b, _) in &self.made {
            b.destroy();
        }
        self.pool.destroy();
    }
}

/// A file in memory, to share with the compositor.
pub fn memory(size: u64) -> Result<File, String> {
    // SAFETY: makes a new file; the name is a constant that ends in a zero byte.
    let fd = unsafe { libc::memfd_create(c"glassbar".as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    // SAFETY: the file just made, owned from here on.
    let file = unsafe { File::from_raw_fd(fd) };
    file.set_len(size).map_err(|e| e.to_string())?;
    Ok(file)
}

enum Blur {
    /// Up to Plasma 6.6.
    Kwin(org_kde_kwin_blur::OrgKdeKwinBlur),
    /// From Plasma 6.7.
    Effect(ext_background_effect_surface_v1::ExtBackgroundEffectSurfaceV1),
}

/// A window of ours that is up.
struct Surf {
    win: Win,
    output: u32,
    scale: f64,
    place: Place,
    /// Its size and place on its screen in logical pixels.
    size: (i32, i32),
    at: (i32, i32),
    surface: wl_surface::WlSurface,
    layer: zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
    viewport: Option<wp_viewport::WpViewport>,
    blur: Option<Blur>,
    /// The compositor has answered: a picture may be attached.
    configured: bool,
    /// Its size changed: the rest of the change goes out with the picture that fits it.
    waiting: bool,
    /// It goes once the pointer has left it (`hide_when_left`).
    leaving: bool,
    pool: Option<Pool>,
}

impl Surf {
    /// The size of its frames.
    fn frame(&self) -> (i32, i32) {
        if self.place.blank && self.viewport.is_some() {
            return (1, 1);
        }
        let px = |v: i32| (f64::from(v) * self.scale).round() as i32;
        (px(self.size.0).max(self.place.w), px(self.size.1).max(self.place.h))
    }
}

impl Drop for Surf {
    fn drop(&mut self) {
        match self.blur.take() {
            Some(Blur::Kwin(b)) => b.release(),
            Some(Blur::Effect(b)) => b.destroy(),
            None => {}
        }
        if let Some(v) = self.viewport.take() {
            v.destroy();
        }
        self.layer.destroy();
        self.surface.destroy();
    }
}

#[derive(Default)]
struct Pointer {
    handle: Option<wl_pointer::WlPointer>,
    shape: Option<wp_cursor_shape_device_v1::WpCursorShapeDeviceV1>,
    on: Option<Win>,
    /// In logical pixels of the window it is on.
    x: f64,
    y: f64,
    /// The wheel in this frame: exact steps (120 to a notch), and how far (logical pixels).
    steps: Option<i32>,
    far: f64,
    /// What is left of a notch, from a touchpad.
    rest: f64,
}

#[derive(Default)]
struct Keyboard {
    handle: Option<wl_keyboard::WlKeyboard>,
    keys: Option<Keys>,
    on: Option<Win>,
    /// Repeats a second, and how long a key is held before the first (ms).
    rate: i32,
    delay: i32,
    /// The key held down, and when it repeats next.
    held: Option<(u32, f64)>,
}

struct Offer {
    handle: wl_data_offer::WlDataOffer,
    kinds: Vec<String>,
}

struct Entry {
    window: Window,
    handle: org_kde_plasma_window::OrgKdePlasmaWindow,
    /// KWin has told us all of it once.
    ready: bool,
}

struct Desktop {
    id: String,
    handle: org_kde_plasma_virtual_desktop::OrgKdePlasmaVirtualDesktop,
    active: bool,
}

pub struct State {
    qh: QueueHandle<State>,
    compositor: wl_compositor::WlCompositor,
    shm: wl_shm::WlShm,
    shell: zwlr_layer_shell_v1::ZwlrLayerShellV1,
    viewporter: Option<wp_viewporter::WpViewporter>,
    shapes: Option<wp_cursor_shape_manager_v1::WpCursorShapeManagerV1>,
    xdg_outputs: Option<zxdg_output_manager_v1::ZxdgOutputManagerV1>,
    kwin_blur: Option<org_kde_kwin_blur_manager::OrgKdeKwinBlurManager>,
    effects: Option<ext_background_effect_manager_v1::ExtBackgroundEffectManagerV1>,
    can_blur: bool,
    activation: Option<xdg_activation_v1::XdgActivationV1>,
    data_manager: Option<wl_data_device_manager::WlDataDeviceManager>,
    data_device: Option<wl_data_device::WlDataDevice>,
    management: Option<org_kde_plasma_window_management::OrgKdePlasmaWindowManagement>,
    _desktop_management: Option<org_kde_plasma_virtual_desktop_management::OrgKdePlasmaVirtualDesktopManagement>,
    _order: Option<kde_output_order_v1::KdeOutputOrderV1>,
    seat: Option<(u32, wl_seat::WlSeat)>,
    pointer: Pointer,
    keyboard: Keyboard,
    touch: Option<wl_touch::WlTouch>,
    /// The finger that stands for the pointer, and the window it went down on.
    finger: Option<(i32, Win)>,
    /// The last press or key, as the compositor numbered it.
    serial: u32,
    outputs: Vec<Output>,
    /// The screens' names, the main one first.
    order: Vec<String>,
    order_next: Vec<String>,
    surfaces: Vec<Surf>,
    /// Pictures drawn before their window could take them.
    pictures: HashMap<Win, Picture>,
    pools: u32,
    windows: Vec<Entry>,
    window_count: isize,
    desktops: Vec<Desktop>,
    showing_desktop: bool,
    offers: Vec<Offer>,
    selection: Option<wl_data_offer::WlDataOffer>,
    /// What we put on the clipboard.
    copied: Option<(wl_data_source::WlDataSource, String)>,
    token: Option<String>,
    events: Vec<Event>,
}

struct Wl {
    conn: Connection,
    queue: EventQueue<State>,
    state: State,
}

thread_local! {
    static WL: RefCell<Option<Wl>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    WL.with(|w| w.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(|w| f(&mut w.state))))
}

fn with_queue<R>(f: impl FnOnce(&mut EventQueue<State>, &mut State) -> R) -> Option<R> {
    WL.with(|w| w.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(|w| f(&mut w.queue, &mut w.state))))
}

fn bind<I>(g: &GlobalList, qh: &QueueHandle<State>, lowest: u32, highest: u32) -> Option<I>
where
    I: Proxy + 'static,
    State: Dispatch<I, ()>,
{
    g.bind::<I, State, ()>(qh, lowest..=highest.min(I::interface().version), ()).ok()
}

// ---------- The connection ----------

/// Connects to the compositor. An error says what is missing, in words for the user.
pub fn connect() -> Result<(), String> {
    let conn = Connection::connect_to_env().map_err(|e| format!("Glassbar needs a Wayland session ({e})."))?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn).map_err(|e| e.to_string())?;
    let qh = queue.handle();
    let missing = |what: &str| format!("This desktop has no {what}. Glassbar needs KDE Plasma 6 on Wayland.");
    let compositor = bind(&globals, &qh, 4, 6).ok_or_else(|| missing("wl_compositor 4"))?;
    let shm = bind(&globals, &qh, 1, 1).ok_or_else(|| missing("wl_shm"))?;
    let shell = bind(&globals, &qh, 3, 4).ok_or_else(|| missing("layer shell (GNOME does not offer it)"))?;
    let mut state = State {
        qh: qh.clone(),
        compositor,
        shm,
        shell,
        viewporter: bind(&globals, &qh, 1, 1),
        shapes: bind(&globals, &qh, 1, 1),
        xdg_outputs: bind(&globals, &qh, 2, 3),
        kwin_blur: bind(&globals, &qh, 1, 1),
        effects: bind(&globals, &qh, 1, 1),
        can_blur: false,
        activation: bind(&globals, &qh, 1, 1),
        data_manager: bind(&globals, &qh, 1, 3),
        data_device: None,
        // (`stacking_order` needs nothing of ours; 13 names windows by their UUID.)
        management: bind(&globals, &qh, 13, 16),
        _desktop_management: bind(&globals, &qh, 1, 2),
        _order: bind(&globals, &qh, 1, 1),
        seat: None,
        pointer: Pointer::default(),
        keyboard: Keyboard { rate: 25, delay: 600, ..Default::default() },
        touch: None,
        finger: None,
        serial: 0,
        outputs: Vec::new(),
        order: Vec::new(),
        order_next: Vec::new(),
        surfaces: Vec::new(),
        pictures: HashMap::new(),
        pools: 0,
        windows: Vec::new(),
        window_count: 0,
        desktops: Vec::new(),
        showing_desktop: false,
        offers: Vec::new(),
        selection: None,
        copied: None,
        token: None,
        events: Vec::new(),
    };
    for g in globals.contents().clone_list() {
        state.global(globals.registry(), g.name, &g.interface, g.version);
    }
    // The screens and the seat describe themselves, then the windows; then their details.
    for _ in 0..3 {
        queue.roundtrip(&mut state).map_err(|e| e.to_string())?;
    }
    crate::log(&format!("wayland: {} screens, window list {}, blur {}", state.outputs.len(), state.management.is_some(), state.can_blur || state.kwin_blur.is_some()));
    WL.set(Some(Wl { conn, queue, state }));
    Ok(())
}

/// Closes the connection (every window of ours goes with it).
pub fn disconnect() {
    if let Some(w) = WL.take() {
        let Wl { conn, queue, state } = w;
        drop(state);
        drop(queue);
        let _ = conn.flush();
    }
}

/// Whether KWin gives us its window list.
pub fn has_window_list() -> bool {
    with(|s| s.management.is_some()).unwrap_or(false)
}

pub fn flush() {
    WL.with(|w| {
        if let Ok(g) = w.try_borrow()
            && let Some(w) = g.as_ref()
        {
            let _ = w.conn.flush();
        }
    });
}

/// Handles what has been read (it becomes events).
pub fn dispatch() -> Result<(), String> {
    with_queue(|q, s| q.dispatch_pending(s).map(|_| ())).unwrap_or(Ok(())).map_err(|e| e.to_string())
}

/// Sends what waits and gets ready to read. `None`: there is more to handle first.
pub fn prepare() -> Result<Option<ReadEventsGuard>, String> {
    with_queue(|q, _| {
        match q.flush() {
            Ok(()) => {}
            // The compositor is slow to read: it goes out with the next flush.
            Err(wayland_client::backend::WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e.to_string()),
        }
        Ok(q.prepare_read())
    })
    .unwrap_or(Ok(None))
}

pub fn take_events() -> Vec<Event> {
    with(|s| std::mem::take(&mut s.events)).unwrap_or_default()
}

/// Whether something happened that nobody has taken yet.
pub fn pending() -> bool {
    with(|s| !s.events.is_empty()).unwrap_or(false)
}

// ---------- Screens ----------

/// Every screen, the main one first.
pub fn screens() -> Vec<Screen> {
    with(|s| {
        let mut list: Vec<&Output> = s.outputs.iter().filter(|o| o.mode.0 > 0).collect();
        list.sort_by_key(|o| (s.order.iter().position(|n| *n == o.name).unwrap_or(usize::MAX), o.slot));
        list.iter()
            .enumerate()
            .map(|(i, o)| {
                let ((x, y), (w, h)) = (o.origin(), o.px());
                let area = RECT { left: x, top: y, right: x + w, bottom: y + h };
                Screen { handle: o.id as isize, area, work: area, scale: o.scale() as f32, primary: i == 0 }
            })
            .collect()
    })
    .unwrap_or_default()
}

/// The scale of the screen at `x`.
pub fn scale_at(x: i32) -> f32 {
    with(|s| s.output_at(x).map(|o| o.scale() as f32)).flatten().unwrap_or(1.0)
}

/// A screen's name ("DP-1").
pub fn screen_name(handle: isize) -> Option<String> {
    with(|s| s.outputs.iter().find(|o| o.id as isize == handle).map(|o| o.name.clone())).flatten()
}

/// The screen a window is on (its middle, or the nearest).
pub fn screen_at(geometry: (i32, i32, i32, i32)) -> Option<isize> {
    let (x, y) = (geometry.0 + geometry.2 / 2, geometry.1 + geometry.3 / 2);
    with(|s| {
        let far = |o: &&Output| {
            let d = |v: i32, a: i32, n: i32| if v < a { a - v } else { (v - (a + n - 1)).max(0) };
            d(x, o.pos.0, o.size.0) + d(y, o.pos.1, o.size.1)
        };
        s.outputs.iter().min_by_key(far).map(|o| o.id as isize)
    })
    .flatten()
}

/// A part of the plane as (x, y, w, h) on the desktop, in logical pixels, whole ones that cover it.
pub fn to_desktop(r: RECT) -> Option<(i32, i32, i32, i32)> {
    with(|s| {
        let o = s.output_at(r.left)?;
        let (ox, oy) = o.origin();
        let k = o.scale();
        let lo = |v: i32| (f64::from(v) / k + 1e-6).floor() as i32;
        let hi = |v: i32| (f64::from(v) / k - 1e-6).ceil() as i32;
        let (x, y) = (lo(r.left - ox), lo(r.top - oy));
        Some((o.pos.0 + x, o.pos.1 + y, hi(r.right - ox) - x, hi(r.bottom - oy) - y))
    })
    .flatten()
}

/// The part of the plane that part of the desktop is (`to_desktop` turned round), on the screen
/// at `x`.
pub fn from_desktop(x: i32, at: (i32, i32, i32, i32)) -> Option<RECT> {
    with(|s| {
        let o = s.output_at(x)?;
        let (ox, oy) = o.origin();
        let k = o.scale();
        let px = |v: i32| (f64::from(v) * k).round() as i32;
        let (l, t) = (at.0 - o.pos.0, at.1 - o.pos.1);
        Some(RECT { left: ox + px(l), top: oy + px(t), right: ox + px(l + at.2), bottom: oy + px(t + at.3) })
    })
    .flatten()
}

// ---------- Our windows ----------

/// Puts a window of ours at a place (made if it is not up yet). It shows once it has a picture.
pub fn place(win: Win, p: Place) {
    with(|s| s.place(win, p));
}

/// Takes a window of ours off the screen.
pub fn hide(win: Win) {
    with(|s| s.hide(win));
}

/// The same, but not while the pointer is on it: until it moves off, only this window can say
/// that it is there (KWin looks at what is under a resting pointer when windows come and go, not
/// when one slides under it).
pub fn hide_when_left(win: Win) {
    with(|s| {
        if s.pointer.on == Some(win)
            && let Some(f) = s.surfaces.iter_mut().find(|f| f.win == win)
        {
            f.leaving = true;
        } else {
            s.hide(win);
        }
    });
}

pub fn is_up(win: Win) -> bool {
    with(|s| s.surfaces.iter().any(|x| x.win == win)).unwrap_or(false)
}

/// Keeps `height` pixels along the bottom of a screen free of maximized windows, for as long as
/// `win` is up.
pub fn reserve(win: Win, screen: isize, height: i32) {
    with(|s| s.reserve(win, screen, height));
}

/// A new picture of a window (premultiplied BGRA). Kept until the window can take it.
pub fn present(win: Win, w: u32, h: u32, px: &[u8]) -> Result<(), String> {
    let (w, h) = (w as i32, h as i32);
    with(|s| {
        s.pictures.remove(&win);
        if !s.attach(win, Some((w, h, px))) {
            s.pictures.insert(win, Picture { w, h, px: px.to_vec() });
        }
    })
    .ok_or_else(|| "no connection".to_owned())
}

/// Where the pointer is while it is over a window of ours (Wayland does not say otherwise).
pub fn pointer() -> Option<(i32, i32)> {
    with(|s| {
        let win = s.pointer.on?;
        let f = s.surfaces.iter().find(|f| f.win == win)?;
        Some((f.place.x + (s.pointer.x * f.scale).floor() as i32, f.place.y + (s.pointer.y * f.scale).floor() as i32))
    })
    .flatten()
}

/// Whether the compositor blurs what is behind our windows (the person can switch that off).
pub fn blurs() -> bool {
    with(|s| s.can_blur || s.kwin_blur.is_some()).unwrap_or(false)
}

/// Whether Shift and Ctrl are held (KWin tells the window under the pointer too, not only the one
/// with the keyboard).
pub fn modifiers() -> (bool, bool) {
    with(|s| s.keyboard.keys.as_ref().map(|k| (k.shift(), k.ctrl()))).flatten().unwrap_or_default()
}

/// When a held key repeats next (ms, `crate::now`).
pub fn next_repeat() -> Option<f64> {
    with(|s| s.keyboard.held.map(|(_, at)| at)).flatten()
}

/// Repeats the held key when it is time.
pub fn repeat_key() {
    with(|s| {
        let now = crate::now();
        if let Some((key, at)) = s.keyboard.held
            && now >= at
        {
            s.keyboard.held = Some((key, now + 1000.0 / f64::from(s.keyboard.rate.max(1))));
            s.key_down(key);
        }
    });
}

impl State {
    fn output_at(&self, x: i32) -> Option<&Output> {
        let slot = x.div_euclid(APART);
        self.outputs.iter().find(|o| o.slot == slot)
    }

    fn place(&mut self, win: Win, p: Place) {
        let Some(out) = self.output_at(p.x) else { return };
        let (id, scale, origin) = (out.id, out.scale(), out.origin());
        let handle = out.handle.clone();
        let logical = |v: i32| (f64::from(v) / scale).round() as i32;
        let at = (logical(p.x - origin.0), logical(p.y - origin.1));
        let size = (cover(p.w, scale), cover(p.h + p.below, scale));
        if self.surfaces.iter().any(|s| s.win == win && (s.output != id || s.scale != scale || s.place.scope != p.scope)) {
            // (A picture already drawn for the new place stays.)
            let kept = self.pictures.remove(&win);
            self.hide(win);
            self.pictures.extend(kept.map(|k| (win, k)));
        }
        let Some(i) = self.surfaces.iter().position(|s| s.win == win) else {
            let surface = self.compositor.create_surface(&self.qh, ());
            let layer = self.shell.get_layer_surface(&surface, Some(&handle), p.layer, p.scope.to_owned(), &self.qh, win);
            layer.set_anchor(zwlr_layer_surface_v1::Anchor::Top | zwlr_layer_surface_v1::Anchor::Left);
            layer.set_exclusive_zone(-1);
            let viewport = self.viewporter.as_ref().map(|v| v.get_viewport(&surface, &self.qh, ()));
            self.surfaces.push(Surf { win, output: id, scale, place: p, size, at, surface, layer, viewport, blur: None, configured: false, waiting: false, leaving: false, pool: None });
            let i = self.surfaces.len() - 1;
            self.shape(i);
            let s = &self.surfaces[i];
            s.layer.set_keyboard_interactivity(interactivity(p.keyboard));
            s.layer.set_size(size.0 as u32, size.1 as u32);
            s.layer.set_margin(at.1, 0, 0, at.0);
            // Without a picture: the compositor answers with `configure`.
            s.surface.commit();
            return;
        };
        self.surfaces[i].leaving = false;
        let had = self.surfaces[i].place;
        let resized = self.surfaces[i].size != size || (had.w, had.h) != (p.w, p.h);
        let moved = self.surfaces[i].at != at;
        if had == p && !resized && !moved {
            return;
        }
        {
            let s = &mut self.surfaces[i];
            s.place = p;
            s.size = size;
            s.at = at;
            if had.layer != p.layer {
                s.layer.set_layer(p.layer);
            }
            if had.keyboard != p.keyboard {
                s.layer.set_keyboard_interactivity(interactivity(p.keyboard));
            }
            s.layer.set_size(size.0 as u32, size.1 as u32);
            s.layer.set_margin(at.1, 0, 0, at.0);
            s.waiting |= resized;
        }
        if resized || had.above != p.above || had.input != p.input || had.blur != p.blur {
            self.shape(i);
        }
        if self.surfaces[i].waiting {
            // With the picture that fits, when it is there already.
            self.attach_kept(win);
        } else {
            self.surfaces[i].surface.commit();
        }
    }

    /// Tells the compositor where window `i` takes the pointer, and where to blur behind it.
    fn shape(&mut self, i: usize) {
        let s = &self.surfaces[i];
        let (w, h) = s.size;
        let p = s.place;
        let k = s.scale;
        if !p.input || p.above > 0 {
            let r = self.compositor.create_region(&self.qh, ());
            if p.input {
                let top = (f64::from(p.above) / k).round() as i32;
                r.add(0, top, w, h - top);
            }
            s.surface.set_input_region(Some(&r));
            r.destroy();
        } else {
            s.surface.set_input_region(None);
        }
        if p.blur <= 0.0 && s.blur.is_none() {
            return;
        }
        let region = (p.blur > 0.0).then(|| {
            let r = self.compositor.create_region(&self.qh, ());
            for (x, y, w, h) in rounded_rows((f64::from(p.w) / k).round() as i32, (f64::from(p.h) / k).round() as i32, f64::from(p.blur) / k) {
                r.add(x, y, w, h);
            }
            r
        });
        if s.blur.is_none() {
            let new = if let Some(e) = self.effects.as_ref().filter(|_| self.can_blur) {
                Some(Blur::Effect(e.get_background_effect(&s.surface, &self.qh, ())))
            } else {
                self.kwin_blur.as_ref().map(|m| Blur::Kwin(m.create(&s.surface, &self.qh, ())))
            };
            self.surfaces[i].blur = new;
        }
        match (&self.surfaces[i].blur, &region) {
            (Some(Blur::Effect(b)), _) => b.set_blur_region(region.as_ref()),
            (Some(Blur::Kwin(b)), Some(r)) => {
                b.set_region(Some(r));
                b.commit();
            }
            (Some(Blur::Kwin(_)), None) => {
                // (An empty region here means the whole window: the blur itself goes.)
                if let (Some(m), Some(Blur::Kwin(b))) = (&self.kwin_blur, self.surfaces[i].blur.take()) {
                    m.unset(&self.surfaces[i].surface);
                    b.release();
                }
            }
            (None, _) => {}
        }
        if let Some(r) = region {
            r.destroy();
        }
    }

    fn reserve(&mut self, win: Win, screen: isize, height: i32) {
        let Some(out) = self.outputs.iter().find(|o| o.id as isize == screen) else { return };
        let zone = (f64::from(height) / out.scale()).round() as i32;
        let place = Place { h: height, blank: true, input: false, layer: Layer::Bottom, scope: "glassbar-space", ..Default::default() };
        if let Some(s) = self.surfaces.iter().find(|s| s.win == win) {
            if s.output == out.id && s.place == place {
                return;
            }
            self.hide(win);
        }
        let Some(out) = self.outputs.iter().find(|o| o.id as isize == screen) else { return };
        let surface = self.compositor.create_surface(&self.qh, ());
        let layer = self.shell.get_layer_surface(&surface, Some(&out.handle), Layer::Bottom, place.scope.to_owned(), &self.qh, win);
        use zwlr_layer_surface_v1::Anchor;
        layer.set_anchor(Anchor::Bottom | Anchor::Left | Anchor::Right);
        layer.set_size(0, 1);
        layer.set_exclusive_zone(zone);
        let empty = self.compositor.create_region(&self.qh, ());
        surface.set_input_region(Some(&empty));
        empty.destroy();
        let viewport = self.viewporter.as_ref().map(|v| v.get_viewport(&surface, &self.qh, ()));
        surface.commit();
        self.surfaces.push(Surf { win, output: out.id, scale: out.scale(), place, size: (1, 1), at: (0, 0), surface, layer, viewport, blur: None, configured: false, waiting: false, leaving: false, pool: None });
    }

    fn hide(&mut self, win: Win) {
        self.pictures.remove(&win);
        let Some(i) = self.surfaces.iter().position(|s| s.win == win) else { return };
        if self.pointer.on == Some(win) {
            self.pointer.on = None;
            self.events.push(Event::Leave(win));
        }
        if self.finger.is_some_and(|(_, w)| w == win) {
            self.finger = None;
        }
        if self.keyboard.on == Some(win) {
            self.keyboard.on = None;
            self.keyboard.held = None;
        }
        drop(self.surfaces.remove(i));
    }

    /// Shows the picture kept for a window, if it can take it now.
    fn attach_kept(&mut self, win: Win) {
        if let Some(p) = self.pictures.remove(&win) {
            if !self.attach(win, Some((p.w, p.h, &p.px))) {
                self.pictures.insert(win, p);
            }
        } else {
            self.attach(win, None);
        }
    }

    /// Hands a window's picture to the compositor, with every change waiting for it. False when
    /// it cannot take it yet: not up, not answered, another size, or every frame still in use.
    fn attach(&mut self, win: Win, picture: Option<(i32, i32, &[u8])>) -> bool {
        let Some(i) = self.surfaces.iter().position(|s| s.win == win) else { return false };
        let s = &mut self.surfaces[i];
        if !s.configured {
            return false;
        }
        let fits = match picture {
            Some((w, h, _)) => (w, h) == (s.place.w, s.place.h) && !s.place.blank,
            None => s.place.blank,
        };
        if !fits {
            return false;
        }
        let (fw, fh) = s.frame();
        if s.pool.as_ref().is_none_or(|p| (p.w, p.h) != (fw, fh)) {
            self.pools += 1;
            match Pool::new(&self.shm, &self.qh, self.pools, fw, fh) {
                Ok(p) => s.pool = Some(p),
                Err(e) => {
                    crate::log(&format!("window memory: {e}"));
                    return false;
                }
            }
        }
        let Some(pool) = s.pool.as_mut() else { return false };
        let Some(n) = pool.free(&self.qh, win) else { return false };
        if let Some((w, h, px)) = picture
            && let Err(e) = pool.write(n, w, h, px)
        {
            crate::log(&format!("window memory: {e}"));
            return false;
        }
        let (buffer, held) = &mut pool.made[n];
        *held = true;
        s.surface.attach(Some(buffer), 0, 0);
        s.surface.damage_buffer(0, 0, fw, fh);
        match &s.viewport {
            Some(v) => v.set_destination(s.size.0, s.size.1),
            None => s.surface.set_buffer_scale(s.scale.round().max(1.0) as i32),
        }
        s.surface.commit();
        s.waiting = false;
        true
    }

    // ---------- Pointer and keys ----------

    /// The pointer (or the finger) is off one of our windows.
    fn left(&mut self, win: Win) {
        self.pointer.on = None;
        self.events.push(Event::Leave(win));
        if self.surfaces.iter().any(|f| f.win == win && f.leaving) {
            self.hide(win);
        }
    }

    fn window_of(&self, surface: &wl_surface::WlSurface) -> Option<Win> {
        self.surfaces.iter().find(|s| s.surface == *surface).map(|s| s.win)
    }

    /// The pointer in window pixels.
    fn point(&self, win: Win) -> (i32, i32) {
        let k = self.surfaces.iter().find(|s| s.win == win).map_or(1.0, |s| s.scale);
        ((self.pointer.x * k).floor() as i32, (self.pointer.y * k).floor() as i32)
    }

    fn moved(&mut self) {
        let Some(win) = self.pointer.on else { return };
        let (x, y) = self.point(win);
        // Only where it is now counts: a place not looked at yet is replaced.
        if let Some(Event::Motion(w, ex, ey)) = self.events.last_mut()
            && *w == win
        {
            (*ex, *ey) = (x, y);
            return;
        }
        self.events.push(Event::Motion(win, x, y));
    }

    fn button(&mut self, button: Button, down: bool) {
        let Some(win) = self.pointer.on else { return };
        let (x, y) = self.point(win);
        self.events.push(Event::Button { win, x, y, button, down });
    }

    /// The end of a group of pointer events: the wheel's go out as one.
    fn pointer_frame(&mut self) {
        let (steps, far) = (self.pointer.steps.take(), std::mem::take(&mut self.pointer.far));
        let delta = match steps {
            Some(n) => -n,
            None if far != 0.0 => {
                // A touchpad: 15 logical pixels are a notch, as for libinput's wheels.
                self.pointer.rest -= far / 15.0 * 120.0;
                let whole = self.pointer.rest.trunc();
                self.pointer.rest -= whole;
                whole as i32
            }
            None => 0,
        };
        let Some(win) = self.pointer.on else { return };
        if delta != 0 {
            let (x, y) = self.point(win);
            self.events.push(Event::Wheel { win, x, y, delta });
        }
    }

    fn key_down(&mut self, key: u32) {
        let (Some(win), Some(keys)) = (self.keyboard.on, self.keyboard.keys.as_mut()) else { return };
        let stroke = keys.press(key);
        let (shift, ctrl, other) = (keys.shift(), keys.ctrl(), keys.alt_or_meta());
        let vk = virtual_key(stroke.sym).filter(|_| !other);
        let text = if ctrl || other { String::new() } else { stroke.text.chars().filter(|c| !c.is_control()).collect() };
        if vk.is_some() || !text.is_empty() {
            self.events.push(Event::Key { win, vk, text, shift, ctrl });
        }
    }

    // ---------- Globals ----------

    fn global(&mut self, registry: &wl_registry::WlRegistry, name: u32, interface: &str, version: u32) {
        match interface {
            "wl_output" => {
                let handle = registry.bind::<wl_output::WlOutput, _, _>(name, version.min(4), &self.qh, name);
                let xdg = self.xdg_outputs.as_ref().map(|m| m.get_xdg_output(&handle, &self.qh, name));
                let slot = (0..).find(|n| !self.outputs.iter().any(|o| o.slot == *n)).unwrap_or(0);
                self.outputs.push(Output { id: name, slot, handle, xdg, name: String::new(), sideways: false, mode: (0, 0), factor: 1, pos: (0, 0), size: (0, 0) });
            }
            "wl_seat" if self.seat.is_none() => {
                let seat = registry.bind::<wl_seat::WlSeat, _, _>(name, version.min(8), &self.qh, ());
                self.data_device = self.data_manager.as_ref().map(|m| m.get_data_device(&seat, &self.qh, ()));
                self.seat = Some((name, seat));
            }
            _ => {}
        }
    }

    fn global_gone(&mut self, name: u32) {
        if let Some(i) = self.outputs.iter().position(|o| o.id == name) {
            let o = self.outputs.remove(i);
            let gone: Vec<Win> = self.surfaces.iter().filter(|s| s.output == name).map(|s| s.win).collect();
            for win in gone {
                self.hide(win);
            }
            if let Some(x) = o.xdg {
                x.destroy();
            }
            if o.handle.version() >= 3 {
                o.handle.release();
            }
            self.screens_changed();
        }
    }

    fn screens_changed(&mut self) {
        if !self.events.contains(&Event::Screens) {
            self.events.push(Event::Screens);
        }
    }

    fn windows_changed(&mut self) {
        if !self.events.contains(&Event::Windows) {
            self.events.push(Event::Windows);
        }
    }
}

fn interactivity(on: bool) -> zwlr_layer_surface_v1::KeyboardInteractivity {
    if on { zwlr_layer_surface_v1::KeyboardInteractivity::OnDemand } else { zwlr_layer_surface_v1::KeyboardInteractivity::None }
}

/// A rectangle with round corners as whole rows (x, y, w, h), for a region.
fn rounded_rows(w: i32, h: i32, radius: f64) -> Vec<(i32, i32, i32, i32)> {
    let n = (radius.ceil() as i32).min(h / 2).max(0);
    let mut rows = Vec::new();
    for y in 0..n {
        let d = radius - f64::from(y) - 0.5;
        let inset = (radius - (radius * radius - d * d).max(0.0).sqrt()).round() as i32;
        if w > 2 * inset {
            rows.push((inset, y, w - 2 * inset, 1));
            rows.push((inset, h - 1 - y, w - 2 * inset, 1));
        }
    }
    if h > 2 * n {
        rows.push((0, n, w, h - 2 * n));
    }
    rows
}

// ---------- Open windows ----------

/// The windows a person would call open on the desktop in use, as KWin lists them.
pub fn windows() -> Vec<Window> {
    with(|s| {
        let here = s.desktops.iter().find(|d| d.active).map(|d| d.id.clone());
        let on = |w: &Window| w.flags & state::ALL_DESKTOPS != 0 || w.desktops.is_empty() || here.as_ref().is_none_or(|h| w.desktops.contains(h));
        s.windows.iter().filter(|e| e.ready && on(&e.window)).map(|e| e.window.clone()).collect()
    })
    .unwrap_or_default()
}

/// The window in front, as KWin has it (none while one of ours has the keyboard).
pub fn active() -> Option<isize> {
    with(|s| s.windows.iter().find(|e| e.ready && e.window.flags & (state::ACTIVE | state::MINIMIZED) == state::ACTIVE).map(|e| e.window.id)).flatten()
}

/// Whether a window of ours that takes the keyboard is up.
pub fn wants_keyboard() -> bool {
    with(|s| s.surfaces.iter().any(|f| f.place.keyboard)).unwrap_or(false)
}

/// One window by our number, on whatever desktop it is.
pub fn window(id: isize) -> Option<Window> {
    with(|s| s.windows.iter().find(|e| e.window.id == id).map(|e| e.window.clone())).flatten()
}

/// Turns states of a window (`state::…`) on or off.
pub fn set_window(id: isize, flags: u32, on: bool) {
    with(|s| {
        if let Some(e) = s.windows.iter().find(|e| e.window.id == id) {
            e.handle.set_state(flags, if on { flags } else { 0 });
        }
    });
}

pub fn close_window(id: isize) {
    with(|s| {
        if let Some(e) = s.windows.iter().find(|e| e.window.id == id) {
            e.handle.close();
        }
    });
}

/// Tells KWin which part of a window of ours stands for an open window: it shrinks there when it
/// is minimized. In window pixels.
pub fn set_icon_place(id: isize, on: Win, r: crate::draw::Rect) {
    with(|s| {
        let (Some(e), Some(f)) = (s.windows.iter().find(|e| e.window.id == id), s.surfaces.iter().find(|f| f.win == on)) else { return };
        let l = |v: f32| (f64::from(v) / f.scale).max(0.0).round() as u32;
        e.handle.set_minimized_geometry(&f.surface, l(r.x), l(r.y), l(r.w).max(1), l(r.h).max(1));
    });
}

/// The icon a window carries itself, for one no desktop entry is known for: KWin writes it into
/// the pipe whose other end this is (a `QIcon` as Qt stores it, see `apps.rs`).
pub fn window_icon(id: isize) -> Option<File> {
    let (read, write) = pipe()?;
    let asked = with(|s| s.windows.iter().find(|e| e.window.id == id).map(|e| e.handle.get_icon(write.as_fd()))).flatten();
    flush();
    asked.map(|()| File::from(read))
}

/// Shows the desktop, or brings the windows back.
pub fn toggle_desktop() {
    with(|s| {
        if let Some(m) = &s.management {
            m.show_desktop(u32::from(!s.showing_desktop));
        }
    });
}

// ---------- Starting programs, and the clipboard ----------

/// A token for a program about to start: with it KWin brings its window to the front.
pub fn activation_token(app: &str) -> Option<String> {
    with_queue(|q, s| {
        let t = s.activation.as_ref()?.get_activation_token(&s.qh, ());
        s.token = None;
        if let Some((_, seat)) = &s.seat {
            t.set_serial(s.serial, seat);
        }
        if let Some(f) = s.keyboard.on.or(s.pointer.on).and_then(|w| s.surfaces.iter().find(|f| f.win == w)) {
            t.set_surface(&f.surface);
        }
        t.set_app_id(app.to_owned());
        t.commit();
        let _ = q.roundtrip(s);
        t.destroy();
        s.token.take()
    })
    .flatten()
}

const TEXT_KINDS: [&str; 4] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "STRING"];

/// The text on the clipboard (at most 64 KB; half a second for its owner to answer).
pub fn clipboard() -> Option<String> {
    let read = WL.with(|w| {
        let g = w.try_borrow().ok()?;
        let w = g.as_ref()?;
        let s = &w.state;
        // Our own text: nobody else would answer.
        if let Some((_, text)) = &s.copied {
            return Some(Err(text.clone()));
        }
        let offer = s.offers.iter().find(|o| Some(&o.handle) == s.selection.as_ref())?;
        let kind = TEXT_KINDS.iter().find(|k| offer.kinds.iter().any(|o| o == *k))?;
        let (read, write) = pipe()?;
        offer.handle.receive((*kind).to_owned(), write.as_fd());
        let _ = w.conn.flush();
        Some(Ok(read))
    })?;
    let read = match read {
        Ok(fd) => fd,
        Err(text) => return Some(text),
    };
    let end = crate::now() + 500.0;
    let mut file = File::from(read);
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    while out.len() < 65_536 {
        let left = (end - crate::now()).max(0.0) as i32;
        if !readable(file.as_raw_fd(), left) {
            break;
        }
        match file.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => out.extend_from_slice(&buf[..n]),
        }
    }
    Some(String::from_utf8_lossy(&out).into_owned())
}

/// Puts text on the clipboard.
pub fn set_clipboard(text: &str) {
    with(|s| {
        let (Some(m), Some(d)) = (&s.data_manager, &s.data_device) else { return };
        let source = m.create_data_source(&s.qh, ());
        for k in TEXT_KINDS {
            source.offer(k.to_owned());
        }
        d.set_selection(Some(&source), s.serial);
        if let Some((old, _)) = s.copied.replace((source, text.to_owned())) {
            old.destroy();
        }
    });
    flush();
}

pub fn pipe() -> Option<(OwnedFd, OwnedFd)> {
    let mut fds = [0 as RawFd; 2];
    // SAFETY: writes two new files into a local array.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return None;
    }
    // SAFETY: both files are new and ours from here on.
    Some(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

/// Waits up to `ms` for a file to have something to read.
pub fn readable(fd: RawFd, ms: i32) -> bool {
    let mut p = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
    // SAFETY: one entry in a local.
    unsafe { libc::poll(&mut p, 1, ms) > 0 }
}

// ---------- Events ----------

delegate_noop!(State: wl_compositor::WlCompositor);
delegate_noop!(State: wl_shm_pool::WlShmPool);
delegate_noop!(State: wl_region::WlRegion);
delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: ignore wl_surface::WlSurface);
delegate_noop!(State: wl_data_device_manager::WlDataDeviceManager);
delegate_noop!(State: zwlr_layer_shell_v1::ZwlrLayerShellV1);
delegate_noop!(State: wp_viewporter::WpViewporter);
delegate_noop!(State: wp_viewport::WpViewport);
delegate_noop!(State: wp_cursor_shape_manager_v1::WpCursorShapeManagerV1);
delegate_noop!(State: wp_cursor_shape_device_v1::WpCursorShapeDeviceV1);
delegate_noop!(State: zxdg_output_manager_v1::ZxdgOutputManagerV1);
delegate_noop!(State: org_kde_kwin_blur_manager::OrgKdeKwinBlurManager);
delegate_noop!(State: org_kde_kwin_blur::OrgKdeKwinBlur);
delegate_noop!(State: ext_background_effect_surface_v1::ExtBackgroundEffectSurfaceV1);
delegate_noop!(State: xdg_activation_v1::XdgActivationV1);

type Conn = Connection;
type Queue = QueueHandle<State>;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(s: &mut State, registry: &wl_registry::WlRegistry, e: wl_registry::Event, _: &GlobalListContents, _: &Conn, _: &Queue) {
        match e {
            wl_registry::Event::Global { name, interface, version } => s.global(registry, name, &interface, version),
            wl_registry::Event::GlobalRemove { name } => s.global_gone(name),
            _ => {}
        }
    }
}

impl Dispatch<wl_output::WlOutput, u32> for State {
    fn event(s: &mut State, _: &wl_output::WlOutput, e: wl_output::Event, id: &u32, _: &Conn, _: &Queue) {
        let Some(o) = s.outputs.iter_mut().find(|o| o.id == *id) else { return };
        match e {
            wl_output::Event::Geometry { transform, .. } => {
                use wl_output::Transform as T;
                o.sideways = matches!(transform, WEnum::Value(T::_90 | T::_270 | T::Flipped90 | T::Flipped270));
            }
            wl_output::Event::Mode { flags, width, height, .. } => {
                if let WEnum::Value(f) = flags
                    && f.contains(wl_output::Mode::Current)
                {
                    o.mode = (width, height);
                }
            }
            wl_output::Event::Scale { factor } => o.factor = factor,
            wl_output::Event::Name { name } => o.name = name,
            wl_output::Event::Done => s.screens_changed(),
            _ => {}
        }
    }
}

impl Dispatch<zxdg_output_v1::ZxdgOutputV1, u32> for State {
    fn event(s: &mut State, _: &zxdg_output_v1::ZxdgOutputV1, e: zxdg_output_v1::Event, id: &u32, _: &Conn, _: &Queue) {
        let Some(o) = s.outputs.iter_mut().find(|o| o.id == *id) else { return };
        match e {
            zxdg_output_v1::Event::LogicalPosition { x, y } => o.pos = (x, y),
            zxdg_output_v1::Event::LogicalSize { width, height } => o.size = (width, height),
            zxdg_output_v1::Event::Name { name } => o.name = name,
            _ => return,
        }
        s.screens_changed();
    }
}

impl Dispatch<kde_output_order_v1::KdeOutputOrderV1, ()> for State {
    fn event(s: &mut State, _: &kde_output_order_v1::KdeOutputOrderV1, e: kde_output_order_v1::Event, _: &(), _: &Conn, _: &Queue) {
        match e {
            kde_output_order_v1::Event::Output { output_name } => s.order_next.push(output_name),
            kde_output_order_v1::Event::Done => {
                let next = std::mem::take(&mut s.order_next);
                if next != s.order {
                    s.order = next;
                    s.screens_changed();
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_buffer::WlBuffer, (Win, u32, usize)> for State {
    fn event(s: &mut State, _: &wl_buffer::WlBuffer, e: wl_buffer::Event, (win, serial, n): &(Win, u32, usize), _: &Conn, _: &Queue) {
        if !matches!(e, wl_buffer::Event::Release) {
            return;
        }
        if let Some(p) = s.surfaces.iter_mut().find(|f| f.win == *win).and_then(|f| f.pool.as_mut()).filter(|p| p.serial == *serial)
            && let Some(b) = p.made.get_mut(*n)
        {
            b.1 = false;
        }
        // A picture that found every frame in use.
        if s.pictures.contains_key(win) {
            s.attach_kept(*win);
        }
    }
}

impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, Win> for State {
    fn event(s: &mut State, l: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, e: zwlr_layer_surface_v1::Event, win: &Win, _: &Conn, _: &Queue) {
        let Some(i) = s.surfaces.iter().position(|f| f.win == *win && f.layer == *l) else { return };
        match e {
            zwlr_layer_surface_v1::Event::Configure { serial, width, .. } => {
                l.ack_configure(serial);
                let f = &mut s.surfaces[i];
                let first = !std::mem::replace(&mut f.configured, true);
                // The reserved strip is as wide as the compositor makes it.
                if f.place.scope == "glassbar-space" {
                    f.size.0 = (width as i32).max(1);
                }
                if first || f.waiting || f.place.blank {
                    s.attach_kept(*win);
                }
            }
            zwlr_layer_surface_v1::Event::Closed => {
                s.hide(*win);
                s.events.push(Event::Closed(*win));
            }
            _ => {}
        }
    }
}

impl Dispatch<ext_background_effect_manager_v1::ExtBackgroundEffectManagerV1, ()> for State {
    fn event(s: &mut State, _: &ext_background_effect_manager_v1::ExtBackgroundEffectManagerV1, e: ext_background_effect_manager_v1::Event, _: &(), _: &Conn, _: &Queue) {
        if let ext_background_effect_manager_v1::Event::Capabilities { flags } = e {
            s.can_blur = matches!(flags, WEnum::Value(f) if f.contains(ext_background_effect_manager_v1::Capability::Blur));
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(s: &mut State, seat: &wl_seat::WlSeat, e: wl_seat::Event, _: &(), _: &Conn, qh: &Queue) {
        let wl_seat::Event::Capabilities { capabilities: WEnum::Value(c) } = e else { return };
        let has = |x: wl_seat::Capability| c.contains(x);
        if has(wl_seat::Capability::Pointer) && s.pointer.handle.is_none() {
            let p = seat.get_pointer(qh, ());
            s.pointer.shape = s.shapes.as_ref().map(|m| m.get_pointer(&p, qh, ()));
            s.pointer.handle = Some(p);
        } else if !has(wl_seat::Capability::Pointer)
            && let Some(p) = s.pointer.handle.take()
        {
            if let Some(d) = s.pointer.shape.take() {
                d.destroy();
            }
            p.release();
            s.pointer.on = None;
        }
        if has(wl_seat::Capability::Keyboard) && s.keyboard.handle.is_none() {
            s.keyboard.handle = Some(seat.get_keyboard(qh, ()));
        } else if !has(wl_seat::Capability::Keyboard)
            && let Some(k) = s.keyboard.handle.take()
        {
            k.release();
            s.keyboard.on = None;
            s.keyboard.held = None;
        }
        if has(wl_seat::Capability::Touch) && s.touch.is_none() {
            s.touch = Some(seat.get_touch(qh, ()));
        } else if !has(wl_seat::Capability::Touch)
            && let Some(t) = s.touch.take()
        {
            t.release();
        }
    }
}

/// Linux' button numbers.
const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;

impl Dispatch<wl_pointer::WlPointer, ()> for State {
    fn event(s: &mut State, _: &wl_pointer::WlPointer, e: wl_pointer::Event, _: &(), _: &Conn, _: &Queue) {
        use wl_pointer::Event as E;
        match e {
            E::Enter { serial, surface, surface_x, surface_y } => {
                if let Some(d) = &s.pointer.shape {
                    d.set_shape(serial, wp_cursor_shape_device_v1::Shape::Default);
                }
                s.pointer.on = s.window_of(&surface);
                (s.pointer.x, s.pointer.y) = (surface_x, surface_y);
                s.pointer.rest = 0.0;
                s.moved();
            }
            E::Leave { surface, .. } => {
                if let Some(win) = s.pointer.on
                    && s.window_of(&surface).is_none_or(|w| w == win)
                {
                    s.left(win);
                }
            }
            E::Motion { surface_x, surface_y, .. } => {
                (s.pointer.x, s.pointer.y) = (surface_x, surface_y);
                s.moved();
            }
            E::Button { serial, button, state, .. } => {
                s.serial = serial;
                let down = matches!(state, WEnum::Value(wl_pointer::ButtonState::Pressed));
                match button {
                    BTN_LEFT => s.button(Button::Left, down),
                    BTN_RIGHT => s.button(Button::Right, down),
                    BTN_MIDDLE => s.button(Button::Middle, down),
                    _ => {}
                }
            }
            E::Axis { axis: WEnum::Value(wl_pointer::Axis::VerticalScroll), value, .. } => s.pointer.far += value,
            E::AxisDiscrete { axis: WEnum::Value(wl_pointer::Axis::VerticalScroll), discrete } => s.pointer.steps = Some(s.pointer.steps.unwrap_or(0) + discrete * 120),
            E::AxisValue120 { axis: WEnum::Value(wl_pointer::Axis::VerticalScroll), value120 } => s.pointer.steps = Some(s.pointer.steps.unwrap_or(0) + value120),
            E::Frame => s.pointer_frame(),
            _ => {}
        }
    }
}

/// One finger does what the left button does.
impl Dispatch<wl_touch::WlTouch, ()> for State {
    fn event(s: &mut State, _: &wl_touch::WlTouch, e: wl_touch::Event, _: &(), _: &Conn, _: &Queue) {
        use wl_touch::Event as E;
        match e {
            E::Down { serial, surface, id, x, y, .. } if s.finger.is_none() => {
                let Some(win) = s.window_of(&surface) else { return };
                s.serial = serial;
                s.finger = Some((id, win));
                s.pointer.on = Some(win);
                (s.pointer.x, s.pointer.y) = (x, y);
                s.moved();
                s.button(Button::Left, true);
            }
            E::Motion { id, x, y, .. } if s.finger.is_some_and(|(f, _)| f == id) => {
                (s.pointer.x, s.pointer.y) = (x, y);
                s.moved();
            }
            E::Up { id, serial, .. } if s.finger.is_some_and(|(f, _)| f == id) => {
                s.serial = serial;
                s.button(Button::Left, false);
                if let Some((_, win)) = s.finger.take() {
                    s.left(win);
                }
            }
            E::Cancel => {
                if let Some((_, win)) = s.finger.take() {
                    s.left(win);
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for State {
    fn event(s: &mut State, _: &wl_keyboard::WlKeyboard, e: wl_keyboard::Event, _: &(), _: &Conn, _: &Queue) {
        use wl_keyboard::Event as E;
        match e {
            E::Keymap { format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1), fd, size } => {
                let mut map = vec![0u8; size as usize];
                s.keyboard.keys = match File::from(fd).read_exact_at(&mut map, 0) {
                    Ok(()) => Keys::new(&map),
                    Err(e) => {
                        crate::log(&format!("keymap: {e}"));
                        None
                    }
                };
                if s.keyboard.keys.is_none() {
                    crate::log("no keymap: is libxkbcommon installed?");
                }
            }
            E::Enter { serial, surface, .. } => {
                s.serial = serial;
                s.keyboard.on = s.window_of(&surface);
                if let Some(win) = s.keyboard.on {
                    s.events.push(Event::Focus(win, true));
                }
            }
            E::Leave { .. } => {
                s.keyboard.held = None;
                if let Some(win) = s.keyboard.on.take() {
                    s.events.push(Event::Focus(win, false));
                }
            }
            E::Key { serial, key, state, .. } => {
                s.serial = serial;
                if matches!(state, WEnum::Value(wl_keyboard::KeyState::Pressed)) {
                    let repeats = s.keyboard.rate > 0 && s.keyboard.keys.as_ref().is_some_and(|k| k.repeats(key));
                    s.keyboard.held = repeats.then(|| (key, crate::now() + f64::from(s.keyboard.delay)));
                    s.key_down(key);
                } else if s.keyboard.held.is_some_and(|(k, _)| k == key) {
                    s.keyboard.held = None;
                }
            }
            E::Modifiers { mods_depressed, mods_latched, mods_locked, group, .. } => {
                if let Some(k) = s.keyboard.keys.as_mut() {
                    k.modifiers(mods_depressed, mods_latched, mods_locked, group);
                }
            }
            E::RepeatInfo { rate, delay } => (s.keyboard.rate, s.keyboard.delay) = (rate, delay),
            _ => {}
        }
    }
}

impl Dispatch<wl_data_device::WlDataDevice, ()> for State {
    fn event(s: &mut State, _: &wl_data_device::WlDataDevice, e: wl_data_device::Event, _: &(), _: &Conn, _: &Queue) {
        match e {
            wl_data_device::Event::DataOffer { id } => s.offers.push(Offer { handle: id, kinds: Vec::new() }),
            wl_data_device::Event::Selection { id } => {
                // Every other offer is out of date.
                s.offers.retain(|o| {
                    let keep = Some(&o.handle) == id.as_ref();
                    if !keep {
                        o.handle.destroy();
                    }
                    keep
                });
                s.selection = id;
            }
            _ => {}
        }
    }

    event_created_child!(State, wl_data_device::WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (wl_data_offer::WlDataOffer, ()),
    ]);
}

impl Dispatch<wl_data_offer::WlDataOffer, ()> for State {
    fn event(s: &mut State, o: &wl_data_offer::WlDataOffer, e: wl_data_offer::Event, _: &(), _: &Conn, _: &Queue) {
        if let wl_data_offer::Event::Offer { mime_type } = e
            && let Some(offer) = s.offers.iter_mut().find(|x| x.handle == *o)
        {
            offer.kinds.push(mime_type);
        }
    }
}

impl Dispatch<wl_data_source::WlDataSource, ()> for State {
    fn event(s: &mut State, source: &wl_data_source::WlDataSource, e: wl_data_source::Event, _: &(), _: &Conn, _: &Queue) {
        match e {
            wl_data_source::Event::Send { fd, .. } => {
                if let Some((_, text)) = s.copied.as_ref().filter(|(x, _)| x == source) {
                    let _ = File::from(fd).write_all(text.as_bytes());
                }
            }
            wl_data_source::Event::Cancelled => {
                if s.copied.as_ref().is_some_and(|(x, _)| x == source) {
                    s.copied = None;
                }
                source.destroy();
            }
            _ => {}
        }
    }
}

impl Dispatch<xdg_activation_token_v1::XdgActivationTokenV1, ()> for State {
    fn event(s: &mut State, _: &xdg_activation_token_v1::XdgActivationTokenV1, e: xdg_activation_token_v1::Event, _: &(), _: &Conn, _: &Queue) {
        if let xdg_activation_token_v1::Event::Done { token } = e {
            s.token = Some(token);
        }
    }
}

impl Dispatch<org_kde_plasma_window_management::OrgKdePlasmaWindowManagement, ()> for State {
    fn event(s: &mut State, m: &org_kde_plasma_window_management::OrgKdePlasmaWindowManagement, e: org_kde_plasma_window_management::Event, _: &(), _: &Conn, qh: &Queue) {
        use org_kde_plasma_window_management::Event as E;
        match e {
            E::ShowDesktopChanged { state } => s.showing_desktop = state != 0,
            E::WindowWithUuid { uuid, .. } => {
                s.window_count += 1;
                let id = s.window_count;
                let handle = m.get_window_by_uuid(uuid.clone(), qh, id);
                s.windows.push(Entry { window: Window { id, uuid, ..Default::default() }, handle, ready: false });
            }
            _ => {}
        }
    }
}

impl Dispatch<org_kde_plasma_window::OrgKdePlasmaWindow, isize> for State {
    fn event(s: &mut State, _: &org_kde_plasma_window::OrgKdePlasmaWindow, e: org_kde_plasma_window::Event, id: &isize, _: &Conn, _: &Queue) {
        use org_kde_plasma_window::Event as E;
        let Some(i) = s.windows.iter().position(|w| w.window.id == *id) else { return };
        let ready = s.windows[i].ready;
        let w = &mut s.windows[i].window;
        // Moving a window says so many times a second: only a covering one's place matters.
        let mut matters = true;
        match e {
            E::TitleChanged { title } => w.title = title,
            E::AppIdChanged { app_id } => w.app = app_id,
            E::StateChanged { flags } => w.flags = flags,
            E::ThemedIconNameChanged { name } => w.icon = name,
            E::PidChanged { pid } => w.pid = pid,
            E::ParentWindow { parent } => w.parent = parent.is_some(),
            E::VirtualDesktopEntered { id } => {
                if !w.desktops.contains(&id) {
                    w.desktops.push(id);
                }
            }
            E::VirtualDesktopLeft { is } => w.desktops.retain(|d| *d != is),
            E::Geometry { x, y, width, height } => {
                w.geometry = (x, y, width as i32, height as i32);
                matters = w.flags & (state::MAXIMIZED | state::FULLSCREEN) != 0;
            }
            E::InitialState => s.windows[i].ready = true,
            E::Unmapped => {
                let gone = s.windows.remove(i);
                gone.handle.destroy();
            }
            _ => return,
        }
        if matters && (ready || s.windows.get(i).is_none_or(|w| w.ready)) {
            s.windows_changed();
        }
    }
}

impl Dispatch<org_kde_plasma_virtual_desktop_management::OrgKdePlasmaVirtualDesktopManagement, ()> for State {
    fn event(s: &mut State, m: &org_kde_plasma_virtual_desktop_management::OrgKdePlasmaVirtualDesktopManagement, e: org_kde_plasma_virtual_desktop_management::Event, _: &(), _: &Conn, qh: &Queue) {
        use org_kde_plasma_virtual_desktop_management::Event as E;
        match e {
            E::DesktopCreated { desktop_id, .. } => {
                let handle = m.get_virtual_desktop(desktop_id.clone(), qh, desktop_id.clone());
                s.desktops.push(Desktop { id: desktop_id, handle, active: false });
            }
            E::DesktopRemoved { desktop_id } => {
                s.desktops.retain(|d| d.id != desktop_id);
                s.windows_changed();
            }
            _ => {}
        }
    }
}

impl Dispatch<org_kde_plasma_virtual_desktop::OrgKdePlasmaVirtualDesktop, String> for State {
    fn event(s: &mut State, h: &org_kde_plasma_virtual_desktop::OrgKdePlasmaVirtualDesktop, e: org_kde_plasma_virtual_desktop::Event, _: &String, _: &Conn, _: &Queue) {
        let Some(d) = s.desktops.iter_mut().find(|d| d.handle == *h) else { return };
        match e {
            org_kde_plasma_virtual_desktop::Event::Activated => d.active = true,
            org_kde_plasma_virtual_desktop::Event::Deactivated => d.active = false,
            _ => return,
        }
        s.windows_changed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_come_in_steps_of_a_120th() {
        assert_eq!(scale_of(3440, 3440, 1), 1.0);
        assert_eq!(scale_of(3440, 2752, 2), 1.25);
        // KWin rounds the logical width: 3440 / 1.2 = 2866.67.
        assert_eq!(scale_of(3440, 2867, 2), 1.2);
        assert_eq!(scale_of(3840, 1920, 2), 2.0);
        // Not described yet: the whole factor.
        assert_eq!(scale_of(0, 0, 2), 2.0);
    }

    #[test]
    fn logical_sizes_cover_the_pixels() {
        assert_eq!(cover(620, 1.0), 620);
        assert_eq!(cover(775, 1.25), 620);
        assert_eq!(cover(776, 1.25), 621);
        assert_eq!(cover(0, 1.5), 1);
    }

    #[test]
    fn a_rounded_region_misses_only_its_corners() {
        let rows = rounded_rows(40, 30, 8.0);
        let area: i32 = rows.iter().map(|(_, _, w, h)| w * h).sum();
        // Four corners of 8 px lose (4 - pi) * 64 = 55 pixels.
        assert!((1200 - 55 - area).abs() < 8, "{area}");
        assert!(rows.iter().all(|(x, y, w, h)| *x >= 0 && *y >= 0 && x + w <= 40 && y + h <= 30));
        assert_eq!(rounded_rows(10, 10, 0.0), [(0, 0, 10, 10)]);
    }
}
