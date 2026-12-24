//! The apps the launcher lists, from the desktop entries, with their icons from the icon theme,
//! written to `cache/startmenu.json` in the Windows scan's shape. Entries menus leave out are
//! written too, marked: a window may still be one of theirs. Runs only in the `--scan` child,
//! so reading the icon theme never stays in Glassbar's memory.

use super::desktop;
use serde_json::{Value, json};
use std::path::Path;

/// A stable short name for a cache file.
pub fn hash(s: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// Lists the desktop entries into `cache/startmenu.json`. Returns how many the launcher shows.
pub fn scan(cache: &Path) -> usize {
    let icons = cache.join("icons");
    let mut list = Vec::new();
    let mut shown = 0;
    for e in desktop::all() {
        // Glassbar itself has no place on its own dock.
        if e.id == "glassbar" {
            continue;
        }
        let icon = desktop::find_icon(&e.icon).and_then(|found| {
            // (A theme that changed its icon has another path or another date.)
            let date = found.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
            let png = icons.join(format!("app2-{}.png", hash(&format!("{}:{date}", found.display()))));
            (png.exists() || desktop::save_icon(&found, &png)).then(|| png.to_string_lossy().into_owned())
        });
        shown += usize::from(!e.hidden);
        list.push(json!({
            "name": e.name, "appId": e.id, "icon": icon, "exe": desktop::program_file(&e).map(|p| p.to_string_lossy().into_owned()),
            "class": e.wm_class, "program": e.program(), "hidden": e.hidden, "game": steam_game(&e.exec),
        }));
    }
    if !list.is_empty() {
        let tmp = cache.join("startmenu.json.tmp");
        if std::fs::write(&tmp, Value::Array(list).to_string()).is_ok() {
            let _ = std::fs::rename(&tmp, cache.join("startmenu.json"));
        }
    }
    shown
}

/// The Steam game an entry starts (Steam's own shortcuts run `steam steam://rungameid/620`).
fn steam_game(exec: &str) -> Option<String> {
    let rest = exec.split("steam://rungameid/").nth(1)?;
    let id: String = rest.chars().take_while(char::is_ascii_digit).collect();
    (!id.is_empty()).then_some(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_shortcuts_name_their_game() {
        assert_eq!(steam_game("steam steam://rungameid/620").as_deref(), Some("620"));
        assert_eq!(steam_game("firefox %u"), None);
        assert_ne!(hash("a"), hash("b"));
    }
}
