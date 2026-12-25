//! What an app is to the dock on either system: an entry of the launcher's list, a pin, and what
//! starts it. How windows find their app, starting and icons are each system's own (`apps.rs`).

use serde_json::{Value, json};
use std::path::PathBuf;

/// An app the launcher lists (a Start menu entry; on Linux a desktop entry).
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    /// What `shell:AppsFolder\<appId>` opens; on Linux the desktop entry's ID.
    pub app_id: String,
    pub icon: Option<PathBuf>,
    /// The program it starts (on Windows in lower case).
    pub exe: Option<String>,
}

/// A pinned app. Started through its shortcut when it has one, else its app ID, else its
/// program.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Pin {
    pub name: String,
    pub app_id: Option<String>,
    pub exe: Option<String>,
    pub link: Option<String>,
}

impl Pin {
    pub fn from_json(v: &Value) -> Option<Pin> {
        let s = |k: &str| v.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned);
        let pin = Pin { name: s("name")?, app_id: s("appId"), exe: s("exe").map(|e| crate::apps::plain_path(&e)), link: s("link") };
        (pin.app_id.is_some() || pin.exe.is_some() || pin.link.is_some()).then_some(pin)
    }
    pub fn to_json(&self) -> Value {
        let mut v = json!({ "name": self.name });
        if let Some(a) = &self.app_id {
            v["appId"] = Value::from(a.as_str());
        }
        if let Some(e) = &self.exe {
            v["exe"] = Value::from(e.as_str());
        }
        if let Some(l) = &self.link {
            v["link"] = Value::from(l.as_str());
        }
        v
    }
    pub fn from_entry(e: &Entry) -> Pin {
        Pin { name: e.name.clone(), app_id: Some(e.app_id.clone()), exe: e.exe.clone(), link: None }
    }
}

/// What starts an app.
#[derive(Clone, Debug, PartialEq)]
pub enum Launch {
    /// A file, folder, shortcut or URI, opened as Explorer would.
    Open(String),
    /// An app of the launcher's list: `shell:AppsFolder\<id>`, or a desktop entry.
    AppId(String),
}

impl Launch {
    pub fn of_pin(p: &Pin) -> Option<Launch> {
        if let Some(l) = &p.link {
            return Some(Launch::Open(l.clone()));
        }
        if let Some(a) = &p.app_id {
            return Some(Launch::AppId(a.clone()));
        }
        p.exe.clone().map(Launch::Open)
    }
    pub fn describe(&self) -> String {
        match self {
            Launch::Open(t) => t.clone(),
            Launch::AppId(id) => crate::apps::describe_id(id),
        }
    }
}

/// Drops pins that would show twice (the same app ID, or the same program when neither names
/// an app ID: Windows keeps "File Explorer" and "File Explorer (2)"), and pins of programs that
/// are gone (a shortcut left behind by an uninstalled browser). `exists` checks a program path.
pub fn tidy_pins(pins: Vec<Pin>, exists: impl Fn(&str) -> bool) -> Vec<Pin> {
    let mut out: Vec<Pin> = Vec::new();
    for p in pins {
        if p.exe.as_deref().is_some_and(|e| !exists(e)) {
            continue;
        }
        let same = out.iter().any(|q| match (&p.app_id, &q.app_id) {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            (None, None) => p.exe.is_some() && p.exe.as_deref().map(str::to_lowercase) == q.exe.as_deref().map(str::to_lowercase),
            _ => false,
        });
        if !same {
            out.push(p);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_shown_twice_or_gone_are_dropped() {
        let pin = |name: &str, id: Option<&str>, exe: Option<&str>| Pin { name: name.into(), app_id: id.map(Into::into), exe: exe.map(Into::into), link: None };
        let pins = vec![
            pin("File Explorer", Some("Microsoft.Windows.Explorer"), None),
            pin("File Explorer (2)", Some("microsoft.windows.explorer"), None),
            pin("Microsoft Edge", Some("MSEdge"), Some(r"c:\gone\msedge.exe")),
            pin("Steam", None, Some(r"c:\steam\steam.exe")),
            pin("Steam", None, Some(r"C:\Steam\Steam.exe")),
            pin("Firefox", Some("308046B0AF4A39CB"), Some(r"c:\firefox\firefox.exe")),
        ];
        let kept = tidy_pins(pins, |p| !p.contains("gone"));
        let names: Vec<&str> = kept.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["File Explorer", "Steam", "Firefox"]);
    }

    #[test]
    fn pins_keep_what_starts_them() {
        let p = Pin { name: "Thing".into(), app_id: None, exe: Some(r"c:\tools\thing.exe".into()), link: Some(r"C:\l\Thing.lnk".into()) };
        assert_eq!(Pin::from_json(&p.to_json()), Some(p.clone()));
        assert_eq!(Launch::of_pin(&p), Some(Launch::Open(r"C:\l\Thing.lnk".into())), "the shortcut first: it carries arguments");
        assert_eq!(Pin::from_json(&json!({ "name": "Nothing" })), None, "a pin must start something");
    }
}
