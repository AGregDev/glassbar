//! Drawing on Linux, with the same functions as the Windows renderer (`gfx.rs`): tiny-skia on
//! the CPU into one picture per window, handed to KWin through shared memory (`linux/wl.rs`);
//! text from `linux/text.rs` (Figtree through swash), images decoded with `image` on a worker
//! thread at the size they are drawn, and Lucide icons from their SVG paths. The dock's liquid
//! glass is made here too, from the live picture of what is behind it (`linux/behind.rs`).
//!
//! Pictures are kept in BGRA order, which is what Wayland's shared memory takes: tiny-skia gets
//! every colour and every image with red and blue swapped. Blending is the same either way round.

use crate::draw::{PathSink, Pt, icon_path_data, walk_path};
pub use crate::draw::{Align, Color, Fit, Rect};
pub use crate::linux::behind::Behind;
use crate::linux::text::Text;
use crate::os::{RECT, Win};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use tiny_skia as sk;

pub const WM_IMAGE: u32 = 0x8000 + 1; // a decoded image is ready

/// tiny-skia's colour for ours, red and blue swapped (the frame is BGRA).
fn sk_color(c: Color) -> sk::Color {
    let f = |v: f32| v.clamp(0.0, 1.0);
    sk::Color::from_rgba(f(c.2), f(c.1), f(c.0), f(c.3)).unwrap_or(sk::Color::TRANSPARENT)
}

fn paint(c: Color) -> sk::Paint<'static> {
    let mut p = sk::Paint::default();
    p.set_color(sk_color(c));
    p.anti_alias = true;
    p
}

/// `a * b / 255`, rounded.
fn mul(a: u32, b: u32) -> u32 {
    let t = a * b + 128;
    (t + (t >> 8)) >> 8
}

// ---------- Images ----------

#[derive(Clone, PartialEq, Eq, Hash)]
struct ImageKey {
    path: PathBuf,
    w: u32,
    h: u32,
    cover: bool,
}

struct Decoded {
    key: ImageKey,
    pixels: Option<(u32, u32, Vec<u8>)>,
}

enum Slot {
    Loading,
    Ready { px: sk::Pixmap, w: u32, h: u32, ready_at: f64, used: u64 },
    Failed,
}

/// Decodes images at the size they are drawn, off the UI thread.
fn decoder_thread(rx: Receiver<ImageKey>, tx: Sender<Decoded>, notify: isize) {
    for key in rx {
        let pixels = decode(&key);
        if tx.send(Decoded { key, pixels }).is_err() {
            break;
        }
        crate::post(notify, WM_IMAGE, 0);
    }
}

/// The image at `key`'s size (never larger than the file), premultiplied BGRA.
fn decode(key: &ImageKey) -> Option<(u32, u32, Vec<u8>)> {
    let img = image::ImageReader::open(&key.path).ok()?.with_guessed_format().ok()?.decode().ok()?;
    let (sw, sh) = (img.width(), img.height());
    if sw == 0 || sh == 0 {
        return None;
    }
    // Never upscale: draw-time scaling handles small sources.
    let s = if key.cover { (key.w as f32 / sw as f32).max(key.h as f32 / sh as f32) } else { (key.w as f32 / sw as f32).min(key.h as f32 / sh as f32) };
    let s = s.min(1.0);
    let (w, h) = (((sw as f32 * s).round() as u32).max(1), ((sh as f32 * s).round() as u32).max(1));
    let rgba = img.into_rgba8();
    let rgba = if (w, h) == (sw, sh) { rgba } else { image::imageops::thumbnail(&rgba, w, h) };
    let (w, h) = rgba.dimensions();
    let mut px = rgba.into_raw();
    for p in px.as_chunks_mut::<4>().0 {
        let a = u32::from(p[3]);
        let (r, g, b) = (u32::from(p[0]), u32::from(p[1]), u32::from(p[2]));
        p[0] = mul(b, a) as u8;
        p[1] = mul(g, a) as u8;
        p[2] = mul(r, a) as u8;
    }
    Some((w, h, px))
}

// ---------- Paths ----------

/// SVG path data into a tiny-skia path.
#[derive(Default)]
struct Builder {
    pb: sk::PathBuilder,
    open: bool,
}

impl PathSink for Builder {
    fn begin(&mut self, p: Pt) {
        self.pb.move_to(p.0, p.1);
        self.open = true;
    }
    fn end(&mut self, closed: bool) {
        if self.open && closed {
            self.pb.close();
        }
        self.open = false;
    }
    fn line(&mut self, p: Pt) {
        self.pb.line_to(p.0, p.1);
    }
    fn cubic(&mut self, c1: Pt, c2: Pt, p: Pt) {
        self.pb.cubic_to(c1.0, c1.1, c2.0, c2.1, p.0, p.1);
    }
    fn quad(&mut self, c1: Pt, p: Pt) {
        self.pb.quad_to(c1.0, c1.1, p.0, p.1);
    }
    fn arc(&mut self, from: Pt, to: Pt, rx: f32, ry: f32, rotation: f32, large: bool, sweep: bool) {
        arc_to(&mut self.pb, from, to, rx, ry, rotation, large, sweep);
    }
}

/// An SVG elliptical arc as cubic Béziers (SVG 1.1, appendix F.6).
#[allow(clippy::too_many_arguments)]
fn arc_to(pb: &mut sk::PathBuilder, from: Pt, to: Pt, rx: f32, ry: f32, rotation: f32, large: bool, sweep: bool) {
    let (x1, y1, x2, y2) = (from.0 as f64, from.1 as f64, to.0 as f64, to.1 as f64);
    let (mut rx, mut ry) = ((rx as f64).abs(), (ry as f64).abs());
    if rx < 1e-9 || ry < 1e-9 || (x1 == x2 && y1 == y2) {
        pb.line_to(to.0, to.1);
        return;
    }
    let phi = (rotation as f64).to_radians();
    let (cos, sin) = (phi.cos(), phi.sin());
    let (dx, dy) = ((x1 - x2) / 2.0, (y1 - y2) / 2.0);
    let (x1p, y1p) = (cos * dx + sin * dy, -sin * dx + cos * dy);
    let lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
    if lambda > 1.0 {
        rx *= lambda.sqrt();
        ry *= lambda.sqrt();
    }
    let num = rx * rx * ry * ry - rx * rx * y1p * y1p - ry * ry * x1p * x1p;
    let den = rx * rx * y1p * y1p + ry * ry * x1p * x1p;
    let mut coef = if den == 0.0 { 0.0 } else { (num / den).max(0.0).sqrt() };
    if large == sweep {
        coef = -coef;
    }
    let (cxp, cyp) = (coef * rx * y1p / ry, -coef * ry * x1p / rx);
    let (cx, cy) = (cos * cxp - sin * cyp + (x1 + x2) / 2.0, sin * cxp + cos * cyp + (y1 + y2) / 2.0);
    let angle = |ux: f64, uy: f64, vx: f64, vy: f64| {
        let a = (ux * vy - uy * vx).atan2(ux * vx + uy * vy);
        if a.is_nan() { 0.0 } else { a }
    };
    let (ux, uy) = ((x1p - cxp) / rx, (y1p - cyp) / ry);
    let (vx, vy) = ((-x1p - cxp) / rx, (-y1p - cyp) / ry);
    let theta = angle(1.0, 0.0, ux, uy);
    let mut delta = angle(ux, uy, vx, vy);
    if !sweep && delta > 0.0 {
        delta -= std::f64::consts::TAU;
    } else if sweep && delta < 0.0 {
        delta += std::f64::consts::TAU;
    }
    let segments = (delta.abs() / std::f64::consts::FRAC_PI_2).ceil().max(1.0) as usize;
    let step = delta / segments as f64;
    let k = 4.0 / 3.0 * (step / 4.0).tan();
    let point = |t: f64| {
        let (ct, st) = (t.cos(), t.sin());
        (cx + rx * ct * cos - ry * st * sin, cy + rx * ct * sin + ry * st * cos)
    };
    let deriv = |t: f64| {
        let (ct, st) = (t.cos(), t.sin());
        (-rx * st * cos - ry * ct * sin, -rx * st * sin + ry * ct * cos)
    };
    let mut t = theta;
    for i in 0..segments {
        let t2 = t + step;
        let (p1, d1) = (point(t), deriv(t));
        let (p2, d2) = (if i + 1 == segments { (x2, y2) } else { point(t2) }, deriv(t2));
        pb.cubic_to((p1.0 + k * d1.0) as f32, (p1.1 + k * d1.1) as f32, (p2.0 - k * d2.0) as f32, (p2.1 - k * d2.1) as f32, p2.0 as f32, p2.1 as f32);
        t = t2;
    }
}

/// A rectangle with round corners (`radius` 0: square).
fn rounded(r: Rect, radius: f32) -> Option<sk::Path> {
    let rad = radius.min(r.w / 2.0).min(r.h / 2.0).max(0.0);
    if rad <= 0.0 {
        return Some(sk::PathBuilder::from_rect(sk::Rect::from_xywh(r.x, r.y, r.w, r.h)?));
    }
    let k = rad * 0.552_284_8;
    let (x0, y0, x1, y1) = (r.x, r.y, r.right(), r.bottom());
    let mut pb = sk::PathBuilder::new();
    pb.move_to(x0 + rad, y0);
    pb.line_to(x1 - rad, y0);
    pb.cubic_to(x1 - rad + k, y0, x1, y0 + rad - k, x1, y0 + rad);
    pb.line_to(x1, y1 - rad);
    pb.cubic_to(x1, y1 - rad + k, x1 - rad + k, y1, x1 - rad, y1);
    pb.line_to(x0 + rad, y1);
    pb.cubic_to(x0 + rad - k, y1, x0, y1 - rad + k, x0, y1 - rad);
    pb.line_to(x0, y0 + rad);
    pb.cubic_to(x0, y0 + rad - k, x0 + rad - k, y0, x0 + rad, y0);
    pb.close();
    pb.finish()
}

// ---------- Renderer ----------

/// One window Glassbar draws into: its picture, handed to KWin by `end`.
pub struct Surface {
    win: Win,
    px: sk::Pixmap,
}

/// How a window's glass looks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// Blur (standard deviation, pixels).
    pub blur: f32,
    pub saturation: f32,
    /// How much of the colour is kept (the rest goes to dark), and a lift toward white.
    pub keep: f32,
    pub lift: f32,
    /// The bend map's scale (pixels per full step), and how differently red and blue bend from
    /// green (0.1 = 10 %).
    pub scale: f32,
    pub fringe: f32,
}

/// The glass thickened under the pointer: where (window pixels), how wide, how much larger
/// it shows what is behind, and how far it is shown (0..1).
#[derive(Clone, Copy, Debug)]
pub struct Warp {
    pub x: f32,
    pub y: f32,
    pub rx: f32,
    pub ry: f32,
    pub mag: f32,
    pub on: f32,
}

/// What is behind a window, blurred and toned, kept until the picture or the place changes (the
/// pointer's weight moves over the same picture many times a second).
struct Toned {
    /// Whose it is (the bend map's name), the picture's number, where in it, and the look.
    key: String,
    serial: u64,
    at: (i32, i32),
    look: Look,
    /// How far the kept part reaches past the window on every side.
    reach: usize,
    w: usize,
    h: usize,
    px: Vec<u8>,
}

/// Whether something with these bounds needs the clip.
enum Clip {
    Skip,
    Free,
    Mask,
}

pub struct Gfx {
    px: sk::Pixmap,
    /// Axis-aligned clips, each already intersected with the one below, on whole pixels.
    clips: Vec<Rect>,
    /// Masks for the clips last used in this picture (the same few rectangles).
    masks: Vec<(Rect, sk::Mask)>,
    text: Text,
    /// Glyph coverage brightened as DirectWrite's contrast does (`text::contrast_table`).
    contrast: [u8; 256],
    icons: HashMap<(&'static str, bool), Option<sk::Path>>,
    images: HashMap<ImageKey, Slot>,
    image_bytes: u64,
    /// Pictures handed over as pixels (tray icons, window previews, the glass maps), by key.
    raw: HashMap<String, sk::Pixmap>,
    /// The same, fitted to the size they are drawn at (tray icons come much larger).
    fitted: HashMap<String, sk::Pixmap>,
    requests: Sender<ImageKey>,
    decoded: Receiver<Decoded>,
    /// The `images` thread, joined when Glassbar quits.
    decoder: Option<std::thread::JoinHandle<()>>,
    toned: Vec<Toned>,
    frame: u64,
    pub now: f64,
}

/// Decoded pixels kept: icons are small, 32 MB is plenty.
const IMAGE_BUDGET: u64 = 32 * 1024 * 1024;

impl Gfx {
    /// Quitting: the `images` thread ends after the picture it is decoding. Returns the thread
    /// to wait for.
    pub fn stop_decoder(&mut self) -> Option<std::thread::JoinHandle<()>> {
        self.requests = channel().0;
        self.decoder.take()
    }

    /// `font` is Figtree as TrueType.
    pub fn new(notify: Win, font: &'static [u8]) -> Result<Gfx, String> {
        let (requests, rx) = channel::<ImageKey>();
        let (tx, decoded) = channel::<Decoded>();
        let to = crate::os::id(notify);
        let decoder = std::thread::Builder::new().name("images".into()).spawn(move || decoder_thread(rx, tx, to)).map_err(|e| e.to_string())?;
        Ok(Gfx {
            px: sk::Pixmap::new(1, 1).ok_or("no picture")?,
            clips: Vec::new(),
            masks: Vec::new(),
            text: Text::new(font),
            contrast: crate::linux::text::contrast_table(),
            icons: HashMap::new(),
            images: HashMap::new(),
            image_bytes: 0,
            raw: HashMap::new(),
            fitted: HashMap::new(),
            requests,
            decoded,
            decoder: Some(decoder),
            toned: Vec::new(),
            frame: 0,
            now: 0.0,
        })
    }

    pub fn surface(&self, win: Win, width: u32, height: u32) -> Result<Surface, String> {
        Ok(Surface { win, px: sk::Pixmap::new(width.max(1), height.max(1)).ok_or("no picture")? })
    }

    /// Starts a window's picture, all clear, `width` x `height` pixels.
    pub fn begin(&mut self, s: &mut Surface, width: u32, height: u32, now: f64) -> Result<(), String> {
        let (w, h) = (width.max(1), height.max(1));
        if (w, h) == (s.px.width(), s.px.height()) {
            s.px.fill(sk::Color::TRANSPARENT);
        } else {
            s.px = sk::Pixmap::new(w, h).ok_or("no picture")?;
        }
        std::mem::swap(&mut self.px, &mut s.px);
        self.now = now;
        self.frame += 1;
        self.clips.clear();
        self.masks.clear();
        Ok(())
    }

    /// Shows the window's picture.
    pub fn end(&mut self, s: &mut Surface) -> Result<(), String> {
        std::mem::swap(&mut self.px, &mut s.px);
        self.masks.clear();
        // Text layouts not drawn for a while are dropped.
        if self.frame.is_multiple_of(300) {
            self.text.forget(self.frame, false);
        }
        crate::linux::wl::present(s.win, s.px.width(), s.px.height(), s.px.data())
    }

    // ---------- The liquid glass ----------

    pub fn behind_open(&self, area: RECT, band: RECT) -> Option<Behind> {
        Behind::open(area, band)
    }

    /// Asks for another part of the screen. False when it has to be opened again instead.
    pub fn behind_reband(&self, b: &mut Behind, band: RECT) -> bool {
        b.reband(band)
    }

    /// Waits a moment for the first picture of a new band, so a panel opens as glass.
    pub fn behind_seed(&self, b: &mut Behind) {
        b.seed();
    }

    /// Takes the newest picture, if one came. Ok(true) when it changed.
    pub fn behind_poll(&mut self, b: &mut Behind) -> Result<bool, String> {
        b.poll()
    }

    /// Draws what is behind a window as liquid glass, cut to `outline` (window pixels):
    /// - lightly blurred (`look.blur`), richer in colour and toned (`look.keep`) so text stays
    ///   readable;
    /// - bent at its curved edges by the map `map_key` (see `liquid::glass_maps`), red, green
    ///   and blue each by a slightly different amount, so the edges split light into colours;
    /// - thickened under the pointer (`warp`): magnified there, fading out smoothly, no rim;
    /// - lit by `light_key` (rim, glow, sheen).
    ///
    /// (`x`, `y`): the window's corner in the band.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_glass(&mut self, b: &Behind, x: f32, y: f32, outline: &[(f32, f32)], look: &Look, map_key: &str, light_key: &str, warp: Option<Warp>) -> Result<(), String> {
        if outline.len() < 3 {
            return Ok(());
        }
        let (Some(map), Some(light)) = (self.raw.get(map_key), self.raw.get(light_key)) else { return Ok(()) };
        let (w, h) = (self.px.width() as usize, self.px.height() as usize);
        if (map.width() as usize, map.height() as usize) != (w, h) || (light.width() as usize, light.height() as usize) != (w, h) {
            return Ok(());
        }
        // The shape's edge, smooth.
        let mut pb = sk::PathBuilder::new();
        pb.move_to(outline[0].0, outline[0].1);
        for p in &outline[1..] {
            pb.line_to(p.0, p.1);
        }
        pb.close();
        let path = pb.finish().ok_or("no outline")?;
        let mut cut = sk::Mask::new(w as u32, h as u32).ok_or("no mask")?;
        cut.fill_path(&path, sk::FillRule::Winding, true, sk::Transform::identity());
        // What is behind, blurred and toned (again only when it changed).
        let at = (x.round() as i32, y.round() as i32);
        let reach = (look.scale / 2.0 * (1.0 + look.fringe)).ceil() as usize + 2;
        let n = match self.toned.iter().position(|t| t.key == map_key) {
            Some(n) => n,
            None => {
                self.toned.push(Toned { key: map_key.to_owned(), serial: 0, at: (0, 0), look: *look, reach: 0, w: 0, h: 0, px: Vec::new() });
                self.toned.len() - 1
            }
        };
        let t = &mut self.toned[n];
        if (t.serial, t.at, t.look, t.reach, t.w, t.h) != (b.serial(), at, *look, reach, w, h) {
            t.px = toned(b, at, (w, h), reach, look);
            (t.serial, t.at, t.look, t.reach, t.w, t.h) = (b.serial(), at, *look, reach, w, h);
        }
        let t = &self.toned[n];
        let tw = w + 2 * reach;
        // One colour of the toned picture at a point of the window, between its four pixels.
        let pick = |fx: f32, fy: f32, c: usize| -> f32 {
            let fx = (fx + reach as f32).clamp(0.0, (tw - 1) as f32);
            let fy = (fy + reach as f32).clamp(0.0, (h + 2 * reach - 1) as f32);
            let (x0, y0) = (fx as usize, fy as usize);
            let (dx, dy) = (fx - x0 as f32, fy - y0 as f32);
            let (x1, y1) = ((x0 + 1).min(tw - 1), (y0 + 1).min(h + 2 * reach - 1));
            let p = |x: usize, y: usize| f32::from(t.px[(y * tw + x) * 4 + c]);
            (p(x0, y0) * (1.0 - dx) + p(x1, y0) * dx) * (1.0 - dy) + (p(x0, y1) * (1.0 - dx) + p(x1, y1) * dx) * dy
        };
        // Red bends most, blue least: the edge splits light like a prism. (BGRA order.)
        let spread = [1.0 - look.fringe, 1.0, 1.0 + look.fringe];
        let mut glass = vec![0u8; w * h * 4];
        let (map, light, cover) = (map.data(), light.data(), cut.data());
        for row in 0..h {
            for col in 0..w {
                let o = (row * w + col) * 4;
                if cover[row * w + col] == 0 {
                    continue;
                }
                let (mx, my) = (map[o + 2], map[o + 1]);
                if mx == 128 && my == 128 {
                    let i = ((row + reach) * tw + col + reach) * 4;
                    glass[o..o + 4].copy_from_slice(&t.px[i..i + 4]);
                    continue;
                }
                let (dx, dy) = ((f32::from(mx) / 255.0 - 0.5) * look.scale, (f32::from(my) / 255.0 - 0.5) * look.scale);
                for (c, k) in spread.iter().enumerate() {
                    glass[o + c] = pick(col as f32 + dx * k, row as f32 + dy * k, c).round() as u8;
                }
                glass[o + 3] = 255;
            }
        }
        if let Some(wp) = warp.filter(|p| p.on > 0.01) {
            magnify(&mut glass, w, h, &wp);
        }
        // Lit, then cut to the outline.
        let out = self.px.data_mut();
        for (n, &c) in cover.iter().enumerate() {
            if c == 0 {
                continue;
            }
            let o = n * 4;
            let (c, l) = (u32::from(c), u32::from(light[o + 3]));
            for k in 0..3 {
                let lit = u32::from(light[o + k]) + mul(u32::from(glass[o + k]), 255 - l);
                out[o + k] = mul(lit.min(255), c) as u8;
            }
            out[o + 3] = c as u8;
        }
        Ok(())
    }

    // ---------- Pictures given as pixels ----------

    /// A picture given as 32-bit premultiplied BGRA rows, kept under `key` until replaced.
    pub fn put_raw(&mut self, key: &str, w: u32, h: u32, px: &[u8]) {
        if w == 0 || h == 0 || px.len() < (w * h * 4) as usize {
            return;
        }
        let Some(p) = sk::IntSize::from_wh(w, h).and_then(|s| sk::Pixmap::from_vec(px[..(w * h * 4) as usize].to_vec(), s)) else { return };
        self.raw.insert(key.to_owned(), p);
        self.fitted.remove(key);
    }

    pub fn has_raw(&self, key: &str) -> bool {
        self.raw.contains_key(key)
    }

    /// A raw picture's size in pixels.
    pub fn raw_size(&self, key: &str) -> Option<(u32, u32)> {
        self.raw.get(key).map(|p| (p.width(), p.height()))
    }

    pub fn drop_raw(&mut self, key: &str) {
        self.raw.remove(key);
        self.fitted.remove(key);
    }

    /// Draws a picture given with `put_raw`, fitted inside `r`. False when there is none.
    pub fn raw(&mut self, key: &str, r: Rect, opacity: f32) -> bool {
        let Some(src) = self.raw.get(key) else { return false };
        let (bw, bh) = (src.width() as f32, src.height() as f32);
        let s = (r.w / bw).min(r.h / bh);
        let (dw, dh) = ((bw * s).round().max(1.0), (bh * s).round().max(1.0));
        let (x, y) = ((r.x + (r.w - dw) / 2.0).round() as i32, (r.y + (r.h - dh) / 2.0).round() as i32);
        let paint = sk::PixmapPaint { opacity: opacity.clamp(0.0, 1.0), ..sk::PixmapPaint::default() };
        if (dw, dh) == (bw, bh) {
            self.px.draw_pixmap(x, y, src.as_ref(), &paint, sk::Transform::identity(), None);
            return true;
        }
        // Tray icons and previews come larger than they are drawn: shrunk once, smoothly.
        let (fw, fh) = (dw as u32, dh as u32);
        if self.fitted.get(key).is_none_or(|p| (p.width(), p.height()) != (fw, fh)) {
            let Some(img) = image::RgbaImage::from_raw(src.width(), src.height(), src.data().to_vec()) else { return false };
            let small = image::imageops::resize(&img, fw, fh, image::imageops::FilterType::Triangle);
            let Some(p) = sk::IntSize::from_wh(fw, fh).and_then(|s| sk::Pixmap::from_vec(small.into_raw(), s)) else { return false };
            self.fitted.insert(key.to_owned(), p);
        }
        if let Some(p) = self.fitted.get(key) {
            self.px.draw_pixmap(x, y, p.as_ref(), &paint, sk::Transform::identity(), None);
        }
        true
    }

    // ---------- Shapes ----------

    fn clip_for(&self, b: Rect) -> Clip {
        let Some(c) = self.clips.last() else { return Clip::Free };
        if b.right() <= c.x || b.x >= c.right() || b.bottom() <= c.y || b.y >= c.bottom() || c.w <= 0.0 || c.h <= 0.0 {
            Clip::Skip
        } else if b.x >= c.x && b.y >= c.y && b.right() <= c.right() && b.bottom() <= c.bottom() {
            Clip::Free
        } else {
            Clip::Mask
        }
    }

    /// The mask of the current clip (built once per rectangle).
    fn mask(&mut self) -> Option<usize> {
        let c = *self.clips.last()?;
        if let Some(i) = self.masks.iter().position(|(r, _)| *r == c) {
            return Some(i);
        }
        let mut m = sk::Mask::new(self.px.width(), self.px.height())?;
        let path = sk::PathBuilder::from_rect(sk::Rect::from_xywh(c.x, c.y, c.w, c.h)?);
        m.fill_path(&path, sk::FillRule::Winding, false, sk::Transform::identity());
        if self.masks.len() >= 3 {
            self.masks.remove(0);
        }
        self.masks.push((c, m));
        Some(self.masks.len() - 1)
    }

    /// Draws `path` with `paint` within the clip.
    fn fill_path(&mut self, path: &sk::Path, paint: &sk::Paint, bounds: Rect, tf: sk::Transform) {
        match self.clip_for(bounds) {
            Clip::Skip => {}
            Clip::Free => self.px.fill_path(path, paint, sk::FillRule::Winding, tf, None),
            Clip::Mask => {
                if let Some(i) = self.mask() {
                    self.px.fill_path(path, paint, sk::FillRule::Winding, tf, Some(&self.masks[i].1));
                }
            }
        }
    }

    pub fn fill(&mut self, r: Rect, c: Color, radius: f32) {
        if c.3 <= 0.0 || r.w <= 0.0 || r.h <= 0.0 {
            return;
        }
        let p = paint(c);
        if radius <= 0.0 {
            // Square: the clip is a rectangle too, so the two simply intersect.
            let r = match self.clips.last() {
                Some(c) => {
                    let (x0, y0) = (r.x.max(c.x), r.y.max(c.y));
                    let (x1, y1) = (r.right().min(c.right()), r.bottom().min(c.bottom()));
                    Rect::new(x0, y0, x1 - x0, y1 - y0)
                }
                None => r,
            };
            if let Some(rect) = sk::Rect::from_xywh(r.x, r.y, r.w, r.h).filter(|_| r.w > 0.0 && r.h > 0.0) {
                self.px.fill_rect(rect, &p, sk::Transform::identity(), None);
            }
            return;
        }
        if let Some(path) = rounded(r, radius) {
            self.fill_path(&path, &p, r, sk::Transform::identity());
        }
    }

    pub fn clip(&mut self, r: Rect) {
        // Whole pixels, as Direct2D's aliased clip.
        let (x0, y0, x1, y1) = (r.x.round(), r.y.round(), r.right().round(), r.bottom().round());
        let mut c = Rect::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0));
        if let Some(p) = self.clips.last() {
            let (x0, y0) = (c.x.max(p.x), c.y.max(p.y));
            let (x1, y1) = (c.right().min(p.right()), c.bottom().min(p.bottom()));
            c = Rect::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0));
        }
        self.clips.push(c);
    }

    pub fn unclip(&mut self) {
        self.clips.pop();
    }

    pub fn stroke(&mut self, r: Rect, c: Color, radius: f32, width: f32) {
        if c.3 <= 0.0 {
            return;
        }
        let Some(path) = rounded(r, radius) else { return };
        let stroke = sk::Stroke { width, ..sk::Stroke::default() };
        let b = r.inset(-width);
        let p = paint(c);
        match self.clip_for(b) {
            Clip::Skip => {}
            Clip::Free => self.px.stroke_path(&path, &p, &stroke, sk::Transform::identity(), None),
            Clip::Mask => {
                if let Some(i) = self.mask() {
                    self.px.stroke_path(&path, &p, &stroke, sk::Transform::identity(), Some(&self.masks[i].1));
                }
            }
        }
    }

    /// A rounded shape filled (`stroke` None) or outlined with a vertical gradient: the glass's
    /// rim light and sheen. Stops are fractions of the shape's height.
    pub fn glass_gradient(&mut self, r: Rect, radius: f32, stops: &[(f32, Color)], stroke: Option<f32>) {
        let s: Vec<sk::GradientStop> = stops.iter().map(|(p, c)| sk::GradientStop::new(*p, sk_color(*c))).collect();
        let Some(shader) = sk::LinearGradient::new(sk::Point::from_xy(r.x, r.y), sk::Point::from_xy(r.x, r.bottom()), s, sk::SpreadMode::Pad, sk::Transform::identity()) else { return };
        let p = sk::Paint { shader, anti_alias: true, ..sk::Paint::default() };
        let Some(path) = rounded(r, radius) else { return };
        match stroke {
            None => self.fill_path(&path, &p, r, sk::Transform::identity()),
            Some(width) => {
                let st = sk::Stroke { width, ..sk::Stroke::default() };
                match self.clip_for(r.inset(-width)) {
                    Clip::Skip => {}
                    Clip::Free => self.px.stroke_path(&path, &p, &st, sk::Transform::identity(), None),
                    Clip::Mask => {
                        if let Some(i) = self.mask() {
                            self.px.stroke_path(&path, &p, &st, sk::Transform::identity(), Some(&self.masks[i].1));
                        }
                    }
                }
            }
        }
    }

    // ---------- Text ----------

    /// Width and height of a single line of text.
    pub fn measure(&mut self, text: &str, size: f32, weight: u32) -> (f32, f32) {
        let l = self.text.layout(text, size, weight, 100_000.0, 0, Align::Left, 0.0, self.frame);
        (l.width, l.height)
    }

    /// Draws text with its top-left at (x, y), within `width`.
    #[allow(clippy::too_many_arguments)]
    pub fn text(&mut self, s: &str, x: f32, y: f32, width: f32, size: f32, weight: u32, c: Color, align: Align, lines: u32, tracking: f32) {
        if s.is_empty() || c.3 <= 0.0 {
            return;
        }
        let layout = self.text.layout(s, size, weight, width, lines, align, tracking, self.frame);
        let (pw, ph) = (self.px.width() as i32, self.px.height() as i32);
        let (cx0, cy0, cx1, cy1) = match self.clips.last() {
            Some(c) => ((c.x as i32).max(0), (c.y as i32).max(0), (c.right() as i32).min(pw), (c.bottom() as i32).min(ph)),
            None => (0, 0, pw, ph),
        };
        if cx0 >= cx1 || cy0 >= cy1 {
            return;
        }
        // The colour premultiplied, in the frame's BGRA order.
        let a = (c.3.clamp(0.0, 1.0) * 255.0).round() as u32;
        let ch = |v: f32| mul((v.clamp(0.0, 1.0) * 255.0).round() as u32, a);
        let col = [ch(c.2), ch(c.1), ch(c.0), a];
        let stride = pw as usize * 4;
        let contrast = self.contrast;
        for line in &layout.lines {
            let base_y = (y + line.baseline).round() as i32;
            for g in &line.glyphs {
                let pen = x + line.x + g.x;
                let whole = pen.floor();
                let fx = (((pen - whole) * 4.0).round() as u8).min(3);
                let gy = base_y + (g.y.round() as i32);
                let Some(img) = self.text.glyph(g.face, g.id, size, weight, fx) else { continue };
                let (left, top) = (whole as i32 + img.left, gy - img.top);
                let (x0, y0) = (left.max(cx0), top.max(cy0));
                let (x1, y1) = ((left + img.w as i32).min(cx1), (top + img.h as i32).min(cy1));
                if x0 >= x1 || y0 >= y1 {
                    continue;
                }
                let data = self.px.data_mut();
                for py in y0..y1 {
                    let row = (py - top) as usize * img.w as usize;
                    let out = py as usize * stride;
                    for px in x0..x1 {
                        let i = out + px as usize * 4;
                        if img.color {
                            let j = (row + (px - left) as usize) * 4;
                            let (r, g2, b, sa) = (u32::from(img.data[j]), u32::from(img.data[j + 1]), u32::from(img.data[j + 2]), mul(u32::from(img.data[j + 3]), a));
                            if sa == 0 {
                                continue;
                            }
                            let inv = 255 - sa;
                            data[i] = (mul(b, sa) + mul(u32::from(data[i]), inv)).min(255) as u8;
                            data[i + 1] = (mul(g2, sa) + mul(u32::from(data[i + 1]), inv)).min(255) as u8;
                            data[i + 2] = (mul(r, sa) + mul(u32::from(data[i + 2]), inv)).min(255) as u8;
                            data[i + 3] = (sa + mul(u32::from(data[i + 3]), inv)).min(255) as u8;
                        } else {
                            let m = u32::from(contrast[usize::from(img.data[row + (px - left) as usize])]);
                            if m == 0 {
                                continue;
                            }
                            let sa = mul(col[3], m);
                            let inv = 255 - sa;
                            for k in 0..3 {
                                data[i + k] = (mul(col[k], m) + mul(u32::from(data[i + k]), inv)).min(255) as u8;
                            }
                            data[i + 3] = (sa + mul(u32::from(data[i + 3]), inv)).min(255) as u8;
                        }
                    }
                }
            }
        }
    }

    // ---------- Icons ----------

    /// Draws a 24-unit icon into `r`: stroked (Lucide) or filled (brand marks).
    pub fn icon(&mut self, name: &'static str, svg: &str, r: Rect, c: Color, filled: bool, stroke: f32) {
        if c.3 <= 0.0 {
            return;
        }
        self.icons.entry((name, filled)).or_insert_with(|| {
            let mut b = Builder::default();
            walk_path(&icon_path_data(svg), &mut b);
            b.end(false);
            b.pb.finish()
        });
        let s = r.w.min(r.h) / 24.0;
        let tf = sk::Transform::from_row(s, 0.0, 0.0, s, r.x + (r.w - 24.0 * s) / 2.0, r.y + (r.h - 24.0 * s) / 2.0);
        let decision = self.clip_for(r.inset(-stroke * s));
        let mask = if matches!(decision, Clip::Mask) { self.mask() } else { None };
        if matches!(decision, Clip::Skip) || (matches!(decision, Clip::Mask) && mask.is_none()) {
            return;
        }
        let Some(Some(path)) = self.icons.get(&(name, filled)) else { return };
        let m = mask.map(|i| &self.masks[i].1);
        let p = paint(c);
        if filled {
            self.px.fill_path(path, &p, sk::FillRule::Winding, tf, m);
        } else {
            let st = sk::Stroke { width: stroke, line_cap: sk::LineCap::Round, line_join: sk::LineJoin::Round, ..sk::Stroke::default() };
            self.px.stroke_path(path, &p, &st, tf, m);
        }
    }

    // ---------- Images ----------

    /// Takes images the worker finished. Returns true when any arrived (the frame should be
    /// drawn again).
    pub fn take_decoded(&mut self) -> bool {
        let mut any = false;
        while let Ok(d) = self.decoded.try_recv() {
            any = true;
            let slot = match d.pixels.and_then(|(w, h, px)| sk::IntSize::from_wh(w, h).and_then(|s| sk::Pixmap::from_vec(px, s)).map(|p| (w, h, p))) {
                Some((w, h, px)) => {
                    self.image_bytes += u64::from(w) * u64::from(h) * 4;
                    Slot::Ready { px, w, h, ready_at: self.now, used: self.frame }
                }
                None => Slot::Failed,
            };
            self.images.insert(d.key, slot);
        }
        if self.image_bytes > IMAGE_BUDGET {
            self.evict();
        }
        any
    }

    fn evict(&mut self) {
        let mut ready: Vec<(u64, ImageKey, u64)> = self
            .images
            .iter()
            .filter_map(|(k, s)| match s {
                Slot::Ready { w, h, used, .. } => Some((*used, k.clone(), u64::from(*w) * u64::from(*h) * 4)),
                _ => None,
            })
            .collect();
        ready.sort_by_key(|(used, ..)| *used);
        for (used, key, bytes) in ready {
            if self.image_bytes <= IMAGE_BUDGET * 3 / 4 || used + 8 >= self.frame {
                break;
            }
            self.images.remove(&key);
            self.image_bytes -= bytes;
        }
    }

    /// Draws an image into `r` (requesting it when not decoded yet). Returns its fade-in
    /// progress (0 while loading, 1 once shown for 250 ms) or None when it cannot be loaded.
    pub fn image(&mut self, path: &Path, r: Rect, fit: Fit, radius: f32, opacity: f32) -> Option<f32> {
        self.image_sized(path, r, (r.w, r.h), fit, radius, opacity)
    }

    /// Like `image`, decoded at `base` size whatever size it is drawn at, so art that zooms
    /// (a focused tile, the hero settling) is decoded once.
    #[allow(clippy::too_many_arguments)]
    pub fn image_sized(&mut self, path: &Path, r: Rect, base: (f32, f32), fit: Fit, radius: f32, opacity: f32) -> Option<f32> {
        if r.w < 1.0 || r.h < 1.0 || base.0 < 1.0 || base.1 < 1.0 {
            return Some(0.0);
        }
        let cover = matches!(fit, Fit::Cover | Fit::CoverAt(_));
        let key = ImageKey { path: path.to_path_buf(), w: base.0.ceil() as u32, h: base.1.ceil() as u32, cover };
        // Close sizes share one decode (focus scaling changes the size by a few percent).
        let key = ImageKey { w: key.w.div_ceil(16) * 16, h: key.h.div_ceil(16) * 16, ..key };
        let (frame, now) = (self.frame, self.now);
        let (bw, bh, fade) = match self.images.get_mut(&key) {
            None => {
                self.images.insert(key.clone(), Slot::Loading);
                let _ = self.requests.send(key);
                return Some(0.0);
            }
            Some(Slot::Loading) => return Some(0.0),
            Some(Slot::Failed) => return None,
            Some(Slot::Ready { w, h, ready_at, used, .. }) => {
                *used = frame;
                (*w as f32, *h as f32, (((now - *ready_at) / 250.0) as f32).clamp(0.0, 1.0))
            }
        };
        // Source rectangle for cover, or destination for contain.
        let (src, dst) = match fit {
            Fit::Cover | Fit::CoverAt(_) => {
                let focal = if let Fit::CoverAt(f) = fit { f } else { 0.5 };
                let s = (r.w / bw).max(r.h / bh);
                let (sw, sh) = (r.w / s, r.h / s);
                (Rect::new((bw - sw) / 2.0, (bh - sh) * focal, sw, sh), r)
            }
            Fit::Contain | Fit::ContainLeftBottom => {
                let s = (r.w / bw).min(r.h / bh);
                let (dw, dh) = (bw * s, bh * s);
                let at = if fit == Fit::Contain { Rect::new(r.x + (r.w - dw) / 2.0, r.y + (r.h - dh) / 2.0, dw, dh) } else { Rect::new(r.x, r.bottom() - dh, dw, dh) };
                (Rect::new(0.0, 0.0, bw, bh), at)
            }
        };
        let alpha = opacity * fade;
        if alpha <= 0.0 {
            return Some(fade);
        }
        let (sx, sy) = (dst.w / src.w, dst.h / src.h);
        let tf = sk::Transform::from_row(sx, 0.0, 0.0, sy, dst.x - src.x * sx, dst.y - src.y * sy);
        let decision = self.clip_for(dst);
        // A square image and a square clip meet in a rectangle; round corners need the mask.
        let mask = if matches!(decision, Clip::Mask) && radius > 0.0 { self.mask() } else { None };
        let clip = self.clips.last().copied();
        let Some(Slot::Ready { px, .. }) = self.images.get(&key) else { return Some(fade) };
        let quality = if (sx - 1.0).abs() < 0.002 && (sy - 1.0).abs() < 0.002 { sk::FilterQuality::Nearest } else { sk::FilterQuality::Bilinear };
        let shader = sk::Pattern::new(px.as_ref(), sk::SpreadMode::Pad, quality, alpha, tf);
        let p = sk::Paint { shader, anti_alias: true, ..sk::Paint::default() };
        match decision {
            Clip::Skip => {}
            Clip::Free => {
                if let Some(path) = rounded(dst, radius) {
                    self.px.fill_path(&path, &p, sk::FillRule::Winding, sk::Transform::identity(), None);
                }
            }
            Clip::Mask if radius <= 0.0 => {
                let Some(c) = clip else { return Some(fade) };
                let (x0, y0) = (dst.x.max(c.x), dst.y.max(c.y));
                let (x1, y1) = (dst.right().min(c.right()), dst.bottom().min(c.bottom()));
                if let Some(rect) = sk::Rect::from_xywh(x0, y0, x1 - x0, y1 - y0).filter(|_| x1 > x0 && y1 > y0) {
                    self.px.fill_rect(rect, &p, sk::Transform::identity(), None);
                }
            }
            Clip::Mask => {
                if let (Some(i), Some(path)) = (mask, rounded(dst, radius)) {
                    self.px.fill_path(&path, &p, sk::FillRule::Winding, sk::Transform::identity(), Some(&self.masks[i].1));
                }
            }
        }
        Some(fade)
    }

    /// Whether an image finished loading in the last 250 ms (so frames should keep coming).
    pub fn fading(&self) -> bool {
        self.images.values().any(|s| matches!(s, Slot::Ready { ready_at, .. } if self.now - ready_at < 260.0))
    }

    /// Gives the glass's memory back while the docks are away: the blurred pictures, the maps'
    /// masks and the text layouts go. Icons stay (they would blink coming back).
    pub fn release_glass(&mut self) {
        self.toned = Vec::new();
        self.text.forget(self.frame, true);
        crate::platform::trim_working_set();
    }
}

/// The part of the live picture around a window (`reach` past it on every side), blurred and
/// toned: opaque BGRA. (`x`, `y`): the window's corner in the picture.
fn toned(b: &Behind, (x, y): (i32, i32), (w, h): (usize, usize), reach: usize, look: &Look) -> Vec<u8> {
    let (bw, bh, src) = b.picture();
    // The blur reaches past the part kept, so its edges are right too.
    let r = box_radius(look.blur);
    let pad = reach + 3 * r;
    let (pw, ph) = (w + 2 * pad, h + 2 * pad);
    let mut px = vec![0u8; pw * ph * 4];
    if bw == 0 || bh == 0 {
        return vec![0u8; (w + 2 * reach) * (h + 2 * reach) * 4];
    }
    let xs: Vec<usize> = (0..pw).map(|c| (x + c as i32 - pad as i32).clamp(0, bw as i32 - 1) as usize * 4).collect();
    for (row, line) in px.chunks_exact_mut(pw * 4).enumerate() {
        let sy = (y + row as i32 - pad as i32).clamp(0, bh as i32 - 1) as usize;
        let s = &src[sy * bw * 4..][..bw * 4];
        for (o, sx) in line.as_chunks_mut::<4>().0.iter_mut().zip(&xs) {
            o.copy_from_slice(&s[*sx..*sx + 4]);
        }
    }
    box_blur(&mut px, pw, ph, r);
    // Saturation, then toned down (`keep`) and lifted, each colour from all three.
    let wts = [0.0722f32, 0.7152, 0.2126];
    let k = 65536.0;
    let own = (look.keep * look.saturation * k) as i32;
    let shared: Vec<i32> = wts.iter().map(|w| (look.keep * (1.0 - look.saturation) * w * k) as i32).collect();
    let lift = (look.lift * 255.0 * k) as i32 + 32768;
    let (tw, th) = (w + 2 * reach, h + 2 * reach);
    let mut out = vec![0u8; tw * th * 4];
    for (row, line) in out.chunks_exact_mut(tw * 4).enumerate() {
        let s = &px[((row + 3 * r) * pw + 3 * r) * 4..][..tw * 4];
        for (o, p) in line.as_chunks_mut::<4>().0.iter_mut().zip(s.as_chunks::<4>().0) {
            let grey = shared[0] * i32::from(p[0]) + shared[1] * i32::from(p[1]) + shared[2] * i32::from(p[2]) + lift;
            for c in 0..3 {
                o[c] = ((grey + own * i32::from(p[c])) >> 16).clamp(0, 255) as u8;
            }
            o[3] = 255;
        }
    }
    out
}

/// The box that, run three times, blurs like a Gaussian of `sigma`.
fn box_radius(sigma: f32) -> usize {
    (((4.0 * sigma * sigma + 1.0).sqrt() - 1.0) / 2.0).round().max(0.0) as usize
}

/// Three box blurs one after the other (close to a Gaussian), across and then down.
fn box_blur(px: &mut [u8], w: usize, h: usize, r: usize) {
    if r == 0 || w == 0 || h == 0 {
        return;
    }
    // (65536 / span, rounded: the sums stay far below 2^32 for any radius used.)
    let span = (2 * r + 1) as u32;
    let inv = (65536 + span / 2) / span;
    let mut line = vec![[0u8; 4]; w];
    for row in px.chunks_exact_mut(w * 4) {
        for _ in 0..3 {
            let (s, _) = row.as_chunks_mut::<4>();
            let mut sum = [0u32; 3];
            for c in 0..3 {
                sum[c] = u32::from(s[0][c]) * (r as u32 + 1) + (1..=r).map(|i| u32::from(s[i.min(w - 1)][c])).sum::<u32>();
            }
            for x in 0..w {
                let (add, sub) = (s[(x + r + 1).min(w - 1)], s[x.saturating_sub(r)]);
                for c in 0..3 {
                    line[x][c] = ((sum[c] * inv + 0x8000) >> 16).min(255) as u8;
                    sum[c] = sum[c] + u32::from(add[c]) - u32::from(sub[c]);
                }
                line[x][3] = 255;
            }
            s.copy_from_slice(&line);
        }
    }
    let stride = w * 4;
    let mut tmp = vec![0u8; px.len()];
    let mut sums = vec![0u32; stride];
    let pass = |src: &[u8], dst: &mut [u8], sums: &mut [u32]| {
        let at = |y: usize| &src[y.min(h - 1) * stride..][..stride];
        for (s, v) in sums.iter_mut().zip(at(0)) {
            *s = u32::from(*v) * (r as u32 + 1);
        }
        for i in 1..=r {
            for (s, v) in sums.iter_mut().zip(at(i)) {
                *s += u32::from(*v);
            }
        }
        for y in 0..h {
            let (add, sub) = (at(y + r + 1), at(y.saturating_sub(r)));
            for (((s, d), a), b) in sums.iter_mut().zip(&mut dst[y * stride..][..stride]).zip(add).zip(sub) {
                *d = ((*s * inv + 0x8000) >> 16).min(255) as u8;
                *s = *s + u32::from(*a) - u32::from(*b);
            }
        }
    };
    pass(px, &mut tmp, &mut sums);
    pass(&tmp, px, &mut sums);
    pass(px, &mut tmp, &mut sums);
    px.copy_from_slice(&tmp);
}

/// Under the pointer the liquid is thicker: what is behind shows larger there, fading smoothly
/// into the rest (no edge of its own), with a soft highlight where the swell catches the light.
fn magnify(glass: &mut [u8], w: usize, h: usize, p: &Warp) {
    let (x0, x1) = ((p.x - p.rx).max(0.0) as usize, ((p.x + p.rx).ceil().max(0.0) as usize).min(w));
    let (y0, y1) = ((p.y - p.ry).max(0.0) as usize, ((p.y + p.ry).ceil().max(0.0) as usize).min(h));
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let src = glass.to_vec();
    for y in y0..y1 {
        for x in x0..x1 {
            let o = (y * w + x) * 4;
            if src[o + 3] == 0 {
                continue;
            }
            let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
            let d = (((cx - p.x) / p.rx).powi(2) + ((cy - p.y) / p.ry).powi(2)).sqrt();
            if d < 1.0 {
                // Full in the middle, 0.6 a little past half way, nothing at the edge.
                let a = p.on * if d < 0.55 { 1.0 - 0.4 * d / 0.55 } else { 0.6 * (1.0 - d) / 0.45 };
                let (sx, sy) = (p.x + (cx - p.x) / p.mag - 0.5, p.y + (cy - p.y) / p.mag - 0.5);
                let (ix, iy) = ((sx.max(0.0) as usize).min(w - 1), (sy.max(0.0) as usize).min(h - 1));
                let (tx, ty) = ((sx - ix as f32).clamp(0.0, 1.0), (sy - iy as f32).clamp(0.0, 1.0));
                let (jx, jy) = ((ix + 1).min(w - 1), (iy + 1).min(h - 1));
                let at = |x: usize, y: usize, c: usize| {
                    let i = (y * w + x) * 4;
                    // (Past the glass there is nothing to show larger.)
                    if src[i + 3] == 0 { f32::from(src[o + c]) } else { f32::from(src[i + c]) }
                };
                for c in 0..3 {
                    let v = (at(ix, iy, c) * (1.0 - tx) + at(jx, iy, c) * tx) * (1.0 - ty) + (at(ix, jy, c) * (1.0 - tx) + at(jx, jy, c) * tx) * ty;
                    glass[o + c] = (f32::from(src[o + c]) * (1.0 - a) + v * a).round() as u8;
                }
            }
            let shine = (((cx - (p.x - p.rx * 0.3)) / (p.rx * 0.55)).powi(2) + ((cy - (p.y - p.ry * 0.45)) / (p.ry * 0.35)).powi(2)).sqrt();
            if shine < 1.0 {
                let a = 0.16 * p.on * (1.0 - shine);
                for c in 0..3 {
                    glass[o + c] = (f32::from(glass[o + c]) * (1.0 - a) + 255.0 * a).round() as u8;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Pts(Vec<(f32, f32)>);

    impl Pts {
        fn of(path: &sk::Path) -> Pts {
            Pts(path.points().iter().map(|p| (p.x, p.y)).collect())
        }
    }

    #[test]
    fn arcs_end_where_svg_says() {
        let mut pb = sk::PathBuilder::new();
        pb.move_to(0.0, 12.0);
        arc_to(&mut pb, (0.0, 12.0), (24.0, 12.0), 12.0, 12.0, 0.0, true, true);
        let path = pb.finish().expect("a half circle");
        let pts = Pts::of(&path);
        let last = *pts.0.last().expect("points");
        assert!((last.0 - 24.0).abs() < 1e-3 && (last.1 - 12.0).abs() < 1e-3, "{last:?}");
        // Clockwise from the left: the arc passes over the top (y near 0).
        assert!(pts.0.iter().any(|p| p.1 < 1.0), "{:?}", pts.0);
    }

    #[test]
    fn rounded_rects_stay_inside_their_box() {
        let path = rounded(Rect::new(10.0, 10.0, 100.0, 40.0), 50.0).expect("path");
        let b = path.bounds();
        assert!(b.left() >= 9.99 && b.right() <= 110.01 && b.top() >= 9.99 && b.bottom() <= 50.01);
    }

    #[test]
    fn decoding_premultiplies_into_bgra() {
        let dir = std::env::temp_dir().join(format!("glassbar-gfx-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("red.png");
        image::RgbaImage::from_pixel(8, 4, image::Rgba([255, 0, 0, 128])).save(&file).expect("png");
        let (w, h, px) = decode(&ImageKey { path: file.clone(), w: 8, h: 4, cover: false }).expect("decoded");
        assert_eq!((w, h), (8, 4));
        assert_eq!(&px[..4], &[0, 0, 128, 128]);
        let (w, h, _) = decode(&ImageKey { path: file, w: 4, h: 4, cover: false }).expect("smaller");
        assert_eq!((w, h), (4, 2), "contain shrinks to fit, keeping the shape");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_blur_keeps_a_flat_colour_and_spreads_a_point() {
        let mut flat = vec![90u8; 40 * 20 * 4];
        box_blur(&mut flat, 40, 20, 4);
        assert!(flat.as_chunks::<4>().0.iter().all(|p| (89..=91).contains(&p[0])), "{:?}", &flat[..8]);
        let mut dot = vec![0u8; 41 * 41 * 4];
        dot[(20 * 41 + 20) * 4] = 255;
        dot[(20 * 41 + 21) * 4] = 255;
        dot[(21 * 41 + 20) * 4] = 255;
        box_blur(&mut dot, 41, 41, 1);
        let at = |x: usize, y: usize| dot[(y * 41 + x) * 4];
        assert!(at(20, 20) > at(23, 20) && at(20, 20) < 255 && at(30, 30) == 0);
        // The same amount to the left as above (but for rounding): across and down blur alike.
        assert!(at(18, 20).abs_diff(at(20, 18)) <= 1, "{} and {}", at(18, 20), at(20, 18));
        assert_eq!((box_radius(2.5), box_radius(9.0), box_radius(0.0)), (2, 9, 0));
    }
}
