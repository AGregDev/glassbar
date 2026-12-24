//! The user's wallpaper on Windows: which picture, how it is fitted, and reading the part of it
//! behind the dock (WIC). `liquid.rs` blurs it and makes the glass from it.

use crate::glass::Screen;
use crate::liquid::Position;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::core::*;

/// A text value under HKEY_CURRENT_USER.
fn user_text(key: &str, name: &str) -> Option<String> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    let mut buf = [0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    // SAFETY: reads into a local buffer of the size given.
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(name), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut size)) };
    if r.is_err() {
        return None;
    }
    let n = (size as usize / 2).saturating_sub(1).min(buf.len());
    Some(String::from_utf16_lossy(&buf[..n]))
}

/// The wallpaper file, how Windows fits it, and the colour around it (BGR), as the user's
/// settings say. Read from the registry, not from Explorer: no cross-process call.
pub fn wallpaper(_screen: &Screen) -> (Option<String>, Position, [u8; 3]) {
    // A QA run can be given a picture to stand in for the wallpaper (qa\media.ps1 uses its own
    // backdrop, so README pictures show nothing of this PC's).
    if crate::qa()
        && let Ok(p) = std::env::var("GLASSBAR_WALLPAPER")
    {
        return (Some(p), Position::Fill, [0, 0, 0]);
    }
    let path = user_text("Control Panel\\Desktop", "WallPaper").filter(|s| !s.is_empty());
    let tile = user_text("Control Panel\\Desktop", "TileWallpaper").as_deref() == Some("1");
    let fit = match user_text("Control Panel\\Desktop", "WallpaperStyle").as_deref() {
        _ if tile => Position::Tile,
        Some("6") => Position::Fit,
        Some("2") => Position::Stretch,
        Some("0") => Position::Center,
        _ => Position::Fill,
    };
    let bg = user_text("Control Panel\\Colors", "Background")
        .and_then(|s| {
            let v: Vec<u8> = s.split_whitespace().filter_map(|n| n.parse().ok()).collect();
            (v.len() == 3).then(|| [v[2], v[1], v[0]])
        })
        .unwrap_or([0x24, 0x20, 0x20]);
    let path = path.filter(|p| std::path::Path::new(p).exists()).or_else(|| {
        // A slideshow or Spotlight: Windows keeps the picture shown last here.
        let t = std::env::var("APPDATA").ok()? + "\\Microsoft\\Windows\\Themes\\TranscodedWallpaper";
        std::path::Path::new(&t).exists().then_some(t)
    });
    (path, fit, bg)
}

/// Draws the wallpaper, fitted to a `sw` x `sh` screen as Windows does, into `out` (the rows
/// from `y0` to `y1`).
pub fn paint_wallpaper(path: &str, fit: Position, sw: usize, sh: usize, y0: usize, y1: usize, out: &mut [u8]) -> Result<()> {
    // SAFETY: WIC objects owned here; buffers sized from the sizes passed to CopyPixels.
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let decoder = wic.CreateDecoderFromFilename(&HSTRING::from(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        let frame = decoder.GetFrame(0)?;
        let (mut iw, mut ih) = (0u32, 0u32);
        frame.GetSize(&mut iw, &mut ih)?;
        if iw == 0 || ih == 0 {
            return Err(Error::from(E_FAIL));
        }
        let (fw, fh) = (sw as f32 / iw as f32, sh as f32 / ih as f32);
        // The picture's size on the screen, and its top-left corner.
        let (dw, dh) = match fit {
            Position::Fill => (iw as f32 * fw.max(fh), ih as f32 * fw.max(fh)),
            Position::Fit => (iw as f32 * fw.min(fh), ih as f32 * fw.min(fh)),
            Position::Stretch => (sw as f32, sh as f32),
            Position::Center | Position::Tile => (iw as f32, ih as f32),
        };
        let (dw, dh) = ((dw.round() as u32).max(1), (dh.round() as u32).max(1));
        let (ox, oy) = if fit == Position::Tile { (0, 0) } else { ((sw as i32 - dw as i32) / 2, (sh as i32 - dh as i32) / 2) };
        let scaler = wic.CreateBitmapScaler()?;
        scaler.Initialize(&frame, dw, dh, WICBitmapInterpolationModeFant)?;
        let conv = wic.CreateFormatConverter()?;
        conv.Initialize(&scaler, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeMedianCut)?;
        let h = y1 - y0;
        if fit == Position::Tile {
            // Small tiles, repeated: read the whole tile once.
            let mut tile = vec![0u8; (dw * dh * 4) as usize];
            conv.CopyPixels(std::ptr::null(), dw * 4, &mut tile)?;
            for y in 0..h {
                let ty = (y0 + y) % dh as usize;
                for x in 0..sw {
                    let tx = x % dw as usize;
                    let s = (ty * dw as usize + tx) * 4;
                    out[(y * sw + x) * 4..][..4].copy_from_slice(&tile[s..s + 4]);
                }
            }
            return Ok(());
        }
        // Only the band: the part of the picture that overlaps it.
        let left = ox.max(0);
        let right = (ox + dw as i32).min(sw as i32);
        let top = (oy.max(y0 as i32)).max(0);
        let bottom = (oy + dh as i32).min(y1 as i32);
        if right <= left || bottom <= top {
            return Ok(());
        }
        let (cw, ch) = ((right - left) as u32, (bottom - top) as u32);
        let rect = WICRect { X: left - ox, Y: top - oy, Width: cw as i32, Height: ch as i32 };
        let mut part = vec![0u8; (cw * ch * 4) as usize];
        conv.CopyPixels(&rect, cw * 4, &mut part)?;
        for y in 0..ch as usize {
            let oy = top as usize - y0 + y;
            let dst = (oy * sw + left as usize) * 4;
            out[dst..dst + cw as usize * 4].copy_from_slice(&part[y * cw as usize * 4..(y + 1) * cw as usize * 4]);
        }
        Ok(())
    }
}
