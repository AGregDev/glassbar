//! Pictures of a part of the screen, or of one window, from KWin (`org.kde.KWin.ScreenShot2`):
//! what the live glass and the window previews are made of. KWin leaves Glassbar's own windows
//! out from Plasma 6.6.1 on; before that a dock would see itself, so there the glass is made from
//! the wallpaper.

use super::bus;
use std::collections::HashMap;
use std::io::Read;
use std::os::fd::{AsFd, AsRawFd};
use zbus::zvariant::{Fd, OwnedValue, Value};

const NAME: &str = "org.kde.KWin";
const PATH: &str = "/org/kde/KWin/ScreenShot2";
const INTERFACE: &str = "org.kde.KWin.ScreenShot2";

/// A picture: premultiplied BGRA, rows without gaps.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shot {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

/// The version of KWin's screenshot interface, 0 without one.
pub fn version() -> u32 {
    bus::get(bus::session(), NAME, PATH, INTERFACE, "Version").and_then(|v| u32::try_from(v).ok()).unwrap_or(0)
}

/// A part of the desktop (logical pixels) at the screen's own resolution, without our windows
/// and the pointer.
pub fn area((x, y, w, h): (i32, i32, i32, i32)) -> Result<Shot, String> {
    let options = HashMap::from([("native-resolution", Value::from(true)), ("hide-caller-windows", Value::from(true)), ("include-cursor", Value::from(false))]);
    take(|pipe| bus::call(bus::session(), NAME, PATH, INTERFACE, "CaptureArea", &(x, y, w.max(1) as u32, h.max(1) as u32, options, pipe)))
}

/// One window with its title bar, whatever covers it.
pub fn window(uuid: &str) -> Result<Shot, String> {
    let options = HashMap::from([("include-decoration", Value::from(true)), ("include-shadow", Value::from(false)), ("include-cursor", Value::from(false))]);
    take(|pipe| bus::call(bus::session(), NAME, PATH, INTERFACE, "CaptureWindow", &(uuid, options, pipe)))
}

/// Asks with one end of a pipe; KWin answers with the picture's measures and writes it there.
fn take(ask: impl FnOnce(Fd<'_>) -> Result<zbus::Message, String>) -> Result<Shot, String> {
    let (read, write) = super::wl::pipe().ok_or("no pipe")?;
    // SAFETY: a larger buffer for our own pipe; a refusal changes nothing.
    unsafe { libc::fcntl(write.as_raw_fd(), libc::F_SETPIPE_SZ, 1 << 20) };
    let answer = ask(Fd::from(write.as_fd()))?;
    drop(write);
    let about: HashMap<String, OwnedValue> = answer.body().deserialize().map_err(|e| e.to_string())?;
    let n = |k: &str| about.get(k).and_then(|v| u32::try_from(v).ok()).unwrap_or(0) as usize;
    let (w, h, stride, format) = (n("width"), n("height"), n("stride"), n("format"));
    if w == 0 || h == 0 || stride < w * 4 || w > 32_768 || h > 32_768 {
        return Err(format!("KWin's picture is {w} x {h}, {stride} bytes a row"));
    }
    let mut data = Vec::with_capacity(stride * h);
    let mut from = std::fs::File::from(read);
    let mut part = vec![0u8; 1 << 18];
    while data.len() < stride * h {
        // KWin writes at once; one that stopped answering must not hold us.
        if !super::wl::readable(from.as_raw_fd(), 3000) {
            return Err("KWin sent no picture".into());
        }
        match from.read(&mut part) {
            Ok(0) => break,
            Ok(n) => data.extend_from_slice(&part[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    if data.len() < stride * h {
        return Err(format!("KWin's picture ended after {} of {} bytes", data.len(), stride * h));
    }
    let px = premultiplied_bgra(&data, w, h, stride, format).ok_or_else(|| format!("KWin's picture has an unknown format ({format})"))?;
    Ok(Shot { w, h, px })
}

/// Rows in one of QImage's 32-bit formats as premultiplied BGRA without gaps.
fn premultiplied_bgra(data: &[u8], w: usize, h: usize, stride: usize, format: usize) -> Option<Vec<u8>> {
    // (Red and blue the other way round, no transparency, not premultiplied yet.)
    let (swap, opaque, straight) = match format {
        4 => (false, true, false),
        5 => (false, false, true),
        6 => (false, false, false),
        16 => (true, true, false),
        17 => (true, false, true),
        18 => (true, false, false),
        _ => return None,
    };
    let mut px = Vec::with_capacity(w * h * 4);
    for row in data.chunks(stride).take(h) {
        px.extend_from_slice(row.get(..w * 4)?);
    }
    for p in px.as_chunks_mut::<4>().0 {
        if swap {
            p.swap(0, 2);
        }
        if opaque {
            p[3] = 255;
        } else if straight && p[3] != 255 {
            let a = u32::from(p[3]);
            for c in &mut p[..3] {
                *c = ((u32::from(*c) * a + 127) / 255) as u8;
            }
        }
    }
    Some(px)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_come_out_as_premultiplied_bgra() {
        // One row of two pixels and a gap, half red then opaque blue, in QImage's RGBA8888.
        let rgba = [255, 0, 0, 128, 0, 0, 255, 255, 9, 9, 9, 9];
        assert_eq!(premultiplied_bgra(&rgba, 2, 1, 12, 17).as_deref(), Some(&[0, 0, 128, 128, 255, 0, 0, 255][..]));
        // The same bytes said to be opaque (RGBX8888): only the order changes.
        assert_eq!(premultiplied_bgra(&rgba, 2, 1, 12, 16).as_deref(), Some(&[0, 0, 255, 255, 255, 0, 0, 255][..]));
        // Already in our order (ARGB32_Premultiplied).
        assert_eq!(premultiplied_bgra(&[1, 2, 3, 4], 1, 1, 4, 6).as_deref(), Some(&[1, 2, 3, 4][..]));
        assert_eq!(premultiplied_bgra(&rgba, 2, 1, 12, 30), None);
    }
}
