//! What only the Linux build has: the program itself (`app`), its side of Wayland (`wl`, `keys`)
//! and of Plasma (`plasma`: the panel it hides, the Meta key), the pictures KWin takes for the
//! live glass (`shot`, `behind`), and what stands in for parts of Windows (desktop entries,
//! `/proc`, D-Bus, clocks, `pactl`). The other files here are named in `main.rs`: they give the
//! shared code the same functions as their Windows counterparts.

pub mod app;
pub mod behind;
pub mod bus;
pub mod clock;
pub mod desktop;
pub mod dbusmenu;
pub mod keys;
pub mod plasma;
pub mod proc;
pub mod scan;
pub mod shot;
pub mod sound;
pub mod standin;
pub mod text;
pub mod wake;
pub mod wl;
