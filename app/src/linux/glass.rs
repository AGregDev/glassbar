//! The screens Glassbar draws on. (The blur behind the launcher and the pop-ups is KWin's own,
//! asked for in `linux/wl.rs`; the dock draws its own glass, see `liquid.rs`.)

use crate::os::RECT;

/// A screen: its whole area, the part not reserved by docks and panels, and its scale (1.0 at
/// 96 dpi).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    pub handle: isize,
    pub area: RECT,
    pub work: RECT,
    pub scale: f32,
    pub primary: bool,
}

/// Every screen, the main one first.
pub fn screens() -> Vec<Screen> {
    crate::linux::wl::screens()
}
