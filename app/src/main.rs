//! Glassbar: a fast glass dock that replaces the Windows taskbar, or Plasma's panel on Linux.
//!
//! One executable, several modes: the dock itself; `Glassbar-Setup-*.exe` (any name with
//! "setup") installs; `--uninstall`, `--restore` (gives the system's taskbar back), `--guard <pid>`
//! (gives it back if the dock ends without doing so, or starts it again after a crash),
//! `--signin` (a start at sign-in: ends quietly if the dock is already up), `--scan <cache>`
//! (the Start menu, in a child process), and for QA runs `--qa` and `--standin <name>` (a made-up program window).
//!
//! The program is `winapp.rs` on Windows and `linux/app.rs` on Linux; this file holds the list of
//! modules, the clock and the log. A module with a `path = "linux/…"` is written once for each
//! system, with the same functions; every other module is shared.

#![windows_subsystem = "windows"]

#[cfg_attr(target_os = "linux", path = "linux/apps.rs")]
mod apps;
#[cfg_attr(target_os = "linux", path = "linux/controls.rs")]
mod controls;
mod draw;
mod frame;
#[cfg_attr(target_os = "linux", path = "linux/gfx.rs")]
mod gfx;
#[cfg_attr(target_os = "linux", path = "linux/glass.rs")]
mod glass;
mod icons;
mod input;
#[cfg_attr(target_os = "linux", path = "linux/install.rs")]
mod install;
#[cfg(target_os = "linux")]
mod linux;
mod liquid;
#[cfg_attr(target_os = "linux", path = "linux/media.rs")]
mod media;
#[cfg_attr(target_os = "linux", path = "linux/mixer.rs")]
mod mixer;
#[cfg_attr(target_os = "linux", path = "linux/os.rs")]
mod os;
#[cfg_attr(target_os = "linux", path = "linux/pad.rs")]
mod pad;
mod panels;
mod pins;
#[cfg_attr(target_os = "linux", path = "linux/places.rs")]
mod places;
#[cfg_attr(target_os = "linux", path = "linux/platform.rs")]
mod platform;
mod search;
#[cfg(windows)]
mod startmenu;
#[cfg(windows)]
mod startwatch;
#[cfg_attr(target_os = "linux", path = "linux/status.rs")]
mod status;
mod store;
#[cfg(windows)]
mod taskbar;
#[cfg_attr(target_os = "linux", path = "linux/tasks.rs")]
mod tasks;
#[cfg_attr(target_os = "linux", path = "linux/tray.rs")]
mod tray;
mod ui;
mod view;
#[cfg_attr(target_os = "linux", path = "linux/wallpaper.rs")]
mod wallpaper;
#[cfg(windows)]
mod winapp;
#[cfg(windows)]
mod winkey;

#[cfg(target_os = "linux")]
use linux::app as program;
#[cfg(windows)]
use winapp as program;

// What the shared modules ask of the program: its timers, and work it does between events.
pub use program::{WM_SCREENS, autohide_soon, post, refresh_scan, reserve, start_anim_timer, start_behind_timer, start_hover_timer, start_leave_timer, start_panel_timer, start_slide_timer, stop_hover_timer, trim_soon, watch_edge, watch_status};

use std::io::Write;
use std::sync::{Mutex, OnceLock};

const VERSION: &str = env!("CARGO_PKG_VERSION");

static QA: OnceLock<bool> = OnceLock::new();
static LOG: Mutex<Option<std::fs::File>> = Mutex::new(None);
static START: OnceLock<std::time::Instant> = OnceLock::new();

pub fn qa() -> bool {
    QA.get().copied().unwrap_or(false)
}

/// Milliseconds since Glassbar started.
pub fn now() -> f64 {
    START.get_or_init(std::time::Instant::now).elapsed().as_secs_f64() * 1000.0
}

/// A diagnostic log, only with `--log` (`%TEMP%\glassbar.log`, on Linux
/// `~/.cache/glassbar/glassbar.log`) or in a QA run.
pub fn log(line: &str) {
    if let Ok(mut g) = LOG.lock()
        && let Some(f) = g.as_mut()
    {
        let _ = writeln!(f, "{:>9.0} {line}", now());
    }
}

fn main() -> std::process::ExitCode {
    program::main()
}
