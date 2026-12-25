//! `%APPDATA%\glassbar\glassbar.json` (on Linux `~/.config/glassbar/glassbar.json`): settings,
//! the pinned apps and the apps opened from the launcher. Unknown keys are kept as they are.

use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

pub struct Store {
    file: PathBuf,
    pub data: Map<String, Value>,
    dirty: bool,
}

fn defaults() -> Map<String, Value> {
    let v = json!({
        "settings": {
            "autoHide": true,
            "allDisplays": true,
            "overFullScreen": false,
            "launchAtLogin": true,
            "webSearch": "https://www.bing.com/search?q=%s"
        },
        "pins": [],
        "recent": []
    });
    match v {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

impl Store {
    pub fn open(dir: &Path) -> Store {
        let file = dir.join("glassbar.json");
        let mut data = defaults();
        let text = std::fs::read_to_string(&file).ok();
        // Editors may add a byte order mark; Glassbar writes plain UTF-8.
        let parsed = text.as_deref().and_then(|t| serde_json::from_str::<Value>(t.trim_start_matches('\u{feff}')).ok());
        if text.as_deref().is_some_and(|t| !t.trim().is_empty()) && parsed.is_none() {
            // Unreadable: keep a copy before Glassbar writes its defaults over it.
            let _ = std::fs::copy(&file, dir.join("glassbar.json.unreadable"));
        }
        if let Some(Value::Object(saved)) = parsed {
            for (k, v) in saved {
                if k == "settings" {
                    if let (Some(Value::Object(base)), Value::Object(s)) = (data.get_mut("settings"), v) {
                        base.extend(s);
                    }
                } else {
                    data.insert(k, v);
                }
            }
        }
        Store { file, data, dirty: false }
    }

    pub fn setting(&self, key: &str) -> Option<&Value> {
        self.data.get("settings")?.get(key)
    }
    pub fn flag(&self, key: &str) -> bool {
        self.setting(key).and_then(Value::as_bool).unwrap_or(false)
    }
    pub fn text(&self, key: &str) -> &str {
        self.setting(key).and_then(Value::as_str).unwrap_or("")
    }
    pub fn set(&mut self, key: &str, value: Value) {
        if let Some(Value::Object(s)) = self.data.get_mut("settings") {
            s.insert(key.into(), value);
            self.dirty = true;
        }
    }
    /// A top-level list (`pins`, `recent`).
    pub fn list(&self, key: &str) -> Vec<Value> {
        self.data.get(key).and_then(Value::as_array).cloned().unwrap_or_default()
    }
    pub fn set_list(&mut self, key: &str, list: Vec<Value>) {
        self.data.insert(key.into(), Value::Array(list));
        self.dirty = true;
    }
    pub fn has(&self, key: &str) -> bool {
        self.data.contains_key(key)
    }
    pub fn top_flag(&self, key: &str) -> bool {
        self.data.get(key).and_then(Value::as_bool).unwrap_or(false)
    }
    pub fn set_top(&mut self, key: &str, value: Value) {
        self.data.insert(key.into(), value);
        self.dirty = true;
    }

    /// Writes the file if anything changed (atomically, through a temp file).
    pub fn flush(&mut self) {
        if !self.dirty {
            return;
        }
        if let Some(dir) = self.file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = self.file.with_extension("json.tmp");
        if let Ok(text) = serde_json::to_string_pretty(&Value::Object(self.data.clone()))
            && std::fs::write(&tmp, text).is_ok()
            && std::fs::rename(&tmp, &self.file).is_ok()
        {
            self.dirty = false;
        }
    }
}

/// `%APPDATA%\glassbar`, or on Linux `~/.config/glassbar`.
pub fn data_dir() -> PathBuf {
    #[cfg(windows)]
    let dir = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(target_os = "linux")]
    let dir = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
    dir.unwrap_or_default().join("glassbar")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_settings_join_the_defaults_and_unknown_keys_stay() {
        let dir = std::env::temp_dir().join(format!("glassbar-store-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("glassbar.json"), "\u{feff}{\"settings\":{\"autoHide\":true},\"later\":5}").unwrap();
        let mut s = Store::open(&dir);
        assert!(s.flag("autoHide"));
        assert!(s.flag("allDisplays"), "a default the file did not name");
        s.set("allDisplays", Value::Bool(false));
        s.flush();
        let again = Store::open(&dir);
        assert!(!again.flag("allDisplays"));
        assert_eq!(again.data.get("later"), Some(&json!(5)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unreadable_file_is_kept_aside() {
        let dir = std::env::temp_dir().join(format!("glassbar-store-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("glassbar.json"), "{ not json").unwrap();
        let s = Store::open(&dir);
        assert!(s.flag("autoHide"), "the defaults, as for a first start");
        assert!(dir.join("glassbar.json.unreadable").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
