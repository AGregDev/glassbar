//! One frame: draws what changed (docks, launcher, pop-up) and makes the glass behind it, from
//! the live picture of what is behind a dock or from the wallpaper. `view.rs` draws what is on
//! the glass; the program (`winapp.rs`, `linux/app.rs`) says when.

use crate::os::RECT;
use crate::ui::{App, size};
use crate::{liquid, log, now, start_anim_timer, start_behind_timer, view};
use std::cell::Cell;

thread_local! {
    static FIRST_FRAME: Cell<bool> = const { Cell::new(false) };
}

pub fn draw_all(app: &mut App) {
    let t = now();
    app.animating = false;
    for i in 0..app.bars.len() {
        if !app.bars[i].dirty {
            continue;
        }
        app.bars[i].dirty = false;
        let (w, h) = view::layout_bar(app, i);
        if (w, h) != (app.bars[i].w, app.bars[i].h) {
            let b = &mut app.bars[i];
            b.w = w;
            b.h = h;
            let a = b.screen.area;
            b.x = a.left + (a.right - a.left - w) / 2;
            b.y = if app.qa { a.top + (a.bottom - a.top) * 3 / 5 } else { a.bottom - (size::GAP * b.screen.scale) as i32 - h };
            app.place_bar(i);
            app.bars[i].dirty = false;
        }
        let (w, h) = (app.bars[i].w as u32, (app.bars[i].h + app.bars[i].room) as u32);
        view::step_weight(app, i);
        make_liquid(app, i);
        if app.bars[i].surface.is_none() {
            app.bars[i].surface = app.gfx.surface(app.bars[i].hwnd, w, h).ok();
        }
        let Some(mut s) = app.bars[i].surface.take() else { continue };
        if app.gfx.begin(&mut s, w, h, t).is_ok() {
            view::draw_bar(app, i);
            if let Err(e) = app.gfx.end(&mut s) {
                log(&format!("draw bar: {e}"));
            }
        }
        app.bars[i].surface = Some(s);
        app.frames += 1;
        if !FIRST_FRAME.get() {
            FIRST_FRAME.set(true);
            log(&format!("first frame {:.0} ms", now()));
        }
    }
    if app.launcher.open && app.launcher.dirty {
        draw_launcher_now(app);
    }
    if app.popup.kind.is_some() && app.popup.dirty {
        draw_popup_now(app);
    }
    if app.animating {
        start_anim_timer(app.main);
    }
}

/// Draws the launcher now. Called before it is shown too, so it never shows the picture it
/// had when it last closed (an old search) for a frame.
pub fn draw_launcher_now(app: &mut App) {
    if !app.launcher.open {
        return;
    }
    let t = now();
    app.launcher.dirty = false;
    let l = &app.launcher;
    glass_behind(app, l.x + l.w / 2, l.y + l.h / 2);
    let (w, h) = (app.launcher.w as u32, app.launcher.h as u32);
    if app.launcher.surface.is_none() {
        app.launcher.surface = app.gfx.surface(app.launcher.hwnd, w, h).ok();
    }
    if let Some(mut s) = app.launcher.surface.take() {
        if app.gfx.begin(&mut s, w, h, t).is_ok() {
            view::draw_launcher(app);
            let _ = app.gfx.end(&mut s);
        }
        app.launcher.surface = Some(s);
    }
}

/// Draws the pop-up now. Called before it is shown, moved or resized too: shown first, it
/// would flash the last panel's picture (or that picture stretched) until the next draw.
pub fn draw_popup_now(app: &mut App) {
    if app.popup.kind.is_none() {
        return;
    }
    let t = now();
    app.popup.dirty = false;
    let p = &app.popup;
    glass_behind(app, p.x + p.w / 2, p.y + p.h / 2);
    let (w, h) = (app.popup.w as u32, app.popup.h as u32);
    if app.popup.surface.is_none() {
        app.popup.surface = app.gfx.surface(app.popup.hwnd, w, h).ok();
    }
    if let Some(mut s) = app.popup.surface.take() {
        if app.gfx.begin(&mut s, w, h, t).is_ok() {
            view::draw_popup(app);
            let _ = app.gfx.end(&mut s);
        }
        app.popup.surface = Some(s);
    }
}

/// Whether the docks show what is really behind them (desktop duplication). QA runs use the
/// wallpaper, so screenshots of the dock stay the same from run to run, unless `--live-glass`.
pub fn live_glass(qa: bool) -> bool {
    if std::env::var_os("GLASSBAR_BISECT_A").is_some() {
        return false;
    }
    !qa || std::env::args().any(|a| a == "--live-glass")
}

/// Debugging the look (`GLASSBAR_GLASS_SHOT=1`): the dock can be captured, and its live glass
/// keeps the first picture (else it would show itself).
fn glass_shot() -> bool {
    std::env::var_os("GLASSBAR_GLASS_SHOT").is_some()
}

/// The strip of screen a dock's live glass is made from: the dock and a little around it (the
/// edges bend what lies just beyond them, the blur reaches a little further), down to the
/// bottom (where it slides). Opened again when the dock changes size.
fn behind_band(app: &App, i: usize) -> RECT {
    let b = &app.bars[i];
    let a = b.screen.area;
    let reach = (48.0 * b.screen.scale) as i32;
    let mut r = RECT { left: b.x - reach, top: b.y - b.room - reach, right: b.x + b.w + reach, bottom: b.y + b.h + reach };
    // The launcher and pop-ups over this dock's screen are glass too: the band reaches them.
    let on_screen = |x: i32, y: i32| x >= a.left && x < a.right && y >= a.top && y < a.bottom;
    let mut add = |x: i32, y: i32, w: i32, h: i32| {
        if w > 0 && h > 0 && on_screen(x + w / 2, y + h / 2) {
            r = RECT { left: r.left.min(x - reach), top: r.top.min(y - reach), right: r.right.max(x + w + reach), bottom: r.bottom.max(y + h + reach) };
        }
    };
    if app.launcher.open {
        let l = &app.launcher;
        add(l.x, l.y, l.w, l.h);
    }
    if app.popup.kind.is_some() {
        let p = &app.popup;
        add(p.x, p.y, p.w, p.h);
    }
    RECT { left: r.left.max(a.left), top: r.top.max(a.top), right: r.right.min(a.right), bottom: r.bottom.min(a.bottom).max(b.y + 1) }
}

/// Opens dock `i`'s live picture of what is behind it, if it has none (at most every 3 s
/// after a failure: a locked screen, a display change).
fn open_behind(app: &mut App, i: usize) {
    let b = &app.bars[i];
    // (Over a full-screen window the dock is up only for the launcher or a panel.)
    if !live_glass(app.qa) || b.h == 0 || b.shown <= 0.0 {
        return;
    }
    let band = behind_band(app, i);
    let b = &mut app.bars[i];
    if let Some(x) = b.behind.as_mut()
        && x.band != band
    {
        if app.gfx.behind_reband(x, band) {
            app.gfx.behind_seed(x);
        } else {
            b.behind = None;
            b.behind_tried = -1e9;
        }
    }
    if b.behind.is_some() || now() - b.behind_tried < 3000.0 {
        return;
    }
    b.behind_tried = now();
    let area = b.screen.area;
    b.behind = app.gfx.behind_open(area, band);
    if app.bars[i].behind.is_some() {
        log("live glass on");
        let b = &mut app.bars[i];
        if let Some(x) = b.behind.as_mut() {
            let _ = app.gfx.behind_poll(x);
            if !x.has_frame {
                app.gfx.behind_seed(x);
            }
        }
    } else {
        log("live glass unavailable: using the wallpaper");
    }
}

/// Makes sure the live picture behind the dock on the screen at (`x`, `y`) reaches the
/// launcher or pop-up there (their glass is made from it).
fn glass_behind(app: &mut App, x: i32, y: i32) {
    let on = app.bars.iter().position(|b| {
        let a = b.screen.area;
        x >= a.left && x < a.right && y >= a.top && y < a.bottom
    });
    if let Some(i) = on {
        open_behind(app, i);
        if app.bars[i].behind.is_some() {
            start_behind_timer(app.main);
        }
    }
}

/// One look at what is behind each dock that is up. False when no dock needs looking.
pub fn poll_behind(app: &mut App) -> bool {
    let mut any = false;
    for i in 0..app.bars.len() {
        let b = &mut app.bars[i];
        if b.shown <= 0.0 {
            continue;
        }
        let Some(x) = b.behind.as_mut() else { continue };
        if x.has_frame && x.fresh && glass_shot() {
            // The picture is kept: the dock and panels may now be captured (to check the look).
            crate::os::allow_capture(app, i);
            continue;
        }
        any = true;
        match app.gfx.behind_poll(x) {
            Ok(true) => {
                if !std::mem::replace(&mut b.glass_seen, true) {
                    log("live glass first picture");
                }
                b.dirty = true;
                // The launcher and pop-ups show the same picture.
                app.launcher.dirty |= app.launcher.open;
                app.popup.dirty |= app.popup.kind.is_some();
            }
            Ok(false) => {}
            Err(e) => {
                log(&format!("live glass lost: {e}"));
                b.behind = None;
                b.behind_tried = now();
                b.dirty = true;
            }
        }
    }
    any
}

/// Makes dock `i`'s glass: the light and bend maps for the live glass, or, without it, the
/// glass picture from the wallpaper.
fn make_liquid(app: &mut App, i: usize) {
    open_behind(app, i);
    let waiting = app.bars[i].behind.as_ref().is_some_and(|x| !x.has_frame);
    if waiting && app.bars[i].shown > 0.0 {
        // The first picture comes with the screen's next frame.
        start_behind_timer(app.main);
    }
    if app.bars[i].behind.as_ref().is_some_and(|x| x.has_frame) {
        let shape = view::dock_shape(&app.bars[i]);
        let rest = liquid::Shape { swell: 0.0, at: 0.0, ..shape };
        let b = &mut app.bars[i];
        if b.maps_for != Some(shape) || !app.gfx.has_raw(&format!("light:{i}")) {
            b.maps_for = Some(shape);
            let s = b.screen.scale;
            let (w, h) = (b.w.max(1) as usize, (b.h + b.room).max(1) as usize);
            if b.rest_maps.as_ref().is_none_or(|(r, _)| *r != rest) {
                b.rest_maps = Some((rest, liquid::glass_maps(w, h, &rest, s, liquid::bend_scale(s))));
            }
            let Some((_, at_rest)) = &b.rest_maps else { return };
            let (bend, light) = liquid::swell_maps(w, h, &shape, s, liquid::bend_scale(s), at_rest);
            app.gfx.put_raw(&format!("light:{i}"), w as u32, h as u32, &light);
            app.gfx.put_raw(&format!("bend:{i}"), w as u32, h as u32, &bend);
        }
        if app.bars[i].shown > 0.0 && !glass_shot() {
            start_behind_timer(app.main);
        }
        return;
    }
    make_wallpaper_glass(app, i);
}

/// Makes dock `i`'s glass picture from the wallpaper again when the dock moved or changed size
/// (or the wallpaper changed: its backdrop was dropped).
fn make_wallpaper_glass(app: &mut App, i: usize) {
    let b = &mut app.bars[i];
    let at = (b.x, b.y, b.w, b.h);
    let key = format!("liquid:{i}");
    if b.backdrop.is_none() {
        // The band from a little above the dock (the edges bend what lies just beyond them).
        let t = now();
        let reach = (40.0 * b.screen.scale) as i32;
        b.backdrop = Some(liquid::backdrop(&b.screen, b.y - reach, b.y + b.h + reach));
        log(&format!("wallpaper read in {:.0} ms", now() - t));
        b.glass_at = (0, 0, 0, 0);
    } else if b.glass_at == at && app.gfx.has_raw(&key) {
        return;
    }
    let b = &mut app.bars[i];
    let Some(bd) = &b.backdrop else { return };
    // A dock that moved above the band (QA places it mid-screen) needs a band from higher up.
    let margin = (12.0 * b.screen.scale) as i32;
    // (Clamped to the screen, which is as far as a band can reach.)
    let (a, z) = ((b.y - margin).max(b.screen.area.top), (b.y + b.h + margin).min(b.screen.area.bottom));
    if a < bd.y || z > bd.y + bd.h as i32 {
        b.backdrop = None;
        make_wallpaper_glass(app, i);
        return;
    }
    let s = b.screen.scale;
    let px = liquid::compose(bd, b.x, b.y, b.w.max(0) as usize, b.h.max(0) as usize, view::DOCK_R * s, s);
    let (w, h) = (b.w as u32, b.h as u32);
    b.glass_at = at;
    app.gfx.put_raw(&key, w, h, &px);
}
