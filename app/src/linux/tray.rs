//! The tray: the icons programs show through `StatusNotifierItem` (Steam, Discord, and any
//! program with an icon in Plasma's own tray). Plasma's `StatusNotifierWatcher` keeps their list
//! and lets anyone read it, so nothing is taken from Plasma's tray, and quitting loses nothing.
//! Which icons are on the dock and which are behind its arrow follows the person's settings in
//! Plasma's tray.
//!
//! The thread `tray` reads an icon when its program says it changed (`heard`). A click asks the
//! program to act; its menu is read (`dbusmenu.rs`) and drawn as glass, like the dock's own.
//!
//! A QA run shows only the icons of its stand-in programs, which it finds by their names on the
//! bus (`QA_NAMES`).

use crate::linux::{app, bus, dbusmenu, desktop, proc, wl};
use crate::ui::{App, MenuLine, MenuOn, PopupKind, line};
use image::{RgbaImage, imageops};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use zbus::Message;
use zbus::zvariant::{OwnedValue, Value};

/// The icons changed.
pub const WM_TRAY: u32 = 0x8000 + 23;
/// An icon's menu was read: it can be shown (`show_menu`).
pub const WM_TRAYMENU: u32 = 0x8000 + 42;

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const ITEM: &str = "org.kde.StatusNotifierItem";
/// What the names of a QA run's stand-in programs on the bus begin with.
pub const QA_NAMES: &str = "glassbar.qa";
const QA_PATH: &str = "/StatusNotifierItem";

/// The signals to listen for (`bus::listen`, `heard`): icons coming, going and changing.
pub const RULES: [&str; 4] = [
    "type='signal',interface='org.kde.StatusNotifierWatcher'",
    "type='signal',interface='org.kde.StatusNotifierItem'",
    "type='signal',interface='org.freedesktop.DBus',member='NameOwnerChanged',arg0='org.kde.StatusNotifierWatcher'",
    "type='signal',interface='org.freedesktop.DBus',member='NameOwnerChanged',arg0namespace='glassbar.qa'",
];

/// How large a picture is kept: sharp on any screen.
const SIDE: u32 = 64;

/// An icon in the tray.
#[derive(Clone, Debug, Default)]
pub struct Icon {
    pub tip: String,
    pub show_tip: bool,
    /// On the dock, not behind its arrow.
    pub promoted: bool,
    /// Where its program answers: a name on the bus (and that name's owner), and an object.
    service: String,
    owner: String,
    path: String,
    /// The name it has in the settings of Plasma's tray.
    name: String,
    /// It has nothing to say (Plasma keeps such an icon behind the arrow).
    quiet: bool,
    /// Its menu, when it has one, and whether a click only opens that.
    menu: Option<String>,
    menu_only: bool,
    picture: Option<Arc<Picture>>,
}

/// Rows of premultiplied BGRA.
#[derive(Debug)]
struct Picture {
    key: String,
    w: u32,
    h: u32,
    px: Vec<u8>,
}

impl Icon {
    pub fn picture_key(&self) -> String {
        self.picture.as_ref().map_or_else(|| "tray".into(), |p| p.key.clone())
    }

    pub fn pixels(&self) -> Option<(u32, u32, Vec<u8>)> {
        self.picture.as_ref().map(|p| (p.w, p.h, p.px.clone()))
    }
}

enum Job {
    /// Icons came or went: read the list again.
    List,
    /// A program (its unique name on the bus) changed the icon at a path.
    Changed(String, String),
    /// Glassbar is quitting: the thread ends.
    Quit,
}

/// Where `heard` tells the thread of a change.
static EARS: Mutex<Option<Sender<Job>>> = Mutex::new(None);
/// Every icon, as last read.
static ICONS: Mutex<Vec<Icon>> = Mutex::new(Vec::new());
static SETTINGS: Mutex<Settings> = Mutex::new(Settings { shown: Vec::new(), hidden: Vec::new(), off: Vec::new(), all: false });

/// Starts the `tray` thread.
pub fn start(qa: bool) {
    refresh_promoted();
    let (tx, rx) = channel();
    let _ = tx.send(Job::List);
    if let Ok(mut e) = EARS.lock() {
        *e = Some(tx);
    }
    let _ = std::thread::Builder::new().name("tray".into()).spawn(move || work(&rx, qa));
}

pub fn stop() {
    tell(Job::Quit);
}

fn tell(j: Job) {
    if let Ok(e) = EARS.lock()
        && let Some(tx) = e.as_ref()
    {
        let _ = tx.send(j);
    }
}

/// A signal from the bus.
pub fn heard(m: &Message) {
    let h = m.header();
    match h.interface().map(|i| i.as_str()) {
        Some(ITEM) => {
            if let (Some(owner), Some(path)) = (h.sender(), h.path()) {
                tell(Job::Changed(owner.to_string(), path.to_string()));
            }
        }
        Some(WATCHER) => tell(Job::List),
        Some("org.freedesktop.DBus") => {
            if m.body().deserialize::<(String, String, String)>().is_ok_and(|(name, ..)| name == WATCHER || name.starts_with(QA_NAMES)) {
                tell(Job::List);
            }
        }
        _ => {}
    }
}

/// The icons to show, on the dock and behind its arrow.
pub fn icons() -> Vec<Icon> {
    let (Ok(all), Ok(set)) = (ICONS.lock(), SETTINGS.lock()) else { return Vec::new() };
    all.iter().filter_map(|i| set.place(&i.name, i.quiet).map(|promoted| Icon { promoted, ..i.clone() })).collect()
}

// ---------- Reading ----------

fn work(rx: &Receiver<Job>, qa: bool) {
    let mut icons: Vec<Icon> = Vec::new();
    // Programs that did not answer yet (one may put its icon on the list first): asked again.
    let mut again = 0;
    loop {
        let first = match (again > 0).then(|| rx.recv_timeout(Duration::from_secs(1))) {
            None => rx.recv().unwrap_or(Job::Quit),
            Some(Ok(j)) => j,
            Some(Err(RecvTimeoutError::Timeout)) => {
                again -= 1;
                Job::List
            }
            Some(Err(RecvTimeoutError::Disconnected)) => Job::Quit,
        };
        // A new picture, a new tip and a new state come one by one: all are read at once.
        std::thread::sleep(Duration::from_millis(15));
        let mut list = false;
        let mut changed: Vec<(String, String)> = Vec::new();
        for j in std::iter::once(first).chain(rx.try_iter()) {
            match j {
                Job::Quit => return,
                Job::List => list = true,
                Job::Changed(owner, path) => changed.push((owner, path)),
            }
        }
        if list && let Some(names) = listed(qa) {
            icons.retain(|i| names.iter().any(|(s, p)| *s == i.service && *p == i.path));
            let before = again;
            let mut silent = false;
            for (service, path) in names {
                if !icons.iter().any(|i| i.service == service && i.path == path) {
                    match read(&service, &path) {
                        Some(i) => icons.push(i),
                        None => silent = true,
                    }
                }
            }
            again = if silent { if before > 0 { before } else { 5 } } else { 0 };
        }
        for i in &mut icons {
            if changed.iter().any(|(o, p)| *o == i.owner && *p == i.path)
                && let Some(new) = read(&i.service, &i.path)
            {
                *i = new;
            }
        }
        if let Ok(mut all) = ICONS.lock() {
            all.clone_from(&icons);
        }
        app::notify(WM_TRAY);
    }
}

/// The icons there are, as (name on the bus, object). None when nobody keeps the list yet.
fn listed(qa: bool) -> Option<Vec<(String, String)>> {
    if qa {
        let m = bus::call(bus::session(), "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "ListNames", &()).ok()?;
        let names: Vec<String> = m.body().deserialize().ok()?;
        return Some(names.into_iter().filter(|n| n.starts_with(QA_NAMES)).map(|n| (n, QA_PATH.into())).collect());
    }
    let list = bus::get(bus::session(), WATCHER, "/StatusNotifierWatcher", WATCHER, "RegisteredStatusNotifierItems")?;
    Some(bus::texts(&list).iter().filter_map(|i| i.find('/').map(|at| (i[..at].to_owned(), i[at..].to_owned()))).collect())
}

/// Asks a program for its icon.
fn read(service: &str, path: &str) -> Option<Icon> {
    let p = bus::all(bus::session(), service, path, ITEM);
    if p.is_empty() {
        return None;
    }
    let ask = |what: &str| bus::call(bus::session(), "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", what, &(service,)).ok();
    let text = |k: &str| p.get(k).and_then(bus::text).unwrap_or_default();
    let (title, about) = tool_tip(p.get("ToolTip"));
    let id = text("Id");
    let title = [title, text("Title"), id.clone()].into_iter().find(|t| !t.trim().is_empty()).unwrap_or_default();
    let status = text("Status");
    Some(Icon {
        tip: if about.is_empty() || about == title { title } else { format!("{title} · {about}") },
        show_tip: true,
        promoted: true,
        service: service.to_owned(),
        owner: ask("GetNameOwner").and_then(|m| m.body().deserialize().ok()).unwrap_or_else(|| service.to_owned()),
        path: path.to_owned(),
        name: settings_name(&id, || ask("GetConnectionUnixProcessID").and_then(|m| m.body().deserialize().ok()).map(process_name).unwrap_or_default()),
        quiet: status == "Passive",
        menu: p.get("Menu").and_then(|m| bus::path(m)).filter(|m| m != "/NO_DBUSMENU"),
        menu_only: p.get("ItemIsMenu").is_some_and(|m| bool::try_from(m) == Ok(true)),
        picture: picture(&p, status == "NeedsAttention", &id).map(Arc::new),
    })
}

/// A tool tip's title and its first line of text, as plain words.
fn tool_tip(v: Option<&OwnedValue>) -> (String, String) {
    let Some(Value::Structure(s)) = v.map(|v| &**v) else { return Default::default() };
    let [_, _, Value::Str(title), Value::Str(text), ..] = s.fields() else { return Default::default() };
    (words(title), words(text))
}

/// The first line of a text that may be written in simple HTML, without its tags.
fn words(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html.trim_start();
    while let Some(c) = rest.chars().next() {
        if c == '<' && let Some(end) = rest.find('>') {
            let tag = rest[1..end].trim_start_matches('/').to_ascii_lowercase();
            rest = &rest[end + 1..];
            if ["br", "p", "div", "li", "tr"].iter().any(|t| tag.split([' ', '/']).next() == Some(t)) && !out.trim().is_empty() {
                break;
            }
            continue;
        }
        if c == '\n' && !out.trim().is_empty() {
            break;
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    let out = out.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&nbsp;", " ").replace("&amp;", "&");
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The name Plasma's settings know an icon by: some programs' icons have a new name each time.
fn settings_name(id: &str, program: impl FnOnce() -> String) -> String {
    if id.starts_with("dropbox-client-") {
        return "dropbox-client-PID".into();
    }
    if id.starts_with("chrome_status_icon_") {
        let p = program();
        if !p.is_empty() {
            return format!("{id}@{p}");
        }
    }
    id.to_owned()
}

/// What Plasma calls a process: an Electron app by its folder, any other by its program.
fn process_name(pid: u32) -> String {
    let asar = proc::args(pid).into_iter().find(|a| a.ends_with(".asar"));
    let folder = asar.and_then(|a| Some(Path::new(&a).parent()?.file_name()?.to_string_lossy().into_owned()));
    folder.unwrap_or_else(|| proc::comm(pid))
}

// ---------- Pictures ----------

/// An icon's picture: the one for its state, with the small one over its corner.
fn picture(p: &HashMap<String, OwnedValue>, attention: bool, id: &str) -> Option<Picture> {
    let text = |k: &str| p.get(k).and_then(bus::text).unwrap_or_default();
    let theme = text("IconThemePath");
    let find = |kind: &str| named(&text(&format!("{kind}IconName")), &theme).or_else(|| drawn(p.get(&format!("{kind}IconPixmap"))));
    let mut pic = attention.then(|| find("Attention")).flatten().or_else(|| find("")).or_else(|| named(&id.to_lowercase(), "")).or_else(|| named("application-x-executable", ""))?;
    if pic.width().max(pic.height()) > SIDE {
        let k = SIDE as f32 / pic.width().max(pic.height()) as f32;
        let to = |n: u32| ((n as f32 * k).round() as u32).max(1);
        pic = imageops::resize(&pic, to(pic.width()), to(pic.height()), imageops::FilterType::Triangle);
    }
    if let Some(over) = find("Overlay") {
        let (w, h) = (pic.width() * 2 / 5, pic.height() * 2 / 5);
        let small = imageops::resize(&over, w.max(1), h.max(1), imageops::FilterType::Triangle);
        let (x, y) = (pic.width() - small.width(), pic.height() - small.height());
        imageops::overlay(&mut pic, &small, i64::from(x), i64::from(y));
    }
    let mut px = Vec::with_capacity(pic.as_raw().len());
    for c in pic.pixels() {
        let [r, g, b, a] = c.0;
        let by = |v: u8| ((u32::from(v) * u32::from(a) + 127) / 255) as u8;
        px.extend([by(b), by(g), by(r), a]);
    }
    Some(Picture { key: format!("tray:{:016x}", fingerprint(&px)), w: pic.width(), h: pic.height(), px })
}

fn fingerprint(b: &[u8]) -> u64 {
    use std::hash::Hasher;
    let mut h = std::hash::DefaultHasher::new();
    h.write(b);
    h.finish()
}

/// The picture a name stands for: in the program's own folder (`theme`), else in the person's
/// icon theme, where the drawing in one colour is preferred, as in Plasma's tray.
fn named(name: &str, theme: &str) -> Option<RgbaImage> {
    if name.is_empty() {
        return None;
    }
    let file = own(theme, name).or_else(|| desktop::find_small_icon(&format!("{name}-symbolic"))).or_else(|| desktop::find_small_icon(name))?;
    let data = std::fs::read(&file).ok()?;
    if !desktop::vector(&file) {
        return image::load_from_memory(&data).ok().map(image::DynamicImage::into_rgba8);
    }
    let Ok(svg) = std::str::from_utf8(&data) else { return desktop::draw_svg(&data, SIDE) };
    let mut pic = desktop::draw_svg(lit(svg).as_bytes(), SIDE)?;
    // A symbolic icon is a shape to be filled with the colour of the text around it.
    if file.file_stem().is_some_and(|s| s.to_string_lossy().ends_with("-symbolic")) && !svg.contains("ColorScheme-") {
        for p in pic.pixels_mut() {
            (p.0[0], p.0[1], p.0[2]) = LIGHT;
        }
    }
    Some(pic)
}

/// The colour of icons in one colour on the dark glass.
const LIGHT: (u8, u8, u8) = (0xf2, 0xf2, 0xf5);

/// Breeze's drawings say "the colour of the text" (`.ColorScheme-Text`) and leave it to the
/// program: here it is light, whatever theme the person has.
fn lit(svg: &str) -> String {
    let at = svg.find(".ColorScheme-Text").and_then(|a| Some(a + svg[a..].find("color:")? + 6));
    let Some(at) = at else { return svg.to_owned() };
    let end = svg[at..].find([';', '}']).map_or(svg.len(), |e| at + e);
    format!("{}#{:02x}{:02x}{:02x}{}", &svg[..at], LIGHT.0, LIGHT.1, LIGHT.2, &svg[end..])
}

/// An icon in the folder a program keeps its own in (loose, or laid out like an icon theme).
fn own(theme: &str, name: &str) -> Option<PathBuf> {
    if theme.is_empty() || name.starts_with('/') || desktop::data_dirs().iter().any(|d| Path::new(theme).starts_with(d.join("icons"))) {
        return None;
    }
    let mut best: Option<(u32, PathBuf)> = None;
    let mut dirs = vec![(PathBuf::from(theme), 0, 0)];
    while let Some((dir, size, depth)) = dirs.pop() {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let (p, file) = (e.path(), e.file_name().to_string_lossy().into_owned());
            if p.is_dir() {
                if depth < 4 {
                    dirs.push((p, file.split('x').next().and_then(|n| n.parse().ok()).unwrap_or(size), depth + 1));
                }
                continue;
            }
            let picture = [".svg", ".png"].iter().any(|x| file.strip_suffix(x) == Some(name)) || file == name;
            let worth = if desktop::vector(&p) { 1000 } else { size.min(999) + 1 };
            if picture && best.as_ref().is_none_or(|(b, _)| worth > *b) {
                best = Some((worth, p));
            }
        }
    }
    best.map(|(_, p)| p)
}

/// The best of the pictures a program sends itself: the smallest that is sharp, else the
/// largest. (Each is 32-bit ARGB, the first byte alpha.)
fn drawn(v: Option<&OwnedValue>) -> Option<RgbaImage> {
    let Value::Array(all) = &**v? else { return None };
    let mut best: Option<(u32, u32, &Value)> = None;
    for one in all.iter() {
        let Value::Structure(s) = one else { continue };
        let [Value::I32(w), Value::I32(h), px] = s.fields() else { continue };
        let (Ok(w), Ok(h)) = (u32::try_from(*w), u32::try_from(*h)) else { continue };
        let better = best.is_none_or(|(b, ..)| if b < SIDE { w > b } else { w >= SIDE && w < b });
        if (1..=1024).contains(&w) && (1..=1024).contains(&h) && better {
            best = Some((w, h, px));
        }
    }
    let (w, h, px) = best?;
    let mut px = bus::bytes(px);
    for c in px.as_chunks_mut::<4>().0 {
        c.rotate_left(1);
    }
    px.truncate((w * h * 4) as usize);
    RgbaImage::from_raw(w, h, px)
}

// ---------- On the dock or behind its arrow ----------

/// What the person chose in the settings of Plasma's tray.
#[derive(Debug, Default, PartialEq)]
struct Settings {
    shown: Vec<String>,
    hidden: Vec<String>,
    off: Vec<String>,
    all: bool,
}

impl Settings {
    /// From the file Plasma keeps its panels in: its tray is a container of its own there.
    fn read(text: &str) -> Settings {
        let mut group = "";
        let tray = text.lines().map(str::trim).find_map(|l| {
            if l.starts_with('[') {
                group = l;
            }
            (l == "plugin=org.kde.plasma.private.systemtray").then_some(group)
        });
        let Some(tray) = tray else { return Settings::default() };
        let value = |k: &str| desktop::ini_value(text, &format!("{tray}[General]"), k).unwrap_or_default();
        let list = |k: &str| value(k).split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect();
        Settings { shown: list("shownItems"), hidden: list("hiddenItems"), off: list("disabledStatusNotifiers"), all: value("showAllItems") == "true" }
    }

    /// Where an icon goes: on the dock (true), behind its arrow (false), or nowhere.
    fn place(&self, name: &str, quiet: bool) -> Option<bool> {
        let has = |l: &[String]| l.iter().any(|n| n == name);
        if self.all || has(&self.shown) {
            return Some(true);
        }
        (!has(&self.off)).then(|| !quiet && !has(&self.hidden))
    }
}

/// Reads again which icons go behind the arrow.
pub fn refresh_promoted() {
    let text = if crate::qa() { String::new() } else { std::fs::read_to_string(desktop::config_home().join("plasma-org.kde.plasma.desktop-appletsrc")).unwrap_or_default() };
    if let Ok(mut s) = SETTINGS.lock() {
        *s = Settings::read(&text);
    }
}

// ---------- Clicks ----------

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Press {
    Left,
    Double,
    Right,
}

/// Tells an icon's program it was clicked, as Plasma does, and lets it come forward; or opens
/// its menu. `x`, `y`: where, on the screen.
pub fn click(icon: &Icon, press: Press, x: i32, y: i32) {
    crate::log(&format!("action tray {press:?} {}", icon.tip));
    let menu = Menu { service: icon.service.clone(), icon: icon.path.clone(), path: icon.menu.clone().unwrap_or_default(), x, y, levels: vec![(0, String::new())], rows: Vec::new(), shown: false };
    match press {
        // (The first of the two clicks opened it. Many programs take a second for "hide".)
        Press::Double => {}
        Press::Right => open(menu),
        Press::Left if icon.menu_only => open(menu),
        Press::Left => {
            let token = wl::activation_token("glassbar");
            std::thread::spawn(move || {
                give_token(&menu.service, &menu.icon, token);
                // A program with only a menu (Ubuntu's kind of icon) does not know the call.
                if ask(&menu, "Activate").is_err() {
                    fetch(menu);
                }
            });
        }
    }
}

/// (Nothing to tell: programs give their tool tip with the icon.)
pub fn hover(_: &Icon, _: bool, _: i32, _: i32) {}

/// Calls one of an icon's own methods with a place on the screen.
fn ask(m: &Menu, method: &str) -> Result<Message, String> {
    bus::call(bus::session(), &m.service, &m.icon, ITEM, method, &(m.x, m.y))
}

/// Lets a program bring its window forward: only a click of the person's gives such a token.
fn give_token(service: &str, icon: &str, token: Option<String>) {
    if let Some(t) = token {
        // (Older programs do not know the call.)
        let _ = bus::call(bus::session(), service, icon, ITEM, "ProvideXdgActivationToken", &(t,));
    }
}

/// An icon's menu, open or being read.
#[derive(Clone, Default)]
struct Menu {
    service: String,
    /// The icon's object on the bus, and its menu's ("" for none).
    icon: String,
    path: String,
    /// Where the icon was clicked.
    x: i32,
    y: i32,
    /// The rows opened to get here, by number and words; the menu itself first.
    levels: Vec<(i32, String)>,
    rows: Vec<dbusmenu::Row>,
    /// It is on the screen.
    shown: bool,
}

static MENU: Mutex<Option<Menu>> = Mutex::new(None);

/// The numbers of a tray menu's rows as commands (`ui::cmd` has the lower ones).
const FIRST: u32 = 5000;
const BACK: u32 = FIRST - 1;

/// Reads an icon's menu, then shows it.
fn open(menu: Menu) {
    std::thread::spawn(move || fetch(menu));
}

fn fetch(mut m: Menu) {
    let level = m.levels.last().map_or(0, |l| l.0);
    let rows = if m.path.is_empty() { Err("no menu".into()) } else { dbusmenu::rows(&m.service, &m.path, level) };
    match rows {
        Ok(rows) if !rows.is_empty() => {
            m.rows = rows;
            let _ = dbusmenu::event(&m.service, &m.path, level, "opened");
            if let Ok(mut open) = MENU.lock() {
                *open = Some(m);
            }
            app::notify(WM_TRAYMENU);
        }
        // A program that draws its menu itself.
        _ if level == 0 => {
            if let Err(e) = ask(&m, "ContextMenu") {
                crate::log(&format!("tray menu: {e}"));
            }
        }
        _ => {}
    }
}

/// Shows the menu that was read, above its icon.
pub fn show_menu(app: &mut App) {
    let Some(m) = MENU.lock().ok().and_then(|mut m| {
        let m = m.as_mut()?;
        m.shown = true;
        Some(m.clone())
    }) else {
        return;
    };
    let mut lines: Vec<MenuLine> = Vec::new();
    if m.levels.len() > 1 {
        let name = m.levels.last().map_or("", |l| &l.1);
        lines.push(MenuLine { icon: Some("chevronLeft"), ..line(BACK, name) });
        lines.push(line(0, ""));
    }
    for (i, r) in m.rows.iter().enumerate() {
        let cmd = if r.live && !r.line() { FIRST + i as u32 } else { 0 };
        lines.push(MenuLine { checked: r.on, more: r.more, ..line(cmd, &r.text) });
    }
    let bar = app.bars.iter().position(|b| m.x >= b.screen.area.left && m.x < b.screen.area.right).unwrap_or(0);
    let Some(b) = app.bars.get(bar) else { return };
    let (top, s) = (m.y.min(b.y + b.room), b.screen.scale);
    app.popup.bar = bar;
    app.open_menu(m.x, top, true, s, lines, MenuOn::Tray);
}

/// A row was picked: its program is told, or the rows under it are shown in its place.
pub fn menu_pick(n: u32) {
    let Some(mut m) = MENU.lock().ok().and_then(|mut m| m.take()) else { return };
    let level = m.levels.last().map_or(0, |l| l.0);
    let picked = n.checked_sub(FIRST).and_then(|i| m.rows.get(i as usize)).cloned();
    match picked {
        None if n == BACK => {
            m.levels.pop();
        }
        Some(r) if r.more => m.levels.push((r.id, r.text)),
        Some(r) => {
            crate::log(&format!("action tray menu {}", r.text));
            let token = wl::activation_token("glassbar");
            std::thread::spawn(move || {
                give_token(&m.service, &m.icon, token);
                if let Err(e) = dbusmenu::event(&m.service, &m.path, r.id, "clicked") {
                    crate::log(&format!("tray menu: {e}"));
                }
                let _ = dbusmenu::event(&m.service, &m.path, level, "closed");
            });
            return;
        }
        None => return,
    }
    open(m);
}

/// Tells an icon's program that its menu is not on the screen any more, when that is so.
pub fn menu_gone(app: &App) {
    if app.popup.kind == Some(PopupKind::Menu) {
        return;
    }
    let gone = MENU.lock().ok().and_then(|mut m| m.take_if(|m| m.shown));
    if let Some(m) = gone {
        std::thread::spawn(move || dbusmenu::event(&m.service, &m.path, m.levels.last().map_or(0, |l| l.0), "closed"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_go_where_plasma_puts_them() {
        let file = "[Containments][2]\nplugin=org.kde.panel\n\n[Containments][8]\nformfactor=2\nplugin=org.kde.plasma.private.systemtray\n\n[Containments][8][General]\nhiddenItems=steam,org.kde.x\nshownItems=chrome_status_icon_1@discord\ndisabledStatusNotifiers=off\n";
        let s = Settings::read(file);
        assert_eq!((s.hidden.len(), s.shown.len(), s.all), (2, 1, false));
        assert_eq!((s.place("steam", false), s.place("vlc", false), s.place("vlc", true)), (Some(false), Some(true), Some(false)));
        assert_eq!((s.place("chrome_status_icon_1@discord", true), s.place("off", false)), (Some(true), None));
        assert_eq!(Settings::read("[Containments][2]\nplugin=org.kde.panel\n"), Settings::default());
    }

    #[test]
    fn icons_keep_one_name_in_the_settings() {
        assert_eq!(settings_name("dropbox-client-4711", String::new), "dropbox-client-PID");
        assert_eq!(settings_name("chrome_status_icon_1", || "vesktop".into()), "chrome_status_icon_1@vesktop");
        assert_eq!(settings_name("steam", || unreachable!()), "steam");
    }

    #[test]
    fn tool_tips_are_plain_words() {
        assert_eq!(words("<b>2 devices</b> &amp; more<br/>second line"), "2 devices & more");
        assert_eq!(words("\n  Volume at  40%\nHeadphones"), "Volume at 40%");
        assert_eq!(words("a < b"), "a < b");
        assert_eq!(words("<p>First</p><p>Second</p>"), "First");
    }

    #[test]
    fn pictures_programs_send_are_read_with_their_colours() {
        let one = |n: i32, argb: [u8; 4]| Value::from(zbus::zvariant::StructureBuilder::new().add_field(n).add_field(n).add_field(argb.repeat((n * n) as usize)).build().expect("a picture"));
        let sent = OwnedValue::try_from(Value::from(vec![one(16, [255, 1, 1, 1]), one(96, [255, 10, 20, 30]), one(128, [255, 2, 2, 2])])).expect("pictures");
        let pic = drawn(Some(&sent)).expect("the smallest that is sharp");
        assert_eq!((pic.width(), pic.get_pixel(0, 0).0), (96, [10, 20, 30, 255]));
        let p = HashMap::from([("IconPixmap".to_owned(), sent)]);
        let shown = picture(&p, true, "").expect("a picture");
        assert_eq!((shown.w, shown.h, &shown.px[..4]), (64, 64, &[30, 20, 10, 255][..]));
    }

    #[test]
    fn drawings_in_the_text_colour_are_light() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 22 22"><style type="text/css">.ColorScheme-Text { color:#232629; } .ColorScheme-Highlight { color:#3daee9; }</style><path class="ColorScheme-Text" fill="currentColor" d="M0 0h22v22H0z"/></svg>"#;
        let lit = lit(svg);
        assert!(lit.contains("color:#f2f2f5;") && lit.contains("#3daee9") && !lit.contains("#232629"));
        let pic = desktop::draw_svg(lit.as_bytes(), 22).expect("a drawing");
        assert_eq!(pic.get_pixel(11, 11).0, [0xf2, 0xf2, 0xf5, 255]);
        assert_eq!(super::lit("<svg/>"), "<svg/>");
    }
}
