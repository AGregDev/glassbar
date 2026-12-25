//! The dock's right end: network, volume, battery, and the clock, read from Linux (`/proc`,
//! `/sys`, `linux/sound.rs`, the C library's dates).

use crate::linux::{clock, sound};
use std::path::Path;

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
    /// Battery percent and charging. None on a computer without a battery.
    pub battery: Option<(u32, bool)>,
    pub time: String,
    pub date: String,
}

impl Status {
    pub fn read() -> Status {
        let (time, date) = clock::time_and_date();
        Status { net: network(), volume: sound::volume(), battery: battery(Path::new("/sys/class/power_supply")), time, date }
    }

    /// Made-up values for QA runs (the computer's own change under the run).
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

/// Changes the volume by `step` points (the mouse wheel over the volume icon).
pub fn nudge_volume(step: i32) -> Option<(u32, bool)> {
    if crate::qa() {
        crate::log(&format!("action volume {step:+}"));
        return None;
    }
    let (now, muted) = sound::volume()?;
    let to = (now as i32 + step).clamp(0, 100) as u32;
    sound::set_volume(to);
    Some((to, muted && to == 0))
}

/// Sets the volume (the control center's slider), unmuting above 0.
pub fn set_volume(pct: u32) -> Option<(u32, bool)> {
    let pct = pct.min(100);
    if crate::qa() {
        crate::log(&format!("action set-volume {pct}"));
        return Some((pct, false));
    }
    sound::volume()?;
    sound::set_volume(pct);
    Some((pct, pct == 0))
}

/// Mutes the sound, or brings it back.
pub fn toggle_mute(now: Option<(u32, bool)>) -> Option<(u32, bool)> {
    if crate::qa() {
        crate::log("action mute");
        return now.map(|(v, m)| (v, !m));
    }
    let (v, muted) = sound::volume()?;
    sound::set_mute(!muted);
    Some((v, !muted))
}

/// The battery's charge and whether power is plugged in; two batteries count as one.
fn battery(supplies: &Path) -> Option<(u32, bool)> {
    let read = |dir: &Path, f: &str| std::fs::read_to_string(dir.join(f)).map(|s| s.trim().to_owned()).unwrap_or_default();
    let (mut now, mut full, mut percents, mut plugged) = (0.0f64, 0.0f64, Vec::new(), true);
    for d in std::fs::read_dir(supplies).ok()?.flatten().map(|d| d.path()) {
        // ("Device": the battery of a mouse or a controller.)
        if read(&d, "type") != "Battery" || read(&d, "scope") == "Device" || read(&d, "present") == "0" {
            continue;
        }
        let Ok(p) = read(&d, "capacity").parse::<u32>() else { continue };
        percents.push(p.min(100));
        plugged &= read(&d, "status") != "Discharging";
        let number = |a: &str, b: &str| read(&d, a).parse::<f64>().or_else(|_| read(&d, b).parse()).unwrap_or(0.0);
        now += number("energy_now", "charge_now");
        full += number("energy_full", "charge_full");
    }
    match percents.as_slice() {
        [] => None,
        [p] => Some((*p, plugged)),
        _ if full > 0.0 => Some(((now / full * 100.0).round().clamp(0.0, 100.0) as u32, plugged)),
        all => Some((all.iter().sum::<u32>() / all.len() as u32, plugged)),
    }
}

/// How this computer reaches the network: the interface its default route goes through.
fn network() -> Net {
    let read = |f: &str| std::fs::read_to_string(f).unwrap_or_default();
    let ways = default_routes(&read("/proc/net/route"), &read("/proc/net/ipv6_route"));
    let sys = |i: &str, f: &str| Path::new("/sys/class/net").join(i).join(f).exists();
    // (A VPN's tunnel has no device behind it: the one it runs over says what we are on.)
    let real = ways.iter().find(|i| sys(i, "device")).or(ways.first());
    match real {
        None => Net::None,
        Some(i) if sys(i, "wireless") || sys(i, "phy80211") => Net::Wireless,
        Some(_) => Net::Wired,
    }
}

/// The interfaces of the default routes (`/proc/net/route`, `/proc/net/ipv6_route`), the
/// preferred one first.
fn default_routes(v4: &str, v6: &str) -> Vec<String> {
    const UP: u32 = 1;
    let mut found: Vec<(u32, String)> = Vec::new();
    for l in v4.lines().skip(1) {
        let c: Vec<&str> = l.split_whitespace().collect();
        if let [name, "00000000", _, flags, _, _, metric, "00000000", ..] = c[..]
            && u32::from_str_radix(flags, 16).is_ok_and(|f| f & UP != 0)
        {
            found.push((metric.parse().unwrap_or(0), name.to_owned()));
        }
    }
    for l in v6.lines() {
        let c: Vec<&str> = l.split_whitespace().collect();
        if let [to, "00", _, _, _, metric, _, _, flags, name] = c[..]
            && to.bytes().all(|b| b == b'0')
            && name != "lo"
            && u32::from_str_radix(flags, 16).is_ok_and(|f| f & UP != 0)
        {
            found.push((u32::from_str_radix(metric, 16).unwrap_or(0), name.to_owned()));
        }
    }
    found.sort();
    let mut names: Vec<String> = Vec::new();
    for (_, n) in found {
        if !names.contains(&n) {
            names.push(n);
        }
    }
    names
}

/// Opens a settings page or other address (logged, and only logged in a QA run).
pub fn open(uri: &str) {
    crate::log(&format!("action open {uri}"));
    if !crate::qa() {
        crate::platform::shell(uri);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_way_out_is_the_preferred_default_route() {
        let v4 = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\nwlan0\t00000000\t0101A8C0\t0003\t0\t0\t600\t00000000\t0\t0\t0\nenp5s0\t00000000\t0101A8C0\t0003\t0\t0\t100\t00000000\t0\t0\t0\nenp5s0\t0001A8C0\t00000000\t0001\t0\t0\t100\t00FFFFFF\t0\t0\t0\n";
        assert_eq!(default_routes(v4, ""), ["enp5s0", "wlan0"]);
        let v6 = "00000000000000000000000000000000 00 00000000000000000000000000000000 00 fe80000000000000000000000000abcd 00000400 00000001 00000000 00000003     wlan0\n00000000000000000000000000000000 00 00000000000000000000000000000000 00 00000000000000000000000000000000 ffffffff 00000001 00000000 00200200       lo\n";
        assert_eq!(default_routes("", v6), ["wlan0"]);
        assert!(default_routes("Iface\n", "").is_empty());
    }

    #[test]
    fn batteries_are_read_and_a_mouse_is_not_one() {
        let dir = std::env::temp_dir().join(format!("glassbar-battery-{}", std::process::id()));
        let put = |b: &str, files: &[(&str, &str)]| {
            let d = dir.join(b);
            std::fs::create_dir_all(&d).expect("made");
            for (f, v) in files {
                std::fs::write(d.join(f), format!("{v}\n")).expect("written");
            }
        };
        std::fs::create_dir_all(&dir).expect("made");
        assert_eq!(battery(&dir), None);
        put("AC", &[("type", "Mains"), ("online", "0")]);
        put("hidpp_battery_0", &[("type", "Battery"), ("scope", "Device"), ("capacity", "5"), ("status", "Discharging")]);
        assert_eq!(battery(&dir), None);
        put("BAT0", &[("type", "Battery"), ("present", "1"), ("capacity", "71"), ("status", "Discharging"), ("energy_now", "35500000"), ("energy_full", "50000000")]);
        assert_eq!(battery(&dir), Some((71, false)));
        put("BAT1", &[("type", "Battery"), ("present", "1"), ("capacity", "10"), ("status", "Charging"), ("energy_now", "2500000"), ("energy_full", "25000000")]);
        assert_eq!(battery(&dir), Some((51, false)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
