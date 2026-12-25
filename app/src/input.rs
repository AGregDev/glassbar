//! What the pointer does to the dock, the launcher and the pop-ups, and the steps a QA run asks
//! for. The program (`winapp.rs`, `linux/app.rs`) turns its system's events into these calls;
//! points are in window pixels.

use crate::draw::Rect;
use crate::os;
use crate::tray::Press;
use crate::ui::{App, LSpot, PopupKind, PopupSpot, Spot};

/// The spot a point is on, among what a window drew.
fn hit<T: Copy>(hits: &[(T, Rect)], x: i32, y: i32) -> Option<T> {
    hits.iter().find(|(_, r)| (x as f32) >= r.x && (x as f32) < r.right() && (y as f32) >= r.y && (y as f32) < r.bottom()).map(|(s, _)| *s)
}

// ---------- The dock ----------

pub fn bar_move(app: &mut App, i: usize, x: i32, y: i32) {
    let s = app.scale(i);
    let spot = app.spot_at(i, x as f32, y as f32);
    // The pointer weighs on the glass wherever it is on the dock.
    let b = &mut app.bars[i];
    b.pointer = (y >= b.room).then_some((x as f32, y as f32));
    b.dirty = true;
    if let Some((pb, Spot::Item(n), px)) = app.press
        && pb == i
        && app.drag.is_none()
        && (x - px).abs() as f32 > 6.0 * s
        && let Some(p) = app.items.get(n).and_then(|it| it.pin)
    {
        app.drag = Some(p);
        app.hide_popup();
    }
    if let Some(d) = app.drag {
        if let Some(to) = app.pin_slot_at(i, x as f32)
            && to != d
        {
            app.move_pin(d, to);
            app.drag = Some(to);
        }
        app.dirty_bars();
        return;
    }
    let now_on = spot.map(|sp| (i, sp));
    if now_on != app.hover {
        app.hover = now_on;
        app.dirty_bars();
        match spot {
            // Moving along the dock with previews up: follow at once.
            Some(sp @ Spot::Item(_)) if matches!(app.popup.kind, Some(PopupKind::Previews { .. } | PopupKind::Label(_))) => app.hover_popup(i, sp),
            Some(_) => {
                if !app.popup.kind.as_ref().is_some_and(|k| *k == PopupKind::Overflow || k.sticky()) {
                    app.hide_popup();
                }
                crate::start_hover_timer(app.main);
            }
            None => crate::stop_hover_timer(app.main),
        }
    }
    if app.hides(i) {
        crate::autohide_soon(app.main);
    }
}

pub fn bar_leave(app: &mut App, i: usize) {
    app.bars[i].pointer = None;
    app.bars[i].dirty = true;
    if app.press.is_none() {
        app.hover = None;
        crate::stop_hover_timer(app.main);
        app.dirty_bars();
    }
}

/// The left button goes down. True when it is on a button: the pointer is the dock's until the
/// button is let go.
pub fn bar_press(app: &mut App, i: usize, x: i32, y: i32) -> bool {
    let Some(spot) = app.spot_at(i, x as f32, y as f32) else { return false };
    app.press = Some((i, spot, x));
    app.dirty_bars();
    true
}

/// The left button goes up: a click, or the end of a drag. `shift`, `ctrl`: the keys held.
pub fn bar_release(app: &mut App, i: usize, x: i32, y: i32, shift: bool, ctrl: bool) {
    let pressed = app.press.take();
    if app.drag.take().is_some() {
        app.save_pins();
        app.dirty_bars();
        return;
    }
    if let Some((_, spot, _)) = pressed
        && app.spot_at(i, x as f32, y as f32) == Some(spot)
    {
        app.click(i, spot, Press::Left, false, shift, ctrl);
    }
    app.dirty_bars();
}

/// A double click. False when it is only two clicks here (it counts on a tray icon alone).
pub fn bar_double(app: &mut App, i: usize, x: i32, y: i32) -> bool {
    let Some(spot @ Spot::Tray(_)) = app.spot_at(i, x as f32, y as f32) else { return false };
    app.click(i, spot, Press::Double, false, false, false);
    true
}

pub fn bar_right(app: &mut App, i: usize, x: i32, y: i32) {
    match app.spot_at(i, x as f32, y as f32) {
        Some(spot) => app.click(i, spot, Press::Right, false, false, false),
        None => app.click(i, Spot::TaskView, Press::Right, false, false, false),
    }
}

pub fn bar_middle(app: &mut App, i: usize, x: i32, y: i32) {
    if let Some(spot) = app.spot_at(i, x as f32, y as f32) {
        app.click(i, spot, Press::Left, true, false, false);
    }
}

pub fn bar_wheel(app: &mut App, i: usize, x: i32, y: i32, delta: i32) {
    if let Some(spot) = app.spot_at(i, x as f32, y as f32) {
        app.wheel(spot, delta);
    }
}

// ---------- The launcher ----------

/// A character typed: it goes to the search, and a menu over the list closes first.
pub fn launcher_char(app: &mut App, c: char) {
    if c.is_control() {
        return;
    }
    if app.popup.kind == Some(PopupKind::Menu) {
        app.hide_popup();
    }
    app.type_text(c);
}

pub fn launcher_move(app: &mut App, x: i32, y: i32) {
    let h = hit(&app.launcher.hits, x, y);
    if h != app.launcher.hover {
        app.launcher.hover = h;
        app.launcher.dirty = true;
    }
}

pub fn launcher_release(app: &mut App, x: i32, y: i32) {
    match hit(&app.launcher.hits, x, y) {
        Some(LSpot::Row(r)) => {
            app.launcher.sel = r;
            app.run_row(r, false);
        }
        Some(LSpot::Power) => {
            let r = app.launcher.hits.iter().find(|(s, _)| *s == LSpot::Power).map(|(_, r)| *r).unwrap_or_default();
            let (px, py) = (app.launcher.x + r.right() as i32, app.launcher.y + r.y as i32);
            app.power_menu(px, py);
        }
        None => {}
    }
}

pub fn launcher_right(app: &mut App, x: i32, y: i32) {
    if let Some(LSpot::Row(r)) = hit(&app.launcher.hits, x, y) {
        let (px, py) = (app.launcher.x + x, app.launcher.y + y);
        app.launcher_menu(r, px, py);
    }
}

// ---------- Pop-ups ----------

/// Where a slider's pointer is, as a fraction of the slider's track.
fn slide_to(app: &mut App, n: u8, x: i32) {
    if let Some((_, r)) = app.popup.hits.iter().find(|(s, _)| *s == PopupSpot::Slider(n)) {
        let f = (x as f32 - r.x) / r.w.max(1.0);
        app.slide(n, f);
    }
}

pub fn popup_move(app: &mut App, x: i32, y: i32) {
    if let Some(n) = app.popup.slide {
        slide_to(app, n, x);
        return;
    }
    let h = hit(&app.popup.hits, x, y);
    if h != app.popup.hover {
        app.popup.hover = h;
        app.popup.dirty = true;
    }
}

/// The left button goes down. True when it is on a slider: the pointer is the pop-up's while the
/// slider is dragged.
pub fn popup_press(app: &mut App, x: i32, y: i32) -> bool {
    let Some(PopupSpot::Slider(n)) = hit(&app.popup.hits, x, y) else { return false };
    app.popup.slide = Some(n);
    slide_to(app, n, x);
    true
}

pub fn popup_release(app: &mut App, x: i32, y: i32) {
    if app.popup.slide.take().is_some() {
        app.popup.dirty = true;
        return;
    }
    if let Some(s) = hit(&app.popup.hits, x, y) {
        app.popup_click(s, Press::Left);
    }
}

pub fn popup_right(app: &mut App, x: i32, y: i32) {
    match hit(&app.popup.hits, x, y) {
        Some(s @ PopupSpot::Tray(_)) => app.popup_click(s, Press::Right),
        // A menu's row takes either button, as Windows' menus do.
        Some(s @ PopupSpot::Menu(_)) => app.popup_click(s, Press::Left),
        _ => {}
    }
}

// ---------- QA ----------

/// What a QA run asks for: what a person would do, by number (`Spot::code`, `ui::cmd`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    /// A dock button; `l`: 0 left, 1 middle, 2 right, 3 with Shift, 4 double, 5 with Ctrl+Shift.
    Click,
    /// The button held down on the first dock (`w` = 1) or let go (`w` = 0): the liquid drop
    /// squashes.
    Point,
    /// The pointer rests on a dock button, or (another number) leaves the dock.
    Hover,
    /// A menu command.
    Command,
    /// The button at `w` dragged to `l`.
    Drag,
    /// A place in the pop-up: `l` says which kind, `w` which one.
    Popup,
    /// The wheel over a dock button, by `l`.
    Wheel,
    /// A launcher row opened, or (`l` = 1) its menu.
    Row,
    /// The desktop shown.
    Desktop,
    /// The state written to the log.
    State,
}

pub fn qa_step(app: &mut App, step: Step, w: usize, l: isize) {
    match step {
        Step::Click => {
            let Some(spot) = Spot::from_code(w) else { return };
            let press = match l {
                2 => Press::Right,
                4 => Press::Double,
                _ => Press::Left,
            };
            app.click(0, spot, press, l == 1, l == 3 || l == 5, l == 5);
        }
        Step::Point => {
            app.press = (w == 1).then(|| (0, app.hover.map_or(Spot::Launcher, |(_, sp)| sp), 0));
            app.dirty_bars();
        }
        Step::Hover => {
            if let Some(spot) = Spot::from_code(w) {
                app.hover = Some((0, spot));
                app.hover_popup(0, spot);
                // The pointer's weight sits on the middle of the spot (window pixels).
                if let Some(b) = app.bars.first_mut()
                    && let Some((_, r)) = b.hits.iter().find(|(s, _)| *s == spot)
                {
                    b.pointer = Some((r.x + r.w / 2.0, b.room as f32 + r.y + r.h / 2.0));
                }
            } else {
                app.hover = None;
                app.hide_popup();
                if let Some(b) = app.bars.first_mut() {
                    b.pointer = None;
                }
            }
            app.dirty_bars();
        }
        Step::Command => app.run_command(w as u32),
        Step::Drag => {
            let (from, to) = (w, l as usize);
            if let (Some(f), Some(t)) = (app.items.get(from).and_then(|i| i.pin), app.items.get(to).and_then(|i| i.pin)) {
                app.drag = Some(f);
                app.move_pin(f, t);
                app.drag = None;
                app.save_pins();
            }
        }
        Step::Popup => {
            let spot = match l {
                1 => PopupSpot::Close(w),
                2 => PopupSpot::Tray(w),
                3 => PopupSpot::Tile(w as u8),
                // A slider: w = which * 1000 + value (0 to 100).
                4 => {
                    app.slide((w / 1000) as u8, (w % 1000) as f32 / 100.0);
                    return;
                }
                5 => PopupSpot::Month(w as i32 - 1),
                6 => PopupSpot::Output(w),
                8 => PopupSpot::Power(w),
                7 => PopupSpot::AppMute(w),
                9 => PopupSpot::Menu(w),
                10 => PopupSpot::Wired(w),
                11 => PopupSpot::Wlan(w),
                12 => PopupSpot::Setting(w as u8),
                13 => PopupSpot::Engine(w),
                _ => PopupSpot::Window(w),
            };
            app.popup_click(spot, Press::Left);
        }
        Step::Wheel => {
            if let Some(spot) = Spot::from_code(w) {
                app.wheel(spot, l as i32);
            }
        }
        Step::Row => match l {
            1 => app.launcher_menu(w, 0, 0),
            _ => app.run_row(w, false),
        },
        Step::Desktop => os::press(os::Keys::Desktop),
        Step::State => crate::log(&format!("state {}", app.state())),
    }
}
