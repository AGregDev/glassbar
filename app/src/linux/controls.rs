//! What the control center switches and reads, away from the UI thread: Wi-Fi and the networks
//! (NetworkManager), Bluetooth (BlueZ), and the screens' brightness (Plasma's own service, which
//! knows laptop panels, monitors that take it over their cable, and HDR screens). Each job posts
//! `WM_CONTROLS` to the main window when it has something new; `snapshot` reads it.
//!
//! A QA run never touches the radios or the screens: it logs `action …` and shows made-up
//! values.

use crate::linux::bus;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

/// The radios, the network name or the brightness changed.
pub const WM_CONTROLS: u32 = 0x8000 + 31;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Controls {
    /// On or off; None when the computer has no such radio.
    pub wifi: Option<bool>,
    pub bluetooth: Option<bool>,
    /// The connected network's name (a Wi-Fi network's SSID), if any.
    pub network: Option<String>,
    /// The screens' brightness, 0 to 100; None when no screen lets it be set.
    pub brightness: Option<u32>,
    /// The computer's own wired adapters (not virtual ones), read for the network page.
    pub wired: Vec<Wired>,
    /// The Wi-Fi networks in reach, the one in use first, read for the network page.
    pub wlans: Vec<Wlan>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wired {
    /// "Ethernet", with the interface's name where there are several.
    pub name: String,
    /// A cable is in and the link is up.
    pub connected: bool,
    /// Not switched off.
    pub enabled: bool,
    /// NetworkManager's name for it.
    device: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wlan {
    pub ssid: String,
    /// The saved connection (empty when the network was never joined).
    pub profile: String,
    /// 0 to 100.
    pub signal: u32,
    pub secure: bool,
    pub saved: bool,
    pub connected: bool,
    /// The adapter that sees it, and the access point.
    device: String,
    point: String,
}

/// Networks listed at most on the network page.
pub const MAX_WLANS: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Radio {
    Wifi,
    Bluetooth,
}

static STATE: Mutex<Option<Controls>> = Mutex::new(None);
/// The brightness asked for last, waiting for the brightness thread.
static BRIGHT_WANTED: Mutex<Option<u32>> = Mutex::new(None);
static BRIGHT_BUSY: Mutex<bool> = Mutex::new(false);

pub fn snapshot() -> Controls {
    STATE.lock().ok().and_then(|g| g.clone()).unwrap_or_default()
}

fn update(f: impl FnOnce(&mut Controls), hwnd: isize) {
    if let Ok(mut g) = STATE.lock() {
        f(g.get_or_insert_with(Controls::default));
    }
    crate::post(hwnd, WM_CONTROLS, 0);
}

fn spawn(name: &str, job: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().name(name.into()).spawn(job);
}

/// Reads everything again (the control center opened).
pub fn refresh(hwnd: isize) {
    if crate::qa() {
        update(
            |c| {
                let (wired, wlans) = (std::mem::take(&mut c.wired), std::mem::take(&mut c.wlans));
                *c = Controls { wifi: Some(true), bluetooth: Some(false), network: Some("Home".into()), brightness: Some(70), wired, wlans };
            },
            hwnd,
        );
        return;
    }
    spawn("controls", move || {
        let (wifi, bluetooth, network) = (wifi(), bluetooth(), network_name());
        update(|c| (c.wifi, c.bluetooth, c.network) = (wifi, bluetooth, network), hwnd);
    });
    spawn("brightness", move || {
        let b = brightness();
        update(|c| c.brightness = b, hwnd);
    });
}

/// Switches a radio on or off.
pub fn set_radio(which: Radio, on: bool, hwnd: isize) {
    crate::log(&format!("action radio {which:?} {}", if on { "on" } else { "off" }));
    // The tile shows it at once; what became of it follows.
    let show = move |c: &mut Controls| match which {
        Radio::Wifi => c.wifi = Some(on),
        Radio::Bluetooth => c.bluetooth = Some(on),
    };
    update(show, hwnd);
    if crate::qa() {
        return;
    }
    spawn("radio", move || {
        let done = match which {
            Radio::Wifi => bus::set(bus::system(), NM, NM_PATH, NM, "WirelessEnabled", Value::from(on)),
            Radio::Bluetooth => set_bluetooth(on),
        };
        if let Err(e) = done {
            crate::log(&format!("radio {which:?}: {e}"));
        }
        std::thread::sleep(Duration::from_millis(1500));
        let (wifi, bluetooth, network) = (wifi(), bluetooth(), network_name());
        update(|c| (c.wifi, c.bluetooth, c.network) = (wifi, bluetooth, network), hwnd);
    });
}

// ---------- Bluetooth ----------

/// The Bluetooth adapters, and whether each is on.
fn bluetooth_adapters() -> Vec<(String, bool)> {
    type Objects = HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>>;
    let all: Objects = bus::call(bus::system(), "org.bluez", "/", "org.freedesktop.DBus.ObjectManager", "GetManagedObjects", &()).ok().and_then(|m| m.body().deserialize().ok()).unwrap_or_default();
    all.iter().filter_map(|(path, has)| Some((path.to_string(), has.get("org.bluez.Adapter1")?.get("Powered").is_some_and(|p| bool::try_from(p).unwrap_or(false))))).collect()
}

fn bluetooth() -> Option<bool> {
    let all = bluetooth_adapters();
    let switch = std::fs::read_dir("/sys/class/rfkill").is_ok_and(|d| d.flatten().any(|r| std::fs::read_to_string(r.path().join("type")).is_ok_and(|t| t.trim() == "bluetooth")));
    if all.is_empty() && !switch { None } else { Some(all.iter().any(|(_, on)| *on)) }
}

fn set_bluetooth(on: bool) -> Result<(), String> {
    if on {
        // Plasma switches Bluetooth off with the kernel's own switch: that one comes first.
        unblock_bluetooth();
        std::thread::sleep(Duration::from_millis(300));
    }
    for (path, _) in bluetooth_adapters() {
        bus::set(bus::system(), "org.bluez", &path, "org.bluez.Adapter1", "Powered", Value::from(on))?;
    }
    Ok(())
}

/// Opens the kernel's soft switch of every Bluetooth radio (`/dev/rfkill`: the person at the
/// screen may write to it).
fn unblock_bluetooth() {
    use std::io::Write;
    const BLUETOOTH: u8 = 2;
    const CHANGE_ALL: u8 = 3;
    // struct rfkill_event: index (4 bytes), type, operation, soft, hard.
    let event = [0, 0, 0, 0, BLUETOOTH, CHANGE_ALL, 0, 0];
    if let Err(e) = std::fs::OpenOptions::new().write(true).open("/dev/rfkill").and_then(|mut f| f.write_all(&event)) {
        crate::log(&format!("/dev/rfkill: {e}"));
    }
}

// ---------- Brightness ----------

const SCREENS: &str = "org.kde.ScreenBrightness";
const SCREENS_PATH: &str = "/org/kde/ScreenBrightness";

/// The screens whose brightness can be set, as (object path, now, most).
fn bright_screens() -> Vec<(String, i32, i32)> {
    let names = bus::get(bus::session(), SCREENS, SCREENS_PATH, SCREENS, "DisplaysDBusNames").map(|v| bus::texts(&v)).unwrap_or_default();
    let read = |n: String| {
        let path = format!("{SCREENS_PATH}/{n}");
        let p = bus::all(bus::session(), SCREENS, &path, "org.kde.ScreenBrightness.Display");
        let number = |k: &str| p.get(k).and_then(|v| i32::try_from(v).ok()).unwrap_or(0);
        (path, number("Brightness"), number("MaxBrightness"))
    };
    names.into_iter().map(read).filter(|(_, _, most)| *most > 0).collect()
}

fn brightness() -> Option<u32> {
    bright_screens().first().map(|(_, now, most)| (i64::from(*now) * 100 / i64::from(*most)).clamp(0, 100) as u32)
}

/// Sets every screen's brightness (as the slider moves: only the latest value is sent).
pub fn set_brightness(v: u32, hwnd: isize) {
    let v = v.min(100);
    if crate::qa() {
        crate::log(&format!("action brightness {v}"));
        update(|c| c.brightness = Some(v), hwnd);
        return;
    }
    if let Ok(mut c) = STATE.lock()
        && let Some(c) = c.as_mut()
    {
        c.brightness = Some(v);
    }
    if let Ok(mut w) = BRIGHT_WANTED.lock() {
        *w = Some(v);
    }
    let mut busy = BRIGHT_BUSY.lock().unwrap_or_else(|e| e.into_inner());
    if *busy {
        return;
    }
    *busy = true;
    drop(busy);
    spawn("brightness", || {
        let screens = bright_screens();
        loop {
            let want = BRIGHT_WANTED.lock().ok().and_then(|mut w| w.take());
            let Some(want) = want else {
                if let Ok(mut b) = BRIGHT_BUSY.lock() {
                    *b = false;
                }
                break;
            };
            for (path, _, most) in &screens {
                let to = (i64::from(*most) * i64::from(want) / 100) as i32;
                // (1: Plasma shows no slider of its own for it.)
                if let Err(e) = bus::call(bus::session(), SCREENS, path, "org.kde.ScreenBrightness.Display", "SetBrightness", &(to, 1u32)) {
                    crate::log(&format!("brightness: {e}"));
                }
            }
        }
    });
}

// ---------- Networks ----------

const NM: &str = "org.freedesktop.NetworkManager";
const NM_PATH: &str = "/org/freedesktop/NetworkManager";
const NM_DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const NM_WIFI: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const NM_POINT: &str = "org.freedesktop.NetworkManager.AccessPoint";
/// NetworkManager's kinds of device, and the states of one that matter here.
const ETHERNET: u32 = 1;
const WIFI: u32 = 2;
const UNMANAGED: u32 = 10;
const DISCONNECTED: u32 = 30;
const ACTIVATED: u32 = 100;

struct Device {
    path: String,
    interface: String,
    kind: u32,
    state: u32,
    /// Saved connections it could use now.
    usable: Vec<String>,
}

fn number(p: &HashMap<String, OwnedValue>, k: &str) -> u32 {
    p.get(k).and_then(|v| u32::try_from(v).ok()).unwrap_or(0)
}

fn devices() -> Vec<Device> {
    let list: Vec<OwnedObjectPath> = bus::call(bus::system(), NM, NM_PATH, NM, "GetDevices", &()).ok().and_then(|m| m.body().deserialize().ok()).unwrap_or_default();
    let read = |path: OwnedObjectPath| {
        let p = bus::all(bus::system(), NM, path.as_str(), NM_DEVICE);
        let interface = p.get("Interface").and_then(bus::text).unwrap_or_default();
        Device { path: path.to_string(), interface, kind: number(&p, "DeviceType"), state: number(&p, "State"), usable: p.get("AvailableConnections").map(|v| bus::paths(v)).unwrap_or_default() }
    };
    list.into_iter().map(read).filter(|d| d.state != UNMANAGED).collect()
}

fn wifi() -> Option<bool> {
    let on = |k: &str| bus::get(bus::system(), NM, NM_PATH, NM, k).and_then(|v| bool::try_from(&v).ok()).unwrap_or(false);
    devices().iter().any(|d| d.kind == WIFI).then(|| on("WirelessEnabled") && on("WirelessHardwareEnabled"))
}

/// The name of the connection in use: a Wi-Fi network's own, else NetworkManager's.
fn network_name() -> Option<String> {
    let main = bus::get(bus::system(), NM, NM_PATH, NM, "PrimaryConnection").and_then(|v| bus::path(&v))?;
    let p = bus::all(bus::system(), NM, &main, "org.freedesktop.NetworkManager.Connection.Active");
    let point = p.get("SpecificObject").and_then(|v| bus::path(v)).filter(|_| p.get("Type").and_then(bus::text).as_deref() == Some("802-11-wireless"));
    let ssid = point.and_then(|a| bus::get(bus::system(), NM, &a, NM_POINT, "Ssid")).map(|v| String::from_utf8_lossy(&bus::bytes(&v)).into_owned());
    ssid.or_else(|| p.get("Id").and_then(bus::text)).filter(|n| !n.is_empty())
}

/// Reads the wired adapters and the Wi-Fi networks for the network page, then asks the Wi-Fi
/// adapter to look again and reads the networks once more a few seconds later.
pub fn refresh_network(hwnd: isize) {
    if crate::qa() {
        update(
            |c| {
                if c.wired.is_empty() {
                    c.wired = vec![Wired { name: "Ethernet".into(), connected: true, enabled: true, device: String::new() }];
                    let net = |ssid: &str, signal, secure, saved, connected| Wlan { ssid: ssid.into(), profile: if saved { ssid.into() } else { String::new() }, signal, secure, saved, connected, ..Wlan::default() };
                    c.wlans = vec![net("Home", 92, true, true, true), net("Studio", 70, true, true, false), net("Cafe", 55, false, false, false), net("Neighbour", 30, true, false, false)];
                }
            },
            hwnd,
        );
        return;
    }
    spawn("network", move || {
        let all = devices();
        let (wired, wlans) = (wired_list(&all), wlan_list(&all));
        update(|c| (c.wired, c.wlans) = (wired, wlans), hwnd);
        for d in all.iter().filter(|d| d.kind == WIFI) {
            let _ = bus::call(bus::system(), NM, &d.path, NM_WIFI, "RequestScan", &(HashMap::<&str, Value<'_>>::new(),));
        }
        std::thread::sleep(Duration::from_secs(4));
        let wlans = wlan_list(&devices());
        update(|c| c.wlans = wlans, hwnd);
    });
}

/// The computer's own wired adapters (a virtual one has no device behind it).
fn wired_list(all: &[Device]) -> Vec<Wired> {
    let real: Vec<&Device> = all.iter().filter(|d| d.kind == ETHERNET && std::path::Path::new("/sys/class/net").join(&d.interface).join("device").exists()).collect();
    let name = |d: &Device| if real.len() == 1 { "Ethernet".to_owned() } else { format!("Ethernet ({})", d.interface) };
    real.iter().map(|d| Wired { name: name(d), connected: d.state == ACTIVATED, enabled: d.state != DISCONNECTED, device: d.path.clone() }).collect()
}

/// An access point as NetworkManager lists it.
struct Point {
    path: String,
    ssid: String,
    signal: u32,
    secure: bool,
}

/// The Wi-Fi networks in reach: the one in use, then saved ones, then by signal.
fn wlan_list(all: &[Device]) -> Vec<Wlan> {
    let mut out = Vec::new();
    for d in all.iter().filter(|d| d.kind == WIFI) {
        let paths: Vec<OwnedObjectPath> = bus::call(bus::system(), NM, &d.path, NM_WIFI, "GetAllAccessPoints", &()).ok().and_then(|m| m.body().deserialize().ok()).unwrap_or_default();
        let read = |p: OwnedObjectPath| {
            let a = bus::all(bus::system(), NM, p.as_str(), NM_POINT);
            let ssid = a.get("Ssid").map(|v| String::from_utf8_lossy(&bus::bytes(v)).into_owned()).unwrap_or_default();
            let signal = a.get("Strength").and_then(|v| u8::try_from(v).ok()).unwrap_or(0);
            Point { path: p.to_string(), ssid, signal: u32::from(signal), secure: secure(number(&a, "Flags"), number(&a, "WpaFlags"), number(&a, "RsnFlags")) }
        };
        let points: Vec<Point> = paths.into_iter().map(read).collect();
        let active = bus::get(bus::system(), NM, &d.path, NM_WIFI, "ActiveAccessPoint").and_then(|v| bus::path(&v));
        let saved: Vec<(String, String)> = d.usable.iter().filter_map(|c| Some((saved_ssid(c)?, c.clone()))).collect();
        out.extend(networks(&d.path, points, active.as_deref(), &saved));
    }
    out.sort_by_key(|w: &Wlan| std::cmp::Reverse((w.connected, w.saved, w.signal)));
    out.truncate(MAX_WLANS);
    out
}

/// One line for each network's name, by its strongest access point.
fn networks(device: &str, points: Vec<Point>, active: Option<&str>, saved: &[(String, String)]) -> Vec<Wlan> {
    let mut out: Vec<Wlan> = Vec::new();
    for p in points.into_iter().filter(|p| !p.ssid.is_empty()) {
        let connected = active == Some(p.path.as_str());
        if let Some(w) = out.iter_mut().find(|w| w.ssid == p.ssid) {
            w.connected |= connected;
            if p.signal > w.signal {
                (w.signal, w.point) = (p.signal, p.path);
            }
            continue;
        }
        let profile = saved.iter().find(|(s, _)| *s == p.ssid).map(|(_, c)| c.clone()).unwrap_or_default();
        out.push(Wlan { saved: !profile.is_empty(), profile, signal: p.signal, secure: p.secure, connected, device: device.to_owned(), point: p.path, ssid: p.ssid });
    }
    out
}

/// Whether a network wants a password, from its access point's flags. ("Enhanced open" ones are
/// encrypted, but ask for none.)
fn secure(flags: u32, wpa: u32, rsn: u32) -> bool {
    const PRIVACY: u32 = 0x1;
    const OWE: u32 = 0x800 | 0x1000;
    if rsn & OWE != 0 && wpa == 0 {
        return false;
    }
    flags & PRIVACY != 0 || wpa != 0 || rsn != 0
}

/// The network a saved connection is for.
fn saved_ssid(connection: &str) -> Option<String> {
    type Settings = HashMap<String, HashMap<String, OwnedValue>>;
    let s: Settings = bus::call(bus::system(), NM, connection, "org.freedesktop.NetworkManager.Settings.Connection", "GetSettings", &()).ok()?.body().deserialize().ok()?;
    Some(String::from_utf8_lossy(&bus::bytes(s.get("802-11-wireless")?.get("ssid")?)).into_owned())
}

fn object(path: &str) -> ObjectPath<'_> {
    ObjectPath::try_from(path).unwrap_or(ObjectPath::from_static_str_unchecked("/"))
}

/// Switches a wired adapter on or off; the page shows it at once, and the real state once it is
/// done.
pub fn set_wired(name: &str, on: bool, hwnd: isize) {
    crate::log(&format!("action wired {name} {}", if on { "on" } else { "off" }));
    let device = snapshot().wired.into_iter().find(|w| w.name == name).map(|w| w.device).unwrap_or_default();
    update(
        |c| {
            if let Some(w) = c.wired.iter_mut().find(|w| w.name == name) {
                w.enabled = on;
                w.connected &= on;
            }
        },
        hwnd,
    );
    if crate::qa() {
        return;
    }
    spawn("wired", move || {
        // ("/": the connection NetworkManager finds best for it.)
        let done = if on { bus::call(bus::system(), NM, NM_PATH, NM, "ActivateConnection", &(object("/"), object(&device), object("/"))) } else { bus::call(bus::system(), NM, &device, NM_DEVICE, "Disconnect", &()) };
        if let Err(e) = done {
            crate::log(&format!("wired: {e}"));
        }
        for wait in [1u64, 3] {
            std::thread::sleep(Duration::from_secs(wait));
            let (wired, network) = (wired_list(&devices()), network_name());
            update(|c| (c.wired, c.network) = (wired, network), hwnd);
        }
    });
}

/// Joins a Wi-Fi network: a saved one with its connection, an open one with one made for this
/// once (NetworkManager keeps none).
pub fn join_wlan(net: &Wlan, hwnd: isize) {
    crate::log(&format!("action wifi-join {}", net.ssid));
    if crate::qa() {
        let ssid = net.ssid.clone();
        update(
            |c| {
                for w in &mut c.wlans {
                    w.connected = w.ssid == ssid;
                }
                c.network = Some(ssid);
            },
            hwnd,
        );
        return;
    }
    let net = net.clone();
    spawn("wifi", move || {
        let done = if net.saved {
            bus::call(bus::system(), NM, NM_PATH, NM, "ActivateConnection", &(object(&net.profile), object(&net.device), object("/")))
        } else {
            // (NetworkManager fills in the rest from the access point. A connection for everyone
            // on the computer takes the password of someone who runs it; one's own does not.)
            let own = std::env::var("USER").map(|u| HashMap::from([("permissions", Value::from(vec![format!("user:{u}:")]))]));
            let settings: HashMap<_, _> = own.into_iter().map(|c| ("connection", c)).collect();
            let once = HashMap::from([("persist", Value::from("volatile"))]);
            bus::call(bus::system(), NM, NM_PATH, NM, "AddAndActivateConnection2", &(settings, object(&net.device), object(&net.point), once))
        };
        crate::log(&format!("wifi-join {}: {}", net.ssid, done.map_or_else(|e| e, |_| "asked".into())));
        for wait in [2u64, 3, 4] {
            std::thread::sleep(Duration::from_secs(wait));
            let (wlans, network) = (wlan_list(&devices()), network_name());
            update(|c| (c.wlans, c.network) = (wlans, network), hwnd);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_network_is_listed_once_by_its_best_signal() {
        let p = |path: &str, ssid: &str, signal, secure| Point { path: path.into(), ssid: ssid.into(), signal, secure };
        let list = networks("/d", vec![p("/1", "Home", 40, true), p("/2", "Home", 80, true), p("/3", "", 90, true), p("/4", "Cafe", 55, false)], Some("/1"), &[("Home".into(), "/c/7".into())]);
        assert_eq!(list.len(), 2, "a hidden network has no name to show");
        assert_eq!((list[0].signal, list[0].connected, list[0].saved, list[0].profile.as_str(), list[0].point.as_str()), (80, true, true, "/c/7", "/2"));
        assert_eq!((list[1].saved, list[1].secure, list[1].connected), (false, false, false));
    }

    #[test]
    fn networks_that_ask_for_a_password_are_secure() {
        assert!(!secure(0, 0, 0));
        assert!(secure(0x1, 0, 0), "WEP");
        assert!(secure(0x1, 0, 0x188), "WPA2");
        assert!(!secure(0x1, 0, 0x888), "enhanced open");
    }
}
