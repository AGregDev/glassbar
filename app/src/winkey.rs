//! The Windows key. A low-level keyboard hook on its own thread watches it:
//!
//! - Win pressed and let go on its own opens Glassbar's launcher. Just before the key-up
//!   passes, the hook sends an unassigned key (0xE8), so Windows sees "Win + something" and
//!   keeps the Start menu shut (the way AutoHotkey masks it).
//! - Win + a number (1 to 9, 0) starts or switches to that dock button, as on the taskbar.
//!   The number never reaches Windows (its hidden taskbar's pins are not Glassbar's).
//! - Ctrl+Esc and Win+S open the launcher too, in place of Windows' Start and search. Win+S with
//!   Shift, Ctrl or Alt is not that: Win+Shift+S stays Windows' screenshot.
//! - Every other Win combination (Win+E, Win+R, Win+D, Win+Shift+S, Win+Tab, Win+arrows, ...)
//!   passes through untouched.
//!
//! The hook only posts messages to the UI thread: it must answer Windows within a few hundred
//! milliseconds, whatever the UI is doing. Input Glassbar sends itself (`GLASSBAR_MARK`) passes
//! untouched. Windows does not call the hook for keys going to a program run as administrator;
//! there the Start menu opens, and `startwatch` puts the launcher in its place.

use crate::platform::GLASSBAR_MARK;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_HIGHEST};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Posted to the UI: the Windows key alone (or Ctrl+Esc).
pub const WM_WINKEY: u32 = 0x8000 + 40;
/// Posted to the UI: Win + a number; wparam 1 to 10.
pub const WM_WINNUM: u32 = 0x8000 + 41;

static TARGET: AtomicIsize = AtomicIsize::new(0);
static THREAD: AtomicU32 = AtomicU32::new(0);
static WIN_DOWN: AtomicBool = AtomicBool::new(false);
/// A key that reached Windows was pressed while Win was down (a Windows shortcut).
static OTHER: AtomicBool = AtomicBool::new(false);
/// A Win + number the dock took was pressed while Win was down.
static TAKEN: AtomicBool = AtomicBool::new(false);

/// Posted to the hook's thread: set the hook again.
const REARM: u32 = 0x8000 + 1;

/// The S of a Win+S the launcher took is still down.
static S_TAKEN: AtomicBool = AtomicBool::new(false);

const S: u16 = 0x53;
const MASK_KEY: u16 = 0xE8;

/// What the hook does with a key event, kept apart from the hook so it can be tested.
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    /// Pass it, after masking the Start menu (and maybe opening the launcher).
    MaskThenPass { launcher: bool },
    /// Keep it from Windows; the dock acts on it.
    Take(u32),
}

/// The hook's decision for a key going down or up, given whether Ctrl, and
/// Shift or Alt, are held.
pub fn decide(vk: u16, down: bool, ctrl: bool, shift_alt: bool) -> Verdict {
    if vk == S && !down && S_TAKEN.swap(false, Ordering::SeqCst) {
        return Verdict::Take(0);
    }
    let win = vk == VK_LWIN.0 || vk == VK_RWIN.0;
    if win {
        if down {
            if !WIN_DOWN.swap(true, Ordering::SeqCst) {
                OTHER.store(false, Ordering::SeqCst);
                TAKEN.store(false, Ordering::SeqCst);
            }
            return Verdict::Pass;
        }
        if !WIN_DOWN.swap(false, Ordering::SeqCst) {
            return Verdict::Pass;
        }
        if OTHER.load(Ordering::SeqCst) {
            return Verdict::Pass;
        }
        return Verdict::MaskThenPass { launcher: !TAKEN.load(Ordering::SeqCst) };
    }
    if WIN_DOWN.load(Ordering::SeqCst) {
        let number = match vk {
            0x31..=0x39 => Some(u32::from(vk - 0x30)),
            0x30 => Some(10),
            _ => None,
        };
        if let Some(n) = number {
            if down {
                TAKEN.store(true, Ordering::SeqCst);
                return Verdict::Take(n);
            }
            return Verdict::Take(0);
        }
        if vk == S && down && !ctrl && !shift_alt {
            TAKEN.store(true, Ordering::SeqCst);
            // Once, however long it is held.
            return Verdict::Take(if S_TAKEN.swap(true, Ordering::SeqCst) { 0 } else { 100 });
        }
        if down && !matches!(vk, 0x10 | 0x11 | 0x12 | 0xA0..=0xA5) {
            OTHER.store(true, Ordering::SeqCst);
        }
        return Verdict::Pass;
    }
    if vk == VK_ESCAPE.0 && ctrl {
        return if down { Verdict::Take(100) } else { Verdict::Take(0) };
    }
    Verdict::Pass
}

fn post(msg: u32, w: usize) {
    crate::post(TARGET.load(Ordering::SeqCst), msg, w);
}

fn mask() {
    let key = |up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(MASK_KEY), wScan: 0, dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, time: 0, dwExtraInfo: GLASSBAR_MARK } },
    };
    // SAFETY: the array lives on the stack for the call.
    unsafe {
        SendInput(&[key(false), key(true)], std::mem::size_of::<INPUT>() as i32);
    }
}

unsafe extern "system" fn hook(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && l.0 != 0 {
        // SAFETY: for HC_ACTION, lParam points at the event's KBDLLHOOKSTRUCT.
        let k = unsafe { &*(l.0 as *const KBDLLHOOKSTRUCT) };
        if k.dwExtraInfo != GLASSBAR_MARK {
            let down = matches!(w.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            // SAFETY: a plain read of the key state.
            let held = |v: VIRTUAL_KEY| unsafe { GetAsyncKeyState(v.0 as i32) } < 0;
            match decide(k.vkCode as u16, down, held(VK_CONTROL), held(VK_SHIFT) || held(VK_MENU)) {
                Verdict::Pass => {}
                Verdict::MaskThenPass { launcher } => {
                    mask();
                    if launcher {
                        post(WM_WINKEY, 0);
                    }
                }
                Verdict::Take(0) => return LRESULT(1),
                Verdict::Take(100) => {
                    post(WM_WINKEY, 0);
                    return LRESULT(1);
                }
                Verdict::Take(n) => {
                    post(WM_WINNUM, n as usize);
                    return LRESULT(1);
                }
            }
        }
    }
    // SAFETY: hands the event to the next hook, as every hook must.
    unsafe { CallNextHookEx(None, code, w, l) }
}

/// Starts the hook's thread; it posts to `target`.
pub fn start(target: isize) -> Option<std::thread::JoinHandle<()>> {
    TARGET.store(target, Ordering::SeqCst);
    std::thread::Builder::new()
        .name("winkey".into())
        .spawn(|| {
            // SAFETY: the hook lives on this thread, which pumps messages until told to quit,
            // then removes it.
            unsafe {
                THREAD.store(GetCurrentThreadId(), Ordering::SeqCst);
                let module = GetModuleHandleW(None).ok().map(|m| HINSTANCE(m.0));
                // Windows drops a hook that answers late, so its thread goes ahead of others.
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
                let Ok(mut h) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), module, 0) else {
                    crate::log("winkey: the keyboard hook could not be set");
                    return;
                };
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    if msg.message == REARM {
                        let _ = UnhookWindowsHookEx(h);
                        WIN_DOWN.store(false, Ordering::SeqCst);
                        match SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), module, 0) {
                            Ok(again) => h = again,
                            Err(_) => crate::log("winkey: the keyboard hook could not be set again"),
                        }
                        continue;
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                let _ = UnhookWindowsHookEx(h);
            }
        })
        .ok()
}

/// Sets the hook again: Windows removes one that answered too late without saying so.
pub fn rearm() {
    let id = THREAD.load(Ordering::SeqCst);
    if id != 0 {
        // SAFETY: posting to the hook's own thread.
        unsafe {
            let _ = PostThreadMessageW(id, REARM, WPARAM(0), LPARAM(0));
        }
    }
}

/// Ends the hook's thread.
pub fn stop() {
    let id = THREAD.load(Ordering::SeqCst);
    if id != 0 {
        // SAFETY: posting to the hook's own thread.
        unsafe {
            let _ = PostThreadMessageW(id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIN: u16 = 0x5B;
    const E: u16 = 0x45;
    const SHIFT: u16 = 0xA0;

    // The verdicts share the hook's state: one test walks every case in turn.
    #[test]
    fn the_windows_key_alone_opens_the_launcher_and_combinations_pass() {
        // Win alone: the launcher, with the Start menu masked.
        assert_eq!(decide(WIN, true, false, false), Verdict::Pass);
        assert_eq!(decide(WIN, true, false, false), Verdict::Pass, "the key repeating while held");
        assert_eq!(decide(WIN, false, false, false), Verdict::MaskThenPass { launcher: true });
        // Win+E: Windows' own shortcut, nothing masked.
        decide(WIN, true, false, false);
        assert_eq!(decide(E, true, false, false), Verdict::Pass);
        assert_eq!(decide(E, false, false, false), Verdict::Pass);
        assert_eq!(decide(WIN, false, false, false), Verdict::Pass);
        // Win+Shift alone (a modifier) still counts as Win alone.
        decide(WIN, true, false, false);
        decide(SHIFT, true, false, false);
        decide(SHIFT, false, false, false);
        assert_eq!(decide(WIN, false, false, false), Verdict::MaskThenPass { launcher: true });
        // Win+3: the dock's third button; Windows never sees the 3, and Start stays shut
        // without the launcher opening.
        decide(WIN, true, false, false);
        assert_eq!(decide(0x33, true, false, false), Verdict::Take(3));
        assert_eq!(decide(0x33, false, false, false), Verdict::Take(0));
        assert_eq!(decide(0x30, true, false, false), Verdict::Take(10));
        assert_eq!(decide(WIN, false, false, false), Verdict::MaskThenPass { launcher: false });
        // Numbers without Win, and a stray Win key-up.
        assert_eq!(decide(0x33, true, false, false), Verdict::Pass);
        assert_eq!(decide(WIN, false, false, false), Verdict::Pass);
        // Win+S opens the launcher once while held, and Windows never sees the S.
        decide(WIN, true, false, false);
        assert_eq!(decide(S, true, false, false), Verdict::Take(100));
        assert_eq!(decide(S, true, false, false), Verdict::Take(0), "the key repeating");
        assert_eq!(decide(S, false, false, false), Verdict::Take(0));
        assert_eq!(decide(WIN, false, false, false), Verdict::MaskThenPass { launcher: false });
        // Win+Shift+S is Windows' screenshot; S alone is a letter.
        decide(WIN, true, false, false);
        assert_eq!(decide(S, true, false, true), Verdict::Pass);
        assert_eq!(decide(S, false, false, true), Verdict::Pass);
        assert_eq!(decide(WIN, false, false, false), Verdict::Pass);
        assert_eq!(decide(S, true, false, false), Verdict::Pass);
        assert_eq!(decide(S, false, false, false), Verdict::Pass);
        // Ctrl+Esc opens the launcher; Esc alone passes.
        assert_eq!(decide(0x1B, true, true, false), Verdict::Take(100));
        assert_eq!(decide(0x1B, false, true, false), Verdict::Take(0));
        assert_eq!(decide(0x1B, true, false, false), Verdict::Pass);
    }
}
