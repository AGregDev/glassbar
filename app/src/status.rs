//! The dock's right end: network, volume, battery, and the clock, read from Windows. Clicking
//! them opens Glassbar's control center and calendar; Windows' notifications stay one click
//! away in the calendar (`open_notifications`).

use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{EDataFlow, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eConsole, eRender};
use windows::Win32::System::Com::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Net {
    None,
    Wired,
    Wireless,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub net: Net,
    /// Volume from 0 to 100, and muted. None without a sound output.
    pub volume: Option<(u32, bool)>,
    /// Battery percent and charging. None on a PC without a battery.
    pub battery: Option<(u32, bool)>,
    pub time: String,
    pub date: String,
}

impl Status {
    pub fn read() -> Status {
        let (time, date) = clock();
        Status { net: network(), volume: volume(), battery: battery(), time, date }
    }

    /// Made-up values for QA runs (the PC's own change under the run).
    pub fn qa() -> Status {
        Status { net: Net::Wireless, volume: Some((40, false)), battery: Some((80, false)), time: "1:08 PM".into(), date: "12/15/2026".into() }
    }

    pub fn tip(&self) -> String {
        let net = match self.net {
            Net::None => "No internet",
            Net::Wired => "Ethernet",
            Net::Wireless => "Wi-Fi",
        };
        let vol = match self.volume {
            Some((_, true)) => "Muted".to_owned(),
            Some((v, false)) => format!("Volume {v}%"),
            None => "No sound output".into(),
        };
        match self.battery {
            Some((p, c)) => format!("{net}  ·  {vol}  ·  Battery {p}%{}", if c { ", charging" } else { "" }),
            None => format!("{net}  ·  {vol}"),
        }
    }
}

/// The time without seconds and the short date, as Windows formats them for this user.
pub fn clock() -> (String, String) {
    use windows::Win32::Globalization::{DATE_SHORTDATE, GetDateFormatEx, GetTimeFormatEx, TIME_NOSECONDS};
    let mut t = [0u16; 64];
    let mut d = [0u16; 64];
    // SAFETY: writes into local buffers of the given sizes; null locale and time mean the
    // user's and now.
    unsafe {
        let nt = GetTimeFormatEx(None, TIME_NOSECONDS, None, None, Some(&mut t));
        let nd = GetDateFormatEx(None, DATE_SHORTDATE, None, None, Some(&mut d), None);
        let s = |b: &[u16], n: i32| String::from_utf16_lossy(&b[..(n.max(1) - 1) as usize]);
        (s(&t, nt), s(&d, nd))
    }
}

fn endpoint() -> Option<IAudioEndpointVolume> {
    endpoint_of(eRender)
}

fn endpoint_of(flow: EDataFlow) -> Option<IAudioEndpointVolume> {
    // SAFETY: COM objects created and released here (COM is initialized on the UI thread).
    unsafe {
        let e: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let dev = e.GetDefaultAudioEndpoint(flow, eConsole).ok()?;
        dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok()
    }
}

/// Whether the default microphone is muted; None without a microphone.
pub fn mic_muted() -> Option<bool> {
    let ep = endpoint_of(eCapture)?;
    // SAFETY: a plain getter.
    unsafe { ep.GetMute().ok().map(|m| m.as_bool()) }
}

/// Mutes the default microphone or brings it back; returns the state now.
pub fn set_mic_muted(muted: bool) -> Option<bool> {
    let ep = endpoint_of(eCapture)?;
    // SAFETY: a plain setter on the default microphone.
    unsafe {
        let _ = ep.SetMute(muted, std::ptr::null());
    }
    mic_muted()
}

pub fn volume() -> Option<(u32, bool)> {
    let ep = endpoint()?;
    // SAFETY: plain getters.
    unsafe {
        let level = ep.GetMasterVolumeLevelScalar().ok()?;
        let muted = ep.GetMute().ok()?.as_bool();
        Some(((level * 100.0).round() as u32, muted))
    }
}

/// Changes the volume by `step` points (the mouse wheel over the volume icon).
pub fn nudge_volume(step: i32) -> Option<(u32, bool)> {
    if crate::qa() {
        crate::log(&format!("action volume {step:+}"));
        return None;
    }
    let ep = endpoint()?;
    let (now, _) = volume()?;
    let to = (now as i32 + step).clamp(0, 100) as f32 / 100.0;
    // SAFETY: plain setters on the default output.
    unsafe {
        let _ = ep.SetMasterVolumeLevelScalar(to, std::ptr::null());
        if to > 0.0 {
            let _ = ep.SetMute(false, std::ptr::null());
        }
    }
    volume()
}

/// Sets the volume (the control center's slider), unmuting above 0.
pub fn set_volume(pct: u32) -> Option<(u32, bool)> {
    let pct = pct.min(100);
    if crate::qa() {
        crate::log(&format!("action set-volume {pct}"));
        return Some((pct, false));
    }
    let ep = endpoint()?;
    // SAFETY: plain setters on the default output.
    unsafe {
        let _ = ep.SetMasterVolumeLevelScalar(pct as f32 / 100.0, std::ptr::null());
        let _ = ep.SetMute(pct == 0, std::ptr::null());
    }
    volume()
}

/// Mutes the sound, or brings it back.
pub fn toggle_mute(now: Option<(u32, bool)>) -> Option<(u32, bool)> {
    if crate::qa() {
        crate::log("action mute");
        return now.map(|(v, m)| (v, !m));
    }
    let ep = endpoint()?;
    let (_, muted) = volume()?;
    // SAFETY: a plain setter on the default output.
    unsafe {
        let _ = ep.SetMute(!muted, std::ptr::null());
    }
    volume()
}

pub fn battery() -> Option<(u32, bool)> {
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut s = SYSTEM_POWER_STATUS::default();
    // SAFETY: writes into a local struct.
    unsafe { GetSystemPowerStatus(&mut s) }.ok()?;
    // 128: no system battery; 255: unknown.
    if s.BatteryFlag & 128 != 0 || s.BatteryFlag == 255 || s.BatteryLifePercent > 100 {
        return None;
    }
    Some((u32::from(s.BatteryLifePercent), s.ACLineStatus == 1))
}

/// How this PC reaches the network: an adapter that is up and has a gateway.
pub fn network() -> Net {
    use windows::Win32::NetworkManagement::IpHelper::*;
    use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows::Win32::Networking::WinSock::AF_UNSPEC;
    const IF_TYPE_IEEE80211: u32 = 71;
    let mut size = 16 * 1024u32;
    let mut buf: Vec<u64> = Vec::new();
    let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    for _ in 0..3 {
        buf = vec![0u64; (size as usize).div_ceil(8)];
        // SAFETY: the buffer is `size` bytes, 8-byte aligned; Windows writes a linked list
        // inside it.
        let r = unsafe { GetAdaptersAddresses(AF_UNSPEC.0 as u32, flags, None, Some(buf.as_mut_ptr().cast()), &mut size) };
        if r == 0 {
            break;
        }
        if r != 111 {
            // Not ERROR_BUFFER_OVERFLOW: give up.
            return Net::None;
        }
    }
    let mut best = Net::None;
    // SAFETY: walks the list Windows wrote into `buf`, which outlives the walk.
    unsafe {
        let mut p = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while !p.is_null() {
            let a = &*p;
            if a.OperStatus == IfOperStatusUp && !a.FirstGatewayAddress.is_null() {
                if a.IfType == IF_TYPE_IEEE80211 {
                    if best == Net::None {
                        best = Net::Wireless;
                    }
                } else {
                    best = Net::Wired;
                }
            }
            p = a.Next;
        }
    }
    best
}

/// Windows' own Notification Center.
pub fn open_notifications() {
    open("ms-actioncenter:");
}

/// Opens a Settings page or other URI (logged, and only logged in a QA run).
pub fn open(uri: &str) {
    crate::log(&format!("action open {uri}"));
    if !crate::qa() {
        crate::platform::shell(uri, None, false);
    }
}
