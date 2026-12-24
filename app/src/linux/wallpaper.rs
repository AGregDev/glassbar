//! The desktop's wallpaper on Plasma: which picture, how it is fitted, and reading the part of it
//! behind the dock. `liquid.rs` blurs it and makes the glass from it, where KWin gives no live
//! picture.

use crate::glass::{self, Screen};
use crate::linux::{desktop, plasma};
use crate::liquid::Position;
use image::imageops::{self, FilterType};
use std::path::{Path, PathBuf};

/// The wallpaper's file, how it is fitted, and the colour around it (BGR), as this screen's
/// desktop says.
pub fn wallpaper(screen: &Screen) -> (Option<String>, Position, [u8; 3]) {
    // A QA run is given a picture to stand in for the wallpaper, and shows nothing of this PC's.
    if crate::qa() {
        return (std::env::var("GLASSBAR_WALLPAPER").ok(), Position::Fill, [0x24, 0x20, 0x20]);
    }
    let n = glass::screens().iter().position(|s| s.handle == screen.handle).unwrap_or(0);
    let Some(w) = plasma::wallpaper(n) else { return (None, Position::Fill, [0x24, 0x20, 0x20]) };
    let a = screen.area;
    let file = (w.plugin != "org.kde.color").then(|| picture(&w.image, (a.right - a.left, a.bottom - a.top), dark())).flatten();
    // (Qt's numbers for how a picture fills its place.)
    let fit = match w.fill {
        0 => Position::Stretch,
        1 => Position::Fit,
        3..=5 => Position::Tile,
        6 => Position::Center,
        _ => Position::Fill,
    };
    (file.map(|f| f.to_string_lossy().into_owned()), fit, w.color)
}

/// Whether the person's colours are dark: some wallpapers have a second set of pictures for that.
fn dark() -> bool {
    let c = desktop::kde_setting("kdeglobals", "[Colors:Window]", "BackgroundNormal").unwrap_or_default();
    let c: Vec<u32> = c.split(',').filter_map(|n| n.trim().parse().ok()).collect();
    // (The weights and the limit are those of Plasma's own test.)
    matches!(c[..], [r, g, b, ..] if (r * 11 + g * 16 + b * 5) / 32 < 192)
}

/// The file Plasma shows for a wallpaper setting: a picture, or a folder with one picture for
/// each screen size. Nothing set means the global theme's own.
fn picture(setting: &str, screen: (i32, i32), dark: bool) -> Option<PathBuf> {
    let (at, variant) = setting.split_once('#').unwrap_or((setting, ""));
    let path = match at {
        "" => own_wallpaper()?,
        p if p.starts_with("file:") => PathBuf::from(crate::os::file_of(p)?),
        p => PathBuf::from(p),
    };
    if path.is_file() {
        return Some(path);
    }
    let dark = variant.contains("dark") || (dark && !variant.contains("light"));
    let best = |folder: &str| {
        let files = std::fs::read_dir(path.join("contents").join(folder)).into_iter().flatten().flatten().map(|e| e.path());
        files.filter_map(|p| Some((distance(size_of(&p)?, screen), p))).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, p)| p)
    };
    dark.then(|| best("images_dark")).flatten().or_else(|| best("images"))
}

/// The size a picture's name gives ("2560x1600.png").
fn size_of(p: &Path) -> Option<(i32, i32)> {
    let (w, h) = p.file_stem()?.to_str()?.split_once('x')?;
    Some((w.parse().ok()?, h.parse().ok()?)).filter(|(w, h)| *w > 0 && *h > 0)
}

/// How badly a picture's size suits a screen, by Plasma's own measure: another shape counts most,
/// then a size that must be enlarged.
fn distance(size: (i32, i32), screen: (i32, i32)) -> f64 {
    let shape = |(w, h): (i32, i32)| f64::from(w) / f64::from(h.max(1));
    let wider = f64::from(size.0 - screen.0);
    (shape(size) - shape(screen)).abs() * 25000.0 + if wider >= 0.0 { wider } else { -wider * 2.0 }
}

/// The wallpaper of the person's global theme.
fn own_wallpaper() -> Option<PathBuf> {
    let theme = desktop::kde_setting("kdeglobals", "[KDE]", "LookAndFeelPackage").unwrap_or_else(|| "org.kde.breeze.desktop".into());
    let find = |rest: &str| desktop::data_dirs().into_iter().map(|d| d.join(rest)).find(|p| p.exists());
    let named = find(&format!("plasma/look-and-feel/{theme}/contents/defaults")).and_then(|f| desktop::ini_value(&std::fs::read_to_string(f).ok()?, "[Wallpaper]", "Image"));
    named.and_then(|n| find(&format!("wallpapers/{n}"))).or_else(|| find("wallpapers/Next"))
}

/// Draws the wallpaper, fitted to a `sw` x `sh` screen as Plasma does, into `out` (the rows from
/// `y0` to `y1`, BGRA).
pub fn paint_wallpaper(path: &str, fit: Position, sw: usize, sh: usize, y0: usize, y1: usize, out: &mut [u8]) -> Result<(), String> {
    let img = image::ImageReader::open(path).and_then(image::ImageReader::with_guessed_format).map_err(|e| e.to_string())?.decode().map_err(|e| e.to_string())?.into_rgb8();
    let (iw, ih) = (img.width() as f32, img.height() as f32);
    let (fw, fh) = (sw as f32 / iw, sh as f32 / ih);
    // The picture's size on the screen, and its top-left corner.
    let (dw, dh) = match fit {
        Position::Fill => (iw * fw.max(fh), ih * fw.max(fh)),
        Position::Fit => (iw * fw.min(fh), ih * fw.min(fh)),
        Position::Stretch => (sw as f32, sh as f32),
        Position::Center | Position::Tile => (iw, ih),
    };
    let (dw, dh) = (dw.round().max(1.0), dh.round().max(1.0));
    let mut put = |x: usize, y: usize, c: &image::Rgb<u8>| {
        let at = (y * sw + x) * 4;
        out[at..at + 4].copy_from_slice(&[c.0[2], c.0[1], c.0[0], 255]);
    };
    if fit == Position::Tile {
        for y in y0..y1 {
            for x in 0..sw {
                put(x, y - y0, img.get_pixel(x as u32 % img.width(), y as u32 % img.height()));
            }
        }
        return Ok(());
    }
    // Only the band: the part of the picture that overlaps it.
    let (ox, oy) = ((sw as i32 - dw as i32) / 2, (sh as i32 - dh as i32) / 2);
    let (left, right) = (ox.max(0), (ox + dw as i32).min(sw as i32));
    let (top, bottom) = (oy.max(y0 as i32), (oy + dh as i32).min(y1 as i32));
    if right <= left || bottom <= top {
        return Ok(());
    }
    let (kx, ky) = (iw / dw, ih / dh);
    let (x, y) = (((left - ox) as f32 * kx) as u32, ((top - oy) as f32 * ky) as u32);
    let (w, h) = (((right - left) as f32 * kx).ceil() as u32, ((bottom - top) as f32 * ky).ceil() as u32);
    let part = imageops::crop_imm(&img, x, y, w.max(1), h.max(1)).to_image();
    let part = imageops::resize(&part, (right - left) as u32, (bottom - top) as u32, FilterType::Triangle);
    for (x, y, c) in part.enumerate_pixels() {
        put(left as usize + x as usize, top as usize - y0 + y as usize, c);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picture_for_this_screen_is_taken() {
        let dir = std::env::temp_dir().join(format!("glassbar-wallpaper-{}", std::process::id()));
        for f in ["images/1024x768.png", "images/2560x1440.png", "images/5120x2880.png", "images/readme.txt", "images_dark/1920x1080.png"] {
            let p = dir.join("contents").join(f);
            std::fs::create_dir_all(p.parent().expect("a folder")).expect("folders");
            std::fs::write(p, "").expect("a file");
        }
        let name = |setting: &str, screen, dark| picture(setting, screen, dark).and_then(|p| Some(p.strip_prefix(dir.join("contents")).ok()?.to_string_lossy().into_owned()));
        let at = dir.to_string_lossy().into_owned();
        assert_eq!(name(&at, (1920, 1080), false).as_deref(), Some("images/2560x1440.png"));
        assert_eq!(name(&format!("file://{at}/"), (3840, 2160), false).as_deref(), Some("images/5120x2880.png"));
        assert_eq!(name(&at, (800, 600), false).as_deref(), Some("images/1024x768.png"));
        assert_eq!(name(&at, (800, 600), true).as_deref(), Some("images_dark/1920x1080.png"));
        assert_eq!(name(&format!("{at}#light"), (800, 600), true).as_deref(), Some("images/1024x768.png"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn only_the_rows_behind_the_dock_are_drawn() {
        let file = std::env::temp_dir().join(format!("glassbar-wallpaper-{}.png", std::process::id()));
        // Red above, blue below: on a wide screen the middle of the picture shows.
        image::RgbImage::from_fn(40, 40, |_, y| if y < 20 { image::Rgb([255, 0, 0]) } else { image::Rgb([0, 0, 255]) }).save(&file).expect("a picture");
        let path = file.to_string_lossy();
        let mut out = vec![9u8; 80 * 10 * 4];
        paint_wallpaper(&path, Position::Fill, 80, 40, 30, 40, &mut out).expect("drawn");
        assert!(out.as_chunks::<4>().0.iter().all(|p| *p == [255, 0, 0, 255]), "blue, as BGRA");
        let mut out = vec![9u8; 80 * 40 * 4];
        paint_wallpaper(&path, Position::Center, 80, 40, 0, 40, &mut out).expect("drawn");
        let at = |x: usize, y: usize| &out[(y * 80 + x) * 4..][..4];
        assert_eq!((at(0, 0), at(40, 2), at(40, 38)), (&[9, 9, 9, 9][..], &[0, 0, 255, 255][..], &[255, 0, 0, 255][..]));
        let _ = std::fs::remove_file(&file);
        assert!(paint_wallpaper(&path, Position::Fill, 80, 40, 0, 40, &mut out).is_err());
    }
}
