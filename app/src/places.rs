//! Places the launcher finds on Windows besides apps: Settings pages, system tools, searching
//! files with Explorer, and what looks like something to run.

use crate::pins::Launch;

/// Settings pages: name, other words people look for it by, `ms-settings:` page.
pub const SETTINGS: &[(&str, &str, &str)] = &[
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
pub const TOOLS: &[(&str, &str, &str, &str)] = &[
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

/// What opens a Settings page.
pub fn setting(page: &str) -> Launch {
    Launch::Open(format!("ms-settings:{page}"))
}

/// What opens a tool.
pub fn tool(target: &str) -> Launch {
    Launch::Open(target.into())
}

/// Searches files for `q` (Explorer's search).
pub fn files(q: &str) -> Launch {
    Launch::Open(format!("search-ms:query={}&", crate::search::encode(q)))
}

/// Whether text looks like something to run or open: a path, an address, or a command.
pub fn runnable(q: &str) -> bool {
    let l = q.to_lowercase();
    l.contains(":\\") || l.starts_with("\\\\") || l.starts_with("http://") || l.starts_with("https://") || l.starts_with("www.") || l.starts_with("shell:") || l.starts_with("ms-settings:") || l.ends_with(".exe") || l.ends_with(".msc") || l.starts_with('%')
}
