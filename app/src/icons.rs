//! Line icons, read from `assets/icons.js` (Lucide shapes) at build time.

use std::collections::HashMap;
use std::sync::LazyLock;

const ICONS_JS: &str = include_str!("../assets/icons.js");

/// `name: '<svg markup>',` lines of a JS object literal.
fn entries(js: &'static str) -> HashMap<&'static str, &'static str> {
    let mut out = HashMap::new();
    for line in js.lines() {
        let t = line.trim();
        let Some((name, rest)) = t.split_once(": '") else { continue };
        if !name.chars().all(|c| c.is_ascii_alphanumeric()) {
            continue;
        }
        let Some(value) = rest.strip_suffix("',").or_else(|| rest.strip_suffix('\'')) else { continue };
        out.insert(name, value);
    }
    out
}

static ICONS: LazyLock<HashMap<&'static str, &'static str>> = LazyLock::new(|| entries(ICONS_JS));

/// A Lucide icon's name and SVG elements (stroked).
pub fn icon(name: &str) -> Option<(&'static str, &'static str)> {
    ICONS.get_key_value(name).map(|(k, v)| (*k, *v))
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_icon_the_ui_draws_is_there() {
        for name in crate::view::ICONS_USED {
            assert!(super::icon(name).is_some(), "{name}");
        }
    }
}
