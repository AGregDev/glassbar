//! Windows' own Start menu, caught when it opens anyway. The keyboard hook (`winkey`) keeps it
//! shut, but Windows does not call the hook for keys going to a program run as administrator,
//! drops it without a word when the PC is too busy to answer in time, and Start can be opened
//! without the keyboard. Windows says when Start is shown (`IAppVisibility`): Glassbar then opens
//! its launcher, closes Start, and sets the hook again. Only events: nothing is polled.
//! Windows' search (Win+S) and the Win+X menu are not Start, and are left alone.

use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::*;
use windows::core::*;

/// Posted to the UI: Windows' Start menu is on screen.
pub const WM_START_SHOWN: u32 = 0x8000 + 42;

#[implement(IAppVisibilityEvents)]
struct Events {
    target: isize,
}

impl IAppVisibilityEvents_Impl for Events_Impl {
    fn AppVisibilityOnMonitorChanged(&self, _: HMONITOR, _: MONITOR_APP_VISIBILITY, _: MONITOR_APP_VISIBILITY) -> Result<()> {
        Ok(())
    }
    fn LauncherVisibilityChange(&self, visible: BOOL) -> Result<()> {
        // Only posts: the call comes from inside the UI thread's message loop.
        if visible.as_bool() {
            crate::post(self.target, WM_START_SHOWN, 0);
        }
        Ok(())
    }
}

/// Watching Start; ends when dropped.
pub struct Watch {
    from: IAppVisibility,
    cookie: u32,
}

impl Watch {
    /// Posts `WM_START_SHOWN` to `target` whenever Start opens, and now if it is open already
    /// (the Windows key pressed before Glassbar was up).
    pub fn new(target: isize) -> Result<Watch> {
        let events: IAppVisibilityEvents = Events { target }.into();
        // SAFETY: a system COM object, used on the thread that created it.
        unsafe {
            let from: IAppVisibility = CoCreateInstance(&AppVisibility, None, CLSCTX_INPROC_SERVER)?;
            let cookie = from.Advise(&events)?;
            if from.IsLauncherVisible().is_ok_and(|v| v.as_bool()) {
                crate::post(target, WM_START_SHOWN, 0);
            }
            Ok(Watch { from, cookie })
        }
    }

    /// Whether Start is on screen now.
    pub fn shown(&self) -> bool {
        // SAFETY: a plain query.
        unsafe { self.from.IsLauncherVisible() }.is_ok_and(|v| v.as_bool())
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        // SAFETY: ends the registration `new` made.
        unsafe {
            let _ = self.from.Unadvise(self.cookie);
        }
    }
}
