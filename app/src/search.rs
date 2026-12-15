//! What the launcher finds: Start menu apps, Settings pages, system tools, a sum typed in,
//! something to run, and searching files or the web. Ranking and the sums are plain functions,
//! tested below.

use crate::apps::{Entry, Launch};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    App,
    Setting,
    Tool,
    Sum,
    Run,
    Files,
    Web,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::App => "App",
            Kind::Setting => "Settings",
            Kind::Tool => "System",
            Kind::Sum => "Copy result",
            Kind::Run => "Run",
            Kind::Files => "Files",
            Kind::Web => "Web",
        }
    }
}

/// A launcher row.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub name: String,
    pub kind: Kind,
    pub launch: Launch,
    /// The Start menu entry's index, for apps (their icon, pinning).
    pub entry: Option<usize>,
    /// A Lucide icon for rows that are not apps.
    pub glyph: &'static str,
}

/// Settings pages: name, other words people look for it by, `ms-settings:` page.
const SETTINGS: &[(&str, &str, &str)] = &[
    ("Settings", "control options preferences", ""),
    ("Display", "screen resolution scale brightness monitor hdr", "display"),
    ("Night light", "blue light warm", "nightlight"),
    ("Sound", "audio volume speaker headphones microphone output input", "sound"),
    ("Notifications", "alerts focus do not disturb", "notifications"),
    ("Power & battery", "sleep energy saver battery", "powersleep"),
    ("Storage", "disk space cleanup", "storagesense"),
    ("Multitasking", "snap windows virtual desktops", "multitasking"),
    ("Clipboard", "copy paste history", "clipboard"),
    ("About", "pc name specs system info windows version", "about"),
    ("Bluetooth & devices", "bluetooth pair airpods headphones devices", "bluetooth"),
    ("Printers & scanners", "printer scanner", "printers"),
    ("Mouse", "pointer cursor scroll", "mousetouchpad"),
    ("Touchpad", "trackpad gestures", "devices-touchpad"),
    ("Wi-Fi", "wireless network internet wifi", "network-wifi"),
    ("Network & internet", "ethernet internet connection", "network-status"),
    ("VPN", "vpn", "network-vpn"),
    ("Proxy", "proxy", "network-proxy"),
    ("Mobile hotspot", "hotspot tethering share internet", "network-mobilehotspot"),
    ("Airplane mode", "flight mode", "network-airplanemode"),
    ("Personalization", "theme look", "personalization"),
    ("Background", "wallpaper desktop picture", "personalization-background"),
    ("Colors", "dark mode light mode accent color", "colors"),
    ("Themes", "theme", "themes"),
    ("Lock screen", "lockscreen", "lockscreen"),
    ("Fonts", "font typeface", "fonts"),
    ("Taskbar", "system tray icons notification area overflow", "taskbar"),
    ("Installed apps", "uninstall remove programs apps features", "appsfeatures"),
    ("Default apps", "browser default open with", "defaultapps"),
    ("Startup apps", "startup login boot", "startupapps"),
    ("Accounts", "user account sign-in", "yourinfo"),
    ("Sign-in options", "password pin windows hello fingerprint face", "signinoptions"),
    ("Date & time", "clock time zone", "dateandtime"),
    ("Language & region", "language keyboard layout region", "regionlanguage"),
    ("Typing", "keyboard autocorrect spelling", "typing"),
    ("Gaming", "game mode game bar", "gaming-gamebar"),
    ("Accessibility", "ease of access narrator magnifier contrast", "easeofaccess"),
    ("Privacy & security", "permissions camera location microphone", "privacy"),
    ("Windows Security", "antivirus defender firewall virus", "windowsdefender"),
    ("Windows Update", "updates patch upgrade", "windowsupdate"),
    ("Recovery", "reset restore", "recovery"),
    ("For developers", "developer mode", "developers"),
];

/// System tools: name, other words, what opens them, icon.
const TOOLS: &[(&str, &str, &str, &str)] = &[
    ("Task Manager", "processes performance kill end task", "taskmgr.exe", "app"),
    ("File Explorer", "files folders explorer", "explorer.exe", "folder"),
    ("Control Panel", "classic control panel", "control.exe", "settings"),
    ("Device Manager", "drivers hardware devices", "devmgmt.msc", "settings"),
    ("Disk Management", "partitions drives format volumes", "diskmgmt.msc", "settings"),
    ("Services", "windows services", "services.msc", "settings"),
    ("Event Viewer", "logs errors events", "eventvwr.msc", "settings"),
    ("Registry Editor", "regedit registry", "regedit.exe", "settings"),
    ("Terminal", "command prompt cmd powershell shell console", "wt.exe", "terminal"),
    ("Command Prompt", "cmd console", "cmd.exe", "terminal"),
    ("Run", "run dialog win r", "shell:::{2559a1f3-21d7-11d4-bdaf-00c04f60b9f0}", "arrowRight"),
    ("Recycle Bin", "trash deleted", "shell:RecycleBinFolder", "trash"),
    ("Downloads", "downloaded files", "shell:Downloads", "folder"),
    ("Documents", "my documents", "shell:Personal", "folder"),
    ("Pictures", "photos images", "shell:My Pictures", "folder"),
];

/// How well `name` (with `extra` words) answers `query`; 0 when it does not. Higher is better:
/// the whole name, then its start, then the start of one of its words, then its initials
/// ("vsc" for Visual Studio Code), then anywhere in it, then the extra words.
pub fn score(name: &str, extra: &str, query: &str) -> u32 {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return 0;
    }
    let n = name.to_lowercase();
    if n == q {
        return 1000;
    }
    if n.starts_with(&q) {
        return 900 - (n.len() as u32).min(100);
    }
    let words: Vec<&str> = n.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    if words.iter().any(|w| w.starts_with(&q)) {
        return 700 - (n.len() as u32).min(100);
    }
    // Every word of the query starts a word of the name ("vis code").
    let parts: Vec<&str> = q.split_whitespace().collect();
    if parts.len() > 1 && parts.iter().all(|p| words.iter().any(|w| w.starts_with(p))) {
        return 650;
    }
    let initials: String = words.iter().filter_map(|w| w.chars().next()).collect();
    if q.len() >= 2 && initials.starts_with(&q) {
        return 600;
    }
    if q.len() >= 2 && n.contains(&q) {
        return 400;
    }
    let e = extra.to_lowercase();
    if q.len() >= 3 && e.split_whitespace().any(|w| w.starts_with(&q)) {
        return 300;
    }
    if parts.len() > 1 && parts.iter().all(|p| e.contains(p) || n.contains(p)) {
        return 250;
    }
    0
}

/// The launcher's rows for `query`, best first. `recent` lifts apps opened lately.
pub fn find(query: &str, entries: &[Entry], recent: &[String], web: &str) -> Vec<Found> {
    let q = query.trim();
    let mut out: Vec<(u32, Found)> = Vec::new();
    if q.is_empty() {
        return Vec::new();
    }
    if let Some(v) = sum(q) {
        out.push((2000, Found { name: format!("{} = {}", q, show_number(v)), kind: Kind::Sum, launch: Launch::Open(String::new()), entry: None, glyph: "calculator" }));
    }
    for (i, e) in entries.iter().enumerate() {
        let s = score(&e.name, "", q);
        if s > 0 {
            let lift = if recent.iter().any(|r| r == &e.app_id) { 60 } else { 0 };
            out.push((s + 5 + lift, Found { name: e.name.clone(), kind: Kind::App, launch: Launch::AppId(e.app_id.clone()), entry: Some(i), glyph: "app" }));
        }
    }
    for (name, extra, page) in SETTINGS {
        let s = score(name, extra, q);
        if s > 0 {
            out.push((s, Found { name: (*name).into(), kind: Kind::Setting, launch: Launch::Open(format!("ms-settings:{page}")), entry: None, glyph: "settings" }));
        }
    }
    for (name, extra, target, glyph) in TOOLS {
        // A tool the Start menu lists already shows as that app.
        if entries.iter().any(|e| e.name.eq_ignore_ascii_case(name)) {
            continue;
        }
        let s = score(name, extra, q);
        if s > 0 {
            out.push((s, Found { name: (*name).into(), kind: Kind::Tool, launch: Launch::Open((*target).into()), entry: None, glyph }));
        }
    }
    out.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.to_lowercase().cmp(&b.1.name.to_lowercase())));
    let mut rows: Vec<Found> = out.into_iter().map(|(_, f)| f).take(8).collect();
    if runnable(q) {
        rows.push(Found { name: format!("Run {q}"), kind: Kind::Run, launch: Launch::Open(q.into()), entry: None, glyph: "arrowRight" });
    }
    rows.push(Found { name: format!("Search files for \"{q}\""), kind: Kind::Files, launch: Launch::Open(format!("search-ms:query={}&", encode(q))), entry: None, glyph: "file" });
    if !web.is_empty() {
        rows.push(Found { name: format!("Search the web for \"{q}\""), kind: Kind::Web, launch: Launch::Open(web.replace("%s", &encode(q))), entry: None, glyph: "globe" });
    }
    rows
}

/// Whether text looks like something to run or open: a path, an address, or a command.
pub fn runnable(q: &str) -> bool {
    let l = q.to_lowercase();
    l.contains(":\\") || l.starts_with("\\\\") || l.starts_with("http://") || l.starts_with("https://") || l.starts_with("www.") || l.starts_with("shell:") || l.starts_with("ms-settings:") || l.ends_with(".exe") || l.ends_with(".msc") || l.starts_with('%')
}

/// Percent-encodes text for a URL or a search-ms query.
pub fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// A number as a calculator shows it: no trailing zeros, at most 10 decimals.
pub fn show_number(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        return format!("{}", v as i64);
    }
    let s = format!("{v:.10}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// The value of a sum typed in: + - * / % ^, brackets, decimals (`.` or `,`). None for text
/// that is not a sum, or is only a number.
pub fn sum(q: &str) -> Option<f64> {
    let s: Vec<char> = q.chars().filter(|c| !c.is_whitespace()).map(|c| match c {
        ',' => '.',
        'x' | 'X' | '×' => '*',
        '÷' => '/',
        c => c,
    }).collect();
    if s.is_empty() || !s.iter().any(|c| "+-*/^%(".contains(*c)) || !s.iter().all(|c| c.is_ascii_digit() || "+-*/^%().".contains(*c)) {
        return None;
    }
    let mut p = Parser { s, i: 0 };
    let v = p.expr()?;
    (p.i == p.s.len() && v.is_finite()).then_some(v)
}

struct Parser {
    s: Vec<char>,
    i: usize,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }
    fn expr(&mut self) -> Option<f64> {
        let mut v = self.term()?;
        while let Some(c @ ('+' | '-')) = self.peek() {
            self.i += 1;
            let r = self.term()?;
            v = if c == '+' { v + r } else { v - r };
        }
        Some(v)
    }
    fn term(&mut self) -> Option<f64> {
        let mut v = self.power()?;
        while let Some(c @ ('*' | '/' | '%')) = self.peek() {
            self.i += 1;
            let r = self.power()?;
            v = match c {
                '*' => v * r,
                '/' => v / r,
                _ => v % r,
            };
        }
        Some(v)
    }
    fn power(&mut self) -> Option<f64> {
        let base = self.unary()?;
        if self.peek() == Some('^') {
            self.i += 1;
            let e = self.power()?;
            return Some(base.powf(e));
        }
        Some(base)
    }
    fn unary(&mut self) -> Option<f64> {
        if self.peek() == Some('-') {
            self.i += 1;
            return Some(-self.unary()?);
        }
        if self.peek() == Some('+') {
            self.i += 1;
        }
        self.atom()
    }
    fn atom(&mut self) -> Option<f64> {
        if self.peek() == Some('(') {
            self.i += 1;
            let v = self.expr()?;
            if self.peek() != Some(')') {
                return None;
            }
            self.i += 1;
            return Some(v);
        }
        let start = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_digit() || c == '.') {
            self.i += 1;
        }
        let text: String = self.s[start..self.i].iter().collect();
        text.parse().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, id: &str) -> Entry {
        Entry { name: name.into(), app_id: id.into(), icon: None, exe: None }
    }

    #[test]
    fn ranking_puts_the_obvious_answer_first() {
        assert!(score("Calculator", "", "calc") > score("Visual Studio Code", "", "code"));
        assert!(score("Visual Studio Code", "", "vsc") > 0, "initials");
        assert!(score("Visual Studio Code", "", "vis code") > 0, "word starts");
        assert!(score("Visual Studio Code", "", "code") > score("Xcoder", "", "code"), "a word's start beats the middle");
        assert_eq!(score("Notepad", "", "zz"), 0);
        assert_eq!(score("Notepad", "", ""), 0);
        assert!(score("Sound", "audio volume", "volume") > 0, "other words find settings");
        assert_eq!(score("Sound", "audio volume", "vo"), 0, "but not from two letters");
    }

    #[test]
    fn find_lists_apps_settings_tools_and_searches() {
        let entries = vec![entry("Calculator", "Calc!App"), entry("Discord", "Discord"), entry("Notepad", "Note!App")];
        let rows = find("calc", &entries, &[], "https://www.bing.com/search?q=%s");
        assert_eq!(rows[0].name, "Calculator");
        assert_eq!(rows[0].launch, Launch::AppId("Calc!App".into()));
        assert!(rows.iter().any(|r| r.kind == Kind::Files));
        let web = rows.iter().find(|r| r.kind == Kind::Web).unwrap();
        assert_eq!(web.launch, Launch::Open("https://www.bing.com/search?q=calc".into()));
        let s = find("bluetooth", &entries, &[], "");
        assert_eq!(s[0].kind, Kind::Setting);
        assert_eq!(s[0].launch, Launch::Open("ms-settings:bluetooth".into()));
        assert!(!s.iter().any(|r| r.kind == Kind::Web), "no web search when it is turned off");
        let t = find("task man", &entries, &[], "");
        assert_eq!(t[0].name, "Task Manager");
        let w = find("wifi", &entries, &[], "");
        assert_eq!(w[0].name, "Wi-Fi");
        assert!(find("  ", &entries, &[], "x").is_empty());
    }

    #[test]
    fn recent_apps_rise() {
        let entries = vec![entry("Notes", "A"), entry("Notepad", "B")];
        assert_eq!(find("note", &entries, &[], "")[0].name, "Notes");
        assert_eq!(find("note", &entries, &["B".into()], "")[0].name, "Notepad");
    }

    #[test]
    fn sums_are_worked_out() {
        assert_eq!(sum("2+3*4"), Some(14.0));
        assert_eq!(sum("(2+3)*4"), Some(20.0));
        assert_eq!(sum("2^10"), Some(1024.0));
        assert_eq!(sum("10 / 4"), Some(2.5));
        assert_eq!(sum("1,5*2"), Some(3.0));
        assert_eq!(sum("-3+5"), Some(2.0));
        assert_eq!(sum("12 x 3"), Some(36.0));
        assert_eq!(sum("42"), None, "a number alone is not a sum");
        assert_eq!(sum("calc"), None);
        assert_eq!(sum("2+"), None);
        assert_eq!(sum("1/0"), None);
        assert_eq!(show_number(2.5), "2.5");
        assert_eq!(show_number(14.0), "14");
        assert_eq!(show_number(1.0 / 3.0), "0.3333333333");
        let rows = find("2+2", &[], &[], "");
        assert_eq!(rows[0].kind, Kind::Sum);
        assert_eq!(rows[0].name, "2+2 = 4");
    }

    #[test]
    fn paths_and_addresses_can_be_run() {
        assert!(runnable(r"C:\Windows"));
        assert!(runnable("https://example.com"));
        assert!(runnable("notepad.exe"));
        assert!(!runnable("notepad"));
        let rows = find(r"C:\Users", &[], &[], "");
        assert!(rows.iter().any(|r| r.kind == Kind::Run && r.launch == Launch::Open(r"C:\Users".into())));
        assert_eq!(encode("a b&c"), "a%20b%26c");
    }
}
