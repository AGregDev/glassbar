//! `--standin <name> [--aumid <id>] [--tray] [--listed] [--fullscreen] [--maximized]`: a made-up
//! program for QA runs. Its window can carry an app ID; `--tray` gives it a tray icon with a
//! menu, which only a QA dock looks for (`--listed`: one in Plasma's own tray list, for the test
//! in a nested Plasma); SIGUSR1 makes it ask for attention. What reaches it is written to
//! `<temp>/glassbar-qa/standin-<name>.log`.

use crate::linux::{bus, wake, wl};
use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::path::PathBuf;
use std::sync::OnceLock;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_buffer, wl_compositor, wl_registry, wl_shm, wl_shm_pool, wl_surface};
use wayland_client::{Connection, Dispatch, QueueHandle, delegate_noop};
use wayland_protocols::xdg::activation::v1::client::{xdg_activation_token_v1, xdg_activation_v1};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, StructureBuilder, Value};

static LOG: OnceLock<PathBuf> = OnceLock::new();

fn log(line: &str) {
    if let Some(p) = LOG.get()
        && let Ok(mut f) = File::options().append(true).create(true).open(p)
    {
        let _ = writeln!(f, "{line}");
    }
}

struct Window {
    shm: wl_shm::WlShm,
    surface: wl_surface::WlSurface,
    /// Its colour (BGRA), and its size now.
    color: [u8; 4],
    size: (i32, i32),
    drawn: (i32, i32),
    active: bool,
    hidden: bool,
    token: Option<String>,
    closed: bool,
}

impl Window {
    /// Fills the window with its colour.
    fn draw(&mut self, qh: &QueueHandle<Window>) -> Result<(), String> {
        let (w, h) = self.size;
        let file = wl::memory((w * h * 4) as u64)?;
        (&file).write_all(&self.color.repeat((w * h) as usize)).map_err(|e| e.to_string())?;
        let pool = self.shm.create_pool(file.as_fd(), w * h * 4, qh, ());
        let b = pool.create_buffer(0, w, h, w * 4, wl_shm::Format::Argb8888, qh, ());
        pool.destroy();
        self.surface.attach(Some(&b), 0, 0);
        self.surface.damage_buffer(0, 0, w, h);
        self.surface.commit();
        self.drawn = self.size;
        Ok(())
    }
}

/// Runs the stand-in until its window is closed.
pub fn run(args: &[String]) -> Result<(), String> {
    let arg = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1)).cloned();
    let has = |k: &str| args.iter().any(|a| a == k);
    let name = arg("--standin").unwrap_or_else(|| "Stand-in".into());
    let dir = std::env::temp_dir().join("glassbar-qa");
    let _ = std::fs::create_dir_all(&dir);
    let file = dir.join(format!("standin-{name}.log"));
    let _ = std::fs::write(&file, "");
    let _ = LOG.set(file);
    let asked = attention_signal().ok_or("no signal descriptor")?;

    let conn = Connection::connect_to_env().map_err(|e| e.to_string())?;
    let (globals, mut queue) = registry_queue_init::<Window>(&conn).map_err(|e| e.to_string())?;
    let qh = queue.handle();
    let compositor: wl_compositor::WlCompositor = globals.bind(&qh, 4..=6, ()).map_err(|e| e.to_string())?;
    let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ()).map_err(|e| e.to_string())?;
    let shell: xdg_wm_base::XdgWmBase = globals.bind(&qh, 1..=6, ()).map_err(|e| e.to_string())?;
    let activation: Option<xdg_activation_v1::XdgActivationV1> = globals.bind(&qh, 1..=1, ()).ok();
    let surface = compositor.create_surface(&qh, ());
    let role = shell.get_xdg_surface(&surface, &qh, ());
    let top = role.get_toplevel(&qh, ());
    top.set_title(name.clone());
    if let Some(id) = arg("--aumid") {
        top.set_app_id(id);
    }
    if has("--fullscreen") {
        top.set_fullscreen(None);
    }
    if has("--maximized") {
        top.set_maximized();
    }
    surface.commit();
    // Each stand-in has its own quiet colour, from its name.
    let n = name.bytes().fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)));
    let part = |shift: u32| 0x38 + ((n >> shift) & 0x3f) as u8;
    let mut w = Window { shm, surface, color: [part(0) + 0x18, part(6), part(12), 0xff], size: (420, 260), drawn: (0, 0), active: false, hidden: false, token: None, closed: false };
    let _tray = if has("--tray") || has("--listed") { tray(&name, has("--listed")) } else { None };
    loop {
        queue.dispatch_pending(&mut w).map_err(|e| e.to_string())?;
        if w.closed {
            return Ok(());
        }
        if let Some(t) = w.token.take()
            && let Some(a) = &activation
        {
            // (KWin did not give this one for a click: it marks the window instead of raising it.)
            a.activate(t, &w.surface);
            log("flash");
        }
        queue.flush().map_err(|e| e.to_string())?;
        let Some(guard) = queue.prepare_read() else { continue };
        let ready = wake::wait(&[guard.connection_fd().as_raw_fd(), asked.as_raw_fd()], -1);
        if ready[0] {
            let _ = guard.read();
        } else {
            drop(guard);
        }
        if ready[1] {
            let mut info = [0u8; 128];
            // SAFETY: reads one signal's description into a local of its size.
            unsafe {
                libc::read(asked.as_raw_fd(), info.as_mut_ptr().cast(), info.len());
            }
            if let Some(a) = &activation {
                a.get_activation_token(&qh, ()).commit();
            }
        }
    }
}

/// SIGUSR1 as a descriptor to wait for.
fn attention_signal() -> Option<OwnedFd> {
    // SAFETY: the set is a local; the descriptor is new and ours.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGUSR1);
        libc::sigprocmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        let fd = libc::signalfd(-1, &set, libc::SFD_CLOEXEC);
        (fd >= 0).then(|| OwnedFd::from_raw_fd(fd))
    }
}

delegate_noop!(Window: wl_compositor::WlCompositor);
delegate_noop!(Window: ignore wl_shm::WlShm);
delegate_noop!(Window: wl_shm_pool::WlShmPool);
delegate_noop!(Window: ignore wl_surface::WlSurface);
delegate_noop!(Window: xdg_activation_v1::XdgActivationV1);

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Window {
    fn event(_: &mut Window, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Window>) {}
}

impl Dispatch<wl_buffer::WlBuffer, ()> for Window {
    fn event(_: &mut Window, b: &wl_buffer::WlBuffer, e: wl_buffer::Event, _: &(), _: &Connection, _: &QueueHandle<Window>) {
        if matches!(e, wl_buffer::Event::Release) {
            b.destroy();
        }
    }
}

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for Window {
    fn event(_: &mut Window, shell: &xdg_wm_base::XdgWmBase, e: xdg_wm_base::Event, _: &(), _: &Connection, _: &QueueHandle<Window>) {
        if let xdg_wm_base::Event::Ping { serial } = e {
            shell.pong(serial);
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, ()> for Window {
    fn event(w: &mut Window, s: &xdg_surface::XdgSurface, e: xdg_surface::Event, _: &(), _: &Connection, qh: &QueueHandle<Window>) {
        if let xdg_surface::Event::Configure { serial } = e {
            s.ack_configure(serial);
            if w.size != w.drawn {
                if let Err(e) = w.draw(qh) {
                    log(&format!("draw: {e}"));
                }
            } else {
                w.surface.commit();
            }
        }
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, ()> for Window {
    fn event(w: &mut Window, _: &xdg_toplevel::XdgToplevel, e: xdg_toplevel::Event, _: &(), _: &Connection, _: &QueueHandle<Window>) {
        match e {
            xdg_toplevel::Event::Configure { width, height, states } => {
                if width > 0 && height > 0 {
                    w.size = (width, height);
                }
                let has = |s: xdg_toplevel::State| states.as_chunks::<4>().0.iter().any(|b| u32::from_ne_bytes(*b) == s as u32);
                let (active, hidden) = (has(xdg_toplevel::State::Activated), has(xdg_toplevel::State::Suspended));
                if active && !w.active {
                    log("activated");
                }
                if hidden && !w.hidden {
                    log("suspended");
                }
                (w.active, w.hidden) = (active, hidden);
            }
            xdg_toplevel::Event::Close => {
                log("close");
                w.closed = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<xdg_activation_token_v1::XdgActivationTokenV1, ()> for Window {
    fn event(w: &mut Window, t: &xdg_activation_token_v1::XdgActivationTokenV1, e: xdg_activation_token_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Window>) {
        if let xdg_activation_token_v1::Event::Done { token } = e {
            w.token = Some(token);
            t.destroy();
        }
    }
}

// ---------- Its tray icon ----------

/// A picture as tray icons carry them: width, height, ARGB.
type Pixmap = (i32, i32, Vec<u8>);

struct Icon {
    name: String,
}

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl Icon {
    #[zbus(property)]
    fn id(&self) -> String {
        self.name.clone()
    }
    #[zbus(property)]
    fn title(&self) -> String {
        self.name.clone()
    }
    #[zbus(property)]
    fn category(&self) -> String {
        "ApplicationStatus".into()
    }
    #[zbus(property)]
    fn status(&self) -> String {
        "Active".into()
    }
    /// A light ring, drawn here.
    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<Pixmap> {
        const N: i32 = 32;
        let mut px = Vec::new();
        for y in 0..N {
            for x in 0..N {
                let d = (f64::from(x) - 15.5).hypot(f64::from(y) - 15.5);
                let a = ((13.5 - (d - 9.0).abs() * 4.5).clamp(0.0, 1.0) * 255.0) as u8;
                px.extend([a, 0xf2, 0xf2, 0xf5]);
            }
        }
        vec![(N, N, px)]
    }
    #[zbus(property)]
    fn tool_tip(&self) -> (String, Vec<Pixmap>, String, String) {
        (String::new(), Vec::new(), format!("{} tray", self.name), String::new())
    }
    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn menu(&self) -> OwnedObjectPath {
        zbus::zvariant::ObjectPath::from_static_str_unchecked("/MenuBar").into()
    }
    fn activate(&self, x: i32, y: i32) {
        log(&format!("tray activate {x} {y}"));
    }
    fn secondary_activate(&self, x: i32, y: i32) {
        log(&format!("tray secondary {x} {y}"));
    }
    fn context_menu(&self, x: i32, y: i32) {
        log(&format!("tray menu {x} {y}"));
    }
    fn provide_xdg_activation_token(&self, token: String) {
        log(&format!("tray token {}", !token.is_empty()));
    }
}

/// The icon's menu: two rows, a line, and a row with rows of its own.
struct Rows;

/// A row's number, properties and children, as `com.canonical.dbusmenu` sends them.
type Layout = (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>);

fn owned(v: Value<'_>) -> OwnedValue {
    v.try_to_owned().unwrap_or_else(|_| OwnedValue::from(0u8))
}

fn row(id: i32, props: &[(&str, Value<'_>)]) -> OwnedValue {
    let d: HashMap<String, OwnedValue> = props.iter().filter_map(|(k, v)| Some(((*k).to_owned(), v.try_to_owned().ok()?))).collect();
    let s = StructureBuilder::new().add_field(id).add_field(d).add_field(Vec::<OwnedValue>::new()).build();
    s.map_or_else(|_| OwnedValue::from(0u8), |s| owned(Value::from(s)))
}

#[zbus::interface(name = "com.canonical.dbusmenu")]
impl Rows {
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }
    fn about_to_show(&self, _id: i32) -> bool {
        false
    }
    fn get_layout(&self, parent: i32, _depth: i32, _names: Vec<String>) -> (u32, Layout) {
        let rows = match parent {
            0 => vec![
                row(1, &[("label", "_Open".into())]),
                row(2, &[("label", "Muted".into()), ("toggle-type", "checkmark".into()), ("toggle-state", 1i32.into())]),
                row(3, &[("type", "separator".into())]),
                row(4, &[("label", "More".into()), ("children-display", "submenu".into())]),
            ],
            4 => vec![row(5, &[("label", "Deeper".into())])],
            _ => Vec::new(),
        };
        (1, (parent, HashMap::new(), rows))
    }
    fn event(&self, id: i32, event_id: String, _data: OwnedValue, _timestamp: u32) {
        log(&format!("menu {event_id} {id}"));
    }
}

/// Puts the stand-in's icon on the bus: where a QA dock looks, or (`listed`) in Plasma's list.
fn tray(name: &str, listed: bool) -> Option<zbus::blocking::Connection> {
    let own = if listed { format!("org.kde.StatusNotifierItem-{}-1", std::process::id()) } else { format!("{}.Tray{}", crate::tray::QA_NAMES, std::process::id()) };
    let served = zbus::blocking::connection::Builder::session()
        .and_then(|b| b.serve_at("/StatusNotifierItem", Icon { name: name.to_owned() }))
        .and_then(|b| b.serve_at("/MenuBar", Rows))
        .and_then(|b| b.name(own.as_str())?.build());
    let c = match served {
        Ok(c) => c,
        Err(e) => {
            log(&format!("tray: {e}"));
            return None;
        }
    };
    if listed {
        let r = bus::call(Some(&c), "org.kde.StatusNotifierWatcher", "/StatusNotifierWatcher", "org.kde.StatusNotifierWatcher", "RegisterStatusNotifierItem", &(own.as_str(),));
        log(&format!("tray listed {}", r.is_ok()));
    }
    log("tray added true");
    Some(c)
}
