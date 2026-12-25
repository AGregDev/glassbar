//! What a key means: the compositor sends key numbers and its keymap, and libxkbcommon (loaded
//! when the first keymap comes) turns them into the letters of this user's keyboard layout, dead
//! keys and the Compose key included.

use std::ffi::{CString, c_char};
use xkbcommon_dl as xkb;

/// A key pressed: its symbol, and the text it types (empty while a dead key waits for the next).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stroke {
    pub sym: u32,
    pub text: String,
}

pub struct Keys {
    lib: &'static xkb::XkbCommon,
    context: *mut xkb::xkb_context,
    keymap: *mut xkb::xkb_keymap,
    state: *mut xkb::xkb_state,
    compose: Option<Compose>,
}

struct Compose {
    lib: &'static xkb::XkbCommonCompose,
    table: *mut xkb::xkb_compose_table,
    state: *mut xkb::xkb_compose_state,
}

impl Keys {
    /// From the compositor's keymap (text, as `wl_keyboard.keymap` hands it over).
    pub fn new(keymap: &[u8]) -> Option<Keys> {
        let lib = xkb::xkbcommon_option()?;
        let text = CString::new(keymap.split(|b| *b == 0).next()?).ok()?;
        // SAFETY: calls into libxkbcommon with pointers it gave us or strings that end in a zero
        // byte; everything made here is let go in `drop`.
        unsafe {
            let context = (lib.xkb_context_new)(xkb::xkb_context_flags::XKB_CONTEXT_NO_FLAGS);
            if context.is_null() {
                return None;
            }
            let map = (lib.xkb_keymap_new_from_string)(context, text.as_ptr(), xkb::xkb_keymap_format::XKB_KEYMAP_FORMAT_TEXT_V1, xkb::xkb_keymap_compile_flags::XKB_KEYMAP_COMPILE_NO_FLAGS);
            if map.is_null() {
                (lib.xkb_context_unref)(context);
                return None;
            }
            let state = (lib.xkb_state_new)(map);
            if state.is_null() {
                (lib.xkb_keymap_unref)(map);
                (lib.xkb_context_unref)(context);
                return None;
            }
            Some(Keys { lib, context, keymap: map, state, compose: Compose::new(context) })
        }
    }

    pub fn modifiers(&mut self, depressed: u32, latched: u32, locked: u32, group: u32) {
        // SAFETY: our own state.
        unsafe {
            (self.lib.xkb_state_update_mask)(self.state, depressed, latched, locked, 0, 0, group);
        }
    }

    fn held(&self, name: &[u8]) -> bool {
        // SAFETY: our own state and a constant name that ends in a zero byte.
        unsafe { (self.lib.xkb_state_mod_name_is_active)(self.state, name.as_ptr().cast(), xkb::xkb_state_component::XKB_STATE_MODS_EFFECTIVE) > 0 }
    }

    pub fn shift(&self) -> bool {
        self.held(xkb::XKB_MOD_NAME_SHIFT)
    }

    pub fn ctrl(&self) -> bool {
        self.held(xkb::XKB_MOD_NAME_CTRL)
    }

    /// Alt or Meta held: the key is a shortcut, not text.
    pub fn alt_or_meta(&self) -> bool {
        self.held(xkb::XKB_MOD_NAME_ALT) || self.held(xkb::XKB_MOD_NAME_LOGO)
    }

    /// Whether a key (its Linux number) repeats while it is held.
    pub fn repeats(&self, key: u32) -> bool {
        // SAFETY: our own keymap.
        unsafe { (self.lib.xkb_keymap_key_repeats)(self.keymap, key + 8) == 1 }
    }

    /// A key (its Linux number) went down.
    pub fn press(&mut self, key: u32) -> Stroke {
        let code = key + 8;
        // SAFETY: our own state; the text goes into a local buffer of the size given.
        unsafe {
            let sym = (self.lib.xkb_state_key_get_one_sym)(self.state, code);
            if let Some(c) = self.compose.as_mut()
                && let Some(done) = c.feed(sym)
            {
                return done;
            }
            let text = text_of(|b, n| (self.lib.xkb_state_key_get_utf8)(self.state, code, b, n));
            Stroke { sym, text }
        }
    }
}

/// The text a libxkbcommon call writes into a buffer.
fn text_of(write: impl Fn(*mut c_char, usize) -> i32) -> String {
    let mut b = [0u8; 64];
    let n = write(b.as_mut_ptr().cast(), b.len());
    let n = usize::try_from(n).unwrap_or(0).min(b.len() - 1);
    String::from_utf8_lossy(&b[..n]).into_owned()
}

impl Compose {
    fn new(context: *mut xkb::xkb_context) -> Option<Compose> {
        let lib = xkb::xkbcommon_compose_option()?;
        let locale = ["LC_ALL", "LC_CTYPE", "LANG"].iter().filter_map(|k| std::env::var(k).ok()).find(|v| !v.is_empty()).unwrap_or_else(|| "C".into());
        let locale = CString::new(locale).ok()?;
        // SAFETY: a live context and a string that ends in a zero byte; both results are checked
        // and let go in `drop`.
        unsafe {
            let table = (lib.xkb_compose_table_new_from_locale)(context, locale.as_ptr(), xkb::xkb_compose_compile_flags::XKB_COMPOSE_COMPILE_NO_FLAGS);
            if table.is_null() {
                return None;
            }
            let state = (lib.xkb_compose_state_new)(table, xkb::xkb_compose_state_flags::XKB_COMPOSE_STATE_NO_FLAGS);
            if state.is_null() {
                (lib.xkb_compose_table_unref)(table);
                return None;
            }
            Some(Compose { lib, table, state })
        }
    }

    /// A symbol goes through the Compose sequences. `None`: it is not part of one.
    fn feed(&mut self, sym: u32) -> Option<Stroke> {
        use xkb::xkb_compose_status::*;
        // SAFETY: our own state; the text goes into a local buffer of the size given.
        unsafe {
            (self.lib.xkb_compose_state_feed)(self.state, sym);
            match (self.lib.xkb_compose_state_get_status)(self.state) {
                XKB_COMPOSE_NOTHING => None,
                XKB_COMPOSE_COMPOSING => Some(Stroke { sym: 0, text: String::new() }),
                XKB_COMPOSE_COMPOSED => {
                    let text = text_of(|b, n| (self.lib.xkb_compose_state_get_utf8)(self.state, b, n));
                    (self.lib.xkb_compose_state_reset)(self.state);
                    Some(Stroke { sym: 0, text })
                }
                XKB_COMPOSE_CANCELLED => {
                    (self.lib.xkb_compose_state_reset)(self.state);
                    Some(Stroke { sym: 0, text: String::new() })
                }
            }
        }
    }
}

impl Drop for Compose {
    fn drop(&mut self) {
        // SAFETY: lets go of what `new` made, once.
        unsafe {
            (self.lib.xkb_compose_state_unref)(self.state);
            (self.lib.xkb_compose_table_unref)(self.table);
        }
    }
}

impl Drop for Keys {
    fn drop(&mut self) {
        self.compose = None;
        // SAFETY: lets go of what `new` made, once.
        unsafe {
            (self.lib.xkb_state_unref)(self.state);
            (self.lib.xkb_keymap_unref)(self.keymap);
            (self.lib.xkb_context_unref)(self.context);
        }
    }
}

/// The launcher's keys by their Windows number (`App::launcher_key` is shared): Esc, Enter, up,
/// down, Tab, Backspace, and the letter V (to paste).
pub fn virtual_key(sym: u32) -> Option<u16> {
    use xkb::keysyms as k;
    Some(match sym {
        k::Escape => 0x1B,
        k::Return | k::KP_Enter => 0x0D,
        k::Up | k::KP_Up => 0x26,
        k::Down | k::KP_Down => 0x28,
        k::Tab | k::ISO_Left_Tab => 0x09,
        k::BackSpace => 0x08,
        k::v | k::V => 0x56,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_keys_have_their_windows_numbers() {
        assert_eq!(virtual_key(0xff1b), Some(0x1B));
        assert_eq!(virtual_key(0xff0d), Some(0x0D));
        assert_eq!(virtual_key(0xff8d), Some(0x0D));
        assert_eq!(virtual_key(0xff52), Some(0x26));
        assert_eq!(virtual_key(0x61), None);
    }

    #[test]
    fn a_letter_key_types_its_letter() {
        // The keymap of a plain US keyboard, made by the library itself (where it is installed).
        let Some(lib) = xkb::xkbcommon_option() else { return };
        // SAFETY: calls into libxkbcommon with pointers it gave us; the text is copied.
        let map = unsafe {
            let c = (lib.xkb_context_new)(xkb::xkb_context_flags::XKB_CONTEXT_NO_FLAGS);
            let m = (lib.xkb_keymap_new_from_names)(c, std::ptr::null(), xkb::xkb_keymap_compile_flags::XKB_KEYMAP_COMPILE_NO_FLAGS);
            if m.is_null() {
                return;
            }
            let s = (lib.xkb_keymap_get_as_string)(m, xkb::xkb_keymap_format::XKB_KEYMAP_FORMAT_TEXT_V1);
            std::ffi::CStr::from_ptr(s).to_bytes().to_vec()
        };
        let mut keys = Keys::new(&map).expect("a keymap");
        // KEY_A is 30, KEY_LEFTSHIFT's modifier is bit 0.
        assert_eq!(keys.press(30).text, "a");
        keys.modifiers(1, 0, 0, 0);
        assert!(keys.shift());
        assert_eq!(keys.press(30).text, "A");
    }
}
