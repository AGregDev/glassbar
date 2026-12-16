//! The two panels that replace Windows' flyouts (which look broken with the taskbar hidden):
//! the control center (Wi-Fi, Bluetooth, sound, brightness, what is playing, capture, Settings,
//! power), its sound page (the outputs and each app's volume) and the calendar (the time, the
//! date, the month).

use crate::draw::{Align, Color, Fit, Rect};
use crate::status::Net;
use crate::ui::{App, PopupSpot, slider, tile};
use crate::view::{DIM, FAINT, HOVER, LINE, TEXT, centered, draw_filled, draw_icon};

const CONTROL_W: f32 = 360.0;
const PAD: f32 = 16.0;
const TILE_H: f32 = 76.0;
const ROW_H: f32 = 40.0;
const MEDIA_H: f32 = 76.0;
const FOOTER_H: f32 = 56.0;
/// The row of small tiles: microphone, stay awake, project, cast.
const QUICK_H: f32 = 64.0;
/// The line naming the sound output under the volume.
const OUTPUT_H: f32 = 18.0;
/// A switched-on tile: light glass, dark ink.
const ON: Color = Color(1.0, 1.0, 1.0, 0.90);
const INK: Color = Color(0.07, 0.07, 0.09, 1.0);

// ---------- Control center ----------

pub fn control_size(app: &App, s: f32) -> (f32, f32) {
    let mut h = PAD + TILE_H + PAD + QUICK_H + PAD + ROW_H;
    if output_name(app).is_some() {
        h += OUTPUT_H;
    }
    if app.controls.brightness.is_some() {
        h += 8.0 + ROW_H;
    }
    if app.playing.is_some() {
        h += PAD + MEDIA_H;
    }
    h += PAD + FOOTER_H;
    (CONTROL_W * s, h * s)
}

pub fn draw_control(app: &mut App, w: f32, s: f32, hits: &mut Vec<(PopupSpot, Rect)>) {
    let hover = app.popup.hover;
    let p = PAD * s;
    // Wi-Fi and Bluetooth: the tile switches the radio, its arrow opens the Settings page.
    let tw = (w - 2.0 * p - 12.0 * s) / 2.0;
    let wifi_sub = match (app.controls.wifi, app.status.net) {
        (_, Net::Wired) => app.controls.network.clone().unwrap_or_else(|| "Ethernet".into()),
        (Some(false), _) => "Off".into(),
        (_, Net::Wireless) => app.controls.network.clone().unwrap_or_else(|| "Connected".into()),
        (None, Net::None) => "Not available".into(),
        (_, Net::None) => "Not connected".into(),
    };
    let wifi_on = app.status.net == Net::Wired || app.controls.wifi == Some(true);
    let net_icon = match (app.status.net, app.controls.wifi) {
        (Net::Wired, _) => "network",
        (_, Some(false)) => "wifiOff",
        _ => "wifi",
    };
    let net_title = if app.status.net == Net::Wired { "Network" } else { "Wi-Fi" };
    let bt = app.controls.bluetooth;
    let bt_sub = match bt {
        Some(true) => "On",
        Some(false) => "Off",
        None => "Not available",
    };
    let tiles = [
        (tile::WIFI, tile::WIFI_SETTINGS, net_icon, net_title, wifi_sub, wifi_on),
        (tile::BLUETOOTH, tile::BLUETOOTH_SETTINGS, "bluetooth", "Bluetooth", bt_sub.to_owned(), bt == Some(true)),
    ];
    for (n, (main, more, icon_name, title, sub, on)) in tiles.into_iter().enumerate() {
        let r = Rect::new(p + n as f32 * (tw + 12.0 * s), p, tw, TILE_H * s);
        let arrow = Rect::new(r.right() - 34.0 * s, r.y, 34.0 * s, r.h);
        let body = Rect::new(r.x, r.y, r.w - arrow.w, r.h);
        let (bg, fg, sub_c) = if on { (ON, INK, Color(0.07, 0.07, 0.09, 0.62)) } else { (Color(1.0, 1.0, 1.0, 0.08), TEXT, DIM) };
        app.gfx.fill(r, bg, 14.0 * s);
        if hover == Some(PopupSpot::Tile(main)) || hover == Some(PopupSpot::Tile(more)) {
            app.gfx.fill(r, if on { Color(0.0, 0.0, 0.0, 0.06) } else { HOVER }, 14.0 * s);
        }
        draw_icon(app, icon_name, Rect::new(r.x + 14.0 * s, r.y + 13.0 * s, 20.0 * s, 20.0 * s), fg, s);
        app.gfx.text(title, r.x + 14.0 * s, r.y + 39.0 * s, body.w - 18.0 * s, 13.0 * s, 500, fg, Align::Left, 1, 0.0);
        app.gfx.text(&sub, r.x + 14.0 * s, r.y + 55.0 * s, body.w - 18.0 * s, 12.0 * s, 400, sub_c, Align::Left, 1, 0.0);
        app.gfx.fill(Rect::new(arrow.x, r.y + 18.0 * s, 1.0, r.h - 36.0 * s), if on { Color(0.0, 0.0, 0.0, 0.10) } else { LINE }, 0.0);
        draw_icon(app, "chevronRight", centered(arrow, 16.0 * s), if on { sub_c } else { DIM }, s);
        hits.push((PopupSpot::Tile(more), arrow));
        hits.push((PopupSpot::Tile(main), body));
    }
    let mut y = p + TILE_H * s + p;
    // The small tiles: the microphone's mute, stay awake and dark mode switches; project opens
    // a menu of the display modes.
    let mic_sub = match app.mic {
        Some(true) => "Mic off",
        Some(false) => "Mic on",
        None => "No mic",
    };
    let quick = [
        (tile::MIC, if app.mic == Some(true) { "micOff" } else { "mic" }, mic_sub, app.mic == Some(false), app.mic.is_some()),
        (tile::AWAKE, "coffee", "Stay awake", app.awake, true),
        (tile::DARK, "moon", "Dark mode", app.dark, true),
        (tile::PROJECT, "monitor", "Project", false, true),
    ];
    let qw = (w - 2.0 * p - 3.0 * 8.0 * s) / 4.0;
    for (n, (t, icon_name, label, on, usable)) in quick.into_iter().enumerate() {
        let r = Rect::new(p + n as f32 * (qw + 8.0 * s), y, qw, QUICK_H * s);
        let (bg, fg) = if on { (ON, INK) } else { (Color(1.0, 1.0, 1.0, 0.08), if usable { TEXT } else { DIM }) };
        app.gfx.fill(r, bg, 12.0 * s);
        if usable && hover == Some(PopupSpot::Tile(t)) {
            app.gfx.fill(r, if on { Color(0.0, 0.0, 0.0, 0.06) } else { HOVER }, 12.0 * s);
        }
        draw_icon(app, icon_name, Rect::new(r.x + (r.w - 18.0 * s) / 2.0, r.y + 12.0 * s, 18.0 * s, 18.0 * s), fg, s);
        app.gfx.text(label, r.x + 4.0 * s, r.y + 38.0 * s, r.w - 8.0 * s, 11.5 * s, 500, fg, Align::Center, 1, 0.0);
        if usable {
            hits.push((PopupSpot::Tile(t), r));
        }
    }
    y += QUICK_H * s + p;
    // Sound: mute, the volume, and Settings' sound page.
    let (vol, muted) = app.status.volume.unwrap_or((0, true));
    let mute = Rect::new(p - 6.0 * s, y + (ROW_H * s - 36.0 * s) / 2.0, 36.0 * s, 36.0 * s);
    if hover == Some(PopupSpot::Tile(tile::MUTE)) {
        app.gfx.fill(mute, HOVER, 10.0 * s);
    }
    draw_icon(app, if muted || vol == 0 { "volumeX" } else { "sound" }, centered(mute, 19.0 * s), TEXT, s);
    hits.push((PopupSpot::Tile(tile::MUTE), mute));
    let more = Rect::new(w - p - 30.0 * s, mute.y, 36.0 * s, 36.0 * s);
    if hover == Some(PopupSpot::Tile(tile::SOUND_SETTINGS)) {
        app.gfx.fill(more, HOVER, 10.0 * s);
    }
    draw_icon(app, "chevronRight", centered(more, 16.0 * s), DIM, s);
    hits.push((PopupSpot::Tile(tile::SOUND_SETTINGS), more));
    let track = Rect::new(mute.right() + 8.0 * s, y, more.x - mute.right() - 16.0 * s, ROW_H * s);
    draw_slider(app, track, if muted { 0.0 } else { vol as f32 / 100.0 }, app.popup.slide == Some(slider::VOLUME), s);
    hits.push((PopupSpot::Slider(slider::VOLUME), track));
    y += ROW_H * s;
    if let Some(name) = output_name(app) {
        app.gfx.text(&name, track.x + 9.0 * s, y - 6.0 * s, track.w - 18.0 * s, 11.5 * s, 400, DIM, Align::Left, 1, 0.0);
        y += OUTPUT_H * s;
    }
    // Brightness, when a screen lets it be set.
    if let Some(b) = app.controls.brightness {
        y += 8.0 * s;
        draw_icon(app, "sun", centered(Rect::new(mute.x, y, mute.w, ROW_H * s), 19.0 * s), TEXT, s);
        let track = Rect::new(track.x, y, track.w, ROW_H * s);
        draw_slider(app, track, b as f32 / 100.0, app.popup.slide == Some(slider::BRIGHTNESS), s);
        hits.push((PopupSpot::Slider(slider::BRIGHTNESS), track));
        y += ROW_H * s;
    }
    // What is playing.
    if let Some(np) = app.playing.clone() {
        y += p;
        let card = Rect::new(p, y, w - 2.0 * p, MEDIA_H * s);
        app.gfx.fill(card, Color(1.0, 1.0, 1.0, 0.07), 14.0 * s);
        let art = Rect::new(card.x + 12.0 * s, card.y + 12.0 * s, 52.0 * s, 52.0 * s);
        crate::view::draw_art(app, np.art.as_deref(), art, 10.0 * s, s);
        let bw = 34.0 * s;
        let controls_x = card.right() - 8.0 * s - 3.0 * bw;
        let tx = art.right() + 12.0 * s;
        let tw = controls_x - tx - 6.0 * s;
        app.gfx.text(&np.title, tx, card.y + 18.0 * s, tw, 14.0 * s, 500, TEXT, Align::Left, 1, 0.0);
        let by = if np.app.is_empty() { np.artist.clone() } else if np.artist.is_empty() { np.app.clone() } else { format!("{} · {}", np.artist, np.app) };
        app.gfx.text(&by, tx, card.y + 40.0 * s, tw, 12.0 * s, 400, DIM, Align::Left, 1, 0.0);
        for (n, (t, name)) in [(tile::PREVIOUS, "skipBack"), (tile::PLAY, if np.playing { "pause" } else { "play" }), (tile::NEXT, "skipForward")].into_iter().enumerate() {
            let b = Rect::new(controls_x + n as f32 * bw, card.y + (card.h - bw) / 2.0, bw, bw);
            if hover == Some(PopupSpot::Tile(t)) {
                app.gfx.fill(b, HOVER, bw / 2.0);
            }
            draw_filled(app, name, centered(b, if t == tile::PLAY { 18.0 } else { 15.0 } * s), TEXT);
            hits.push((PopupSpot::Tile(t), b));
        }
        y += MEDIA_H * s;
    }
    // The footer: the battery, capture, Settings and power.
    y += p;
    app.gfx.fill(Rect::new(0.0, y, w, 1.0), LINE, 0.0);
    let fy = y + (FOOTER_H * s - 36.0 * s) / 2.0;
    if let Some((pct, charging)) = app.status.battery {
        let text = format!("{pct}%{}", if charging { ", charging" } else { "" });
        draw_icon(app, "battery", Rect::new(p, fy + 8.0 * s, 20.0 * s, 20.0 * s), DIM, s);
        app.gfx.text(&text, p + 28.0 * s, fy + 9.0 * s, 160.0 * s, 13.0 * s, 400, DIM, Align::Left, 1, 0.0);
    }
    let names = [(tile::DOCK, "dock"), (tile::CAPTURE, "scissors"), (tile::SETTINGS, "settings"), (tile::POWER, "shutdown")];
    for (n, (t, name)) in names.into_iter().enumerate() {
        let b = Rect::new(w - p + 6.0 * s - (4 - n) as f32 * 40.0 * s, fy, 36.0 * s, 36.0 * s);
        if hover == Some(PopupSpot::Tile(t)) {
            app.gfx.fill(b, HOVER, 10.0 * s);
        }
        draw_icon(app, name, centered(b, 18.0 * s), TEXT, s);
        hits.push((PopupSpot::Tile(t), b));
    }
}

// ---------- The sound page ----------

const HEAD_H: f32 = 44.0;
const LABEL_H: f32 = 28.0;
const OUT_H: f32 = 40.0;
const APP_H: f32 = 56.0;
const LINK_H: f32 = 48.0;
/// Apps listed at most; more are left to Settings' volume mixer.
pub const MAX_APPS: usize = 8;

pub fn sound_size(app: &App, s: f32) -> (f32, f32) {
    let outs = app.mixer.outputs.len().max(1) as f32;
    let apps = app.mixer.apps.len().clamp(1, MAX_APPS) as f32;
    let h = 8.0 + HEAD_H + LABEL_H + outs * OUT_H + 8.0 + LABEL_H + apps * APP_H + 8.0 + LINK_H;
    (CONTROL_W * s, h * s)
}

pub fn draw_sound(app: &mut App, w: f32, s: f32, hits: &mut Vec<(PopupSpot, Rect)>) {
    let hover = app.popup.hover;
    let p = PAD * s;
    let mut y = 8.0 * s;
    // Back to the control center, and the page's name.
    let back = Rect::new(p - 8.0 * s, y + 4.0 * s, 36.0 * s, 36.0 * s);
    if hover == Some(PopupSpot::Tile(tile::BACK)) {
        app.gfx.fill(back, HOVER, 10.0 * s);
    }
    draw_icon(app, "chevronLeft", centered(back, 18.0 * s), TEXT, s);
    hits.push((PopupSpot::Tile(tile::BACK), back));
    app.gfx.text("Sound", back.right() + 6.0 * s, y + 12.0 * s, w - back.right() - p, 15.0 * s, 500, TEXT, Align::Left, 1, 0.0);
    y += HEAD_H * s;
    // The outputs: the one in use has a check.
    app.gfx.text("Output", p, y + 8.0 * s, w - 2.0 * p, 12.0 * s, 500, DIM, Align::Left, 1, 0.0);
    y += LABEL_H * s;
    let outputs = app.mixer.outputs.clone();
    if outputs.is_empty() {
        app.gfx.text("No sound outputs", p, y + 12.0 * s, w - 2.0 * p, 13.0 * s, 400, DIM, Align::Left, 1, 0.0);
        y += OUT_H * s;
    }
    for (n, o) in outputs.iter().enumerate() {
        let r = Rect::new(p - 8.0 * s, y, w - 2.0 * p + 16.0 * s, OUT_H * s);
        let current = app.mixer.default.as_deref() == Some(&o.id);
        if current {
            app.gfx.fill(r, Color(1.0, 1.0, 1.0, 0.08), 10.0 * s);
        }
        if hover == Some(PopupSpot::Output(n)) {
            app.gfx.fill(r, HOVER, 10.0 * s);
        }
        draw_icon(app, o.kind.icon(), Rect::new(p, y + 10.0 * s, 20.0 * s, 20.0 * s), if current { TEXT } else { DIM }, s);
        app.gfx.text(&o.name, p + 32.0 * s, y + 11.0 * s, w - 2.0 * p - 60.0 * s, 13.0 * s, if current { 500 } else { 400 }, TEXT, Align::Left, 1, 0.0);
        if current {
            draw_icon(app, "check", Rect::new(w - p - 18.0 * s, y + 11.0 * s, 18.0 * s, 18.0 * s), TEXT, s);
        }
        hits.push((PopupSpot::Output(n), r));
        y += OUT_H * s;
    }
    // Each app's volume.
    y += 8.0 * s;
    app.gfx.fill(Rect::new(0.0, y, w, 1.0), LINE, 0.0);
    app.gfx.text("Apps", p, y + 8.0 * s, w - 2.0 * p, 12.0 * s, 500, DIM, Align::Left, 1, 0.0);
    y += LABEL_H * s;
    let apps = app.mixer.apps.clone();
    if apps.is_empty() {
        app.gfx.text("No app is playing sound", p, y + 20.0 * s, w - 2.0 * p, 13.0 * s, 400, DIM, Align::Left, 1, 0.0);
        y += APP_H * s;
    }
    for (n, a) in apps.iter().take(MAX_APPS).enumerate() {
        let icon = Rect::new(p, y + (APP_H * s - 24.0 * s) / 2.0, 24.0 * s, 24.0 * s);
        let file = a.exe.as_ref().and_then(|e| app.icon_of(&format!("sound:{e}")).cloned());
        match file {
            Some(f) => {
                app.gfx.image(&f, icon, Fit::Contain, 0.0, 1.0);
            }
            None => draw_icon(app, if a.key == crate::mixer::SYSTEM { "bell" } else { "app" }, centered(icon, 20.0 * s), DIM, s),
        }
        let tx = icon.right() + 12.0 * s;
        let mute = Rect::new(w - p - 30.0 * s, y + (APP_H * s - 36.0 * s) / 2.0, 36.0 * s, 36.0 * s);
        app.gfx.text(&a.name, tx, y + 8.0 * s, mute.x - tx - 4.0 * s, 12.0 * s, 400, if a.muted { DIM } else { TEXT }, Align::Left, 1, 0.0);
        let track = Rect::new(tx - 9.0 * s, y + 22.0 * s, mute.x - tx + 9.0 * s, 28.0 * s);
        let which = slider::APP + n as u8;
        draw_slider(app, track, if a.muted { 0.0 } else { a.volume as f32 / 100.0 }, app.popup.slide == Some(which), s);
        hits.push((PopupSpot::Slider(which), track));
        if hover == Some(PopupSpot::AppMute(n)) {
            app.gfx.fill(mute, HOVER, 10.0 * s);
        }
        draw_icon(app, if a.muted || a.volume == 0 { "volumeX" } else { "sound" }, centered(mute, 18.0 * s), if a.muted { DIM } else { TEXT }, s);
        hits.push((PopupSpot::AppMute(n), mute));
        y += APP_H * s;
    }
    // Everything else is in Settings.
    y += 8.0 * s;
    app.gfx.fill(Rect::new(0.0, y, w, 1.0), LINE, 0.0);
    let link = Rect::new(p - 8.0 * s, y + 8.0 * s, w - 2.0 * p + 16.0 * s, 32.0 * s);
    if hover == Some(PopupSpot::Tile(tile::MORE_SOUND)) {
        app.gfx.fill(link, HOVER, 8.0 * s);
    }
    app.gfx.text("More sound settings", p, link.y + 8.0 * s, link.w - 40.0 * s, 13.0 * s, 400, DIM, Align::Left, 1, 0.0);
    draw_icon(app, "chevronRight", Rect::new(w - p - 16.0 * s, link.y + 8.0 * s, 16.0 * s, 16.0 * s), DIM, s);
    hits.push((PopupSpot::Tile(tile::MORE_SOUND), link));
}

/// The sound output in use, named under the control center's volume.
fn output_name(app: &App) -> Option<String> {
    let id = app.mixer.default.as_deref()?;
    app.mixer.outputs.iter().find(|o| o.id == id).map(|o| o.name.clone())
}

/// A page's back arrow and name.
fn draw_head(app: &mut App, title: &str, w: f32, s: f32, hits: &mut Vec<(PopupSpot, Rect)>) -> f32 {
    let p = PAD * s;
    let y = 8.0 * s;
    let back = Rect::new(p - 8.0 * s, y + 4.0 * s, 36.0 * s, 36.0 * s);
    if app.popup.hover == Some(PopupSpot::Tile(tile::BACK)) {
        app.gfx.fill(back, HOVER, 10.0 * s);
    }
    draw_icon(app, "chevronLeft", centered(back, 18.0 * s), TEXT, s);
    hits.push((PopupSpot::Tile(tile::BACK), back));
    app.gfx.text(title, back.right() + 6.0 * s, y + 12.0 * s, w - back.right() - p, 15.0 * s, 500, TEXT, Align::Left, 1, 0.0);
    y + HEAD_H * s
}

/// A section's name, with a line above it unless it is the first.
fn draw_label(app: &mut App, text: &str, y: f32, w: f32, s: f32, line: bool) {
    if line {
        app.gfx.fill(Rect::new(0.0, y, w, 1.0), LINE, 0.0);
    }
    app.gfx.text(text, PAD * s, y + 8.0 * s, w - 2.0 * PAD * s, 12.0 * s, 500, DIM, Align::Left, 1, 0.0);
}

/// An on/off switch, its right edge at `right`, centred on `cy`.
pub fn draw_switch(app: &mut App, right: f32, cy: f32, on: bool, hovered: bool, s: f32) -> Rect {
    let (w, h) = (38.0 * s, 22.0 * s);
    let r = Rect::new(right - w, cy - h / 2.0, w, h);
    let track = if on { Color(1.0, 1.0, 1.0, if hovered { 1.0 } else { 0.90 }) } else { Color(1.0, 1.0, 1.0, if hovered { 0.24 } else { 0.16 }) };
    app.gfx.fill(r, track, h / 2.0);
    let k = h - 6.0 * s;
    let kx = if on { r.right() - 3.0 * s - k } else { r.x + 3.0 * s };
    app.gfx.fill(Rect::new(kx, r.y + 3.0 * s, k, k), if on { INK } else { Color(1.0, 1.0, 1.0, 0.95) }, k / 2.0);
    r
}

/// A link to a Settings page at the bottom of a page.
fn draw_link(app: &mut App, text: &str, t: u8, y: f32, w: f32, s: f32, hits: &mut Vec<(PopupSpot, Rect)>) {
    let p = PAD * s;
    app.gfx.fill(Rect::new(0.0, y, w, 1.0), LINE, 0.0);
    let link = Rect::new(p - 8.0 * s, y + 8.0 * s, w - 2.0 * p + 16.0 * s, 32.0 * s);
    if app.popup.hover == Some(PopupSpot::Tile(t)) {
        app.gfx.fill(link, HOVER, 8.0 * s);
    }
    app.gfx.text(text, p, link.y + 8.0 * s, link.w - 40.0 * s, 13.0 * s, 400, DIM, Align::Left, 1, 0.0);
    draw_icon(app, "chevronRight", Rect::new(w - p - 16.0 * s, link.y + 8.0 * s, 16.0 * s, 16.0 * s), DIM, s);
    hits.push((PopupSpot::Tile(t), link));
}

// ---------- The network page ----------

const NET_ROW_H: f32 = 50.0;

pub fn network_size(app: &App, s: f32) -> (f32, f32) {
    let c = &app.controls;
    let mut h = 8.0 + HEAD_H;
    if !c.wired.is_empty() {
        h += c.wired.len() as f32 * NET_ROW_H + 8.0;
    }
    if let Some(on) = c.wifi {
        h += 8.0 + NET_ROW_H;
        if on {
            h += c.wlans.len().clamp(1, crate::controls::MAX_WLANS) as f32 * NET_ROW_H;
        }
        h += 8.0;
    }
    h += LINK_H;
    (CONTROL_W * s, h * s)
}

/// A device row of the network page: icon, name, state, and its switch (the only thing that
/// takes a click: switching a wired adapter asks Windows for consent).
#[allow(clippy::too_many_arguments)]
fn device_row(app: &mut App, icon_name: &'static str, name: &str, sub: &str, on: bool, spot: PopupSpot, y: f32, w: f32, s: f32, hits: &mut Vec<(PopupSpot, Rect)>) {
    let p = PAD * s;
    let fg = if on { TEXT } else { DIM };
    draw_icon(app, icon_name, Rect::new(p, y + 15.0 * s, 20.0 * s, 20.0 * s), fg, s);
    let tw = w - 2.0 * p - 32.0 * s - 56.0 * s;
    app.gfx.text(name, p + 32.0 * s, y + 8.0 * s, tw, 13.0 * s, 500, TEXT, Align::Left, 1, 0.0);
    app.gfx.text(sub, p + 32.0 * s, y + 27.0 * s, tw, 11.5 * s, 400, DIM, Align::Left, 1, 0.0);
    let hovered = app.popup.hover == Some(spot);
    let sw = draw_switch(app, w - p, y + NET_ROW_H * s / 2.0, on, hovered, s);
    hits.push((spot, sw.inset(-6.0 * s)));
}

pub fn draw_network(app: &mut App, w: f32, s: f32, hits: &mut Vec<(PopupSpot, Rect)>) {
    let hover = app.popup.hover;
    let p = PAD * s;
    let mut y = draw_head(app, "Network", w, s, hits);
    let c = app.controls.clone();
    let wired_in_use = app.status.net == Net::Wired;
    let mut first = true;
    if !c.wired.is_empty() {
        first = false;
        for (n, a) in c.wired.iter().enumerate() {
            let sub = match (a.enabled, a.connected) {
                (false, _) => "Off",
                (true, false) => "No cable",
                (true, true) if wired_in_use => "Connected, in use",
                (true, true) => "Connected",
            };
            device_row(app, "network", &a.name, sub, a.enabled, PopupSpot::Wired(n), y, w, s, hits);
            y += NET_ROW_H * s;
        }
        y += 8.0 * s;
    }
    if let Some(on) = c.wifi {
        // Each device row names itself: a line between the wired and the Wi-Fi part is enough.
        if !first {
            app.gfx.fill(Rect::new(0.0, y, w, 1.0), LINE, 0.0);
        }
        y += 8.0 * s;
        let joined = c.wlans.iter().find(|n| n.connected).map(|n| n.ssid.clone());
        let sub = match (on, joined) {
            (false, _) => "Off".to_owned(),
            (true, Some(ssid)) if !wired_in_use => format!("{ssid}, in use"),
            (true, Some(ssid)) => ssid,
            (true, None) => "Not connected".to_owned(),
        };
        device_row(app, if on { "wifi" } else { "wifiOff" }, "Wi-Fi", &sub, on, PopupSpot::Tile(tile::WIFI_SWITCH), y, w, s, hits);
        y += NET_ROW_H * s;
        if on && c.wlans.is_empty() {
            app.gfx.text("Looking for networks…", p + 32.0 * s, y + 16.0 * s, w - 2.0 * p - 32.0 * s, 13.0 * s, 400, DIM, Align::Left, 1, 0.0);
            y += NET_ROW_H * s;
        }
        if on {
            for (n, net) in c.wlans.iter().take(crate::controls::MAX_WLANS).enumerate() {
                let r = Rect::new(p - 8.0 * s, y, w - 2.0 * p + 16.0 * s, NET_ROW_H * s);
                if net.connected {
                    app.gfx.fill(r, Color(1.0, 1.0, 1.0, 0.08), 10.0 * s);
                }
                if hover == Some(PopupSpot::Wlan(n)) && !net.connected {
                    app.gfx.fill(r, HOVER, 10.0 * s);
                }
                // The signal: a weak network's name is fainter.
                let a = 0.45 + 0.55 * (net.signal as f32 / 100.0);
                draw_icon(app, "wifi", Rect::new(p + 2.0 * s, y + 17.0 * s, 16.0 * s, 16.0 * s), Color(TEXT.0, TEXT.1, TEXT.2, a), s);
                let sub = match (net.connected, net.saved, net.secure) {
                    (true, _, _) => "Connected",
                    (false, true, _) => "Saved",
                    (false, false, false) => "Open",
                    (false, false, true) => "Secured, set up in Settings",
                };
                let tw = w - 2.0 * p - 32.0 * s - 30.0 * s;
                app.gfx.text(&net.ssid, p + 32.0 * s, y + 8.0 * s, tw, 13.0 * s, if net.connected { 500 } else { 400 }, TEXT, Align::Left, 1, 0.0);
                app.gfx.text(sub, p + 32.0 * s, y + 27.0 * s, tw, 11.5 * s, 400, DIM, Align::Left, 1, 0.0);
                let mark = Rect::new(w - p - 18.0 * s, y + 16.0 * s, 18.0 * s, 18.0 * s);
                if net.connected {
                    draw_icon(app, "check", mark, TEXT, s);
                } else if net.secure && !net.saved {
                    draw_icon(app, "lock", centered(mark, 15.0 * s), DIM, s);
                }
                hits.push((PopupSpot::Wlan(n), r));
                y += NET_ROW_H * s;
            }
        }
        y += 8.0 * s;
    }
    draw_link(app, "More network settings", tile::MORE_NETWORK, y, w, s, hits);
}

// ---------- The dock page ----------

const DOCK_SWITCHES: [(u8, &str); 3] = [(crate::ui::setting::ALWAYS_SHOW, "Always show the dock"), (crate::ui::setting::ALL_DISPLAYS, "Show on all displays"), (crate::ui::setting::AUTOSTART, "Start with Windows")];
const ENGINES: [&str; 4] = ["Bing", "Google", "DuckDuckGo", "Off"];

const PROJECT_MODES: [(&str, &str); 4] = [("PC screen only", "monitor"), ("Duplicate", "copy"), ("Extend", "columns"), ("Second screen only", "tv")];

pub fn project_size(s: f32) -> (f32, f32) {
    (CONTROL_W * s, (8.0 + HEAD_H + PROJECT_MODES.len() as f32 * OUT_H + 8.0) * s)
}

/// The project page: the four display modes, the one in use checked.
pub fn draw_project(app: &mut App, w: f32, s: f32, hits: &mut Vec<(PopupSpot, Rect)>) {
    let hover = app.popup.hover;
    let p = PAD * s;
    let mut y = draw_head(app, "Project", w, s, hits);
    for (n, (label, icon_name)) in PROJECT_MODES.iter().enumerate() {
        let n = n as u8;
        let current = app.display_mode == Some(n);
        let r = Rect::new(p - 8.0 * s, y, w - 2.0 * p + 16.0 * s, OUT_H * s);
        if current {
            app.gfx.fill(r, Color(1.0, 1.0, 1.0, 0.08), 10.0 * s);
        }
        if hover == Some(PopupSpot::Mode(n)) {
            app.gfx.fill(r, HOVER, 10.0 * s);
        }
        draw_icon(app, icon_name, Rect::new(p, y + 10.0 * s, 20.0 * s, 20.0 * s), if current { TEXT } else { DIM }, s);
        app.gfx.text(label, p + 32.0 * s, y + 11.0 * s, w - 2.0 * p - 60.0 * s, 13.0 * s, if current { 500 } else { 400 }, TEXT, Align::Left, 1, 0.0);
        if current {
            draw_icon(app, "check", Rect::new(w - p - 18.0 * s, y + 11.0 * s, 18.0 * s, 18.0 * s), TEXT, s);
        }
        hits.push((PopupSpot::Mode(n), r));
        y += OUT_H * s;
    }
}

pub fn dock_size(s: f32) -> (f32, f32) {
    let h = 8.0 + HEAD_H + DOCK_SWITCHES.len() as f32 * OUT_H + 8.0 + LABEL_H + ENGINES.len() as f32 * OUT_H + 8.0 + LINK_H;
    (CONTROL_W * s, h * s)
}

pub fn draw_dock(app: &mut App, w: f32, s: f32, hits: &mut Vec<(PopupSpot, Rect)>) {
    let hover = app.popup.hover;
    let p = PAD * s;
    let mut y = draw_head(app, "Dock", w, s, hits);
    for (n, label) in DOCK_SWITCHES {
        let on = match n {
            crate::ui::setting::ALWAYS_SHOW => !app.store.flag("autoHide"),
            crate::ui::setting::ALL_DISPLAYS => app.store.flag("allDisplays"),
            _ => app.store.flag("launchAtLogin"),
        };
        let r = Rect::new(p - 8.0 * s, y, w - 2.0 * p + 16.0 * s, OUT_H * s);
        let hovered = hover == Some(PopupSpot::Setting(n));
        if hovered {
            app.gfx.fill(r, HOVER, 10.0 * s);
        }
        app.gfx.text(label, p, y + 11.0 * s, w - 2.0 * p - 56.0 * s, 13.0 * s, 400, TEXT, Align::Left, 1, 0.0);
        draw_switch(app, w - p, y + OUT_H * s / 2.0, on, hovered, s);
        hits.push((PopupSpot::Setting(n), r));
        y += OUT_H * s;
    }
    y += 8.0 * s;
    draw_label(app, "Search the web from Start with", y, w, s, true);
    y += LABEL_H * s;
    let web = app.web_search();
    for (n, name) in ENGINES.iter().enumerate() {
        let current = match crate::ui::WEB.get(n) {
            Some((_, _, url)) => web == *url,
            None => web.is_empty(),
        };
        let r = Rect::new(p - 8.0 * s, y, w - 2.0 * p + 16.0 * s, OUT_H * s);
        if current {
            app.gfx.fill(r, Color(1.0, 1.0, 1.0, 0.08), 10.0 * s);
        }
        if hover == Some(PopupSpot::Engine(n)) {
            app.gfx.fill(r, HOVER, 10.0 * s);
        }
        let icon_name = if n < crate::ui::WEB.len() { "globe" } else { "close" };
        draw_icon(app, icon_name, Rect::new(p, y + 10.0 * s, 20.0 * s, 20.0 * s), if current { TEXT } else { DIM }, s);
        app.gfx.text(name, p + 32.0 * s, y + 11.0 * s, w - 2.0 * p - 60.0 * s, 13.0 * s, if current { 500 } else { 400 }, TEXT, Align::Left, 1, 0.0);
        if current {
            draw_icon(app, "check", Rect::new(w - p - 18.0 * s, y + 11.0 * s, 18.0 * s, 18.0 * s), TEXT, s);
        }
        hits.push((PopupSpot::Engine(n), r));
        y += OUT_H * s;
    }
    y += 8.0 * s;
    draw_link(app, "Windows taskbar settings", tile::MORE_TASKBAR, y, w, s, hits);
}

// ---------- Power ----------

const POWER_ROWS: [(&str, &str); 5] = [("lock", "Lock"), ("user", "Sign out"), ("sleep", "Sleep"), ("restart", "Restart"), ("shutdown", "Shut down")];
const POWER_W: f32 = 220.0;

pub fn power_size(back: bool, s: f32) -> (f32, f32) {
    let head = if back { HEAD_H } else { 0.0 };
    let w = if back { CONTROL_W } else { POWER_W };
    (w * s, (8.0 + head + POWER_ROWS.len() as f32 * OUT_H + 8.0) * s)
}

pub fn draw_power(app: &mut App, back: bool, w: f32, s: f32, hits: &mut Vec<(PopupSpot, Rect)>) {
    let hover = app.popup.hover;
    let p = if back { PAD * s } else { 14.0 * s };
    let mut y = 8.0 * s;
    if back {
        let b = Rect::new(p - 8.0 * s, y + 4.0 * s, 36.0 * s, 36.0 * s);
        if hover == Some(PopupSpot::Tile(tile::BACK)) {
            app.gfx.fill(b, HOVER, 10.0 * s);
        }
        draw_icon(app, "chevronLeft", centered(b, 18.0 * s), TEXT, s);
        hits.push((PopupSpot::Tile(tile::BACK), b));
        app.gfx.text("Power", b.right() + 6.0 * s, y + 12.0 * s, w - b.right() - p, 15.0 * s, 500, TEXT, Align::Left, 1, 0.0);
        y += HEAD_H * s;
    }
    for (n, (icon, name)) in POWER_ROWS.iter().enumerate() {
        let r = Rect::new(p - 8.0 * s, y, w - 2.0 * p + 16.0 * s, OUT_H * s);
        if hover == Some(PopupSpot::Power(n)) {
            app.gfx.fill(r, HOVER, 10.0 * s);
        }
        draw_icon(app, icon, Rect::new(p, y + 10.0 * s, 20.0 * s, 20.0 * s), TEXT, s);
        app.gfx.text(name, p + 32.0 * s, y + 11.0 * s, w - 2.0 * p - 32.0 * s, 13.0 * s, 400, TEXT, Align::Left, 1, 0.0);
        hits.push((PopupSpot::Power(n), r));
        y += OUT_H * s;
    }
}

/// A slider: a thin track, filled up to `v` (0 to 1), and a round knob.
fn draw_slider(app: &mut App, r: Rect, v: f32, held: bool, s: f32) {
    let v = v.clamp(0.0, 1.0);
    let k = 18.0 * s;
    let track = Rect::new(r.x + k / 2.0, r.y + r.h / 2.0 - 3.0 * s, r.w - k, 6.0 * s);
    app.gfx.fill(track, Color(1.0, 1.0, 1.0, 0.16), 3.0 * s);
    app.gfx.fill(Rect::new(track.x, track.y, track.w * v, track.h), Color(1.0, 1.0, 1.0, 0.92), 3.0 * s);
    let cx = track.x + track.w * v;
    let knob = Rect::new(cx - k / 2.0, r.y + (r.h - k) / 2.0, k, k);
    app.gfx.fill(knob.inset(-s), Color(0.0, 0.0, 0.0, 0.22), k / 2.0 + s);
    app.gfx.fill(knob, if held { Color(0.92, 0.92, 0.94, 1.0) } else { Color(1.0, 1.0, 1.0, 1.0) }, k / 2.0);
}

// ---------- Calendar ----------

const CAL_W: f32 = 324.0;
const CELL: f32 = 40.0;

pub fn calendar_size(s: f32) -> (f32, f32) {
    (CAL_W * s, (GRID_TOP + 6.0 * CELL + 12.0 + 48.0) * s)
}

const GRID_TOP: f32 = 168.0;

/// Today, as (year, month 1-12, day). A QA run uses a fixed day.
pub fn today() -> (i32, u32, u32) {
    if crate::qa() {
        return (2026, 12, 15);
    }
    // SAFETY: a plain read of the local time.
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    (i32::from(t.wYear), u32::from(t.wMonth), u32::from(t.wDay))
}

/// The month `offset` months from (year, month).
pub fn add_months(y: i32, m: u32, offset: i32) -> (i32, u32) {
    let n = y * 12 + m as i32 - 1 + offset;
    (n.div_euclid(12), (n.rem_euclid(12) + 1) as u32)
}

pub fn days_in(y: i32, m: u32) -> u32 {
    match m {
        2 if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// 0 for Sunday … 6 for Saturday.
pub fn weekday(y: i32, m: u32, d: u32) -> u32 {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if m < 3 { y - 1 } else { y };
    ((y + y / 4 - y / 100 + y / 400 + T[(m - 1) as usize] + d as i32).rem_euclid(7)) as u32
}

/// The first day of the week for this user, 0 for Sunday … 6 for Saturday.
fn first_weekday() -> u32 {
    use windows::Win32::Globalization::{GetLocaleInfoEx, LOCALE_IFIRSTDAYOFWEEK};
    if crate::qa() {
        return 0;
    }
    let mut b = [0u16; 4];
    // SAFETY: writes into a local buffer of the given size; null means the user's locale.
    let n = unsafe { GetLocaleInfoEx(None, LOCALE_IFIRSTDAYOFWEEK, Some(&mut b)) };
    // Windows counts from Monday (0) to Sunday (6).
    let w = if n > 1 { u32::from(b[0].saturating_sub(u16::from(b'0'))) } else { 6 };
    (w + 1) % 7
}

/// A date in this user's words, with a format such as "MMMM yyyy" or "ddd".
fn date_text(y: i32, m: u32, d: u32, format: &str) -> String {
    use windows::Win32::Foundation::SYSTEMTIME;
    use windows::Win32::Globalization::{ENUM_DATE_FORMATS_FLAGS, GetDateFormatEx};
    let st = SYSTEMTIME { wYear: y as u16, wMonth: m as u16, wDay: d as u16, wDayOfWeek: weekday(y, m, d) as u16, ..Default::default() };
    let f = windows::core::HSTRING::from(format);
    let mut b = [0u16; 128];
    // SAFETY: writes into a local buffer of the given size.
    let n = unsafe { GetDateFormatEx(None, ENUM_DATE_FORMATS_FLAGS(0), Some(&st), &f, Some(&mut b), None) };
    String::from_utf16_lossy(&b[..(n.max(1) - 1) as usize])
}

pub fn month_title(offset: i32) -> String {
    let (y, m, _) = today();
    let (y, m) = add_months(y, m, offset);
    date_text(y, m, 1, "MMMM yyyy")
}

pub fn draw_calendar(app: &mut App, month: i32, w: f32, h: f32, s: f32, hits: &mut Vec<(PopupSpot, Rect)>) {
    let hover = app.popup.hover;
    let p = 20.0 * s;
    let (ty, tm, td) = today();
    // The time and the whole date.
    let time = app.status.time.clone();
    app.gfx.text(&time, p, 18.0 * s, w - 2.0 * p, 34.0 * s, 500, TEXT, Align::Left, 1, 0.0);
    let long = date_text(ty, tm, td, "dddd, MMMM d, yyyy");
    let today_r = Rect::new(p - 6.0 * s, 64.0 * s, w - 2.0 * p + 12.0 * s, 26.0 * s);
    if month != 0 && hover == Some(PopupSpot::Tile(tile::TODAY)) {
        app.gfx.fill(today_r, HOVER, 8.0 * s);
    }
    app.gfx.text(&long, p, 68.0 * s, w - 2.0 * p, 13.0 * s, 400, if month != 0 { TEXT } else { DIM }, Align::Left, 1, 0.0);
    hits.push((PopupSpot::Tile(tile::TODAY), today_r));
    app.gfx.fill(Rect::new(0.0, 104.0 * s, w, 1.0), LINE, 0.0);
    // The month, with previous and next.
    let (y, m) = add_months(ty, tm, month);
    app.gfx.text(&date_text(y, m, 1, "MMMM yyyy"), p, 122.0 * s, w - 2.0 * p - 72.0 * s, 15.0 * s, 500, TEXT, Align::Left, 1, 0.0);
    for (n, (d, name)) in [(-1, "chevronLeft"), (1, "chevronRight")].into_iter().enumerate() {
        let b = Rect::new(w - p - 64.0 * s + n as f32 * 34.0 * s, 116.0 * s, 30.0 * s, 30.0 * s);
        if hover == Some(PopupSpot::Month(d)) {
            app.gfx.fill(b, HOVER, 8.0 * s);
        }
        draw_icon(app, name, centered(b, 16.0 * s), TEXT, s);
        hits.push((PopupSpot::Month(d), b));
    }
    // The days of the week and the grid, six weeks long so the panel never changes size.
    let first = first_weekday();
    let cw = (w - 2.0 * p + 8.0 * s) / 7.0;
    let gx = p - 4.0 * s;
    // A known week: 4 January 2026 was a Sunday.
    for c in 0..7u32 {
        let wd = (first + c) % 7;
        let name: String = date_text(2026, 1, 4 + wd, "ddd").chars().take(2).collect();
        app.gfx.text(&name, gx + c as f32 * cw, 150.0 * s, cw, 12.0 * s, 500, FAINT, Align::Center, 1, 0.0);
    }
    let lead = (weekday(y, m, 1) + 7 - first) % 7;
    let (py, pm) = add_months(y, m, -1);
    let prev_days = days_in(py, pm);
    let days = days_in(y, m);
    for cell in 0..42u32 {
        let (row, col) = (cell / 7, cell % 7);
        let r = Rect::new(gx + col as f32 * cw, GRID_TOP * s + row as f32 * CELL * s, cw, CELL * s);
        let (d, inside) = if cell < lead {
            (prev_days - lead + cell + 1, false)
        } else if cell - lead < days {
            (cell - lead + 1, true)
        } else {
            (cell - lead - days + 1, false)
        };
        let is_today = inside && month == 0 && d == td;
        if is_today {
            let side = 32.0 * s;
            app.gfx.fill(centered(r, side), Color(1.0, 1.0, 1.0, 0.92), side / 2.0);
        }
        let c = if is_today {
            INK
        } else if inside {
            TEXT
        } else {
            Color(1.0, 1.0, 1.0, 0.28)
        };
        app.gfx.text(&d.to_string(), r.x, r.y + (r.h - 18.0 * s) / 2.0, r.w, 13.0 * s, if is_today { 600 } else { 400 }, c, Align::Center, 1, 0.0);
    }
    // Windows' notifications, one click away.
    let fy = h - 48.0 * s;
    app.gfx.fill(Rect::new(0.0, fy, w, 1.0), LINE, 0.0);
    let b = Rect::new(p - 8.0 * s, fy + 8.0 * s, 150.0 * s, 32.0 * s);
    if hover == Some(PopupSpot::Tile(tile::NOTIFICATIONS)) {
        app.gfx.fill(b, HOVER, 8.0 * s);
    }
    app.gfx.text("Notifications", b.x + 8.0 * s, b.y + 7.0 * s, b.w - 16.0 * s, 13.0 * s, 400, DIM, Align::Left, 1, 0.0);
    hits.push((PopupSpot::Tile(tile::NOTIFICATIONS), b));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(weekday(2026, 1, 4), 0, "4 January 2026 was a Sunday");
        assert_eq!(weekday(2026, 12, 15), 2, "15 December 2026 is a Tuesday");
        assert_eq!(days_in(2028, 2), 29);
        assert_eq!(days_in(2100, 2), 28);
        assert_eq!(add_months(2026, 12, 1), (2027, 1));
        assert_eq!(add_months(2026, 1, -1), (2025, 12));
        assert_eq!(add_months(2026, 3, -15), (2024, 12));
    }
}
