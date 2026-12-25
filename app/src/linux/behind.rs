//! The live picture of what is behind a dock, the launcher and the pop-ups, and the window
//! previews. One thread (`behind`) takes the pictures from KWin and says when one changed; it
//! sleeps while there is nothing to watch: a dock's watch is there only while the dock is up.
//!
//! KWin tells nobody when a part of the screen changes, so the thread looks: 15 times a second
//! while something moves there, less and less often the longer it stays the same, and at once
//! when a window or the pointer did something (`stir`).

use super::{shot, wl};
use crate::os::RECT;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

/// A watched picture changed (`poll_behind`), or a preview did.
pub const WM_BEHIND: u32 = 0x8000 + 40;

/// How often a preview is taken (ms).
const PREVIEW_EVERY: f64 = 1000.0;

/// What a dock's glass is made of now.
pub struct Behind {
    /// The part of the screens' plane the picture in hand shows.
    pub band: RECT,
    /// There is a picture, all of it from one moment.
    pub has_frame: bool,
    pub fresh: bool,
    watch: u64,
    /// The part asked for (the picture of it may still be on its way), and whether a panel has
    /// waited for it already.
    wanted: RECT,
    waited: bool,
    number: u64,
    picture: Arc<Vec<u8>>,
}

/// A part of the screen the thread keeps an eye on.
struct Watch {
    id: u64,
    band: RECT,
    /// The same in KWin's logical pixels (whole ones, so it may reach a little further), and
    /// the part of the plane that is.
    at: (i32, i32, i32, i32),
    from: RECT,
    due: f64,
    changed: f64,
    /// The newest picture: its number, its part of the plane, its pixels.
    newest: Option<(u64, RECT, Arc<Vec<u8>>)>,
    lost: Option<String>,
}

/// An open window whose preview is on show.
struct Preview {
    window: isize,
    uuid: String,
    /// The largest it is drawn (pixels).
    room: (usize, usize),
    due: f64,
    newest: Option<(u64, Arc<shot::Shot>)>,
}

#[derive(Default)]
struct Work {
    watches: Vec<Watch>,
    previews: Vec<Preview>,
    running: bool,
}

static WORK: Mutex<Work> = Mutex::new(Work { watches: Vec::new(), previews: Vec::new(), running: false });
/// Something to do for the thread; a picture for whoever waits (`seed`).
static ASKED: Condvar = Condvar::new();
static CAME: Condvar = Condvar::new();
/// Pictures are numbered across all watches: a number never means two pictures.
static NUMBER: AtomicU64 = AtomicU64::new(1);

fn work() -> MutexGuard<'static, Work> {
    WORK.lock().unwrap_or_else(|e| e.into_inner())
}

fn number() -> u64 {
    NUMBER.fetch_add(1, Ordering::Relaxed)
}

/// Whether KWin can leave our own windows out of its pictures (Plasma 6.6.1).
fn available() -> bool {
    static YES: OnceLock<bool> = OnceLock::new();
    *YES.get_or_init(|| {
        let v = shot::version();
        if v < 5 {
            crate::log(&format!("KWin's screenshot interface is version {v}: live glass needs 5 (Plasma 6.6.1)"));
        }
        v >= 5
    })
}

impl Behind {
    /// Starts watching `band`. `None` when KWin gives no such pictures.
    pub fn open(_area: RECT, band: RECT) -> Option<Behind> {
        if !available() {
            return None;
        }
        let (at, from) = whole(band)?;
        let id = number();
        let mut w = work();
        w.watches.push(Watch { id, band, at, from, due: 0.0, changed: crate::now(), newest: None, lost: None });
        start(&mut w);
        Some(Behind { band, has_frame: false, fresh: false, watch: id, wanted: band, waited: false, number: 0, picture: Arc::default() })
    }

    /// Asks for another part of the screen (the launcher or a panel opened, or closed). The
    /// picture in hand stays until the new one is there.
    pub fn reband(&mut self, band: RECT) -> bool {
        if band == self.wanted {
            return true;
        }
        let Some((at, from)) = whole(band) else { return false };
        let mut w = work();
        let Some(x) = w.watches.iter_mut().find(|x| x.id == self.watch) else { return false };
        (x.band, x.at, x.from) = (band, at, from);
        (x.due, x.changed) = (0.0, crate::now());
        ASKED.notify_one();
        (self.wanted, self.waited) = (band, false);
        true
    }

    /// Waits a moment for the first picture of a part just asked for, so a panel opens as glass.
    pub fn seed(&mut self) {
        if std::mem::replace(&mut self.waited, true) {
            return;
        }
        let until = std::time::Instant::now() + Duration::from_millis(40);
        let mut w = work();
        loop {
            let there = w.watches.iter().find(|x| x.id == self.watch).is_none_or(|x| x.lost.is_some() || x.newest.as_ref().is_some_and(|(_, b, _)| *b == self.wanted));
            let left = until.saturating_duration_since(std::time::Instant::now());
            if there || left.is_zero() {
                break;
            }
            w = CAME.wait_timeout(w, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        drop(w);
        let _ = self.poll();
    }

    /// Takes the newest picture. Ok(true) when there is a new one, an error when KWin stopped
    /// giving them.
    pub fn poll(&mut self) -> Result<bool, String> {
        let mut w = work();
        let x = w.watches.iter_mut().find(|x| x.id == self.watch).ok_or("no watch")?;
        if let Some(e) = x.lost.take() {
            return Err(e);
        }
        match &x.newest {
            Some((n, band, px)) if *n != self.number => {
                (self.number, self.band, self.picture) = (*n, *band, px.clone());
                (self.has_frame, self.fresh) = (true, true);
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// The number of the picture in hand.
    pub fn serial(&self) -> u64 {
        self.number
    }

    /// The picture in hand: its size and its opaque BGRA pixels.
    pub fn picture(&self) -> (usize, usize, &[u8]) {
        ((self.band.right - self.band.left).max(0) as usize, (self.band.bottom - self.band.top).max(0) as usize, &self.picture)
    }
}

impl Drop for Behind {
    fn drop(&mut self) {
        work().watches.retain(|x| x.id != self.watch);
    }
}

/// A part of the plane in KWin's whole logical pixels, and the part of the plane that is.
fn whole(band: RECT) -> Option<((i32, i32, i32, i32), RECT)> {
    let at = wl::to_desktop(band)?;
    Some((at, wl::from_desktop(band.left, at)?))
}

/// Something may have changed on the screen: look again soon.
pub fn stir() {
    let mut w = work();
    if w.watches.is_empty() {
        return;
    }
    let now = crate::now();
    for x in &mut w.watches {
        x.changed = now;
        x.due = x.due.min(now + 30.0);
    }
    ASKED.notify_one();
}

/// The windows whose previews are on show now, with the room each has (none: no more previews).
pub fn preview(windows: &[(isize, String, (usize, usize))]) {
    let mut w = work();
    let mut had = std::mem::take(&mut w.previews);
    for (id, uuid, room) in windows {
        let p = match had.iter().position(|p| p.window == *id && p.room == *room) {
            Some(n) => had.swap_remove(n),
            None => Preview { window: *id, uuid: uuid.clone(), room: *room, due: 0.0, newest: None },
        };
        w.previews.push(p);
    }
    if !w.previews.is_empty() {
        start(&mut w);
    }
}

/// The newest preview of a window and its number.
pub fn previewed(window: isize) -> Option<(u64, Arc<shot::Shot>)> {
    work().previews.iter().find(|p| p.window == window)?.newest.clone()
}

fn start(w: &mut Work) {
    if !w.running {
        w.running = std::thread::Builder::new().name("behind".into()).spawn(run).is_ok();
    }
    ASKED.notify_one();
}

/// How long until the next look at a part that has been still for `still` ms.
fn pause(still: f64) -> f64 {
    match still {
        s if s < 3_000.0 => 66.0,
        s if s < 30_000.0 => 500.0,
        s if s < 300_000.0 => 1000.0,
        _ => 2000.0,
    }
}

enum Job {
    Watch(u64, RECT, (i32, i32, i32, i32), RECT),
    Preview(isize, String, (usize, usize)),
}

fn run() {
    let mut w = work();
    loop {
        let now = crate::now();
        let first = w.watches.iter().filter(|x| x.lost.is_none()).min_by(|a, b| a.due.total_cmp(&b.due)).map(|x| (x.due, Job::Watch(x.id, x.band, x.at, x.from)));
        let second = w.previews.iter().min_by(|a, b| a.due.total_cmp(&b.due)).map(|p| (p.due, Job::Preview(p.window, p.uuid.clone(), p.room)));
        let next = [first, second].into_iter().flatten().min_by(|a, b| a.0.total_cmp(&b.0));
        let Some((due, job)) = next else {
            w = ASKED.wait(w).unwrap_or_else(|e| e.into_inner());
            continue;
        };
        if due > now {
            let left = Duration::from_micros(((due - now) * 1000.0) as u64 + 1);
            w = ASKED.wait_timeout(w, left).unwrap_or_else(|e| e.into_inner()).0;
            continue;
        }
        drop(w);
        match job {
            Job::Watch(id, band, at, from) => {
                let taken = shot::area(at).map(|s| cut(&own_scale(s, from), (band.left - from.left, band.top - from.top), band));
                w = work();
                let now = crate::now();
                let Some(x) = w.watches.iter_mut().find(|x| x.id == id) else { continue };
                match taken {
                    // (Asked for another part meanwhile: that one is due already.)
                    Ok(_) if x.band != band => continue,
                    Ok(px) => {
                        if x.newest.as_ref().is_none_or(|(_, b, old)| *b != band || **old != px) {
                            x.newest = Some((number(), band, Arc::new(px)));
                            x.changed = now;
                            super::app::notify(WM_BEHIND);
                        }
                        x.due = now + pause(now - x.changed);
                    }
                    Err(e) => {
                        x.lost = Some(e);
                        super::app::notify(WM_BEHIND);
                    }
                }
                CAME.notify_all();
            }
            Job::Preview(window, uuid, room) => {
                let taken = shot::window(&uuid).map(|s| shrink(&s, room));
                w = work();
                let now = crate::now();
                let Some(p) = w.previews.iter_mut().find(|p| p.window == window) else { continue };
                p.due = now + PREVIEW_EVERY;
                if let Ok(s) = taken
                    && p.newest.as_ref().is_none_or(|(_, old)| **old != s)
                {
                    p.newest = Some((number(), Arc::new(s)));
                    super::app::notify(WM_BEHIND);
                }
            }
        }
    }
}

/// The picture of `part` in that screen's own pixels: where the screens differ, KWin takes every
/// picture in the finest scale among them.
fn own_scale(s: shot::Shot, part: RECT) -> shot::Shot {
    let (w, h) = ((part.right - part.left).max(1) as usize, (part.bottom - part.top).max(1) as usize);
    if s.w <= w + 1 && s.h <= h + 1 { s } else { shrink(&s, (w, h)) }
}

/// The part of a picture that shows `band`, `at` from its corner (its last pixels go on past its
/// edge, should rounding leave one short), opaque.
fn cut(s: &shot::Shot, at: (i32, i32), band: RECT) -> Vec<u8> {
    let (w, h) = ((band.right - band.left).max(0) as usize, (band.bottom - band.top).max(0) as usize);
    let mut px = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let sy = (at.1 + y as i32).clamp(0, s.h as i32 - 1) as usize;
        let row = &s.px[sy * s.w * 4..][..s.w * 4];
        let x0 = at.0.clamp(0, s.w as i32 - 1) as usize;
        let n = w.min(s.w - x0);
        px.extend_from_slice(&row[x0 * 4..(x0 + n) * 4]);
        for _ in n..w {
            px.extend_from_slice(&row[(s.w - 1) * 4..]);
        }
    }
    for p in px.as_chunks_mut::<4>().0 {
        p[3] = 255;
    }
    px
}

/// A picture made to fit `room`, each pixel the average of what it stands for. Never larger.
fn shrink(s: &shot::Shot, room: (usize, usize)) -> shot::Shot {
    let k = (room.0 as f64 / s.w as f64).min(room.1 as f64 / s.h as f64);
    if k >= 1.0 {
        return s.clone();
    }
    let (w, h) = (((s.w as f64 * k).round() as usize).max(1), ((s.h as f64 * k).round() as usize).max(1));
    let edge = |i: usize, n: usize, of: usize| i * of / n;
    let mut px = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let (y0, y1) = (edge(y, h, s.h), edge(y + 1, h, s.h).max(edge(y, h, s.h) + 1));
        for x in 0..w {
            let (x0, x1) = (edge(x, w, s.w), edge(x + 1, w, s.w).max(edge(x, w, s.w) + 1));
            let mut sum = [0u32; 4];
            for row in y0..y1 {
                for p in s.px[(row * s.w + x0) * 4..(row * s.w + x1) * 4].as_chunks::<4>().0 {
                    for c in 0..4 {
                        sum[c] += u32::from(p[c]);
                    }
                }
            }
            let n = ((x1 - x0) * (y1 - y0)) as u32;
            px.extend(sum.map(|v| ((v + n / 2) / n) as u8));
        }
    }
    shot::Shot { w, h, px }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(w: usize, h: usize) -> shot::Shot {
        let px = (0..h).flat_map(|y| (0..w).flat_map(move |x| [x as u8, y as u8, 0, 200])).collect();
        shot::Shot { w, h, px }
    }

    #[test]
    fn a_band_is_cut_out_of_the_whole_pixels_around_it() {
        let s = picture(6, 4);
        let band = RECT { left: 100, top: 50, right: 103, bottom: 52 };
        assert_eq!(cut(&s, (2, 1), band), [2, 1, 0, 255, 3, 1, 0, 255, 4, 1, 0, 255, 2, 2, 0, 255, 3, 2, 0, 255, 4, 2, 0, 255]);
        // One pixel short on the right and at the bottom: the last ones go on.
        assert_eq!(cut(&s, (4, 3), band), [4, 3, 0, 255, 5, 3, 0, 255, 5, 3, 0, 255, 4, 3, 0, 255, 5, 3, 0, 255, 5, 3, 0, 255]);
    }

    #[test]
    fn a_picture_in_another_screens_scale_is_made_this_ones() {
        let part = |w, h| RECT { left: 7, top: 9, right: 7 + w, bottom: 9 + h };
        assert_eq!(own_scale(picture(12, 6), part(8, 4)), shrink(&picture(12, 6), (8, 4)));
        // Its own already, or a pixel off by rounding.
        assert_eq!(own_scale(picture(8, 4), part(8, 4)), picture(8, 4));
        assert_eq!(own_scale(picture(9, 4), part(8, 4)), picture(9, 4));
    }

    #[test]
    fn previews_shrink_to_their_room_and_never_grow() {
        let s = picture(8, 4);
        let small = shrink(&s, (4, 4));
        assert_eq!((small.w, small.h), (4, 2));
        assert_eq!(&small.px[..4], &[1, 1, 0, 200], "the average of 0..=1 (rounded up)");
        assert_eq!(shrink(&s, (100, 100)), s);
    }

    #[test]
    fn still_parts_are_looked_at_less_and_less() {
        let p: Vec<f64> = [0.0, 2_999.0, 3_000.0, 30_000.0, 1e9].into_iter().map(pause).collect();
        assert_eq!(p, [66.0, 66.0, 500.0, 1000.0, 2000.0]);
    }
}
