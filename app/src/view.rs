//! Drawing: the dock, the launcher and the pop-ups, over the glass each window gets from
//! `glass.rs`. One accent (amber) marks state only: a window asking for attention. Lucide line
//! icons at 1.5 px, Figtree for text.

use crate::draw::{Align, Color, Fit, Rect};
use crate::glass;
use crate::icons::icon;
use crate::status::Net;
use crate::ui::{App, Launcher, LSpot, Popup, PopupKind, PopupSpot, Spot, size};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;

/// Every icon drawn (checked against `assets/icons.js` by a test).
#[cfg_attr(not(test), allow(dead_code))]
pub const ICONS_USED: &[&str] = &["grid", "taskview", "sofa", "chevronUp", "wifi", "wifiOff", "network", "sound", "volumeX", "battery", "plug", "search", "settings", "shutdown", "app", "close", "calculator", "arrowRight", "file", "globe", "folder", "terminal", "trash", "bluetooth", "sun", "scissors", "play", "pause", "skipBack", "skipForward", "chevronLeft", "chevronRight"];

/// The glass tint behind every window (ARGB): dark and light enough for the blurred desktop
/// to show through.
pub const TINT: u32 = 0x78_18_18_1C;
/// Corner radii (device-independent pixels): the dock, the large panels, the small pop-ups.
/// The panels' corners are DWM's (8 px at 96 dpi), so the drawn rim follows them.
pub const DOCK_R: f32 = 22.0;
pub const PANEL_R: f32 = 8.0;
pub const POPUP_R: f32 = 8.0;

/// The liquid glass over the blur: a soft sheen falling from the top, and a rim of light that
/// is brightest along the top edge, as on a curved pane.
fn glass_surface(app: &mut App, w: f32, h: f32, radius: f32, s: f32) {
    let r = Rect::new(0.0, 0.0, w, h);
    app.gfx.glass_gradient(r, radius, &[(0.0, Color(1.0, 1.0, 1.0, 0.10)), (0.45, Color(1.0, 1.0, 1.0, 0.025)), (1.0, Color(1.0, 1.0, 1.0, 0.04))], None);
    let rim = r.inset(0.5 * s.max(1.0));
    app.gfx.glass_gradient(rim, radius - 0.5, &[(0.0, Color(1.0, 1.0, 1.0, 0.50)), (0.35, Color(1.0, 1.0, 1.0, 0.16)), (0.8, Color(1.0, 1.0, 1.0, 0.08)), (1.0, Color(1.0, 1.0, 1.0, 0.22))], Some(1.0 * s.max(1.0)));
}

pub const TEXT: Color = Color(1.0, 1.0, 1.0, 0.95);
pub const DIM: Color = Color(1.0, 1.0, 1.0, 0.62);
pub const FAINT: Color = Color(1.0, 1.0, 1.0, 0.42);
pub const HOVER: Color = Color(1.0, 1.0, 1.0, 0.10);
const ACTIVE: Color = Color(1.0, 1.0, 1.0, 0.08);
const SELECTED: Color = Color(1.0, 1.0, 1.0, 0.13);
pub const LINE: Color = Color(1.0, 1.0, 1.0, 0.09);
/// The one accent: a window asking for attention.
const ATTENTION: Color = Color::hex(0xFFB547);

pub fn draw_icon(app: &mut App, name: &'static str, r: Rect, c: Color, s: f32) {
    if let Some((n, svg)) = icon(name) {
        app.gfx.icon(n, svg, r, c, false, 1.5 * s.max(1.0) * (r.w / (24.0 * s)).clamp(0.6, 1.2));
    }
}

pub fn centered(r: Rect, side: f32) -> Rect {
    Rect::new(r.x + (r.w - side) / 2.0, r.y + (r.h - side) / 2.0, side, side)
}

// ---------- Dock ----------

/// Lays out dock `i`: where each button goes, and the window's size in pixels.
pub fn layout_bar(app: &mut App, i: usize) -> (i32, i32) {
    let s = app.scale(i);
    let h = size::BAR_H * s;
    let slot = size::SLOT * s;
    let small = size::SMALL_SLOT * s;
    let top = (h - slot) / 2.0;
    let mut x = size::PAD * s;
    let mut hits: Vec<(Spot, Rect)> = Vec::new();
    for spot in [Spot::Launcher, Spot::TaskView] {
        hits.push((spot, Rect::new(x, top, slot, slot)));
        x += slot;
    }
    if app.sofa.is_some() {
        hits.push((Spot::Sofa, Rect::new(x, top, slot, slot)));
        x += slot;
    }
    if !app.items.is_empty() {
        x += size::SEP * s;
        for n in 0..app.items.len() {
            hits.push((Spot::Item(n), Rect::new(x, top, slot, slot)));
            x += slot;
        }
    }
    // What is playing: art and title, then play/pause.
    if let Some(p) = app.playing.clone() {
        x += size::SEP * s;
        let tw = app.gfx.measure(&p.title, 13.0 * s, 500).0.max(app.gfx.measure(&p.artist, 11.0 * s, 400).0).min(MEDIA_TEXT_W * s);
        let mw = 6.0 * s + 34.0 * s + 10.0 * s + tw + 4.0 * s;
        hits.push((Spot::Media, Rect::new(x, top, mw, slot)));
        x += mw;
        hits.push((Spot::MediaPlay, Rect::new(x, top, small, slot)));
        x += small;
    }
    x += size::SEP * s;
    let shown = app.tray.iter().filter(|t| t.promoted).count();
    if app.tray.iter().any(|t| !t.promoted) {
        hits.push((Spot::Chevron, Rect::new(x, top, small, slot)));
        x += small;
    }
    for n in 0..shown {
        hits.push((Spot::Tray(n), Rect::new(x, top, small, slot)));
        x += small;
    }
    hits.push((Spot::Net, Rect::new(x, top, small, slot)));
    x += small;
    hits.push((Spot::Volume, Rect::new(x, top, small, slot)));
    x += small;
    if app.status.battery.is_some() {
        hits.push((Spot::Battery, Rect::new(x, top, small, slot)));
        x += small;
    }
    let (time, date) = (app.status.time.clone(), app.status.date.clone());
    let tw = app.gfx.measure(&time, 16.0 * s, 500).0.max(app.gfx.measure(&date, 12.0 * s, 400).0);
    let cw = tw + 24.0 * s;
    hits.push((Spot::Clock, Rect::new(x, top, cw, slot)));
    x += cw + size::PAD * s;
    app.bars[i].hits = hits;
    (x.ceil() as i32, h.ceil() as i32)
}

pub fn draw_bar(app: &mut App, i: usize) {
    let s = app.scale(i);
    let (w, h) = (app.bars[i].w as f32, app.bars[i].h as f32);
    let hits = app.bars[i].hits.clone();
    let b = &app.bars[i];
    // The glass under everything: live (what is behind the dock) or from the wallpaper.
    let glass = match b.behind.as_ref().filter(|x| x.has_frame) {
        Some(live) => {
            let (x, y) = ((b.x - live.band.left) as f32, (b.y + b.slide_y - live.band.top) as f32);
            let scale = 2.0 * crate::liquid::max_bend(s) + 2.0;
            match app.gfx.draw_behind(live, x, y, w, h, DOCK_R * s, 9.0 * s, &format!("bend:{i}"), scale) {
                Ok(img) => img,
                Err(e) => {
                    crate::log(&format!("live glass draw: {e}"));
                    None
                }
            }
        }
        None => {
            app.gfx.raw(&format!("liquid:{i}"), Rect::new(0.0, 0.0, w, h), 1.0);
            app.gfx.raw_image(&format!("liquid:{i}"))
        }
    };
    draw_lens(app, i, glass, w, h, s);
    if app.bars[i].behind.as_ref().is_some_and(|x| x.has_frame) {
        app.gfx.raw(&format!("light:{i}"), Rect::new(0.0, 0.0, w, h), 1.0);
    }
    step_magnify(app, i);
    let pressed = app.press.filter(|(b, _, _)| *b == i).map(|(_, sp, _)| sp);
    let mut seps: Vec<f32> = Vec::new();
    let mut last_group = 0;
    for (spot, r) in &hits {
        let group = match spot {
            Spot::Launcher | Spot::TaskView | Spot::Sofa => 0,
            Spot::Item(_) => 1,
            Spot::Media | Spot::MediaPlay => 3,
            _ => 2,
        };
        if group != last_group {
            seps.push(r.x - size::SEP * s / 2.0);
            last_group = group;
        }
        let active = match spot {
            Spot::Item(n) => app.active_window(*n).is_some(),
            Spot::Launcher => app.launcher.open,
            Spot::Chevron => app.popup.kind == Some(PopupKind::Overflow),
            Spot::Clock => matches!(app.popup.kind, Some(PopupKind::Calendar { .. })),
            Spot::Net | Spot::Volume | Spot::Battery | Spot::Media => app.popup.kind == Some(PopupKind::Control),
            _ => false,
        };
        // Hover and press show as the liquid drop (`draw_lens`); only what is open stays lit.
        let bg = active.then_some(ACTIVE);
        let dragging = matches!(spot, Spot::Item(n) if app.drag.is_some() && app.items.get(*n).and_then(|it| it.pin) == app.drag);
        let grows = matches!(spot, Spot::Item(_));
        if let Some(c) = bg.filter(|_| !grows || pressed == Some(*spot)) {
            app.gfx.fill(r.inset(4.0 * s), c, 12.0 * s);
        }
        if dragging {
            app.gfx.stroke(r.inset(4.5 * s), Color(1.0, 1.0, 1.0, 0.35), 12.0 * s, 1.0 * s);
        }
        draw_spot(app, i, *spot, *r, s);
    }
    for x in seps {
        app.gfx.fill(Rect::new(x.round(), h * 0.3, 1.0, h * 0.4), LINE, 0.0);
    }
}

fn draw_spot(app: &mut App, _bar: usize, spot: Spot, r: Rect, s: f32) {
    match spot {
        Spot::Launcher => {
            // The start button sits on its own small pane of lighter glass.
            let tile = r.inset(6.0 * s);
            app.gfx.glass_gradient(tile, 12.0 * s, &[(0.0, Color(1.0, 1.0, 1.0, 0.16)), (1.0, Color(1.0, 1.0, 1.0, 0.07))], None);
            app.gfx.glass_gradient(tile.inset(0.5), 11.5 * s, &[(0.0, Color(1.0, 1.0, 1.0, 0.30)), (1.0, Color(1.0, 1.0, 1.0, 0.06))], Some(1.0));
            draw_icon(app, "grid", centered(r, 20.0 * s), TEXT, s);
        }
        Spot::TaskView => draw_icon(app, "taskview", centered(r, 20.0 * s), TEXT, s),
        Spot::Sofa => {
            draw_icon(app, "sofa", centered(r, 20.0 * s), TEXT, s);
            // Open: the same dot as an open app's.
            if !app.sofa_windows.is_empty() {
                let dot = Rect::new(r.x + r.w / 2.0 - 3.0 * s, r.bottom() - 4.0 * s, 6.0 * s, 3.0 * s);
                app.gfx.fill(dot, Color(1.0, 1.0, 1.0, 0.55), 1.5 * s);
            }
        }
        Spot::Item(n) => {
            let Some(it) = app.items.get(n).cloned() else { return };
            // Magnified while the pointer is near: grows and lifts a little.
            let m = app.mag.get(n).copied().unwrap_or(1.0);
            let side = size::ICON * s * m;
            let ir = centered(Rect::new(r.x, r.y - 3.0 * s - (m - 1.0) * 14.0 * s, r.w, r.h), side);
            let drawn = match app.icon_of(&it.icon_key).cloned() {
                // Decoded once at the largest it is drawn (magnified, at this screen's scale: from
                // the 256 px icons, sharp on 4K screens too), not again at each step of the zoom.
                Some(path) => {
                    let most = (size::ICON * s * 1.22).ceil();
                    app.gfx.image_sized(&path, ir, (most, most), Fit::Contain, 0.0, 1.0).is_some()
                }
                None => false,
            };
            if !drawn {
                draw_icon(app, "app", centered(ir, 22.0 * s), DIM, s);
            }
            if !it.windows.is_empty() {
                let active = app.active_window(n).is_some();
                let flashing = app.flashing(n);
                let (w, c) = if flashing {
                    (14.0, ATTENTION)
                } else if active {
                    (14.0, TEXT)
                } else {
                    (4.0, Color(1.0, 1.0, 1.0, 0.6))
                };
                let pill = Rect::new(r.x + (r.w - w * s) / 2.0, r.bottom() - 2.0 * s, w * s, 4.0 * s);
                app.gfx.fill(pill, c, 2.0 * s);
            }
        }
        Spot::Chevron => draw_icon(app, "chevronUp", centered(r, 18.0 * s), TEXT, s),
        Spot::Tray(n) => {
            let icons: Vec<String> = app.tray.iter().filter(|t| t.promoted).map(|t| t.picture_key()).collect();
            if let Some(key) = icons.get(n) {
                app.gfx.raw(key, centered(r, 18.0 * s), 1.0);
            }
        }
        Spot::Net => {
            let name = match app.status.net {
                Net::Wireless => "wifi",
                Net::Wired => "network",
                Net::None => "wifiOff",
            };
            draw_icon(app, name, centered(r, 19.0 * s), TEXT, s);
        }
        Spot::Volume => {
            let muted = app.status.volume.is_none_or(|(v, m)| m || v == 0);
            draw_icon(app, if muted { "volumeX" } else { "sound" }, centered(r, 19.0 * s), TEXT, s);
        }
        Spot::Battery => {
            let Some((pct, charging)) = app.status.battery else { return };
            let b = centered(r, 21.0 * s);
            draw_icon(app, "battery", b, TEXT, s);
            // The level inside the outline (the outline is 16 x 10 of 24, from x 2, y 7).
            let u = b.w / 24.0;
            let inner = Rect::new(b.x + 3.5 * u, b.y + 8.5 * u, 13.0 * u * (pct as f32 / 100.0).clamp(0.08, 1.0), 7.0 * u);
            let c = if pct <= 15 && !charging { ATTENTION } else { TEXT };
            app.gfx.fill(inner, c, 1.0 * u);
            if charging {
                draw_icon(app, "plug", Rect::new(b.right() - 6.0 * s, b.y - 2.0 * s, 9.0 * s, 9.0 * s), TEXT, s);
            }
        }
        Spot::Clock => {
            let (time, date) = (app.status.time.clone(), app.status.date.clone());
            let mid = r.y + r.h / 2.0;
            app.gfx.text(&time, r.x, mid - 20.0 * s, r.w, 16.0 * s, 500, TEXT, Align::Center, 0, 0.0);
            app.gfx.text(&date, r.x, mid + 1.0 * s, r.w, 12.0 * s, 400, DIM, Align::Center, 0, 0.0);
        }
        Spot::Media => {
            let Some(p) = app.playing.clone() else { return };
            let art = Rect::new(r.x + 6.0 * s, r.y + (r.h - 34.0 * s) / 2.0, 34.0 * s, 34.0 * s);
            draw_art(app, p.art.as_deref(), art, 8.0 * s, s);
            let tx = art.right() + 10.0 * s;
            let tw = r.right() - tx - 4.0 * s;
            let mid = r.y + r.h / 2.0;
            app.gfx.text(&p.title, tx, mid - 17.0 * s, tw, 13.0 * s, 500, TEXT, Align::Left, 1, 0.0);
            app.gfx.text(&p.artist, tx, mid + 1.0 * s, tw, 11.0 * s, 400, DIM, Align::Left, 1, 0.0);
        }
        Spot::MediaPlay => {
            let playing = app.playing.as_ref().is_some_and(|p| p.playing);
            draw_filled(app, if playing { "pause" } else { "play" }, centered(r, 16.0 * s), TEXT);
        }
    }
}

/// The widest a track's title gets on the dock.
const MEDIA_TEXT_W: f32 = 150.0;

/// A filled icon (play, pause, skip).
pub fn draw_filled(app: &mut App, name: &'static str, r: Rect, c: Color) {
    if let Some((n, svg)) = icon(name) {
        // Filled, with the outline drawn too, so lines (a skip button's bar) show.
        app.gfx.icon(n, svg, r, c, true, 2.0);
    }
}

/// Album or video art, or a quiet tile with a note when there is none.
pub fn draw_art(app: &mut App, art: Option<&std::path::Path>, r: Rect, radius: f32, s: f32) {
    let drawn = art.is_some_and(|p| app.gfx.image(p, r, Fit::Cover, radius, 1.0).is_some());
    if !drawn {
        app.gfx.fill(r, Color(1.0, 1.0, 1.0, 0.10), radius);
        draw_icon(app, "sound", centered(r, r.w * 0.5), DIM, s);
    }
}

/// The liquid glass drop on the button under the pointer. Its two edges hang on springs of
/// their own: moving to another button, the front edge runs ahead and the back one follows, so
/// the drop stretches out like liquid (thinner while stretched), overshoots and settles. While a
/// button is held it squashes flat and magnifies more, springing back when let go. `glass`: the
/// glass just drawn, which the drop magnifies.
fn draw_lens(app: &mut App, i: usize, glass: Option<windows::Win32::Graphics::Direct2D::ID2D1Image>, w: f32, h: f32, s: f32) {
    let pressed = app.press.is_some_and(|(b, _, _)| b == i);
    let target = app.hover.filter(|(b, _)| *b == i).and_then(|(_, sp)| app.bars[i].hits.iter().find(|(x, _)| *x == sp).map(|(_, r)| *r));
    let t = crate::now();
    let b = &mut app.bars[i];
    let dt = ((t - b.lens_t) as f32).clamp(0.0, 50.0);
    b.lens_t = t;
    let shown = if target.is_some() { 1.0 } else { 0.0 };
    let pad = 3.0 * s;
    let goal = target.map(|r| (r.x + pad, r.right() - pad));
    if let Some(g) = goal
        && b.light_on <= 0.01
    {
        b.drop_lr = g;
        b.drop_v = (0.0, 0.0);
    }
    // Springs, stepped in 4 ms slices. The edge on the side it moves to is quick and steady;
    // the other is slower and bouncier.
    let mut left = dt;
    while left > 0.0 {
        let d = left.min(4.0);
        left -= d;
        if let Some((gl, gr)) = goal {
            let right_leads = (gl + gr) > (b.drop_lr.0 + b.drop_lr.1);
            // (stiffness, damping) per ms: about 140 ms and 290 ms to arrive, the slow one bouncing.
            let (quick, slow) = ((0.00048, 0.035), (0.00012, 0.011));
            let (kl, cl) = if right_leads { slow } else { quick };
            let (kr, cr) = if right_leads { quick } else { slow };
            b.drop_v.0 += (kl * (gl - b.drop_lr.0) - cl * b.drop_v.0) * d;
            b.drop_v.1 += (kr * (gr - b.drop_lr.1) - cr * b.drop_v.1) * d;
            b.drop_lr.0 += b.drop_v.0 * d;
            b.drop_lr.1 += b.drop_v.1 * d;
        }
        let aim = if pressed { 1.0 } else { 0.0 };
        b.squash_v += (0.0016 * (aim - b.squash) - 0.022 * b.squash_v) * d;
        b.squash += b.squash_v * d;
    }
    b.light_on += (shown - b.light_on) * (1.0 - (-dt / 60.0).exp());
    let still = goal.is_none_or(|(gl, gr)| (gl - b.drop_lr.0).abs() < 0.3 && (gr - b.drop_lr.1).abs() < 0.3 && b.drop_v.0.abs() + b.drop_v.1.abs() < 0.003);
    let squashed = (b.squash - if pressed { 1.0 } else { 0.0 }).abs() < 0.003 && b.squash_v.abs() < 0.0005;
    if (b.light_on - shown).abs() < 0.01 && still && squashed {
        b.light_on = shown;
    } else {
        app.animating = true;
    }
    let (on, (l, r), sq) = (b.light_on, b.drop_lr, b.squash.max(-0.4));
    if on <= 0.01 {
        return;
    }
    let rest_w = goal.map_or(r - l, |(gl, gr)| gr - gl).max(1.0);
    let rest_h = target.map_or(size::SLOT * s, |t| t.h) - 2.0 * pad;
    // Stretched out, it thins (a liquid keeps its volume); pressed, it spreads and flattens.
    let stretch = ((r - l) / rest_w - 1.0).max(0.0);
    let spread = 1.0 + 0.10 * sq;
    let dw = (r - l).max(4.0) * spread;
    let dh = rest_h / (1.0 + 0.55 * stretch) * (1.0 - 0.16 * sq) * (0.8 + 0.2 * on);
    let cx = (l + r) / 2.0;
    let shape = Rect::new(cx - dw / 2.0, h / 2.0 - dh / 2.0, dw, dh);
    let corner = (dh / 2.0).min(16.0 * s);
    if let Some(img) = glass {
        app.gfx.lens(&img, Rect::new(0.0, 0.0, w, h), DOCK_R * s, shape, corner, 1.14 + 0.10 * sq, on);
    }
}
/// Moves each button's magnification toward its target (the hovered button most, its
/// neighbours a little), eased by time. Sets `app.animating` while anything still moves.
fn step_magnify(app: &mut App, i: usize) {
    let n = app.items.len();
    app.mag.resize(n, 1.0);
    let hovered = match app.hover {
        Some((b, Spot::Item(h))) if b == i && app.drag.is_none() => Some(h),
        _ => None,
    };
    let t = crate::now();
    // After a rest, the first step is one frame long, not the whole rest.
    let dt = if t - app.mag_at > 100.0 { 16.0 } else { (t - app.mag_at).max(0.0) as f32 };
    app.mag_at = t;
    let k = 1.0 - (-dt / 45.0).exp();
    let mut moving = false;
    for (j, m) in app.mag.iter_mut().enumerate() {
        let target = match hovered {
            Some(h) if h == j => 1.22,
            Some(h) if h.abs_diff(j) == 1 => 1.07,
            _ => 1.0,
        };
        *m += (target - *m) * k;
        if (target - *m).abs() > 0.004 {
            moving = true;
        } else {
            *m = target;
        }
    }
    app.animating |= moving;
}

// ---------- Launcher ----------

const SEARCH_TOP: f32 = 20.0;
const SEARCH_H: f32 = 46.0;
const LIST_TOP: f32 = 82.0;
const FOOTER_H: f32 = 56.0;

pub fn list_height(l: &Launcher, s: f32) -> f32 {
    l.h as f32 - (LIST_TOP + FOOTER_H) * s
}

/// Where row `r` sits in the list (from the list's top, before scrolling).
pub fn row_span(l: &Launcher, r: usize, s: f32) -> (f32, f32) {
    let mut y = 0.0;
    for n in 0..=r.min(l.rows.len()) {
        if l.sections.iter().any(|(at, _)| *at == n) {
            y += size::HEADER_H * s;
        }
        if n == r {
            return (y, y + size::ROW_H * s);
        }
        y += size::ROW_H * s;
    }
    (y, y + size::ROW_H * s)
}

pub fn content_height(l: &Launcher, s: f32) -> f32 {
    row_span(l, l.rows.len().saturating_sub(1), s).1 + 8.0 * s
}

pub fn draw_launcher(app: &mut App) {
    let s = app.launcher.scale;
    let (w, h) = (app.launcher.w as f32, app.launcher.h as f32);
    glass_surface(app, w, h, PANEL_R * s, s);
    let mut hits: Vec<(LSpot, Rect)> = Vec::new();
    // The search field, with the cursor in it.
    let field = Rect::new(20.0 * s, SEARCH_TOP * s, w - 40.0 * s, SEARCH_H * s);
    app.gfx.fill(field, Color(1.0, 1.0, 1.0, 0.08), 14.0 * s);
    app.gfx.glass_gradient(field.inset(0.5), 13.5 * s, &[(0.0, Color(1.0, 1.0, 1.0, 0.05)), (1.0, Color(1.0, 1.0, 1.0, 0.18))], Some(1.0));
    draw_icon(app, "search", Rect::new(field.x + 14.0 * s, field.y + (field.h - 18.0 * s) / 2.0, 18.0 * s, 18.0 * s), DIM, s);
    let tx = field.x + 44.0 * s;
    let ty = field.y + (field.h - 20.0 * s) / 2.0;
    let q = app.launcher.query.clone();
    if q.is_empty() {
        app.gfx.text("Search apps, settings and files", tx, ty, field.w - 60.0 * s, 15.0 * s, 400, FAINT, Align::Left, 0, 0.0);
    } else {
        app.gfx.text(&q, tx, ty, field.w - 60.0 * s, 15.0 * s, 400, TEXT, Align::Left, 0, 0.0);
    }
    let cw = if q.is_empty() { 0.0 } else { app.gfx.measure(&q, 15.0 * s, 400).0 };
    app.gfx.fill(Rect::new((tx + cw + 1.0 * s).min(field.right() - 16.0 * s), field.y + 13.0 * s, 1.5 * s, field.h - 26.0 * s), TEXT, 0.0);
    // The rows.
    let list = Rect::new(12.0 * s, LIST_TOP * s, w - 24.0 * s, list_height(&app.launcher, s));
    app.gfx.clip(list);
    let scroll = app.launcher.scroll;
    let rows = app.launcher.rows.clone();
    let sections = app.launcher.sections.clone();
    let searching = !q.trim().is_empty();
    for (n, row) in rows.iter().enumerate() {
        let (top, bottom) = row_span(&app.launcher, n, s);
        if bottom - scroll < 0.0 {
            continue;
        }
        if top - scroll > list.h {
            break;
        }
        if let Some((_, title)) = sections.iter().find(|(at, _)| *at == n) {
            app.gfx.text(title, list.x + 12.0 * s, list.y + top - scroll - size::HEADER_H * s + 8.0 * s, list.w, 12.0 * s, 600, FAINT, Align::Left, 0, 0.0);
        }
        let r = Rect::new(list.x, list.y + top - scroll, list.w, bottom - top);
        hits.push((LSpot::Row(n), r));
        if n == app.launcher.sel && (searching || app.launcher.hover.is_none()) {
            app.gfx.fill(r, SELECTED, 8.0 * s);
        } else if app.launcher.hover == Some(LSpot::Row(n)) {
            app.gfx.fill(r, HOVER, 8.0 * s);
        }
        let ir = Rect::new(r.x + 10.0 * s, r.y + (r.h - 26.0 * s) / 2.0, 26.0 * s, 26.0 * s);
        let png = row.entry.and_then(|e| app.entries.get(e)).and_then(|e| e.icon.clone());
        let drawn = match png {
            Some(p) => app.gfx.image(&p, ir, Fit::Contain, 0.0, 1.0).is_some(),
            None => false,
        };
        if !drawn {
            draw_icon(app, row.glyph, centered(ir, 20.0 * s), DIM, s);
        }
        let label_w = if searching { 90.0 * s } else { 0.0 };
        app.gfx.text(&row.name, ir.right() + 12.0 * s, r.y + (r.h - 18.0 * s) / 2.0, r.w - 70.0 * s - label_w, 14.0 * s, 400, TEXT, Align::Left, 0, 0.0);
        if searching {
            app.gfx.text(row.kind.label(), r.right() - label_w - 12.0 * s, r.y + (r.h - 16.0 * s) / 2.0, label_w, 12.0 * s, 400, FAINT, Align::Right, 0, 0.0);
        }
    }
    if rows.is_empty() && !app.entries.is_empty() {
        app.gfx.text("Nothing found", list.x, list.y + 24.0 * s, list.w, 14.0 * s, 400, DIM, Align::Center, 0, 0.0);
    } else if app.entries.is_empty() && !searching {
        app.gfx.text("Reading the Start menu…", list.x, list.y + 24.0 * s, list.w, 14.0 * s, 400, DIM, Align::Center, 0, 0.0);
    }
    app.gfx.unclip();
    // The footer: Settings and Power, Windows' own.
    let fy = h - FOOTER_H * s;
    app.gfx.fill(Rect::new(0.0, fy, w, 1.0), LINE, 0.0);
    let b = 36.0 * s;
    let power = Rect::new(w - 20.0 * s - b, fy + (FOOTER_H * s - b) / 2.0, b, b);
    let settings = Rect::new(power.x - b - 6.0 * s, power.y, b, b);
    for (spot, r, name) in [(LSpot::Settings, settings, "settings"), (LSpot::Power, power, "shutdown")] {
        if app.launcher.hover == Some(spot) {
            app.gfx.fill(r, HOVER, 8.0 * s);
        }
        draw_icon(app, name, centered(r, 18.0 * s), TEXT, s);
        hits.push((spot, r));
    }
    app.gfx.text(&format!("{} apps", app.entries.len()), 24.0 * s, fy + (FOOTER_H * s - 16.0 * s) / 2.0, 200.0 * s, 12.0 * s, 400, FAINT, Align::Left, 0, 0.0);
    app.launcher.hits = hits;
}

// ---------- Pop-ups ----------

/// A pop-up's size in pixels.
pub fn popup_size(app: &mut App, kind: &PopupKind, s: f32) -> (f32, f32) {
    match kind {
        PopupKind::Label(t) => {
            let (tw, _) = app.gfx.measure(t, 13.0 * s, 400);
            ((tw + 26.0 * s).min(480.0 * s), 32.0 * s)
        }
        PopupKind::Previews { windows, .. } => {
            let n = windows.len().clamp(1, 6) as f32;
            let card = size::THUMB_W * s + 16.0 * s;
            (n * card + 8.0 * s, size::THUMB_H * s + 50.0 * s)
        }
        PopupKind::Overflow => {
            let n = app.tray.iter().filter(|t| !t.promoted).count().max(1);
            let cols = n.min(5) as f32;
            let rows = n.div_ceil(5) as f32;
            (cols * 36.0 * s + 16.0 * s, rows * 36.0 * s + 16.0 * s)
        }
        PopupKind::Control => crate::panels::control_size(app, s),
        PopupKind::Calendar { .. } => crate::panels::calendar_size(s),
    }
}

/// Unregisters the live window thumbnails.
pub fn drop_thumbnails(p: &mut Popup) {
    for t in p.thumbs.drain(..) {
        // SAFETY: a thumbnail Glassbar registered.
        unsafe {
            let _ = DwmUnregisterThumbnail(t);
        }
    }
}

pub fn draw_popup(app: &mut App) {
    let Some(kind) = app.popup.kind.clone() else { return };
    let s = app.popup.scale;
    let (w, h) = (app.popup.w as f32, app.popup.h as f32);
    glass_surface(app, w, h, POPUP_R * s, s);
    let mut hits: Vec<(PopupSpot, Rect)> = Vec::new();
    match &kind {
        PopupKind::Label(t) => {
            app.gfx.text(t, 13.0 * s, (h - 17.0 * s) / 2.0, w - 26.0 * s, 13.0 * s, 400, TEXT, Align::Center, 0, 0.0);
        }
        PopupKind::Previews { windows, item } => {
            let card_w = size::THUMB_W * s + 16.0 * s;
            let mut places: Vec<(isize, Rect)> = Vec::new();
            let icon_path = app.items.get(*item).and_then(|it| app.icon_of(&it.icon_key).cloned());
            for (n, (hwnd, title)) in windows.iter().take(6).enumerate() {
                let card = Rect::new(4.0 * s + n as f32 * card_w, 4.0 * s, card_w, h - 8.0 * s);
                hits.push((PopupSpot::Window(n), card));
                let hovered = matches!(app.popup.hover, Some(PopupSpot::Window(m) | PopupSpot::Close(m)) if m == n);
                if hovered {
                    app.gfx.fill(card, HOVER, 8.0 * s);
                }
                let mut tx = card.x + 10.0 * s;
                if let Some(p) = &icon_path {
                    app.gfx.image(p, Rect::new(tx, card.y + 9.0 * s, 16.0 * s, 16.0 * s), Fit::Contain, 0.0, 1.0);
                    tx += 22.0 * s;
                }
                app.gfx.text(title, tx, card.y + 9.0 * s, card.right() - tx - 34.0 * s, 12.0 * s, 400, TEXT, Align::Left, 0, 0.0);
                if hovered {
                    let close = Rect::new(card.right() - 30.0 * s, card.y + 4.0 * s, 26.0 * s, 26.0 * s);
                    if app.popup.hover == Some(PopupSpot::Close(n)) {
                        app.gfx.fill(close, Color(0.77, 0.17, 0.11, 0.9), 6.0 * s);
                    }
                    draw_icon(app, "close", centered(close, 14.0 * s), TEXT, s);
                    hits.insert(0, (PopupSpot::Close(n), close));
                }
                places.push((*hwnd, Rect::new(card.x + 8.0 * s, card.y + 34.0 * s, size::THUMB_W * s, size::THUMB_H * s)));
            }
            place_thumbnails(&mut app.popup, &places);
        }
        PopupKind::Overflow => {
            let hidden: Vec<String> = app.tray.iter().filter(|t| !t.promoted).map(|t| t.picture_key()).collect();
            for (n, key) in hidden.iter().enumerate() {
                let r = Rect::new(8.0 * s + (n % 5) as f32 * 36.0 * s, 8.0 * s + (n / 5) as f32 * 36.0 * s, 36.0 * s, 36.0 * s);
                if app.popup.hover == Some(PopupSpot::Tray(n)) {
                    app.gfx.fill(r.inset(2.0 * s), HOVER, 6.0 * s);
                }
                app.gfx.raw(key, centered(r, 16.0 * s), 1.0);
                hits.push((PopupSpot::Tray(n), r));
            }
        }
        PopupKind::Control => crate::panels::draw_control(app, w, s, &mut hits),
        PopupKind::Calendar { month } => crate::panels::draw_calendar(app, *month, w, h, s, &mut hits),
    }
    app.popup.hits = hits;
}

/// Live previews of windows, drawn by DWM into the pop-up, each fitted into its place.
fn place_thumbnails(p: &mut Popup, places: &[(isize, Rect)]) {
    if p.thumbs.len() != places.len() {
        drop_thumbnails(p);
        for (hwnd, _) in places {
            // SAFETY: registers a thumbnail of another window into our own.
            if let Ok(t) = unsafe { DwmRegisterThumbnail(p.hwnd, HWND(*hwnd as *mut _)) } {
                p.thumbs.push(t);
            }
        }
    }
    for (t, (_, r)) in p.thumbs.iter().zip(places) {
        // SAFETY: asks DWM about a thumbnail we registered.
        let src = unsafe { DwmQueryThumbnailSourceSize(*t) }.unwrap_or_default();
        let (sw, sh) = (src.cx.max(1) as f32, src.cy.max(1) as f32);
        let k = (r.w / sw).min(r.h / sh);
        let (dw, dh) = (sw * k, sh * k);
        let d = RECT { left: (r.x + (r.w - dw) / 2.0) as i32, top: (r.y + (r.h - dh) / 2.0) as i32, right: (r.x + (r.w + dw) / 2.0) as i32, bottom: (r.y + (r.h + dh) / 2.0) as i32 };
        let props = DWM_THUMBNAIL_PROPERTIES { dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY | DWM_TNP_SOURCECLIENTAREAONLY, rcDestination: d, opacity: 255, fVisible: TRUE, fSourceClientAreaOnly: FALSE, ..Default::default() };
        // SAFETY: updates our own thumbnail.
        unsafe {
            let _ = DwmUpdateThumbnailProperties(*t, &props);
        }
    }
}

/// Makes a window glass (dock, launcher, pop-up).
pub fn glass(hwnd: HWND, small: bool) {
    glass::make_glass(hwnd, TINT, small);
}
