//! Desktop entries (`.desktop` files, the freedesktop.org menu): what stands in for the Start
//! menu on Linux. Reading them, the program behind one, its command line, and icons from the
//! icon theme.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    /// The desktop file's ID without its ending ("org.kde.dolphin").
    pub id: String,
    pub path: PathBuf,
    pub name: String,
    pub exec: String,
    pub icon: String,
    pub wm_class: String,
    pub dir: String,
    pub terminal: bool,
    /// Not for menus.
    pub hidden: bool,
}

impl Entry {
    /// The program the entry starts, lower case and without its folder ("firefox"; a
    /// Flatpak's app ID, "com.spotify.client").
    pub fn program(&self) -> String {
        program_of(&exec_args(&self.exec, self))
    }
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

/// `$XDG_CONFIG_HOME`, or `~/.config`.
pub fn config_home() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home().join(".config"))
}

/// `$XDG_DATA_HOME`, or `~/.local/share`.
pub fn data_home() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home().join(".local/share"))
}

/// `$XDG_CACHE_HOME`, or `~/.cache`.
pub fn cache_home() -> PathBuf {
    std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home().join(".cache"))
}

/// `$XDG_DATA_HOME` and `$XDG_DATA_DIRS`, most important first, with Flatpak's and Snap's
/// exports when the session does not list them.
pub fn data_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![data_home()];
    let sys = std::env::var("XDG_DATA_DIRS").ok().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    dirs.extend(sys.split(':').filter(|s| !s.is_empty()).map(|s| PathBuf::from(s.trim_end_matches('/'))));
    for extra in [data_home().join("flatpak/exports/share"), PathBuf::from("/var/lib/flatpak/exports/share"), PathBuf::from("/var/lib/snapd/desktop")] {
        dirs.push(extra);
    }
    let mut seen = std::collections::HashSet::new();
    dirs.retain(|d| seen.insert(d.clone()));
    dirs
}

/// The desktops this session is (`XDG_CURRENT_DESKTOP`, "ubuntu:GNOME" lists two).
fn current_desktops() -> Vec<String> {
    std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().split(':').map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).collect()
}

/// The person's language for `Name[xx]` (`LANGUAGE`, `LC_ALL`, `LC_MESSAGES`, `LANG`).
fn languages() -> Vec<String> {
    let raw = ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty() && v != "C" && v != "POSIX")).unwrap_or_default();
    let mut out = Vec::new();
    for l in raw.split(':') {
        let l = l.split(['.', '@']).next().unwrap_or("");
        if l.is_empty() {
            continue;
        }
        out.push(l.to_owned());
        if let Some((lang, _)) = l.split_once('_') {
            out.push(lang.to_owned());
        }
    }
    out
}

/// Reads one desktop file's `[Desktop Entry]` group. `None` for what is not an application, or
/// not installed (`TryExec`).
pub fn parse(path: &Path, id: &str) -> Option<Entry> {
    let text = std::fs::read_to_string(path).ok()?;
    let langs = languages();
    let mut e = Entry { id: id.to_owned(), path: path.to_path_buf(), ..Entry::default() };
    let (mut in_group, mut kind, mut name_rank) = (false, String::new(), usize::MAX);
    let (mut only, mut not, mut try_exec, mut deleted) = (String::new(), String::new(), String::new(), false);
    for line in text.lines() {
        let l = line.trim();
        if l.starts_with('[') {
            in_group = l == "[Desktop Entry]";
            continue;
        }
        if !in_group || l.starts_with('#') {
            continue;
        }
        let Some((k, v)) = l.split_once('=') else { continue };
        let (k, v) = (k.trim(), v.trim());
        if let Some(loc) = k.strip_prefix("Name[").and_then(|r| r.strip_suffix(']')) {
            if let Some(rank) = langs.iter().position(|x| x == loc)
                && rank < name_rank
            {
                name_rank = rank;
                e.name = unescape(v);
            }
            continue;
        }
        match k {
            "Type" => kind = v.to_owned(),
            "Name" if name_rank == usize::MAX => e.name = unescape(v),
            "Exec" => e.exec = v.to_owned(),
            "TryExec" => try_exec = v.to_owned(),
            "Icon" => e.icon = v.to_owned(),
            "StartupWMClass" => e.wm_class = v.to_owned(),
            "Path" => e.dir = v.to_owned(),
            "Terminal" => e.terminal = v.eq_ignore_ascii_case("true"),
            "NoDisplay" if v.eq_ignore_ascii_case("true") => e.hidden = true,
            // (The entry is to be taken as deleted.)
            "Hidden" if v.eq_ignore_ascii_case("true") => deleted = true,
            "OnlyShowIn" => only = v.to_lowercase(),
            "NotShowIn" => not = v.to_lowercase(),
            _ => {}
        }
    }
    if kind != "Application" || e.exec.is_empty() || e.name.is_empty() || deleted {
        return None;
    }
    let desktops = current_desktops();
    let listed = |list: &str| list.split(';').any(|d| !d.is_empty() && desktops.iter().any(|c| c == d));
    if (!only.is_empty() && !listed(&only)) || (!not.is_empty() && listed(&not)) {
        e.hidden = true;
    }
    if !try_exec.is_empty() && which(&try_exec).is_none() {
        return None;
    }
    Some(e)
}

/// `\s`, `\n`, `\t`, `\r` and `\\` in desktop-file strings.
fn unescape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut it = v.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some(o) => out.push(o),
            None => {}
        }
    }
    out
}

/// Every application entry, by desktop file ID, the first of each ID winning (the person's own
/// entries before the system's).
pub fn all() -> Vec<Entry> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for dir in data_dirs() {
        let mut stack = vec![(dir.join("applications"), String::new())];
        while let Some((d, prefix)) = stack.pop() {
            let Ok(list) = std::fs::read_dir(&d) else { continue };
            for f in list.flatten() {
                let p = f.path();
                let name = f.file_name().to_string_lossy().into_owned();
                if p.is_dir() {
                    stack.push((p, format!("{prefix}{name}-")));
                } else if let Some(stem) = name.strip_suffix(".desktop") {
                    let id = format!("{prefix}{stem}");
                    if seen.insert(id.clone())
                        && let Some(e) = parse(&p, &id)
                    {
                        out.push(e);
                    }
                }
            }
        }
    }
    out
}

/// The entry with this ID.
pub fn by_id(id: &str) -> Option<Entry> {
    let id = id.strip_suffix(".desktop").unwrap_or(id);
    for dir in data_dirs() {
        let p = dir.join("applications").join(format!("{id}.desktop"));
        if p.is_file() {
            return parse(&p, id);
        }
    }
    // An ID with a folder in it ("kde-konsole" is `kde/konsole.desktop`).
    if id.contains('-') { all().into_iter().find(|e| e.id == id) } else { None }
}

/// A program on `$PATH` (or a full path that runs).
pub fn which(name: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let runs = |p: &Path| p.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
    if name.contains('/') {
        let p = PathBuf::from(name);
        return runs(&p).then_some(p);
    }
    let path = std::env::var_os("PATH").unwrap_or_else(|| "/usr/local/bin:/usr/bin:/bin".into());
    std::env::split_paths(&path).map(|d| d.join(name)).find(|p| runs(p))
}

/// An `Exec` line as arguments: quotes taken off, field codes (%u, %F, …) filled in or dropped.
pub fn exec_args(exec: &str, e: &Entry) -> Vec<String> {
    let exec = unescape(exec);
    let mut args = Vec::new();
    let mut cur = String::new();
    let (mut quoted, mut any) = (false, false);
    let mut it = exec.chars();
    while let Some(c) = it.next() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            '\\' if quoted => {
                if let Some(n) = it.next() {
                    cur.push(n);
                }
            }
            ' ' | '\t' if !quoted => {
                if any || !cur.is_empty() {
                    args.push(std::mem::take(&mut cur));
                }
                any = false;
            }
            '%' => match it.next() {
                Some('%') => cur.push('%'),
                Some('i') if !e.icon.is_empty() => {
                    if !cur.is_empty() {
                        args.push(std::mem::take(&mut cur));
                    }
                    args.push("--icon".into());
                    cur.clone_from(&e.icon);
                    any = true;
                }
                Some('c') => cur.push_str(&e.name),
                Some('k') => cur.push_str(&e.path.to_string_lossy()),
                _ => {}
            },
            _ => {
                cur.push(c);
                any = true;
            }
        }
    }
    if any || !cur.is_empty() {
        args.push(cur);
    }
    args.retain(|a| !a.is_empty());
    args
}

/// Where the program itself starts in an argument list, past `env VAR=…`.
fn past_env(args: &[String]) -> usize {
    let mut i = 0;
    if args.first().is_some_and(|a| a == "env" || a.ends_with("/env")) {
        i = 1;
        while args.get(i).is_some_and(|a| a.contains('=') || a.starts_with('-')) {
            i += 1;
        }
    }
    i
}

/// The program an argument list runs, past `env VAR=...` and `flatpak run` ("firefox",
/// "com.spotify.client").
pub fn program_of(args: &[String]) -> String {
    let i = past_env(args);
    let Some(first) = args.get(i) else { return String::new() };
    let base = first.rsplit('/').next().unwrap_or(first).to_lowercase();
    if base == "flatpak" && args.get(i + 1).is_some_and(|a| a == "run") {
        return args[i + 2..].iter().find(|a| !a.starts_with('-')).map(|a| a.to_lowercase()).unwrap_or_default();
    }
    base
}

/// The file of the program an entry starts ("/usr/bin/firefox"), links followed. `None` for
/// Flatpaks and scripts of others.
pub fn program_file(e: &Entry) -> Option<PathBuf> {
    let args = exec_args(&e.exec, e);
    let first = args.get(past_env(&args))?;
    if first.rsplit('/').next() == Some("flatpak") {
        return None;
    }
    which(first)
}

// ---------- Icons ----------

/// A setting of KDE's programs, from one of their files (`kdeglobals` has those they share): the
/// person's, else what their global theme or their distribution set.
pub fn kde_setting(file: &str, group: &str, key: &str) -> Option<String> {
    let mut files = vec![config_home().join(file), config_home().join("kdedefaults").join(file)];
    let sys = std::env::var("XDG_CONFIG_DIRS").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/etc/xdg".into());
    files.extend(sys.split(':').map(|d| Path::new(d).join(file)));
    files.iter().find_map(|f| ini_value(&std::fs::read_to_string(f).ok()?, group, key))
}

/// The theme Plasma draws icons from, with the themes it inherits from, ending with hicolor.
fn themes(bases: &[PathBuf]) -> Vec<String> {
    let first = kde_setting("kdeglobals", "[Icons]", "Theme");
    let mut out: Vec<String> = Vec::new();
    let mut queue: Vec<String> = first.into_iter().collect();
    queue.extend(["breeze-dark".to_owned(), "breeze".to_owned(), "Adwaita".to_owned()]);
    while !queue.is_empty() {
        let t = queue.remove(0);
        if out.contains(&t) || t == "hicolor" {
            continue;
        }
        out.push(t.clone());
        for b in bases {
            if let Ok(text) = std::fs::read_to_string(b.join(&t).join("index.theme")) {
                if let Some(inh) = ini_value(&text, "[Icon Theme]", "Inherits") {
                    for i in inh.split(',').map(str::trim).filter(|s| !s.is_empty()).rev() {
                        queue.insert(0, i.to_owned());
                    }
                }
                break;
            }
        }
    }
    out.push("hicolor".into());
    out
}

/// A key's value in one group of an INI file.
pub fn ini_value(text: &str, group: &str, key: &str) -> Option<String> {
    let mut inside = false;
    for l in text.lines().map(str::trim) {
        if l.starts_with('[') {
            inside = l == group;
        } else if inside
            && let Some((k, v)) = l.split_once('=')
            && k.trim() == key
            && !v.trim().is_empty()
        {
            return Some(v.trim().to_owned());
        }
    }
    None
}

/// The text of an INI file with that key set (None takes it out), the rest as it was.
pub fn with_ini_value(text: &str, group: &str, key: &str, value: Option<&str>) -> String {
    let new = value.map(|v| format!("{key}={v}"));
    let mut out: Vec<String> = Vec::new();
    let (mut inside, mut there) = (false, false);
    for l in text.lines() {
        let t = l.trim();
        if t.starts_with('[') {
            inside = t == group;
            out.push(l.to_owned());
            if inside && !there {
                there = true;
                out.extend(new.clone());
            }
        } else if !inside || t.split_once('=').is_none_or(|(k, _)| k.trim() != key) {
            out.push(l.to_owned());
        }
    }
    if let Some(new) = new.filter(|_| !there) {
        if out.last().is_some_and(|l| !l.trim().is_empty()) {
            out.push(String::new());
        }
        out.extend([group.to_owned(), new]);
    }
    out.iter().map(|l| format!("{l}\n")).collect()
}

/// Changes one of the person's KDE settings files as KDE's own programs do: the new one takes
/// the old one's place, with the rights that had.
pub fn change_settings(name: &str, change: impl FnOnce(&str) -> String) -> std::io::Result<()> {
    let file = config_home().join(name);
    // (The file may be a link into a folder of settings files.)
    let file = file.canonicalize().unwrap_or(file);
    let old = match std::fs::read_to_string(&file) {
        Ok(t) => Some(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let text = change(old.as_deref().unwrap_or_default());
    if Some(&text) == old.as_ref() {
        return Ok(());
    }
    let new = file.with_extension("glassbar");
    if old.is_some() {
        std::fs::copy(&file, &new)?;
    }
    std::fs::write(&new, text)?;
    std::fs::rename(&new, &file)
}

/// A theme's folders, the largest icons first: each with their size, and whether they are
/// "symbolic" (drawings in one colour).
struct ThemeDirs {
    dirs: Vec<(PathBuf, u32, bool)>,
}

fn theme_dirs(theme: &str, bases: &[PathBuf]) -> ThemeDirs {
    let mut dirs: Vec<(PathBuf, u32, bool)> = Vec::new();
    let index = bases.iter().find_map(|b| std::fs::read_to_string(b.join(theme).join("index.theme")).ok()).unwrap_or_default();
    let mut sizes: HashMap<&str, u32> = HashMap::new();
    let mut group = "";
    for l in index.lines().map(str::trim) {
        if let Some(g) = l.strip_prefix('[').and_then(|g| g.strip_suffix(']')) {
            group = g;
            if g != "Icon Theme" {
                sizes.insert(g, 0);
            }
        } else if let Some(n) = l.strip_prefix("Size=").and_then(|v| v.trim().parse().ok())
            && let Some(s) = sizes.get_mut(group)
        {
            *s = n;
        } else if let Some(n) = l.strip_prefix("Scale=").and_then(|v| v.trim().parse::<u32>().ok())
            && let Some(s) = sizes.get_mut(group)
        {
            *s *= n;
        }
    }
    // (Without an index: the usual folders. Programs put icons into hicolor either way.)
    if sizes.is_empty() || theme == "hicolor" {
        for (d, n) in [("scalable/apps", 128), ("512x512/apps", 512), ("256x256/apps", 256), ("192x192/apps", 192), ("128x128/apps", 128), ("96x96/apps", 96), ("72x72/apps", 72), ("64x64/apps", 64), ("48x48/apps", 48), ("32x32/apps", 32)] {
            sizes.insert(d, n);
        }
    }
    for (d, size) in sizes {
        for b in bases.iter().filter(|_| size > 0) {
            let p = b.join(theme).join(d);
            if p.is_dir() {
                dirs.push((p, size, d.contains("symbolic")));
            }
        }
    }
    dirs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ThemeDirs { dirs }
}

/// How good an icon file is. On the dock, drawings scale to any size and pictures up to their
/// own; in the tray (`small`), the theme's drawing for that size (22) is best, then the smallest
/// picture that is sharp there.
fn worth(vector: bool, size: u32, small: bool) -> u32 {
    match (small, vector) {
        (false, true) => 300 + size.min(64),
        (false, false) => size.min(512),
        (true, true) => 2000 - size.abs_diff(22).min(999),
        (true, false) if size >= 44 => 1000 - size.min(900),
        (true, false) => size,
    }
}

/// The file for an app's icon, by name, in the person's theme first. A full path is taken as it
/// is.
pub fn find_icon(name: &str) -> Option<PathBuf> {
    find(name, false)
}

/// The same for an icon in the tray.
pub fn find_small_icon(name: &str) -> Option<PathBuf> {
    find(name, true)
}

fn find(name: &str, small: bool) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    if name.starts_with('/') {
        return Path::new(name).is_file().then(|| PathBuf::from(name));
    }
    /// What each name was found to be (None: nothing).
    type Found = HashMap<String, Option<PathBuf>>;
    static CACHES: [Mutex<Option<Found>>; 2] = [const { Mutex::new(None) }; 2];
    let cache = &CACHES[usize::from(small)];
    if let Some(hit) = cache.lock().ok().and_then(|c| c.as_ref()?.get(name).cloned()) {
        return hit;
    }
    static THEMES: OnceLock<Vec<ThemeDirs>> = OnceLock::new();
    let themes = THEMES.get_or_init(|| {
        let mut bases = vec![home().join(".icons")];
        bases.extend(data_dirs().into_iter().map(|d| d.join("icons")));
        bases.retain(|b| b.is_dir());
        themes(&bases).iter().map(|t| theme_dirs(t, &bases)).collect()
    });
    // (Some entries write the file's ending, which the standard does not allow.)
    let plain = [".png", ".svg", ".xpm"].iter().find_map(|x| name.strip_suffix(x)).unwrap_or(name);
    let mut found = themes.iter().find_map(|t| {
        let mut best: Option<(u32, PathBuf)> = None;
        for (dir, size, symbolic) in &t.dirs {
            if *symbolic && !plain.ends_with("-symbolic") {
                continue;
            }
            for (ext, vector) in [("svg", true), ("svgz", true), ("png", false)] {
                let w = worth(vector, *size, small);
                if best.as_ref().is_some_and(|(b, _)| *b >= w) {
                    continue;
                }
                let p = dir.join(format!("{plain}.{ext}"));
                if p.is_file() {
                    best = Some((w, p));
                }
            }
        }
        best.map(|(_, p)| p)
    });
    if found.is_none() {
        found = data_dirs().iter().map(|d| d.join("pixmaps")).find_map(|d| ["png", "svg"].iter().map(|x| d.join(format!("{plain}.{x}"))).find(|p| p.is_file()));
    }
    if let Ok(mut c) = cache.lock() {
        c.get_or_insert_default().insert(name.to_owned(), found.clone());
    }
    found
}

/// How large icons are kept.
const SIDE: u32 = 256;

/// Saves an icon file as a PNG that fills its square.
pub fn save_icon(from: &Path, out: &Path) -> bool {
    let Ok(data) = std::fs::read(from) else { return false };
    let picture = if vector(from) { draw_svg(&data, SIDE) } else { image::load_from_memory(&data).ok().map(image::DynamicImage::into_rgba8) };
    picture.is_some_and(|p| save_picture(p, out))
}

/// Whether an icon file is a drawing (SVG).
pub fn vector(file: &Path) -> bool {
    file.extension().is_some_and(|x| x.eq_ignore_ascii_case("svg") || x.eq_ignore_ascii_case("svgz"))
}

/// Draws an SVG in the middle of a square with this side.
pub fn draw_svg(data: &[u8], side: u32) -> Option<image::RgbaImage> {
    use resvg::{tiny_skia, usvg};
    let tree = usvg::Tree::from_data(data, &usvg::Options::default()).ok()?;
    let size = tree.size();
    let s = side as f32 / size.width().max(size.height()).max(1.0);
    let mut pm = tiny_skia::Pixmap::new(side, side)?;
    let (dx, dy) = ((side as f32 - size.width() * s) / 2.0, (side as f32 - size.height() * s) / 2.0);
    resvg::render(&tree, tiny_skia::Transform::from_row(s, 0.0, 0.0, s, dx, dy), &mut pm.as_mut());
    let px = pm.pixels().iter().flat_map(|p| {
        let c = p.demultiply();
        [c.red(), c.green(), c.blue(), c.alpha()]
    });
    image::RgbaImage::from_raw(side, side, px.collect())
}

/// Saves a picture as an icon: its empty margin cut off when that is wide, at most 256 px.
pub fn save_picture(p: image::RgbaImage, out: &Path) -> bool {
    let p = fill_frame(p);
    let (w, h) = p.dimensions();
    let p = if w.max(h) > SIDE { image::imageops::thumbnail(&p, (w * SIDE / w.max(h)).max(1), (h * SIDE / w.max(h)).max(1)) } else { p };
    if let Some(d) = out.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    // Written beside and moved in place: nobody reads half a file.
    let tmp = out.with_extension("tmp");
    let ok = p.save_with_format(&tmp, image::ImageFormat::Png).is_ok() && std::fs::rename(&tmp, out).is_ok();
    if !ok {
        let _ = std::fs::remove_file(&tmp);
    }
    ok
}

/// Some programs centre a small icon in a large empty square, which then draws small in the
/// dock: the empty margin goes, keeping a square around the icon and a little room.
fn fill_frame(p: image::RgbaImage) -> image::RgbaImage {
    let (w, h) = p.dimensions();
    if w < 32 || w != h {
        return p;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for (x, y, c) in p.enumerate_pixels() {
        if c.0[3] > 8 {
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
        }
    }
    let side = x1.saturating_sub(x0).max(y1.saturating_sub(y0));
    if side == 0 || side * 10 > w * 7 {
        return p;
    }
    let side = (side * 9 / 8).min(w);
    let left = ((x0 + x1) / 2).saturating_sub(side / 2).min(w - side);
    let top = ((y0 + y1) / 2).saturating_sub(side / 2).min(h - side);
    image::imageops::crop_imm(&p, left, top, side, side).to_image()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(exec: &str) -> Entry {
        Entry { name: "Files".into(), icon: "org.kde.dolphin".into(), exec: exec.into(), ..Entry::default() }
    }

    #[test]
    fn exec_lines_lose_their_field_codes() {
        let e = entry("dolphin --new-window %U");
        assert_eq!(exec_args(&e.exec, &e), ["dolphin", "--new-window"]);
        let e = entry(r#""/opt/My App/app" --name="%c" %% %F"#);
        assert_eq!(exec_args(&e.exec, &e), ["/opt/My App/app", "--name=Files", "%"]);
        let e = entry("app %i");
        assert_eq!(exec_args(&e.exec, &e), ["app", "--icon", "org.kde.dolphin"]);
    }

    #[test]
    fn programs_are_found_past_env_and_flatpak() {
        let args = |s: &str| s.split(' ').map(str::to_owned).collect::<Vec<_>>();
        assert_eq!(program_of(&args("/usr/bin/firefox %u")), "firefox");
        assert_eq!(program_of(&args("env GDK_BACKEND=x11 spotify")), "spotify");
        assert_eq!(program_of(&args("/usr/bin/flatpak run --branch=stable --arch=x86_64 com.spotify.Client")), "com.spotify.client");
        assert!(program_file(&entry("sh -c true")).is_some_and(|p| p.ends_with("sh")));
        assert_eq!(program_file(&entry("/usr/bin/flatpak run org.x.Y")), None);
    }

    #[test]
    fn entries_are_read_with_their_names_and_rules() {
        let dir = std::env::temp_dir().join(format!("glassbar-desktop-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let f = dir.join("a.desktop");
        std::fs::write(&f, "[Desktop Entry]\nType=Application\nName=Game\\sCentre\nExec=sh -c true\nStartupWMClass=GameCentre\nNoDisplay=false\n\n[Desktop Action x]\nName=Other\n").expect("write");
        let e = parse(&f, "a").expect("an application");
        assert_eq!((e.name.as_str(), e.wm_class.as_str(), e.hidden), ("Game Centre", "GameCentre", false));
        for (text, why) in [("[Desktop Entry]\nType=Link\nName=Site\nURL=https://example.com\n", "links are not applications"), ("[Desktop Entry]\nType=Application\nName=X\nExec=x\nHidden=true\n", "hidden means deleted"), ("[Desktop Entry]\nType=Application\nName=X\nExec=x\nTryExec=no-such-program-here\n", "not installed")] {
            std::fs::write(&f, text).expect("write");
            assert!(parse(&f, "a").is_none(), "{why}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn theme_files_are_read_by_group() {
        let t = "[General]\nTheme=no\n[Icons]\nTheme = breeze-dark\nOther=1\n";
        assert_eq!(ini_value(t, "[Icons]", "Theme").as_deref(), Some("breeze-dark"));
        assert_eq!(ini_value(t, "[Icons]", "Nothing"), None);
        let new = "[General]\nTheme=no\n[Icons]\nTheme=oxygen\nOther=1\n";
        assert_eq!(with_ini_value(t, "[Icons]", "Theme", Some("oxygen")), new);
        assert_eq!(with_ini_value(new, "[Icons]", "Theme", None), "[General]\nTheme=no\n[Icons]\nOther=1\n");
        assert_eq!(with_ini_value("[A]\nx=1", "[B]", "y", Some("2")), "[A]\nx=1\n\n[B]\ny=2\n");
        assert_eq!(with_ini_value("", "[B]", "y", Some("2")), "[B]\ny=2\n");
        let dock = |vector, size| worth(vector, size, false);
        assert!(dock(true, 48) > dock(false, 256) && dock(false, 512) > dock(true, 48) && dock(false, 64) < dock(true, 16));
        let tray = |vector, size| worth(vector, size, true);
        assert!(tray(true, 22) > tray(true, 48) && tray(true, 256) > tray(false, 48) && tray(false, 48) > tray(false, 256) && tray(false, 256) > tray(false, 32));
    }

    #[test]
    fn small_icons_fill_their_square() {
        let mut p = image::RgbaImage::new(128, 128);
        for (x, y) in (48..80).flat_map(|x| (48..80).map(move |y| (x, y))) {
            p.put_pixel(x, y, image::Rgba([255, 0, 0, 255]));
        }
        let q = fill_frame(p.clone());
        assert_eq!(q.dimensions(), (36, 36), "32 pixels and a little room");
        assert_eq!(q.get_pixel(18, 18).0, [255, 0, 0, 255]);
        let full = image::RgbaImage::from_pixel(64, 64, image::Rgba([1, 2, 3, 255]));
        assert_eq!(fill_frame(full.clone()), full);
    }
}
