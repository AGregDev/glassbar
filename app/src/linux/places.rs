//! Places the launcher finds on Linux besides apps: the pages of Plasma's System Settings,
//! system tools and folders, searching files with Dolphin, and what looks like something to run.

use crate::linux::desktop;
use crate::os;
use crate::pins::Launch;

/// Settings pages: name, other words people look for it by, System Settings' name for it.
pub const SETTINGS: &[(&str, &str, &str)] = &[
    ("Display", "screen monitor resolution scale refresh rate hdr brightness", "kcm_kscreen"),
    ("Night Light", "blue light warm", "kcm_nightlight"),
    ("Sound", "audio volume speaker headphones microphone output input", "kcm_pulseaudio"),
    ("Notifications", "alerts focus do not disturb", "kcm_notifications"),
    ("Power Management", "sleep energy battery suspend", "kcm_powerdevilprofilesconfig"),
    ("About this System", "pc computer specs info version kernel", "kcm_about-distro"),
    ("Bluetooth", "pair airpods headphones devices", "kcm_bluetooth"),
    ("Printers", "printer scanner", "kcm_printer_manager"),
    ("Mouse", "pointer scroll", "kcm_mouse"),
    ("Touchpad", "trackpad gestures", "kcm_touchpad"),
    ("Keyboard", "layout typing repeat", "kcm_keyboard"),
    ("Shortcuts", "keys hotkeys keyboard", "kcm_keys"),
    ("Game Controller", "gamepad joystick", "kcm_gamecontroller"),
    ("Drawing Tablet", "pen wacom", "kcm_tablet"),
    ("Touchscreen", "touch", "kcm_touchscreen"),
    ("Wi-Fi", "wireless network internet wifi", "kcm_networkmanagement"),
    ("Network", "ethernet internet connection vpn hotspot", "kcm_networkmanagement"),
    ("Firewall", "ports security", "kcm_firewall"),
    ("Wallpaper", "background desktop picture", "kcm_wallpaper"),
    ("Global Theme", "look personalization themes", "kcm_lookandfeel"),
    ("Colors", "dark mode light mode accent color", "kcm_colors"),
    ("Icons", "icon theme", "kcm_icons"),
    ("Cursors", "pointer theme", "kcm_cursortheme"),
    ("Fonts", "font typeface", "kcm_fonts"),
    ("Animations", "speed effects", "kcm_animations"),
    ("Window Decorations", "title bar buttons", "kcm_kwindecoration"),
    ("Screen Locking", "lock screen lockscreen", "kcm_screenlocker"),
    ("Login Screen", "sddm sign-in", "kcm_sddm"),
    ("Window Behavior", "focus snap title bar", "kcm_kwinoptions"),
    ("Window Rules", "windows", "kcm_kwinrules"),
    ("Desktop Effects", "blur wobbly", "kcm_kwin_effects"),
    ("Screen Edges", "corners tiling", "kcm_kwinscreenedges"),
    ("Task Switcher", "alt tab", "kcm_kwintabbox"),
    ("Virtual Desktops", "workspaces multitasking", "kcm_kwin_virtualdesktops"),
    ("Default Applications", "browser default open with apps", "kcm_componentchooser"),
    ("Autostart", "startup apps login boot", "kcm_autostart"),
    ("Users", "account password", "kcm_users"),
    ("Date & Time", "clock time zone", "kcm_clock"),
    ("Region & Language", "language formats locale", "kcm_regionandlang"),
    ("Accessibility", "ease of access contrast screen reader", "kcm_access"),
    ("Application Permissions", "flatpak privacy camera microphone", "kcm_app-permissions"),
    ("Software Update", "updates upgrade", "kcm_updates"),
    ("File Search", "baloo index", "kcm_baloofile"),
    ("Session", "sign out restore desktop session", "kcm_smserver"),
];

/// System tools and folders: name, other words, what opens them, icon.
pub const TOOLS: &[(&str, &str, &str, &str)] = &[
    ("Task Manager", "processes performance kill end task system monitor", "app:org.kde.plasma-systemmonitor", "app"),
    ("Files", "file manager folders explorer home", "folder:HOME", "folder"),
    ("Terminal", "command prompt console shell bash", "terminal:", "terminal"),
    ("Trash", "recycle bin deleted", "trash:/", "trash"),
    ("Downloads", "downloaded files", "folder:DOWNLOAD", "folder"),
    ("Documents", "my documents", "folder:DOCUMENTS", "folder"),
    ("Pictures", "photos images", "folder:PICTURES", "folder"),
    ("Music", "songs audio files", "folder:MUSIC", "folder"),
    ("Videos", "movies films", "folder:VIDEOS", "folder"),
];

/// What opens a settings page.
pub fn setting(page: &str) -> Launch {
    Launch::Open(format!("systemsettings {page}"))
}

/// What opens a tool.
pub fn tool(target: &str) -> Launch {
    match target.strip_prefix("app:") {
        Some(id) => Launch::AppId(id.into()),
        None => Launch::Open(target.into()),
    }
}

/// Searches the home folder's files for `q` (Dolphin's search, which takes a pattern).
pub fn files(q: &str) -> Launch {
    let mut pattern = String::new();
    for c in q.chars() {
        if r"\^$.|?*+()[]{}".contains(c) {
            pattern.push('\\');
        }
        pattern.push(c);
    }
    let from = os::file_uri(&desktop::home().to_string_lossy());
    Launch::Open(format!("filenamesearch:/?search={}&url={}", crate::search::encode(&pattern), crate::search::encode(&from)))
}

/// Whether text looks like something to run or open: a path, an address, or a command.
pub fn runnable(q: &str) -> bool {
    let l = q.to_lowercase();
    if q.starts_with('/') || q.starts_with("~/") || l.starts_with("www.") {
        return true;
    }
    if let Some((scheme, rest)) = l.split_once(':') {
        let address = scheme.len() > 1 && scheme.starts_with(|c: char| c.is_ascii_alphabetic()) && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
        if address && rest.starts_with('/') {
            return true;
        }
    }
    q.split_whitespace().next().is_some_and(|w| w.len() > 1 && desktop::which(w).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pins::Entry;
    use crate::search::{Kind, encode, find};

    fn entry(name: &str, id: &str) -> Entry {
        Entry { name: name.into(), app_id: id.into(), icon: None, exe: None }
    }

    #[test]
    fn find_lists_apps_settings_tools_and_searches() {
        let entries = vec![entry("KCalc", "org.kde.kcalc"), entry("Discord", "discord"), entry("Kate", "org.kde.kate")];
        let rows = find("calc", &entries, &[], "https://www.bing.com/search?q=%s");
        assert_eq!(rows[0].name, "KCalc");
        assert_eq!(rows[0].launch, Launch::AppId("org.kde.kcalc".into()));
        let web = rows.iter().find(|r| r.kind == Kind::Web).unwrap();
        assert_eq!(web.launch, Launch::Open("https://www.bing.com/search?q=calc".into()));
        let s = find("bluetooth", &entries, &[], "");
        assert_eq!((s[0].kind, &s[0].launch), (Kind::Setting, &Launch::Open("systemsettings kcm_bluetooth".into())));
        assert!(!s.iter().any(|r| r.kind == Kind::Web), "no web search when it is turned off");
        let t = find("task man", &entries, &[], "");
        assert_eq!((t[0].name.as_str(), &t[0].launch), ("Task Manager", &Launch::AppId("org.kde.plasma-systemmonitor".into())));
        assert_eq!(find("wifi", &entries, &[], "")[0].name, "Wi-Fi");
        assert_eq!(find("recycle bin", &entries, &[], "")[0].name, "Trash");
        assert!(find("  ", &entries, &[], "x").is_empty());
    }

    #[test]
    fn file_searches_take_the_text_as_it_is() {
        let rows = find("a+b c", &[], &[], "");
        let Launch::Open(url) = &rows.iter().find(|r| r.kind == Kind::Files).unwrap().launch else { panic!("not an address") };
        assert!(url.starts_with("filenamesearch:/?search=a%5C%2Bb%20c&url=file%3A%2F%2F%2F"), "{url}");
    }

    #[test]
    fn paths_and_addresses_can_be_run() {
        assert!(runnable("/usr/bin") && runnable("~/x") && runnable("https://example.com") && runnable("www.example.com") && runnable("trash:/"));
        assert!(runnable("sh") && runnable("env FOO=1 sh"), "a program on the PATH");
        assert!(!runnable("no-such-program-here") && !runnable("note: buy milk") && !runnable("a:/b") && !runnable("[") && !runnable(""));
        let rows = find("/usr/share", &[], &[], "");
        assert!(rows.iter().any(|r| r.kind == Kind::Run && r.launch == Launch::Open("/usr/share".into())));
        assert_eq!(encode("a b&c"), "a%20b%26c");
    }
}
