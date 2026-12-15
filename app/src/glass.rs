//! What makes a window glass, and the screens Glassbar draws on.
//!
//! The blur comes from the accent policy (`SetWindowCompositionAttribute`, what Windows' own
//! taskbar and Start use). It is not documented, but unlike the documented system backdrops it
//! keeps blurring while the window is inactive, which a taskbar always is. The corners come
//! from DWM's rounded-corner preference. The dock is the exception: it draws its own glass
//! from the wallpaper (`liquid.rs`).

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::core::*;

#[repr(C)]
struct AccentPolicy {
    state: u32,
    flags: u32,
    /// AABBGGRR.
    color: u32,
    animation: u32,
}

#[repr(C)]
struct CompositionData {
    attribute: u32,
    data: *mut core::ffi::c_void,
    size: usize,
}

type SetWca = unsafe extern "system" fn(HWND, *mut CompositionData) -> BOOL;

const WCA_ACCENT_POLICY: u32 = 19;
const ACCENT_ENABLE_ACRYLICBLURBEHIND: u32 = 4;

/// Blurs what is behind `hwnd` with a tint (`argb`, alpha first), and rounds its corners.
/// `small` asks for the smaller corner radius (menus, tooltips).
pub fn make_glass(hwnd: HWND, argb: u32, small: bool) {
    let (a, r, g, b) = (argb >> 24, (argb >> 16) & 255, (argb >> 8) & 255, argb & 255);
    let mut policy = AccentPolicy { state: ACCENT_ENABLE_ACRYLICBLURBEHIND, flags: 2, color: (a << 24) | (b << 16) | (g << 8) | r, animation: 0 };
    // SAFETY: user32's exported function, called with a struct laid out as it expects and
    // alive for the call; DWM attributes on our own window.
    unsafe {
        if let Ok(user32) = GetModuleHandleW(w!("user32.dll"))
            && let Some(f) = GetProcAddress(user32, s!("SetWindowCompositionAttribute"))
        {
            let set: SetWca = std::mem::transmute::<unsafe extern "system" fn() -> isize, SetWca>(f);
            let mut data = CompositionData { attribute: WCA_ACCENT_POLICY, data: (&mut policy as *mut AccentPolicy).cast(), size: std::mem::size_of::<AccentPolicy>() };
            let _ = set(hwnd, &mut data);
        }
        // DWM rounds the corners (smoothly: it is DWM that clips the blur), and draws no border:
        // the drawn rim is the edge.
        let corner = if small { DWMWCP_ROUNDSMALL } else { DWMWCP_ROUND };
        corners(hwnd, corner, 0xFFFF_FFFE);
    }
}

/// A window that draws everything itself, transparent parts included (the dock's liquid
/// glass): square, no border, no blur behind it.
pub fn plain(hwnd: HWND) {
    corners(hwnd, DWMWCP_DONOTROUND, 0xFFFF_FFFE);
}

fn corners(hwnd: HWND, corner: DWM_WINDOW_CORNER_PREFERENCE, border: u32) {
    // SAFETY: DWM attributes on our own window, from locals of the sizes given.
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, (&corner as *const DWM_WINDOW_CORNER_PREFERENCE).cast(), 4);
        let dark: BOOL = TRUE;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, (&dark as *const BOOL).cast(), 4);
        // DWMWA_COLOR_NONE: no border.
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, (&border as *const u32).cast(), 4);
    }
}

/// A screen: its whole area, the part not reserved by app bars, and its scale (1.0 at 96 dpi).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    pub handle: isize,
    pub area: RECT,
    pub work: RECT,
    pub scale: f32,
    pub primary: bool,
}

unsafe extern "system" fn add_screen(m: HMONITOR, _dc: HDC, _r: *mut RECT, data: LPARAM) -> BOOL {
    // SAFETY: `data` is the Vec passed by `screens`, alive for the enumeration.
    let list = unsafe { &mut *(data.0 as *mut Vec<Screen>) };
    if let Some(s) = screen_of(m) {
        list.push(s);
    }
    TRUE
}

fn screen_of(m: HMONITOR) -> Option<Screen> {
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    let (mut dx, mut dy) = (96u32, 96u32);
    // SAFETY: reads into local structs whose sizes they are given.
    unsafe {
        if !GetMonitorInfoW(m, &mut info).as_bool() {
            return None;
        }
        let _ = GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
    }
    Some(Screen { handle: m.0 as isize, area: info.rcMonitor, work: info.rcWork, scale: dx as f32 / 96.0, primary: info.dwFlags & 1 != 0 })
}

/// Every screen, the main one first.
pub fn screens() -> Vec<Screen> {
    let mut list: Vec<Screen> = Vec::new();
    // SAFETY: the callback writes into `list`, which outlives the call.
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(add_screen), LPARAM((&mut list as *mut Vec<Screen>) as isize));
    }
    list.sort_by_key(|s| !s.primary);
    list
}

/// The screen a window is on.
pub fn screen_of_window(hwnd: HWND) -> Option<Screen> {
    // SAFETY: a plain lookup.
    let m = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    screen_of(m)
}
