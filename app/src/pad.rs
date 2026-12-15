//! Controllers on the dock: the PS or Guide button brings the dock out with a focus ring, the
//! d-pad or left stick moves it, ✕ / A opens what it is on, ○ / B or the PS button again puts it
//! away (the launcher and pop-ups answer too: `App::pad_button`).
//!
//! Sofa, when it runs, owns the PS button (it is a couch home screen): while its window is there
//! nothing here reads a controller, and a DualSense is let go. Two threads:
//! - `pad`: polls XInput pads (Xbox and others; the Guide button through XInputGetStateEx,
//!   ordinal 100) 30 times a second while one is connected, and looks for one every 2 s.
//!   It turns presses into `WM_PAD` messages to the main window, with repeats while a direction
//!   is held.
//! - `dualsense`: reads a DualSense over HID (USB or Bluetooth) into `DS_DOWN`, which `pad`
//!   reads with the XInput buttons.
//!
//! QA runs start neither: their checks post `WM_PAD` themselves.

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering::SeqCst};
use std::time::{Duration, Instant};
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Devices::HumanInterfaceDevice::*;
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::{CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadFile};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::core::{PCSTR, PCWSTR, w};

/// A controller button was pressed (or a held direction repeats): wparam is one of the bits below.
pub const WM_PAD: u32 = 0x8000 + 32;

pub const GUIDE: u32 = 1;
pub const A: u32 = 2;
pub const B: u32 = 4;
pub const LEFT: u32 = 8;
pub const RIGHT: u32 = 16;
pub const UP: u32 = 32;
pub const DOWN: u32 = 64;
/// Menu / Options / Start: the launcher.
pub const MENU: u32 = 128;
const DIRECTIONS: u32 = LEFT | RIGHT | UP | DOWN;

static STOP: AtomicBool = AtomicBool::new(false);
/// The DualSense's buttons down now, and every button pressed since `pad` last looked (a tap
/// shorter than a poll is not lost).
static DS_DOWN: AtomicU32 = AtomicU32::new(0);
static DS_PRESSED: AtomicU32 = AtomicU32::new(0);
/// The DualSense handle being read (0: none), so quitting can cancel the read.
static DS_HANDLE: AtomicIsize = AtomicIsize::new(0);

pub fn start(main: isize) {
    let _ = std::thread::Builder::new().name("pad".into()).spawn(move || poll(main));
    let _ = std::thread::Builder::new().name("dualsense".into()).spawn(dualsense);
}

/// Quitting: both threads end (the DualSense read is cancelled).
pub fn stop() {
    STOP.store(true, SeqCst);
    let h = DS_HANDLE.load(SeqCst);
    if h != 0 {
        // SAFETY: cancels I/O on the handle the thread opened; harmless if it was just closed.
        unsafe {
            let _ = windows::Win32::System::IO::CancelIoEx(HANDLE(h as *mut _), None);
        }
    }
}

/// Sofa is running: it answers the PS button.
fn sofa_running() -> bool {
    // SAFETY: looks up a top-level window by class.
    unsafe { windows::Win32::UI::WindowsAndMessaging::FindWindowW(w!("SofaNative"), PCWSTR::null()) }.is_ok_and(|h| !h.is_invalid())
}

#[repr(C)]
#[derive(Default)]
struct XState {
    packet: u32,
    buttons: u16,
    left_trigger: u8,
    right_trigger: u8,
    lx: i16,
    ly: i16,
    rx: i16,
    ry: i16,
}

type GetState = unsafe extern "system" fn(u32, *mut XState) -> u32;

/// The XInput buttons of a pad as our bits.
fn x_bits(s: &XState) -> u32 {
    let b = s.buttons;
    let mut m = 0;
    let on = |bit: u16| b & bit != 0;
    let stick = 16384;
    if on(0x0400) {
        m |= GUIDE;
    }
    if on(0x1000) {
        m |= A;
    }
    if on(0x2000) {
        m |= B;
    }
    if on(0x0010) {
        m |= MENU;
    }
    if on(0x0004) || s.lx < -stick {
        m |= LEFT;
    }
    if on(0x0008) || s.lx > stick {
        m |= RIGHT;
    }
    if on(0x0001) || s.ly > stick {
        m |= UP;
    }
    if on(0x0002) || s.ly < -stick {
        m |= DOWN;
    }
    m
}

fn poll(main: isize) {
    // SAFETY: loading a system DLL and looking up XInputGetStateEx by its ordinal (100), which
    // reports the Guide button too, else XInputGetState.
    let get: Option<GetState> = unsafe {
        LoadLibraryW(w!("xinput1_4.dll")).ok().and_then(|m| {
            GetProcAddress(m, PCSTR(100 as *const u8))
                .or_else(|| GetProcAddress(m, windows::core::s!("XInputGetState")))
                .map(|f| std::mem::transmute::<unsafe extern "system" fn() -> isize, GetState>(f))
        })
    };
    let mut connected = [false; 4];
    let mut probe_at = Instant::now();
    let mut was = 0u32;
    let mut repeat_at: Option<Instant> = None;
    while !STOP.load(SeqCst) {
        if sofa_running() {
            was = 0;
            std::thread::sleep(Duration::from_secs(1));
            continue;
        }
        let mut now = 0u32;
        if let Some(get) = get {
            // Asking an empty slot is slow: those are looked at every 2 s.
            let probe = probe_at.elapsed() >= Duration::from_secs(2);
            if probe {
                probe_at = Instant::now();
            }
            for (i, c) in connected.iter_mut().enumerate() {
                if !*c && !probe {
                    continue;
                }
                let mut s = XState::default();
                // SAFETY: XInput writes the state into our struct, laid out as XINPUT_STATE.
                *c = unsafe { get(i as u32, &mut s) } == 0;
                if *c {
                    now |= x_bits(&s);
                }
            }
        }
        // Down now, and pressed since the last look (a DualSense tap between two looks).
        now |= DS_DOWN.load(SeqCst);
        let pressed = (now | DS_PRESSED.swap(0, SeqCst)) & !was;
        for bit in [GUIDE, A, B, LEFT, RIGHT, UP, DOWN, MENU] {
            if pressed & bit != 0 {
                crate::post(main, WM_PAD, bit as usize);
            }
        }
        // A direction held down repeats after 400 ms, every 120 ms.
        let held = now & was & DIRECTIONS;
        if pressed & DIRECTIONS != 0 {
            repeat_at = Some(Instant::now() + Duration::from_millis(400));
        } else if held != 0 && repeat_at.is_some_and(|t| Instant::now() >= t) {
            repeat_at = Some(Instant::now() + Duration::from_millis(120));
            for bit in [LEFT, RIGHT, UP, DOWN] {
                if held & bit != 0 {
                    crate::post(main, WM_PAD, bit as usize);
                }
            }
        }
        was = now;
        let idle = !connected.iter().any(|c| *c) && DS_HANDLE.load(SeqCst) == 0;
        std::thread::sleep(Duration::from_millis(if idle { 500 } else { 33 }));
    }
}

const SONY: u16 = 0x054c;
const MODELS: [u16; 2] = [0x0ce6, 0x0df2]; // DualSense, DualSense Edge

/// The first DualSense: its handle, whether it is on Bluetooth, and its input report length.
fn find_dualsense() -> Option<(HANDLE, bool, usize)> {
    // SAFETY: SetupAPI enumeration with buffers sized as the API reports; handles closed on
    // every path that does not return them.
    unsafe {
        let guid = HidD_GetHidGuid();
        let set = SetupDiGetClassDevsW(Some(&guid), PCWSTR::null(), None, DIGCF_PRESENT | DIGCF_DEVICEINTERFACE).ok()?;
        let mut found = None;
        let mut index = 0;
        loop {
            let mut iface = SP_DEVICE_INTERFACE_DATA { cbSize: std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32, ..Default::default() };
            if SetupDiEnumDeviceInterfaces(set, None, &guid, index, &mut iface).is_err() {
                break;
            }
            index += 1;
            let mut needed = 0u32;
            let _ = SetupDiGetDeviceInterfaceDetailW(set, &iface, None, 0, Some(&mut needed), None);
            if needed == 0 {
                continue;
            }
            let mut buf = vec![0u8; needed as usize];
            let detail = buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
            (*detail).cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            if SetupDiGetDeviceInterfaceDetailW(set, &iface, Some(detail), needed, None, None).is_err() {
                continue;
            }
            let path = PCWSTR((*detail).DevicePath.as_ptr());
            let Ok(h) = CreateFileW(path, (GENERIC_READ | GENERIC_WRITE).0, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None) else {
                continue;
            };
            let mut attrs = HIDD_ATTRIBUTES { Size: std::mem::size_of::<HIDD_ATTRIBUTES>() as u32, ..Default::default() };
            let ours = HidD_GetAttributes(h, &mut attrs) && attrs.VendorID == SONY && MODELS.contains(&attrs.ProductID);
            if !ours {
                let _ = CloseHandle(h);
                continue;
            }
            let mut pre = PHIDP_PREPARSED_DATA::default();
            let mut caps = HIDP_CAPS::default();
            let ok = HidD_GetPreparsedData(h, &mut pre) && HidP_GetCaps(pre, &mut caps).is_ok();
            if pre.0 != 0 {
                let _ = HidD_FreePreparsedData(pre);
            }
            if !ok || caps.UsagePage != 1 {
                let _ = CloseHandle(h);
                continue;
            }
            // Bluetooth exposes the long output report (0x31): 78 bytes.
            found = Some((h, caps.OutputReportByteLength >= 78, caps.InputReportByteLength as usize));
            break;
        }
        let _ = SetupDiDestroyDeviceInfoList(set);
        found
    }
}

/// The buttons of a DualSense input report as our bits (None: not a full report).
pub fn ds_bits(report: &[u8], bt: bool) -> Option<u32> {
    let base = match report.first()? {
        0x31 => 2,                                // Bluetooth, full mode
        0x01 if !bt && report.len() >= 64 => 1,   // USB
        _ => return None,                         // Bluetooth basic mode
    };
    let v = report.get(base..base + 10)?;
    let (b0, b2) = (v[7], v[9]);
    let hat = b0 & 0x0f;
    let (lx, ly) = (v[0], v[1]);
    let mut m = 0;
    if b2 & 0x01 != 0 {
        m |= GUIDE;
    }
    if b0 & 0x20 != 0 {
        m |= A; // cross
    }
    if b0 & 0x40 != 0 {
        m |= B; // circle
    }
    if v[8] & 0x20 != 0 {
        m |= MENU; // options
    }
    if (5..=7).contains(&hat) || lx < 64 {
        m |= LEFT;
    }
    if (1..=3).contains(&hat) || lx > 192 {
        m |= RIGHT;
    }
    if hat == 7 || hat == 0 || hat == 1 || ly < 64 {
        m |= UP;
    }
    if (3..=5).contains(&hat) || ly > 192 {
        m |= DOWN;
    }
    Some(m)
}

fn dualsense() {
    while !STOP.load(SeqCst) {
        let found = if sofa_running() { None } else { find_dualsense() };
        let Some((h, bt, len)) = found else {
            // Looks again every 3 s, and sees a quit within 0.1 s.
            for _ in 0..30 {
                if STOP.load(SeqCst) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            continue;
        };
        DS_HANDLE.store(h.0 as isize, SeqCst);
        if bt {
            // Reading the calibration report switches a Bluetooth DualSense to full reports.
            let mut feature = [0u8; 41];
            feature[0] = 0x05;
            // SAFETY: the buffer is the feature report's size.
            let _ = unsafe { HidD_GetFeature(h, feature.as_mut_ptr().cast(), feature.len() as u32) };
        }
        let mut buf = vec![0u8; len.max(78)];
        let mut checked = Instant::now();
        loop {
            let mut read = 0u32;
            // SAFETY: a blocking read into our buffer (cancelled by `stop`).
            let ok = unsafe { ReadFile(h, Some(&mut buf[..len.max(1)]), Some(&mut read), None) }.is_ok();
            if !ok || read == 0 || STOP.load(SeqCst) {
                break;
            }
            if let Some(m) = ds_bits(&buf[..read as usize], bt) {
                DS_DOWN.store(m, SeqCst);
                DS_PRESSED.fetch_or(m, SeqCst);
            }
            // Sofa started: it reads the controller from now on.
            if checked.elapsed() >= Duration::from_secs(1) {
                checked = Instant::now();
                if sofa_running() {
                    break;
                }
            }
        }
        DS_HANDLE.store(0, SeqCst);
        DS_DOWN.store(0, SeqCst);
        // SAFETY: closing the handle this loop opened.
        unsafe {
            let _ = CloseHandle(h);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dualsense_reports() {
        // USB report 0x01: sticks centred, hat 8 (none), cross down.
        let mut usb = vec![0u8; 64];
        usb[0] = 0x01;
        (usb[1], usb[2]) = (128, 128);
        usb[8] = 0x08 | 0x20;
        assert_eq!(ds_bits(&usb, false), Some(A));
        // PS button, d-pad left (hat 6).
        usb[8] = 0x06;
        usb[10] = 0x01;
        assert_eq!(ds_bits(&usb, false), Some(GUIDE | LEFT));
        // Bluetooth basic mode is skipped.
        assert_eq!(ds_bits(&[0x01, 0, 0], true), None);
    }

    #[test]
    fn xinput_buttons() {
        let s = XState { buttons: 0x0400 | 0x1000, lx: -20000, ..XState::default() };
        assert_eq!(x_bits(&s), GUIDE | A | LEFT);
    }
}
