//! Controllers on the dock: the PS or Guide button brings the dock out with a focus ring, the
//! d-pad or left stick moves it, ✕ / A opens what it is on, ○ / B or the PS button again puts it
//! away (the launcher and pop-ups answer too: `App::pad_button`), as on Windows.
//!
//! Every controller is read through evdev (`/dev/input/event*`, which the person at the screen
//! may read): the kernel's drivers give them all the same buttons and sticks. The thread `pad`
//! sleeps until one is plugged in or used, and turns presses into `WM_PAD` messages, with
//! repeats while a direction is held. Controllers that programs make up (`/devices/virtual/input`:
//! Steam Input's) are left alone, or one press would count twice.
//!
//! Sofa, when it runs, owns the PS button (it is a couch home screen): the controllers are let
//! go until it ends.
//!
//! QA runs do not start the thread: their checks send the buttons themselves.

use crate::linux::proc;
use crate::linux::wake::{Bell, wait};
use std::fs::File;
use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::{Duration, Instant};

/// A controller button was pressed (or a held direction repeats): the message's number is one of
/// the bits below.
pub const WM_PAD: u32 = 0x8000 + 32;

pub const GUIDE: u32 = 1;
pub const A: u32 = 2;
pub const B: u32 = 4;
pub const LEFT: u32 = 8;
pub const RIGHT: u32 = 16;
pub const UP: u32 = 32;
pub const DOWN: u32 = 64;
/// Menu / Options / Start: the launcher.
pub const MENU: u32 = 128;
const DIRECTIONS: u32 = LEFT | RIGHT | UP | DOWN;

static STOP: AtomicBool = AtomicBool::new(false);
static BELL: OnceLock<Option<Bell>> = OnceLock::new();

pub fn start(main: isize) {
    let _ = std::thread::Builder::new().name("pad".into()).spawn(move || run(main));
}

/// Quitting: the thread ends.
pub fn stop() {
    STOP.store(true, SeqCst);
    if let Some(b) = BELL.get().and_then(Option::as_ref) {
        b.ring();
    }
}

// The kernel's numbers (`linux/input-event-codes.h`, `linux/input.h`).
const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_ABS: u16 = 3;
const SYN_DROPPED: u16 = 3;
const BTN_SOUTH: u16 = 0x130;
/// The buttons read: ✕ or A, ○ or B, Options or Start, PS or Guide, and a d-pad made of buttons.
const KEYS: [(u16, u32); 8] = [(BTN_SOUTH, A), (0x131, B), (0x13b, MENU), (0x13c, GUIDE), (0x220, UP), (0x221, DOWN), (0x222, LEFT), (0x223, RIGHT)];
/// The axes read: the left stick, and a d-pad made of axes.
const AXES: [u16; 4] = [0x00, 0x01, 0x10, 0x11];

/// A request to read something from an input device (the kernel's `_IOR('E', …)`).
const fn read_request(nr: u16, size: usize) -> u64 {
    (2 << 30) | ((size as u64) << 16) | ((b'E' as u64) << 8) | nr as u64
}

/// Asks an input device for something; it writes at most `out`'s length.
fn ask<T>(file: &File, nr: u16, out: &mut [T]) -> bool {
    // SAFETY: the request says how long `out` is, and the kernel writes no more than that; both
    // kinds asked for here (bytes and i32) can hold any bits.
    unsafe { libc::ioctl(file.as_raw_fd(), read_request(nr, size_of_val(out)) as _, out.as_mut_ptr()) >= 0 }
}

fn bit(set: &[u8], n: u16) -> bool {
    set.get(n as usize / 8).is_some_and(|b| b & (1 << (n % 8)) != 0)
}

/// What a controller's buttons and axes stand at.
#[derive(Default)]
struct State {
    keys: u32,
    /// The left stick, then the d-pad: each from -1 to 1.
    axes: [f32; 4],
    /// The smallest and the largest value of each axis.
    range: [(i32, i32); 4],
    /// The bits as of the last complete report.
    was: u32,
}

impl State {
    fn set(&mut self, kind: u16, code: u16, value: i32) {
        if kind == EV_KEY
            && let Some((_, bit)) = KEYS.iter().find(|(c, _)| *c == code)
        {
            self.keys = if value != 0 { self.keys | bit } else { self.keys & !bit };
        }
        if kind == EV_ABS
            && let Some(i) = AXES.iter().position(|c| *c == code)
        {
            let (min, max) = self.range[i];
            let half = ((max - min) as f32 / 2.0).max(0.5);
            self.axes[i] = ((value as f32 - (min + max) as f32 / 2.0) / half).clamp(-1.0, 1.0);
        }
    }

    fn bits(&self) -> u32 {
        let [x, y, hat_x, hat_y] = self.axes;
        let on = |lit: bool, bit: u32| if lit { bit } else { 0 };
        self.keys | on(x < -0.5 || hat_x < -0.5, LEFT) | on(x > 0.5 || hat_x > 0.5, RIGHT) | on(y < -0.5 || hat_y < -0.5, UP) | on(y > 0.5 || hat_y > 0.5, DOWN)
    }

    /// A report is complete: what was not down in the last one and is now.
    fn report(&mut self) -> u32 {
        let now = self.bits();
        now & !std::mem::replace(&mut self.was, now)
    }
}

struct Pad {
    file: File,
    path: PathBuf,
    state: State,
}

impl Pad {
    /// Opens an input device when it is a controller.
    fn open(path: &Path) -> Option<Pad> {
        let sys = std::fs::read_link(Path::new("/sys/class/input").join(path.file_name()?)).ok()?;
        // (Bluetooth controllers are virtual devices too, but of another kind: `/virtual/misc/uhid`.)
        if sys.to_string_lossy().contains("/devices/virtual/input/") && std::env::var_os("GLASSBAR_VIRTUAL_PADS").is_none() {
            return None;
        }
        let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path).ok()?;
        let mut has = [0u8; 0x300 / 8];
        if !ask(&file, 0x20 + EV_KEY, &mut has) || !bit(&has, BTN_SOUTH) {
            return None;
        }
        let mut pad = Pad { file, path: path.to_path_buf(), state: State::default() };
        pad.look();
        // (What is held down as it is opened was not pressed for us.)
        pad.state.was = pad.state.bits();
        let mut name = [0u8; 128];
        ask(&pad.file, 0x06, &mut name);
        let name = String::from_utf8_lossy(&name).trim_end_matches('\0').to_owned();
        crate::log(&format!("pad: {name} ({})", path.display()));
        Some(pad)
    }

    /// Reads how everything stands now (at first, and when the kernel had to drop reports).
    fn look(&mut self) {
        let mut down = [0u8; 0x300 / 8];
        if ask(&self.file, 0x18, &mut down) {
            for (code, _) in KEYS {
                self.state.set(EV_KEY, code, i32::from(bit(&down, code)));
            }
        }
        for (i, code) in AXES.into_iter().enumerate() {
            // (`input_absinfo`: the value, the smallest, the largest, and three more.)
            let mut info = [0i32; 6];
            if ask(&self.file, 0x40 + code, &mut info) && info[2] > info[1] {
                self.state.range[i] = (info[1], info[2]);
                self.state.set(EV_ABS, code, info[0]);
            }
        }
    }

    /// Reads what happened, adding every press to `pressed`. False when the controller is gone.
    fn read(&mut self, pressed: &mut u32) -> bool {
        let mut buf = [0u8; 24 * 64];
        loop {
            match self.file.read(&mut buf) {
                Ok(0) => return false,
                Ok(n) => {
                    for (kind, code, value) in events(&buf[..n]) {
                        match (kind, code) {
                            (EV_SYN, SYN_DROPPED) => self.look(),
                            (EV_SYN, _) => *pressed |= self.state.report(),
                            _ => self.state.set(kind, code, value),
                        }
                    }
                }
                Err(e) => return matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted),
            }
        }
    }
}

/// The kernel's `input_event`s (kind, code, value), each after the 16 bytes of its time.
fn events(b: &[u8]) -> impl Iterator<Item = (u16, u16, i32)> {
    b.as_chunks::<24>().0.iter().map(|e| (u16::from_ne_bytes([e[16], e[17]]), u16::from_ne_bytes([e[18], e[19]]), i32::from_ne_bytes([e[20], e[21], e[22], e[23]])))
}

/// Opens the controllers that are not open yet.
fn find(pads: &mut Vec<Pad>) {
    for e in std::fs::read_dir("/dev/input").into_iter().flatten().flatten() {
        let path = e.path();
        if e.file_name().to_string_lossy().starts_with("event")
            && !pads.iter().any(|p| p.path == path)
            && let Some(p) = Pad::open(&path)
        {
            pads.push(p);
        }
    }
}

/// Tells when an input device appears, may be read (a moment later) or goes.
fn watch() -> Option<File> {
    // SAFETY: a new descriptor, owned here from now on, and a path that ends in a zero.
    unsafe {
        let fd = libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK);
        let file = (fd >= 0).then(|| File::from(OwnedFd::from_raw_fd(fd)))?;
        (libc::inotify_add_watch(fd, c"/dev/input".as_ptr(), libc::IN_CREATE | libc::IN_ATTRIB | libc::IN_DELETE) >= 0).then_some(file)
    }
}

fn run(main: isize) {
    let Some(bell) = BELL.get_or_init(Bell::new) else { return };
    let mut watch = watch();
    let mut pads = Vec::new();
    find(&mut pads);
    let mut repeat_at: Option<Instant> = None;
    let mut asked: Option<Instant> = None;
    let send = |bits: u32| {
        for bit in [GUIDE, A, B, LEFT, RIGHT, UP, DOWN, MENU] {
            if bits & bit != 0 {
                crate::post(main, WM_PAD, bit as usize);
            }
        }
    };
    while !STOP.load(SeqCst) {
        let mut fds = vec![bell.fd(), watch.as_ref().map_or(-1, |w| w.as_raw_fd())];
        fds.extend(pads.iter().map(|p| p.file.as_raw_fd()));
        let ms = repeat_at.map_or(-1, |t| t.saturating_duration_since(Instant::now()).as_millis() as i32 + 1);
        let woke = wait(&fds, ms);
        let mut pressed = 0;
        let mut at = 2;
        pads.retain_mut(|p| {
            at += 1;
            let here = !woke[at - 1] || p.read(&mut pressed);
            if !here {
                crate::log(&format!("pad: {} gone", p.path.display()));
            }
            here
        });
        if woke[1]
            && let Some(w) = &mut watch
        {
            while w.read(&mut [0u8; 4096]).is_ok_and(|n| n > 0) {}
            find(&mut pads);
        }
        // Sofa started: it answers from this press on, and reads the controllers alone.
        if pressed != 0 && asked.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
            asked = Some(Instant::now());
            if let Some(sofa) = proc::running("sofa") {
                crate::log("pad: let go while Sofa runs");
                pads.clear();
                repeat_at = None;
                while !STOP.load(SeqCst) && proc::alive(sofa) {
                    let end = proc::end_of(sofa);
                    wait(&[bell.fd(), end.as_ref().map_or(-1, |e| e.as_raw_fd())], if end.is_some() { -1 } else { 2000 });
                }
                find(&mut pads);
                continue;
            }
        }
        send(pressed);
        // A direction held down repeats after 400 ms, every 120 ms.
        let held = pads.iter().fold(0, |m, p| m | p.state.was) & DIRECTIONS;
        if pressed & DIRECTIONS != 0 {
            repeat_at = Some(Instant::now() + Duration::from_millis(400));
        } else if held == 0 {
            repeat_at = None;
        } else if repeat_at.is_some_and(|t| Instant::now() >= t) {
            repeat_at = Some(Instant::now() + Duration::from_millis(120));
            send(held);
        }
        // A stick in use reports up to a thousand times a second: looked at sixty times.
        if woke[2..].contains(&true) {
            wait(&[bell.fd()], 16);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A controller as the kernel describes a DualSense: sticks from 0 to 255, a d-pad of axes.
    fn dualsense() -> State {
        State { axes: [0.0; 4], range: [(0, 255), (0, 255), (-1, 1), (-1, 1)], ..State::default() }
    }

    /// Feeds events as they are read from a device; what was pressed.
    fn feed(s: &mut State, list: &[(u16, u16, i32)]) -> u32 {
        let mut b = Vec::new();
        for (kind, code, value) in list {
            b.extend([0u8; 16]);
            b.extend(kind.to_ne_bytes());
            b.extend(code.to_ne_bytes());
            b.extend(value.to_ne_bytes());
        }
        let mut pressed = 0;
        for (kind, code, value) in events(&b) {
            if kind == EV_SYN { pressed |= s.report() } else { s.set(kind, code, value) }
        }
        pressed
    }

    #[test]
    fn a_tap_between_two_looks_is_not_lost() {
        let mut s = dualsense();
        assert_eq!(feed(&mut s, &[(EV_KEY, 0x13c, 1), (EV_SYN, 0, 0), (EV_KEY, 0x13c, 0), (EV_SYN, 0, 0)]), GUIDE);
        assert_eq!(feed(&mut s, &[(EV_KEY, 0x130, 1), (EV_SYN, 0, 0)]), A);
        assert_eq!(feed(&mut s, &[(EV_ABS, 0x03, 200), (EV_SYN, 0, 0)]), 0, "still down, and the right stick does nothing");
    }

    #[test]
    fn d_pads_and_the_left_stick_give_directions() {
        let mut s = dualsense();
        assert_eq!(feed(&mut s, &[(EV_ABS, 0x10, -1), (EV_SYN, 0, 0)]), LEFT);
        assert_eq!(feed(&mut s, &[(EV_ABS, 0x10, 0), (EV_ABS, 0x11, 1), (EV_SYN, 0, 0)]), DOWN);
        assert_eq!(feed(&mut s, &[(EV_ABS, 0x11, 0), (EV_ABS, 0x01, 0), (EV_SYN, 0, 0)]), UP);
        assert_eq!(feed(&mut s, &[(EV_ABS, 0x01, 128), (EV_ABS, 0x00, 180), (EV_SYN, 0, 0)]), 0, "not far enough");
        assert_eq!(feed(&mut s, &[(EV_ABS, 0x00, 255), (EV_KEY, 0x223, 1), (EV_SYN, 0, 0)]), RIGHT);
        assert_eq!(s.was, RIGHT, "held, however it is given");
    }
}
