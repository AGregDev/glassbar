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
pub const ICONS_USED: &[&str] = &["grid", "taskview", "chevronUp", "wifi", "wifiOff", "network", "sound", "volumeX", "battery", "plug", "search", "settings", "shutdown", "app", "close", "calculator", "arrowRight", "file", "globe", "folder", "terminal", "trash"];

/// The glass tint behind every window: dark, about two thirds opaque (ARGB).
pub const TINT: u32 = 0xB0_16_16_1A;

const TEXT: Color = Color(1.0, 1.0, 1.0, 0.95);
const DIM: Color = Color(1.0, 1.0, 1.0, 0.62);
const FAINT: Color = Color(1.0, 1.0, 1.0, 0.42);
const HOVER: Color = Color(1.0, 1.0, 1.0, 0.10);
const PRESSED: Color = Color(1.0, 1.0, 1.0, 0.06);
const ACTIVE: Color = Color(1.0, 1.0, 1.0, 0.08);
const SELECTED: Color = Color(1.0, 1.0, 1.0, 0.13);
const LINE: Color = Color(1.0, 1.0, 1.0, 0.09);
/// The one accent: a window asking for attention.
const ATTENTION: Color = Color::hex(0xFFB547);

fn draw_icon(app: &mut App, name: &'static str, r: Rect, c: Color, s: f32) {
    if let Some((n, svg)) = icon(name) {
        app.gfx.icon(n, svg, r, c, false, 1.5 * s.max(1.0) * (r.w / (24.0 * s)).clamp(0.6, 1.2));
    }
}

fn centered(r: Rect, side: f32) -> Rect {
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
    if !app.items.is_empty() {
        x += size::SEP * s;
        for n in 0..app.items.len() {
            hits.push((Spot::Item(n), Rect::new(x, top, slot, slot)));
            x += slot;
        }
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
    let tw = app.gfx.measure(&time, 12.0 * s, 500).0.max(app.gfx.measure(&date, 11.0 * s, 400).0);
    let cw = tw + 20.0 * s;
    hits.push((Spot::Clock, Rect::new(x, top, cw, slot)));
    x += cw + size::PAD * s;
    app.bars[i].hits = hits;
    (x.ceil() as i32, h.ceil() as i32)
}

pub fn draw_bar(app: &mut App, i: usize) {
    let s = app.scale(i);
    let (w, h) = (app.bars[i].w as f32, app.bars[i].h as f32);
    let hits = app.bars[i].hits.clone();
    // A faint lift over the glass, and a highlight along the top edge.
    app.gfx.fill(Rect::new(0.0, 0.0, w, h), Color(1.0, 1.0, 1.0, 0.025), 0.0);
    app.gfx.fill(Rect::new(0.0, 0.0, w, 1.0), Color(1.0, 1.0, 1.0, 0.07), 0.0);
    let hover = app.hover.filter(|(b, _)| *b == i).map(|(_, sp)| sp);
    let pressed = app.press.filter(|(b, _, _)| *b == i).map(|(_, sp, _)| sp);
    let mut seps: Vec<f32> = Vec::new();
    let mut last_group = 0;
    for (spot, r) in &hits {
        let group = match spot {
            Spot::Launcher | Spot::TaskView => 0,
            Spot::Item(_) => 1,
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
            _ => false,
        };
        let bg = if pressed == Some(*spot) {
            Some(PRESSED)
        } else if hover == Some(*spot) {
            Some(HOVER)
        } else if active {
            Some(ACTIVE)
        } else {
            None
        };
        let dragging = matches!(spot, Spot::Item(n) if app.drag.is_some() && app.items.get(*n).and_then(|it| it.pin) == app.drag);
        if let Some(c) = bg {
            app.gfx.fill(r.inset(2.0 * s), c, 8.0 * s);
        }
        if dragging {
            app.gfx.stroke(r.inset(2.5 * s), Color(1.0, 1.0, 1.0, 0.35), 8.0 * s, 1.0 * s);
        }
        draw_spot(app, i, *spot, *r, s);
    }
    for x in seps {
        app.gfx.fill(Rect::new(x.round(), h * 0.3, 1.0, h * 0.4), LINE, 0.0);
    }
}

fn draw_spot(app: &mut App, _bar: usize, spot: Spot, r: Rect, s: f32) {
    match spot {
        Spot::Launcher => draw_icon(app, "grid", centered(r, 20.0 * s), TEXT, s),
        Spot::TaskView => draw_icon(app, "taskview", centered(r, 19.0 * s), TEXT, s),
        Spot::Item(n) => {
            let Some(it) = app.items.get(n).cloned() else { return };
            let ir = centered(Rect::new(r.x, r.y - 2.0 * s, r.w, r.h), size::ICON * s);
            let drawn = match app.icon_of(&it.icon_key).cloned() {
                Some(path) => app.gfx.image(&path, ir, Fit::Contain, 0.0, 1.0).is_some(),
                None => false,
            };
            if !drawn {
                draw_icon(app, "app", centered(ir, 22.0 * s), DIM, s);
            }
            if !it.windows.is_empty() {
                let active = app.active_window(n).is_some();
                let flashing = app.flashing(n);
                let (w, c) = if flashing {
                    (16.0, ATTENTION)
                } else if active {
                    (16.0, TEXT)
                } else {
                    (6.0, Color(1.0, 1.0, 1.0, 0.55))
                };
                let pill = Rect::new(r.x + (r.w - w * s) / 2.0, r.bottom() - 4.0 * s, w * s, 3.0 * s);
                app.gfx.fill(pill, c, 1.5 * s);
            }
        }
        Spot::Chevron => draw_icon(app, "chevronUp", centered(r, 16.0 * s), TEXT, s),
        Spot::Tray(n) => {
            let icons: Vec<String> = app.tray.iter().filter(|t| t.promoted).map(|t| t.picture_key()).collect();
            if let Some(key) = icons.get(n) {
                app.gfx.raw(key, centered(r, 16.0 * s), 1.0);
            }
        }
        Spot::Net => {
            let name = match app.status.net {
                Net::Wireless => "wifi",
                Net::Wired => "network",
                Net::None => "wifiOff",
            };
            draw_icon(app, name, centered(r, 16.0 * s), TEXT, s);
        }
        Spot::Volume => {
            let muted = app.status.volume.is_none_or(|(v, m)| m || v == 0);
            draw_icon(app, if muted { "volumeX" } else { "sound" }, centered(r, 16.0 * s), TEXT, s);
        }
        Spot::Battery => {
            let Some((pct, charging)) = app.status.battery else { return };
            let b = centered(r, 18.0 * s);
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
            app.gfx.text(&time, r.x, mid - 16.0 * s, r.w, 12.0 * s, 500, TEXT, Align::Center, 0, 0.0);
            app.gfx.text(&date, r.x, mid + 1.0 * s, r.w, 11.0 * s, 400, DIM, Align::Center, 0, 0.0);
        }
    }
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
    app.gfx.fill(Rect::new(0.0, 0.0, w, h), Color(1.0, 1.0, 1.0, 0.02), 0.0);
    let mut hits: Vec<(LSpot, Rect)> = Vec::new();
    // The search field, with the cursor in it.
    let field = Rect::new(20.0 * s, SEARCH_TOP * s, w - 40.0 * s, SEARCH_H * s);
    app.gfx.fill(field, Color(1.0, 1.0, 1.0, 0.08), 10.0 * s);
    app.gfx.stroke(field, Color(1.0, 1.0, 1.0, 0.10), 10.0 * s, 1.0);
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
    app.gfx.fill(Rect::new(0.0, 0.0, w, h), Color(1.0, 1.0, 1.0, 0.03), 0.0);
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
