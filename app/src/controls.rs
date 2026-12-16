//! What the control center switches and reads, away from the UI thread: the Wi-Fi and
//! Bluetooth radios and the network's name (WinRT), and the screens' brightness (DDC/CI, which
//! takes tens of milliseconds a call). Each job posts `WM_CONTROLS` to the main window when it
//! has something new; `snapshot` reads it.
//!
//! A QA run never touches the radios or the screens: it logs `action …` and shows made-up
//! values.

use std::sync::Mutex;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

/// WM_APP + 31: the radios, the network name or the brightness changed.
pub const WM_CONTROLS: u32 = 0x8000 + 31;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Controls {
    /// On or off; None when the PC has no such radio.
    pub wifi: Option<bool>,
    pub bluetooth: Option<bool>,
    /// The connected network's name (a Wi-Fi network's SSID), if any.
    pub network: Option<String>,
    /// The screens' brightness, 0 to 100; None when no screen lets it be set.
    pub brightness: Option<u32>,
    /// The PC's own wired adapters (not virtual ones), read for the network page.
    pub wired: Vec<Wired>,
    /// The Wi-Fi networks in reach, the one in use first, read for the network page.
    pub wlans: Vec<Wlan>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wired {
    /// Windows' name for it ("Ethernet").
    pub name: String,
    /// A cable is in and the link is up.
    pub connected: bool,
    /// Switched on (Windows' adapter setting).
    pub enabled: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wlan {
    pub ssid: String,
    /// The saved profile's name (empty when the network was never joined).
    pub profile: String,
    /// 0 to 100.
    pub signal: u32,
    pub secure: bool,
    pub saved: bool,
    pub connected: bool,
    /// The Wi-Fi adapter that sees it.
    iface: u128,
}

/// Networks listed at most on the network page.
pub const MAX_WLANS: usize = 6;

/// Wired adapters Glassbar switched off: Windows may stop listing an adapter once it is off,
/// and it must stay on the page to be switched on again.
static SWITCHED_OFF: Mutex<Vec<String>> = Mutex::new(Vec::new());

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
    // SAFETY: posting to our own window; a closed window just drops it.
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_CONTROLS, WPARAM(0), LPARAM(0));
    }
}

fn spawn(name: &str, job: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().name(name.into()).spawn(move || {
        // SAFETY: COM for this short-lived thread, before any WinRT call.
        let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) };
        job();
    });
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
        let (wifi, bluetooth) = radios();
        let network = network_name();
        update(|c| (c.wifi, c.bluetooth, c.network) = (wifi, bluetooth, network), hwnd);
    });
    spawn("brightness", move || {
        let b = brightness();
        update(|c| c.brightness = b, hwnd);
    });
}

/// The radios' states: (Wi-Fi, Bluetooth).
fn radios() -> (Option<bool>, Option<bool>) {
    use windows::Devices::Radios::{Radio as R, RadioKind, RadioState};
    let (mut wifi, mut bt) = (None, None);
    let Ok(list) = R::GetRadiosAsync().and_then(|o| o.join()) else { return (None, None) };
    for r in list {
        let (Ok(kind), Ok(state)) = (r.Kind(), r.State()) else { continue };
        let on = state == RadioState::On;
        if kind == RadioKind::WiFi {
            wifi = Some(wifi.unwrap_or(false) || on);
        } else if kind == RadioKind::Bluetooth {
            bt = Some(bt.unwrap_or(false) || on);
        }
    }
    (wifi, bt)
}

fn network_name() -> Option<String> {
    use windows::Networking::Connectivity::NetworkInformation;
    let p = NetworkInformation::GetInternetConnectionProfile().ok()?;
    let n = p.ProfileName().ok()?.to_string();
    (!n.is_empty()).then_some(n)
}

/// Turns a radio on or off, then reads them again.
pub fn set_radio(which: Radio, on: bool, hwnd: isize) {
    crate::log(&format!("action radio {which:?} {}", if on { "on" } else { "off" }));
    if crate::qa() {
        update(
            |c| match which {
                Radio::Wifi => c.wifi = Some(on),
                Radio::Bluetooth => c.bluetooth = Some(on),
            },
            hwnd,
        );
        return;
    }
    // Shown at once; the radio follows.
    update(
        |c| match which {
            Radio::Wifi => c.wifi = Some(on),
            Radio::Bluetooth => c.bluetooth = Some(on),
        },
        hwnd,
    );
    spawn("radio", move || {
        use windows::Devices::Radios::{Radio as R, RadioAccessStatus, RadioKind, RadioState};
        let allowed = R::RequestAccessAsync().and_then(|o| o.join()).is_ok_and(|a| a == RadioAccessStatus::Allowed);
        if allowed && let Ok(list) = R::GetRadiosAsync().and_then(|o| o.join()) {
            let want = if which == Radio::Wifi { RadioKind::WiFi } else { RadioKind::Bluetooth };
            for r in list {
                if r.Kind().is_ok_and(|k| k == want) {
                    let _ = r.SetStateAsync(if on { RadioState::On } else { RadioState::Off }).and_then(|o| o.join());
                }
            }
        }
        let (wifi, bluetooth) = radios();
        let network = network_name();
        update(|c| (c.wifi, c.bluetooth, c.network) = (wifi, bluetooth, network), hwnd);
    });
}

/// Every screen that answers DDC/CI: (handle list to free, physical monitor handles).
fn with_monitors<T>(f: impl FnMut(windows::Win32::Foundation::HANDLE) -> Option<T>) -> Option<T> {
    use windows::Win32::Devices::Display::*;
    use windows::Win32::Foundation::{LPARAM as LP, RECT};
    use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};
    use windows::core::BOOL;
    unsafe extern "system" fn add(m: HMONITOR, _: HDC, _: *mut RECT, data: LP) -> BOOL {
        // SAFETY: `data` is the Vec passed below, alive for the enumeration.
        unsafe { (*(data.0 as *mut Vec<HMONITOR>)).push(m) };
        true.into()
    }
    let mut monitors: Vec<HMONITOR> = Vec::new();
    let mut f = f;
    let mut out = None;
    // SAFETY: physical monitor handles are created and destroyed here.
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(add), LP(&mut monitors as *mut Vec<HMONITOR> as isize));
        for m in monitors {
            let mut n = 0u32;
            if GetNumberOfPhysicalMonitorsFromHMONITOR(m, &mut n).is_err() || n == 0 {
                continue;
            }
            let mut list = vec![PHYSICAL_MONITOR::default(); n as usize];
            if GetPhysicalMonitorsFromHMONITOR(m, &mut list).is_err() {
                continue;
            }
            for p in &list {
                if let Some(v) = f(p.hPhysicalMonitor) {
                    out.get_or_insert(v);
                }
            }
            let _ = DestroyPhysicalMonitors(&list);
        }
    }
    out
}

/// The first screen's brightness that answers, 0 to 100.
fn brightness() -> Option<u32> {
    use windows::Win32::Devices::Display::GetMonitorBrightness;
    with_monitors(|h| {
        let (mut lo, mut now, mut hi) = (0u32, 0u32, 0u32);
        // SAFETY: a physical monitor handle, valid inside `with_monitors`.
        if unsafe { GetMonitorBrightness(h, &mut lo, &mut now, &mut hi) } != 0 && hi > lo {
            Some(((now.saturating_sub(lo)) * 100 / (hi - lo)).min(100))
        } else {
            None
        }
    })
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
    spawn("brightness", move || {
        use windows::Win32::Devices::Display::{GetMonitorBrightness, SetMonitorBrightness};
        loop {
            let want = BRIGHT_WANTED.lock().ok().and_then(|mut w| w.take());
            let Some(want) = want else {
                if let Ok(mut b) = BRIGHT_BUSY.lock() {
                    *b = false;
                }
                break;
            };
            with_monitors::<()>(|h| {
                let (mut lo, mut now, mut hi) = (0u32, 0u32, 0u32);
                // SAFETY: a physical monitor handle, valid inside `with_monitors`.
                unsafe {
                    if GetMonitorBrightness(h, &mut lo, &mut now, &mut hi) != 0 && hi > lo {
                        SetMonitorBrightness(h, lo + (hi - lo) * want / 100);
                    }
                }
                None
            });
        }
    });
}

// ---------- The network page ----------

/// Reads the wired adapters and the Wi-Fi networks for the network page, then asks the Wi-Fi
/// adapter to look again and reads the networks once more a few seconds later.
pub fn refresh_network(hwnd: isize) {
    if crate::qa() {
        update(
            |c| {
                if c.wired.is_empty() {
                    c.wired = vec![Wired { name: "Ethernet".into(), connected: true, enabled: true }];
                    let net = |ssid: &str, signal, secure, saved, connected| Wlan { ssid: ssid.into(), profile: if saved { ssid.into() } else { String::new() }, signal, secure, saved, connected, iface: 0 };
                    c.wlans = vec![net("Home", 92, true, true, true), net("Studio", 70, true, true, false), net("Cafe", 55, false, false, false), net("Neighbour", 30, true, false, false)];
                }
            },
            hwnd,
        );
        return;
    }
    spawn("network", move || {
        let wired = wired_list();
        let wlans = wlan_list();
        update(|c| (c.wired, c.wlans) = (wired, wlans), hwnd);
        let _ = with_wlan(|h, ifs| {
            for i in ifs {
                // SAFETY: asks the adapter to scan; the handle and GUID are valid for the call.
                unsafe {
                    let _ = windows::Win32::NetworkManagement::WiFi::WlanScan(h, &i.InterfaceGuid, None, None, None);
                }
            }
        });
        std::thread::sleep(std::time::Duration::from_secs(4));
        let wlans = wlan_list();
        update(|c| c.wlans = wlans, hwnd);
    });
}

/// The PC's own wired adapters: Ethernet interfaces of a device with a port, not virtual
/// switches, filters or Bluetooth.
fn wired_list() -> Vec<Wired> {
    use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
    const ETHERNET: u32 = 6;
    let mut out: Vec<Wired> = Vec::new();
    let mut t: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    // SAFETY: Windows allocates the table; it is read within its row count, then freed.
    unsafe {
        if GetIfTable2(&mut t).0 != 0 || t.is_null() {
            return out;
        }
        let rows = std::slice::from_raw_parts((*t).Table.as_ptr(), (*t).NumEntries as usize);
        for r in rows {
            // Bit 0: a hardware interface; bit 1: a filter on another; bit 2: it has a port.
            let f = r.InterfaceAndOperStatusFlags._bitfield;
            if r.Type != ETHERNET || f & 1 == 0 || f & 2 != 0 || f & 4 == 0 {
                continue;
            }
            let n = r.Alias.iter().position(|&c| c == 0).unwrap_or(r.Alias.len());
            let name = String::from_utf16_lossy(&r.Alias[..n]);
            if name.is_empty() || out.iter().any(|w| w.name == name) {
                continue;
            }
            // Admin status 1: up; oper status 6: not present (switched off); media 1: connected.
            let enabled = r.AdminStatus.0 == 1 && r.OperStatus.0 != 6;
            out.push(Wired { name, connected: enabled && r.MediaConnectState.0 == 1, enabled });
        }
        FreeMibTable(t as *const _);
    }
    if let Ok(off) = SWITCHED_OFF.lock() {
        for name in off.iter() {
            if !out.iter().any(|w| &w.name == name) {
                out.push(Wired { name: name.clone(), connected: false, enabled: false });
            }
        }
    }
    out
}

/// Opens the Wi-Fi service and runs `f` with its handle and adapters.
fn with_wlan<T>(f: impl FnOnce(windows::Win32::Foundation::HANDLE, &[windows::Win32::NetworkManagement::WiFi::WLAN_INTERFACE_INFO]) -> T) -> Option<T> {
    use windows::Win32::NetworkManagement::WiFi::*;
    let mut version = 0u32;
    let mut h = windows::Win32::Foundation::HANDLE::default();
    // SAFETY: the handle and the adapter list Windows gives are released here; the list is
    // read within its count.
    unsafe {
        if WlanOpenHandle(2, None, &mut version, &mut h) != 0 {
            return None;
        }
        let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
        let r = if WlanEnumInterfaces(h, None, &mut list) == 0 && !list.is_null() {
            let ifs = std::slice::from_raw_parts((*list).InterfaceInfo.as_ptr(), (*list).dwNumberOfItems as usize);
            Some(f(h, ifs))
        } else {
            None
        };
        if !list.is_null() {
            WlanFreeMemory(list as *const _);
        }
        WlanCloseHandle(h, None);
        r
    }
}

/// The networks the Wi-Fi adapters see (one row per name): the one in use first, then saved
/// ones, then by signal.
fn wlan_list() -> Vec<Wlan> {
    use windows::Win32::NetworkManagement::WiFi::*;
    let mut out: Vec<Wlan> = with_wlan(|h, ifs| {
        let mut out: Vec<Wlan> = Vec::new();
        for i in ifs {
            let mut nl: *mut WLAN_AVAILABLE_NETWORK_LIST = std::ptr::null_mut();
            // SAFETY: Windows allocates the list; it is read within its count, then freed.
            unsafe {
                if WlanGetAvailableNetworkList(h, &i.InterfaceGuid, 0, None, &mut nl) != 0 || nl.is_null() {
                    continue;
                }
                let nets = std::slice::from_raw_parts((*nl).Network.as_ptr(), (*nl).dwNumberOfItems as usize);
                for n in nets {
                    let len = (n.dot11Ssid.uSSIDLength as usize).min(32);
                    let ssid = String::from_utf8_lossy(&n.dot11Ssid.ucSSID[..len]).into_owned();
                    if ssid.trim().is_empty() {
                        continue;
                    }
                    let pn = n.strProfileName.iter().position(|&c| c == 0).unwrap_or(n.strProfileName.len());
                    let w = Wlan {
                        ssid,
                        profile: String::from_utf16_lossy(&n.strProfileName[..pn]),
                        signal: n.wlanSignalQuality.min(100),
                        secure: n.bSecurityEnabled.as_bool(),
                        saved: n.dwFlags & WLAN_AVAILABLE_NETWORK_HAS_PROFILE != 0,
                        connected: n.dwFlags & WLAN_AVAILABLE_NETWORK_CONNECTED != 0,
                        iface: i.InterfaceGuid.to_u128(),
                    };
                    match out.iter_mut().find(|o| o.ssid == w.ssid) {
                        Some(o) => {
                            // The same name twice (a saved and a plain entry): keep the better.
                            if (w.connected, w.saved, w.signal) > (o.connected, o.saved, o.signal) {
                                *o = w;
                            }
                        }
                        None => out.push(w),
                    }
                }
                WlanFreeMemory(nl as *const _);
            }
        }
        out
    })
    .unwrap_or_default();
    out.sort_by_key(|w| std::cmp::Reverse((w.connected, w.saved, w.signal)));
    out.truncate(MAX_WLANS);
    out
}

/// Switches a wired adapter on or off. Windows asks for consent (it is an administrator's
/// setting); the page shows the change at once and the real state once it is done.
pub fn set_wired(name: &str, on: bool, hwnd: isize) {
    crate::log(&format!("action wired {name} {}", if on { "on" } else { "off" }));
    let shown = name.to_owned();
    update(
        |c| {
            if let Some(w) = c.wired.iter_mut().find(|w| w.name == shown) {
                w.enabled = on;
                if !on {
                    w.connected = false;
                }
            }
        },
        hwnd,
    );
    if crate::qa() {
        return;
    }
    let name = name.to_owned();
    spawn("wired", move || {
        // netsh takes the name in quotes; a name cannot hold a quote.
        let args = format!("interface set interface name=\"{}\" admin={}", name.replace('"', ""), if on { "enabled" } else { "disabled" });
        let done = crate::platform::run_admin_hidden("netsh.exe", &args);
        crate::log(&format!("wired {name}: netsh {}", if done { "done" } else { "refused or failed" }));
        if done && let Ok(mut off) = SWITCHED_OFF.lock() {
            off.retain(|n| *n != name);
            if !on {
                off.push(name.clone());
            }
        }
        for wait in [1u64, 3] {
            std::thread::sleep(std::time::Duration::from_secs(wait));
            let wired = wired_list();
            let network = network_name();
            update(|c| (c.wired, c.network) = (wired, network), hwnd);
        }
    });
}

/// Joins a Wi-Fi network: a saved one with its profile, an open one with a profile made for
/// this once (Windows keeps none).
pub fn join_wlan(net: &Wlan, hwnd: isize) {
    use windows::Win32::NetworkManagement::WiFi::*;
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
        let guid = windows::core::GUID::from_u128(net.iface);
        let (mode, profile) = if net.saved && !net.profile.is_empty() { (wlan_connection_mode_profile, net.profile.clone()) } else { (wlan_connection_mode_temporary_profile, open_profile(&net.ssid)) };
        let profile = windows::core::HSTRING::from(profile);
        let r = with_wlan(|h, _| {
            let p = WLAN_CONNECTION_PARAMETERS { wlanConnectionMode: mode, strProfile: windows::core::PCWSTR(profile.as_ptr()), dot11BssType: dot11_BSS_type_any, ..Default::default() };
            // SAFETY: the parameters and the profile text live until the call returns.
            unsafe { WlanConnect(h, &guid, &p, None) }
        });
        crate::log(&format!("wifi-join {}: {r:?}", net.ssid));
        for wait in [2u64, 3, 4] {
            std::thread::sleep(std::time::Duration::from_secs(wait));
            let wlans = wlan_list();
            let network = network_name();
            update(|c| (c.wlans, c.network) = (wlans, network), hwnd);
        }
    });
}

/// A profile for an open network (no password), used once.
fn open_profile(ssid: &str) -> String {
    let name: String = ssid.chars().map(|c| match c {
        '&' => "&amp;".to_owned(),
        '<' => "&lt;".to_owned(),
        '>' => "&gt;".to_owned(),
        '"' => "&quot;".to_owned(),
        '\'' => "&apos;".to_owned(),
        c => c.to_string(),
    }).collect();
    format!(
        "<?xml version=\"1.0\"?><WLANProfile xmlns=\"http://www.microsoft.com/networking/WLAN/profile/v1\"><name>{name}</name><SSIDConfig><SSID><name>{name}</name></SSID></SSIDConfig><connectionType>ESS</connectionType><connectionMode>manual</connectionMode><MSM><security><authEncryption><authentication>open</authentication><encryption>none</encryption><useOneX>false</useOneX></authEncryption></security></MSM></WLANProfile>"
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_open_profile_escapes_the_name() {
        let p = super::open_profile("Cafe & <Bar>");
        assert!(p.contains("<name>Cafe &amp; &lt;Bar&gt;</name>"));
        assert!(p.contains("<authentication>open</authentication>"));
    }
}
