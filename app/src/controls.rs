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
}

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
        update(|c| *c = Controls { wifi: Some(true), bluetooth: Some(false), network: Some("Home".into()), brightness: Some(70) }, hwnd);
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
