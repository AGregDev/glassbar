//! Liquid glass for the dock.
//!
//! The dock sits in the strip Glassbar keeps free of windows, so what is behind it is the
//! desktop wallpaper. Glassbar draws that part of the wallpaper itself, blurred, brighter in
//! colour, and bent at the edges like a thick pane of glass, with a rim of light. The result is
//! one premultiplied picture with smooth, anti-aliased corners: no window region and no system
//! blur, so no stepped edges.
//!
//! The wallpaper is read once per screen (and again when it changes); the dock's picture is
//! made again only when its size or place changes. Both are plain loops over a few hundred
//! thousand pixels: a few milliseconds.

use crate::glass::Screen;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::core::*;

/// The blurred wallpaper behind a band along the bottom of a screen: from `y` (screen pixels)
/// to the screen's bottom, across its whole width. Rows of BGRA, opaque.
pub struct Backdrop {
    pub x: i32,
    pub y: i32,
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Position {
    Fill,
    Fit,
    Stretch,
    Center,
    Tile,
}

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
fn wallpaper(_screen: &Screen) -> (Option<String>, Position, [u8; 3]) {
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

/// Reads the wallpaper behind the band of `screen` from `top` to `bottom` (screen pixels), and
/// blurs it.
pub fn backdrop(screen: &Screen, top: i32, bottom: i32) -> Backdrop {
    let a = screen.area;
    let (sw, sh) = ((a.right - a.left).max(1) as usize, (a.bottom - a.top).max(1) as usize);
    let y0 = (top - a.top).clamp(0, sh as i32 - 1) as usize;
    let y1 = ((bottom - a.top).clamp(y0 as i32 + 1, sh as i32)) as usize;
    let h = y1 - y0;
    let (path, fit, bg) = wallpaper(screen);
    let mut px = vec![0u8; sw * h * 4];
    for p in px.as_chunks_mut::<4>().0 {
        p.copy_from_slice(&[bg[0], bg[1], bg[2], 255]);
    }
    if let Some(path) = path {
        let _ = paint_wallpaper(&path, fit, sw, sh, y0, y1, &mut px);
    }
    blur(&mut px, sw, h, (10.0 * screen.scale) as usize);
    Backdrop { x: a.left, y: a.top + y0 as i32, w: sw, h, px }
}

/// Draws the wallpaper, fitted to a `sw` x `sh` screen as Windows does, into `out` (the rows
/// from `y0` to `y1`).
fn paint_wallpaper(path: &str, fit: Position, sw: usize, sh: usize, y0: usize, y1: usize, out: &mut [u8]) -> Result<()> {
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

/// Three box blurs one after the other (close to a Gaussian), across and then down.
fn blur(px: &mut [u8], w: usize, h: usize, r: usize) {
    if r == 0 || w == 0 || h == 0 {
        return;
    }
    let mut tmp = vec![0u8; px.len()];
    for _ in 0..3 {
        box_pass(px, &mut tmp, w, h, r, 4, w * 4);
        box_pass(&tmp, px, h, w, r, w * 4, 4);
    }
}

/// One box blur along lines: `n` samples per line `step` bytes apart, lines `stride` apart.
fn box_pass(src: &[u8], dst: &mut [u8], n: usize, lines: usize, r: usize, step: usize, stride: usize) {
    let span = (2 * r + 1) as u32;
    for l in 0..lines {
        let base = l * stride;
        let at = |i: isize, c: usize| src[base + (i.clamp(0, n as isize - 1) as usize) * step + c] as u32;
        for c in 0..3 {
            let mut sum: u32 = (-(r as isize)..=r as isize).map(|i| at(i, c)).sum();
            for i in 0..n {
                dst[base + i * step + c] = (sum / span) as u8;
                sum += at(i as isize + r as isize + 1, c);
                sum -= at(i as isize - r as isize, c);
            }
        }
        for i in 0..n {
            dst[base + i * step + 3] = 255;
        }
    }
}

/// Bilinear sample of the backdrop at screen point (x, y), as 0..1 RGB.
fn sample(b: &Backdrop, x: f32, y: f32) -> [f32; 3] {
    let fx = (x - b.x as f32 - 0.5).clamp(0.0, (b.w - 1) as f32);
    let fy = (y - b.y as f32 - 0.5).clamp(0.0, (b.h - 1) as f32);
    let (x0, y0) = (fx as usize, fy as usize);
    let (x1, y1) = ((x0 + 1).min(b.w - 1), (y0 + 1).min(b.h - 1));
    let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
    let p = |x: usize, y: usize, c: usize| b.px[(y * b.w + x) * 4 + c] as f32 / 255.0;
    let mut out = [0.0; 3];
    // BGRA to RGB.
    for (k, c) in [2usize, 1, 0].into_iter().enumerate() {
        let top = p(x0, y0, c) * (1.0 - tx) + p(x1, y0, c) * tx;
        let bot = p(x0, y1, c) * (1.0 - tx) + p(x1, y1, c) * tx;
        out[k] = top * (1.0 - ty) + bot * ty;
    }
    out
}

fn smooth(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The pane's shape and light: a `w` x `h` rounded rectangle with corners of `radius` pixels.
struct Pane {
    hw: f32,
    hh: f32,
    r: f32,
    h: f32,
    /// The curved band along the edge, and how far it bends what is behind it.
    band: f32,
    bend: f32,
    rim_w: f32,
    s: f32,
}

/// One point of the pane.
struct At {
    /// How much of the pixel the pane covers (anti-aliased edge).
    cover: f32,
    /// The outward direction of the nearest edge.
    nx: f32,
    ny: f32,
    /// 1 at the edge, 0 past the curved band.
    t: f32,
    /// How far outward the pane shows what is behind it.
    off: f32,
    /// The rim and sheen's light, 0 to 1.
    light: f32,
}

impl Pane {
    fn new(w: usize, h: usize, radius: f32, s: f32) -> Pane {
        Pane::with(w as f32, h as f32, radius, s, 22.0 * s, 26.0 * s)
    }

    fn with(w: f32, h: f32, radius: f32, s: f32, band: f32, bend: f32) -> Pane {
        let (hw, hh) = (w / 2.0, h / 2.0);
        Pane { hw, hh, r: radius.min(hh).min(hw), h, band: band.min(hh * 0.95), bend, rim_w: 1.6 * s.max(1.0), s }
    }

    fn at(&self, px: f32, py: f32) -> Option<At> {
        let (dx, dy) = (px - self.hw, py - self.hh);
        let (qx, qy) = (dx.abs() - (self.hw - self.r), dy.abs() - (self.hh - self.r));
        let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - self.r;
        let d = -outside;
        let cover = (d + 0.5).clamp(0.0, 1.0);
        if cover <= 0.0 {
            return None;
        }
        let (nx, ny) = if qx > 0.0 && qy > 0.0 {
            let l = (qx * qx + qy * qy).sqrt().max(1e-3);
            (qx / l * dx.signum(), qy / l * dy.signum())
        } else if qx > qy {
            (dx.signum(), 0.0)
        } else {
            (0.0, dy.signum())
        };
        // Near the edge the pane is curved: it shows what lies a little beyond the edge.
        let t = (1.0 - d / self.band).clamp(0.0, 1.0);
        let off = t * t * self.bend;
        // Light falls from the top left; its reflection shows on the top-left and bottom-right
        // edges.
        let (lx, ly) = (-0.62f32, -0.78f32);
        let facing = nx * lx + ny * ly;
        let lit = facing.max(0.0).powi(2) + 0.7 * (-facing).max(0.0).powi(2);
        // A bright outer rim, and a fainter second one just inside it (the pane's far side).
        let s = self.s;
        let rim = (1.0 - smooth(0.0, self.rim_w, d)) * (0.22 + 0.78 * lit);
        let inner = (1.0 - smooth(0.0, 1.2 * s, (d - 3.2 * s).abs())) * 0.22 * lit;
        let glow = t.powi(2) * (0.05 + 0.12 * lit);
        let sheen = 0.08 * (1.0 - py / self.h).powi(3);
        let light = (rim + inner + glow + sheen).min(1.0);
        Some(At { cover, nx, ny, t, off, light })
    }
}

/// A pane of liquid glass inside its window: the pane's place at rest (`x`, `y`, `w`, `h`,
/// window pixels), its corners, how thick its curved edge is (`band`) and how far that edge
/// bends what is behind it (`bend`), and a swell of its top edge: `swell` pixels up at `at`,
/// about `spread` wide (the pointer's weight pulling the liquid).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub radius: f32,
    pub band: f32,
    pub bend: f32,
    pub swell: f32,
    pub at: f32,
    pub spread: f32,
}

impl Shape {
    /// A pane filling a `w` x `h` window `room` pixels below its top, at screen scale `s`, with
    /// the dock's thick edge (`bold`) or the panels' thinner one.
    pub fn new(room: f32, w: f32, h: f32, radius: f32, s: f32, bold: bool) -> Shape {
        let (band, bend) = if bold { (30.0 * s, 40.0 * s) } else { (24.0 * s, 30.0 * s) };
        Shape { x: 0.0, y: room, w, h, radius, band, bend, swell: 0.0, at: w / 2.0, spread: 70.0 * s }
    }

    /// How far up the top edge is at `px` (0 away from the swell, and at the corners).
    pub fn lift(&self, px: f32) -> f32 {
        if self.swell.abs() < 0.01 {
            return 0.0;
        }
        // The swell's middle stays off the corners (it slides along the straight part), and it
        // fades to nothing at the pane's two ends, so a corner bends with it instead of snapping.
        let r = self.radius.min(self.w / 2.0);
        let at = self.at.clamp(self.x + 1.5 * r, (self.x + self.w - 1.5 * r).max(self.x + 1.5 * r));
        let k = (px - at) / self.spread;
        let edge = (px - self.x).min(self.x + self.w - px).max(0.0);
        self.swell * (-k * k).exp() * smooth(0.0, r * 2.5, edge)
    }

    /// The outline, as points around it (top edge sampled every 2 px, corners every few
    /// degrees), for the mask that cuts the glass.
    pub fn outline(&self) -> Vec<(f32, f32)> {
        let (x0, y0, x1, y1, r) = (self.x, self.y, self.x + self.w, self.y + self.h, self.radius.min(self.h / 2.0).min(self.w / 2.0));
        let mut pts = Vec::with_capacity(512);
        let arc = |pts: &mut Vec<(f32, f32)>, cx: f32, cy: f32, from: f32| {
            for k in 0..=12 {
                let a = (from + 90.0 * k as f32 / 12.0).to_radians();
                let (px, py) = (cx + r * a.cos(), cy + r * a.sin());
                // A top corner rises with the swell next to it (fully at its top, not at its side).
                let up = if py < y0 + r { self.lift(px) * (y0 + r - py) / r } else { 0.0 };
                pts.push((px, py - up));
            }
        };
        arc(&mut pts, x0 + r, y0 + r, 180.0);
        let mut px = x0 + r;
        while px < x1 - r {
            pts.push((px, y0 - self.lift(px)));
            px += 2.0;
        }
        arc(&mut pts, x1 - r, y0 + r, 270.0);
        arc(&mut pts, x1 - r, y1 - r, 0.0);
        arc(&mut pts, x0 + r, y1 - r, 90.0);
        pts
    }

    /// The pane at rest, for a point of the window: each column of the swollen pane is the
    /// same column at rest, stretched up to its lifted top.
    fn rest_point(&self, px: f32, py: f32) -> (f32, f32) {
        let up = self.lift(px);
        let top = self.y - up;
        ((px - self.x), (py - top) * self.h / (self.h + up))
    }
}

/// A pane's two glass maps (see `glass_maps`): how it bends, and its light.
pub type Maps = (Vec<u8>, Vec<u8>);

/// The glass's two maps for a `ww` x `wh` window, as premultiplied BGRA rows:
/// - how far it bends what is behind it, for Direct2D's displacement map: red the sideways
///   shift and green the vertical one, 0.5 meaning none, `scale` pixels per full step;
/// - its light (rim, a fainter inner rim, glow along the edge, a sheen from the top), white.
pub fn glass_maps(ww: usize, wh: usize, shape: &Shape, s: f32, scale: f32) -> (Vec<u8>, Vec<u8>) {
    // Opaque (alpha 255), so Direct2D reads the shifts as they are.
    let mut bend: Vec<u8> = (0..ww * wh * 4).map(|k| if k % 4 == 3 { 255 } else { 128 }).collect();
    let mut light = vec![0u8; ww * wh * 4];
    maps_cols(ww, wh, shape, s, scale, &mut bend, &mut light, 0, ww);
    (bend, light)
}

/// The maps of `shape` swollen, from the maps of the same pane at rest (`rest`): only the
/// columns the swell reaches are made again (a few hundred, not the whole dock, each frame).
pub fn swell_maps(ww: usize, wh: usize, shape: &Shape, s: f32, scale: f32, rest: &(Vec<u8>, Vec<u8>)) -> (Vec<u8>, Vec<u8>) {
    let (mut bend, mut light) = rest.clone();
    let reach = 3.0 * shape.spread;
    let c0 = (shape.at - reach).max(0.0) as usize;
    let c1 = ((shape.at + reach).max(0.0) as usize).min(ww);
    if shape.swell.abs() >= 0.01 && c0 < c1 {
        // Cleared first: the swollen pane covers rows the resting one did not, and less of others.
        for row in 0..wh {
            for col in c0..c1 {
                let o = (row * ww + col) * 4;
                bend[o..o + 4].copy_from_slice(&[128, 128, 128, 255]);
                light[o..o + 4].copy_from_slice(&[0, 0, 0, 0]);
            }
        }
        maps_cols(ww, wh, shape, s, scale, &mut bend, &mut light, c0, c1);
    }
    (bend, light)
}

#[allow(clippy::too_many_arguments)]
fn maps_cols(ww: usize, wh: usize, shape: &Shape, s: f32, scale: f32, bend: &mut [u8], light: &mut [u8], c0: usize, c1: usize) {
    let pane = Pane::with(shape.w, shape.h, shape.radius, s, shape.band, shape.bend);
    let enc = |v: f32| ((0.5 + v / scale).clamp(0.0, 1.0) * 255.0).round() as u8;
    for row in 0..wh {
        for col in c0..c1 {
            let (rx, ry) = shape.rest_point(col as f32 + 0.5, row as f32 + 0.5);
            if let Some(p) = pane.at(rx, ry) {
                let o = (row * ww + col) * 4;
                bend[o + 2] = enc(p.nx * p.off);
                bend[o + 1] = enc(p.ny * p.off);
                let a = (p.light * p.cover * 255.0).round() as u8;
                light[o..o + 4].copy_from_slice(&[a, a, a, a]);
            }
        }
    }
}

/// How far, at most, any pane bends what is behind it (pixels): the displacement maps' scale
/// is twice this, plus a little.
pub fn bend_scale(s: f32) -> f32 {
    2.0 * 40.0 * s + 2.0
}
/// The dock's glass: a `w` x `h` window at screen point (`wx`, `wy`) with corners of `radius`
/// pixels, as premultiplied BGRA rows.
pub fn compose(b: &Backdrop, wx: i32, wy: i32, w: usize, h: usize, radius: f32, s: f32) -> Vec<u8> {
    let mut out = vec![0u8; w * h * 4];
    if w == 0 || h == 0 || b.w == 0 || b.h == 0 {
        return out;
    }
    // How bright the wallpaper is behind the dock: brighter wallpaper, darker glass, so white
    // text and icons stay readable.
    let mut lum = 0.0;
    let mut n = 0.0;
    for y in (0..h).step_by(4) {
        for x in (0..w).step_by(4) {
            let c = sample(b, wx as f32 + x as f32, wy as f32 + y as f32);
            lum += 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
            n += 1.0;
        }
    }
    let lum = if n > 0.0 { lum / n } else { 0.3 };
    let keep = 0.90 - 0.36 * lum;
    let pane = Pane::new(w, h, radius, s);
    for y in 0..h {
        for x in 0..w {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let Some(p) = pane.at(px, py) else { continue };
            let cover = p.cover;
            let (nx, ny, off, t) = (p.nx, p.ny, p.off, p.t);
            // Light of different colours bends a little differently: a faint fringe at the edge.
            let fringe = 1.0 + 0.10 * t;
            let (sx, sy) = (wx as f32 + px, wy as f32 + py);
            let red = sample(b, sx + nx * off * fringe, sy + ny * off * fringe);
            let mid = sample(b, sx + nx * off, sy + ny * off);
            let blue = sample(b, sx + nx * off / fringe, sy + ny * off / fringe);
            let mut c = [red[0], mid[1], blue[2]];
            let l = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
            let light = p.light;
            for v in &mut c {
                // Richer colour, toned down, then lit.
                let sat = (l + (*v - l) * 1.45).clamp(0.0, 1.0);
                let toned = sat * keep + 0.025;
                *v = toned + (1.0 - toned) * light;
            }
            let o = (y * w + x) * 4;
            out[o] = (c[2] * cover * 255.0).round() as u8;
            out[o + 1] = (c[1] * cover * 255.0).round() as u8;
            out[o + 2] = (c[0] * cover * 255.0).round() as u8;
            out[o + 3] = (cover * 255.0).round() as u8;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(c: u8) -> Backdrop {
        Backdrop { x: 0, y: 0, w: 64, h: 32, px: vec![c; 64 * 32 * 4] }
    }

    #[test]
    fn corners_are_clear_and_middle_is_solid() {
        let g = compose(&flat(128), 8, 4, 40, 20, 8.0, 1.0);
        assert_eq!(g[3], 0, "the corner pixel is outside the rounded shape");
        let mid = (10 * 40 + 20) * 4;
        assert_eq!(g[mid + 3], 255);
        // An edge pixel in the middle of the top side is partly covered or full, never empty.
        assert!(g[(20) * 4 + 3] > 0);
    }

    /// Writes the glass made from this PC's wallpaper to `%TEMP%\glassbar-glass.bgra` (raw BGRA,
    /// 1000 x 64, over a mid grey), to look at while working on the look.
    /// `cargo test glass_sample -- --ignored`
    #[test]
    #[ignore]
    fn glass_sample() {
        // SAFETY: COM for this test thread.
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let screen = crate::glass::screens()[0];
        let (w, h) = (1000usize, 64usize);
        let x = screen.area.left + (screen.area.right - screen.area.left - w as i32) / 2;
        let y = screen.area.bottom - 8 - h as i32;
        let b = backdrop(&screen, y - 40, screen.area.bottom);
        let g = compose(&b, x, y, w, h, 22.0, 1.0);
        // Over grey, so the corners show.
        let mut out = Vec::with_capacity(g.len());
        for p in g.as_chunks::<4>().0 {
            let a = p[3] as u32;
            for c in &p[..3] {
                out.push((*c as u32 + 128 * (255 - a) / 255) as u8);
            }
            out.push(255);
        }
        std::fs::write(std::env::temp_dir().join("glassbar-glass.bgra"), out).unwrap();
    }

    #[test]
    fn blur_keeps_a_flat_colour() {
        let mut b = flat(90);
        blur(&mut b.px, b.w, b.h, 3);
        assert!(b.px.as_chunks::<4>().0.iter().all(|p| p[0] == 90 && p[3] == 255));
    }
}
