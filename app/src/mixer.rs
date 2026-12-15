//! The sound pop-up's second page: which output plays the sound, and each app's volume.
//!
//! Outputs are read through the documented endpoint APIs (IMMDeviceEnumerator); making one the
//! default goes through the policy config interface Windows' own Sound settings use (undocumented
//! but unchanged since Windows 7, as in Sofa's `audio.rs`). Apps are the default output's audio
//! sessions (IAudioSessionManager2), grouped by program, each set with ISimpleAudioVolume.
//!
//! Every call runs on the UI thread (COM is initialised there) and takes a few milliseconds. A QA
//! run reads made-up devices and apps (`Mixer::qa`) and never calls the setters.

use std::ffi::c_void;
use windows::Win32::Foundation::{PROPERTYKEY, S_OK};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantClear, PropVariantToStringAlloc, PropVariantToUInt32};
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::core::*;

/// What a sound output is, for its icon.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// HDMI or DisplayPort: a TV or monitor.
    Screen,
    Headphones,
    Speakers,
}

impl Kind {
    pub fn icon(self) -> &'static str {
        match self {
            Kind::Screen => "tv",
            Kind::Headphones => "headphones",
            Kind::Speakers => "speaker",
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Output {
    pub id: String,
    /// "LG TV", "Headphones": the device's name without the adapter in brackets.
    pub name: String,
    pub kind: Kind,
}

/// One program playing sound (all its sessions on the default output), or the system sounds.
#[derive(Clone, PartialEq, Debug)]
pub struct AppSound {
    /// The program's path in lower case, or `SYSTEM`.
    pub key: String,
    pub name: String,
    /// The program's path, for its icon (None for the system sounds).
    pub exe: Option<String>,
    /// 0 to 100.
    pub volume: u32,
    pub muted: bool,
}

pub const SYSTEM: &str = "system";

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Mixer {
    pub outputs: Vec<Output>,
    /// The default output's id.
    pub default: Option<String>,
    /// The system sounds first, then programs by name.
    pub apps: Vec<AppSound>,
}

impl Mixer {
    pub fn read() -> Mixer {
        let (outputs, default) = outputs();
        Mixer { outputs, default, apps: apps() }
    }

    /// Made-up devices and apps for QA runs.
    pub fn qa() -> Mixer {
        let out = |id: &str, name: &str, kind| Output { id: id.into(), name: name.into(), kind };
        let app = |key: &str, name: &str, volume, muted| AppSound { key: key.into(), name: name.into(), exe: None, volume, muted };
        Mixer {
            outputs: vec![out("qa-speakers", "Speakers", Kind::Speakers), out("qa-headphones", "Headphones", Kind::Headphones), out("qa-tv", "LG TV", Kind::Screen)],
            default: Some("qa-speakers".into()),
            apps: vec![app(SYSTEM, "System sounds", 100, false), app("qa-music", "Music", 80, false), app("qa-browser", "Browser", 45, true)],
        }
    }
}

const PKEY_DEVICE_FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0), pid: 14 };
const PKEY_FORM_FACTOR: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x1da5d803_d492_4edd_8c23_e0c0ffee7f0e), pid: 0 };

fn enumerator() -> Option<IMMDeviceEnumerator> {
    // SAFETY: plain COM object creation on a thread with COM initialised.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.ok()
}

/// A string Windows allocated, copied and freed.
///
/// # Safety
/// `p` must be a CoTaskMem string or null.
unsafe fn take(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: the caller passes a valid CoTaskMem string; it is freed once, after copying.
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const c_void));
        s
    }
}

fn prop<T>(store: &IPropertyStore, key: &PROPERTYKEY, read: impl FnOnce(&PROPVARIANT) -> Option<T>) -> Option<T> {
    // SAFETY: the PROPVARIANT is read, then cleared once.
    unsafe {
        let mut v = store.GetValue(key).ok()?;
        let out = read(&v);
        let _ = PropVariantClear(&mut v);
        out
    }
}

/// "LG TV (NVIDIA High Definition Audio)" without the adapter.
pub fn short_name(full: &str) -> String {
    match (full.find(" ("), full.ends_with(')')) {
        (Some(i), true) if i > 0 => full[..i].trim().to_owned(),
        _ => full.trim().to_owned(),
    }
}

fn kind(full: &str, form: Option<u32>) -> Kind {
    let l = full.to_lowercase();
    // EndpointFormFactor: 3 headphones, 5 headset, 9 digital display (HDMI, DisplayPort).
    match form {
        Some(3 | 5) => Kind::Headphones,
        Some(9) => Kind::Screen,
        _ if l.contains("headphone") || l.contains("headset") || l.contains("earphone") => Kind::Headphones,
        _ => Kind::Speakers,
    }
}

/// The active outputs, in Windows' order, and the default one's id.
fn outputs() -> (Vec<Output>, Option<String>) {
    let Some(e) = enumerator() else { return (Vec::new(), None) };
    let mut list = Vec::new();
    let mut fulls = Vec::new();
    // SAFETY: COM calls on objects this function owns; strings freed by `take`.
    unsafe {
        let default = e.GetDefaultAudioEndpoint(eRender, eConsole).ok().and_then(|d| d.GetId().ok()).map(|p| take(p));
        if let Ok(all) = e.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) {
            for i in 0..all.GetCount().unwrap_or(0) {
                let Ok(d) = all.Item(i) else { continue };
                let Ok(id) = d.GetId() else { continue };
                let id = take(id);
                let Ok(store) = d.OpenPropertyStore(STGM_READ) else { continue };
                let full = prop(&store, &PKEY_DEVICE_FRIENDLY_NAME, |v| PropVariantToStringAlloc(v).ok().map(|p| take(p))).unwrap_or_default();
                let form = prop(&store, &PKEY_FORM_FACTOR, |v| PropVariantToUInt32(v).ok());
                list.push(Output { id, name: short_name(&full), kind: kind(&full, form) });
                fulls.push(full);
            }
        }
        // Two outputs with the same short name keep the adapter's name.
        let names: Vec<String> = list.iter().map(|o| o.name.to_lowercase()).collect();
        for (o, full) in list.iter_mut().zip(fulls) {
            if names.iter().filter(|n| **n == o.name.to_lowercase()).count() > 1 {
                o.name = full;
            }
        }
        (list, default)
    }
}

/// Makes `id` the default output for games, media and calls.
pub fn set_output(id: &str) -> bool {
    const CLSID_POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    const IID_POLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
    // IPolicyConfig: IUnknown's three methods, ten more, then SetDefaultEndpoint(id, role).
    type SetDefaultEndpoint = unsafe extern "system" fn(*mut c_void, PCWSTR, ERole) -> HRESULT;
    // SAFETY: the object is queried for IPolicyConfig and the 14th vtable entry is its
    // SetDefaultEndpoint (stable layout since Windows 7); the queried reference is released.
    unsafe {
        let Ok(unknown) = CoCreateInstance::<_, IUnknown>(&CLSID_POLICY_CONFIG, None, CLSCTX_ALL) else { return false };
        let mut raw: *mut c_void = std::ptr::null_mut();
        if unknown.query(&IID_POLICY_CONFIG, &mut raw).is_err() || raw.is_null() {
            return false;
        }
        let config = IUnknown::from_raw(raw);
        let vtable = *(raw as *const *const usize);
        let set: SetDefaultEndpoint = std::mem::transmute(*vtable.add(13));
        let wide = HSTRING::from(id);
        let mut ok = true;
        for role in [eConsole, eMultimedia, eCommunications] {
            ok &= set(raw, PCWSTR(wide.as_ptr()), role).is_ok();
        }
        drop(config);
        ok
    }
}

/// The default output's sessions that are not expired, with their program's key.
fn sessions() -> Vec<(String, u32, IAudioSessionControl2)> {
    let Some(e) = enumerator() else { return Vec::new() };
    let mut out = Vec::new();
    // SAFETY: COM calls on objects this function owns.
    unsafe {
        let Ok(dev) = e.GetDefaultAudioEndpoint(eRender, eConsole) else { return out };
        let Ok(mgr) = dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { return out };
        let Ok(list) = mgr.GetSessionEnumerator() else { return out };
        for i in 0..list.GetCount().unwrap_or(0) {
            let Ok(c) = list.GetSession(i) else { continue };
            let Ok(c2) = c.cast::<IAudioSessionControl2>() else { continue };
            if c2.GetState().is_ok_and(|s| s == AudioSessionStateExpired) {
                continue;
            }
            if c2.IsSystemSoundsSession() == S_OK {
                out.push((SYSTEM.to_owned(), 0, c2));
                continue;
            }
            let pid = c2.GetProcessId().unwrap_or(0);
            let exe = if pid == 0 { String::new() } else { crate::tasks::exe_of(pid) };
            if !exe.is_empty() {
                out.push((exe, pid, c2));
            }
        }
    }
    out
}

/// The apps playing on the default output: the system sounds first, then by name.
fn apps() -> Vec<AppSound> {
    let mut apps: Vec<AppSound> = Vec::new();
    for (key, _, c) in sessions() {
        let Ok(v) = c.cast::<ISimpleAudioVolume>() else { continue };
        // SAFETY: plain getters on a session this function holds.
        let (level, muted) = unsafe { (v.GetMasterVolume().unwrap_or(1.0), v.GetMute().is_ok_and(|m| m.as_bool())) };
        let volume = (level * 100.0).round() as u32;
        if let Some(a) = apps.iter_mut().find(|a| a.key == key) {
            // A program with several sessions is muted only if all of them are.
            a.muted &= muted;
            continue;
        }
        let (name, exe) = if key == SYSTEM {
            ("System sounds".to_owned(), None)
        } else {
            // SAFETY: a string Windows allocated, freed by `take`.
            let shown = unsafe { c.GetDisplayName().map(|p| take(p)).unwrap_or_default() };
            // Resource references ("@%SystemRoot%\…") are not names.
            let name = if shown.is_empty() || shown.starts_with('@') { crate::apps::program_name(&key) } else { shown };
            (name, Some(key.clone()))
        };
        apps.push(AppSound { key, name, exe, volume, muted });
    }
    apps.sort_by_key(|a| (a.key != SYSTEM, a.name.to_lowercase()));
    apps
}

/// Sets every session of a program (or the system sounds): a volume from 0 to 100, or mute.
fn each_volume(key: &str, set: impl Fn(&ISimpleAudioVolume)) {
    for (k, _, c) in sessions() {
        if k == key
            && let Ok(v) = c.cast::<ISimpleAudioVolume>()
        {
            set(&v);
        }
    }
}

pub fn set_app_volume(key: &str, pct: u32) {
    let level = pct.min(100) as f32 / 100.0;
    // SAFETY: plain setters; null event context.
    each_volume(key, |v| unsafe {
        let _ = v.SetMasterVolume(level, std::ptr::null());
        if level > 0.0 {
            let _ = v.SetMute(false, std::ptr::null());
        }
    });
}

pub fn set_app_mute(key: &str, muted: bool) {
    // SAFETY: a plain setter; null event context.
    each_volume(key, |v| unsafe {
        let _ = v.SetMute(muted, std::ptr::null());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_lose_the_adapter() {
        assert_eq!(short_name("LG TV (NVIDIA High Definition Audio)"), "LG TV");
        assert_eq!(short_name("Speakers (Realtek(R) Audio)"), "Speakers");
        assert_eq!(short_name("Headphones"), "Headphones");
    }

    /// Reads this PC's outputs and apps (nothing is changed): `cargo test -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn reads_this_pc() {
        // SAFETY: COM for this test thread.
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let m = Mixer::read();
        for o in &m.outputs {
            println!("output {:?} {}{}", o.kind, o.name, if m.default.as_deref() == Some(&o.id) { " (default)" } else { "" });
        }
        for a in &m.apps {
            println!("app {} {} muted {}", a.name, a.volume, a.muted);
        }
        assert!(!m.outputs.is_empty());
    }

    #[test]
    fn kinds_follow_the_form_factor() {
        assert_eq!(kind("LG TV (NVIDIA High Definition Audio)", Some(9)), Kind::Screen);
        assert_eq!(kind("Speakers (Realtek(R) Audio)", Some(1)), Kind::Speakers);
        assert_eq!(kind("Headphones (WH-1000XM4)", None), Kind::Headphones);
    }
}
