//! What is playing: Spotify, a browser tab, any player Plasma's own media controls show (MPRIS,
//! on the session's bus). Read on the `media` thread, which sleeps until a player reports a
//! change; the dock and the control center show the track and its art, and play, pause and skip
//! through the same interface, without driving the player's own window.

use crate::linux::bus;
use crate::{apps, os};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use zbus::zvariant::{OwnedValue, Value};

/// What is playing changed.
pub const WM_MEDIA: u32 = 0x8000 + 30;

/// The signals to listen for (`bus::listen`, `heard`): players' changes, and players coming and
/// going.
pub const RULES: [&str; 2] = [
    "type='signal',interface='org.freedesktop.DBus.Properties',member='PropertiesChanged',path='/org/mpris/MediaPlayer2'",
    "type='signal',interface='org.freedesktop.DBus',member='NameOwnerChanged',arg0namespace='org.mpris.MediaPlayer2'",
];

const PREFIX: &str = "org.mpris.MediaPlayer2.";
const PATH: &str = "/org/mpris/MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NowPlaying {
    pub title: String,
    pub artist: String,
    /// The app playing it ("Spotify", "Firefox").
    pub app: String,
    pub playing: bool,
    /// The album or video art, saved in Glassbar's cache.
    pub art: Option<PathBuf>,
}

pub enum Cmd {
    Toggle,
    Next,
    Previous,
    /// A player reported a change: read it again.
    Refresh,
    /// Glassbar is quitting: the thread ends.
    Quit,
}

pub struct Media {
    tx: Option<Sender<Cmd>>,
    state: Arc<Mutex<Option<NowPlaying>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// Where `heard` tells the thread of a change.
static EARS: Mutex<Option<Sender<Cmd>>> = Mutex::new(None);

impl Media {
    /// Starts the `media` thread (not when `enabled` is false: a QA run must not control the
    /// real players, and sets its own made-up track with `set`).
    pub fn start(cache: PathBuf, hwnd: isize, enabled: bool) -> Media {
        let state = Arc::new(Mutex::new(None));
        if !enabled {
            return Media { tx: None, state, thread: None };
        }
        let (tx, rx) = channel();
        if let Ok(mut e) = EARS.lock() {
            *e = Some(tx.clone());
        }
        let _ = tx.send(Cmd::Refresh);
        let shared = state.clone();
        let thread = std::thread::Builder::new().name("media".into()).spawn(move || media_thread(rx, shared, cache, hwnd)).ok();
        Media { tx: Some(tx), state, thread }
    }

    /// Quitting: asks the `media` thread to end. Returns the thread to wait for.
    pub fn stop(&mut self) -> Option<std::thread::JoinHandle<()>> {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Cmd::Quit);
        }
        self.thread.take()
    }

    pub fn send(&self, c: Cmd) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(c);
        }
    }

    pub fn snapshot(&self) -> Option<NowPlaying> {
        self.state.lock().ok().and_then(|g| g.clone())
    }

    /// A QA run's made-up track (the real thread never runs in one).
    pub fn set(&self, np: Option<NowPlaying>) {
        if let Ok(mut g) = self.state.lock() {
            *g = np;
        }
    }
}

/// A signal from the bus: a player's wakes the thread.
pub fn heard(m: &zbus::Message) {
    let h = m.header();
    let of_player = h.path().is_some_and(|p| p.as_str() == PATH) || (h.member().is_some_and(|n| n.as_str() == "NameOwnerChanged") && m.body().deserialize::<(String, String, String)>().is_ok_and(|(n, _, _)| n.starts_with(PREFIX)));
    if of_player && let Some(tx) = EARS.lock().ok().and_then(|e| e.clone()) {
        let _ = tx.send(Cmd::Refresh);
    }
}

/// The players on the bus. (`playerctld` only repeats another's.)
fn players() -> Vec<String> {
    let names: Vec<String> = bus::call(bus::session(), "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "ListNames", &()).ok().and_then(|m| m.body().deserialize().ok()).unwrap_or_default();
    names.into_iter().filter(|n| n.starts_with(PREFIX) && !n.ends_with(".playerctld")).collect()
}

fn media_thread(rx: Receiver<Cmd>, state: Arc<Mutex<Option<NowPlaying>>>, cache: PathBuf, hwnd: isize) {
    // The player that played last stays the one shown while it is paused.
    let mut last: Option<String> = None;
    let mut art_for = String::new();
    while let Ok(cmd) = rx.recv() {
        // (A player reports a new track in several signals: one reading covers those waiting.)
        let mut asked = vec![cmd];
        asked.extend(rx.try_iter());
        if asked.iter().any(|c| matches!(c, Cmd::Quit)) {
            break;
        }
        let list = players();
        let status = |n: &String| bus::get(bus::session(), n, PATH, PLAYER, "PlaybackStatus").and_then(|v| bus::text(&v)).unwrap_or_default();
        let known: Vec<(String, String)> = list.iter().map(|n| (n.clone(), status(n))).collect();
        let playing = known.iter().find(|(n, s)| s == "Playing" && Some(n) == last.as_ref()).or(known.iter().find(|(_, s)| s == "Playing")).map(|(n, _)| n.clone());
        let current = playing.clone().or_else(|| last.clone().filter(|l| list.contains(l))).or_else(|| known.iter().find(|(_, s)| s == "Paused").map(|(n, _)| n.clone()));
        if playing.is_some() {
            last = playing;
        }
        if let Some(p) = &current {
            for c in &asked {
                let method = match c {
                    Cmd::Toggle => "PlayPause",
                    Cmd::Next => "Next",
                    Cmd::Previous => "Previous",
                    Cmd::Refresh | Cmd::Quit => continue,
                };
                if let Err(e) = bus::call(bus::session(), p, PATH, PLAYER, method, &()) {
                    crate::log(&format!("media {method}: {e}"));
                }
            }
        }
        let now = current.as_ref().and_then(|p| read(p, &cache, &mut art_for));
        let differs = state.lock().is_ok_and(|mut g| {
            let d = *g != now;
            *g = now;
            d
        });
        if differs {
            crate::post(hwnd, WM_MEDIA, 0);
        }
    }
    if !art_for.is_empty() {
        let _ = std::fs::remove_file(art_file(&cache, &art_for));
    }
}

fn art_file(cache: &Path, key: &str) -> PathBuf {
    cache.join(format!("nowplaying-{}.img", crate::linux::scan::hash(key)))
}

/// The player's track, status and art (art saved once per track, the previous file removed).
fn read(name: &str, cache: &Path, art_for: &mut String) -> Option<NowPlaying> {
    let p = bus::all(bus::session(), name, PATH, PLAYER);
    let (title, artist, url) = track(p.get("Metadata")?);
    if title.is_empty() {
        return None;
    }
    let playing = p.get("PlaybackStatus").and_then(bus::text).as_deref() == Some("Playing");
    let app = player_name(name);
    let key = format!("{app}\n{title}\n{artist}\n{url}");
    let file = art_file(cache, &key);
    if *art_for != key {
        if !art_for.is_empty() {
            let _ = std::fs::remove_file(art_file(cache, art_for));
        }
        *art_for = key;
        save_art(&url, &file);
    }
    let art = file.exists().then_some(file);
    Some(NowPlaying { title, artist, app, playing, art })
}

/// A track's title, artists and art from its metadata.
fn track(meta: &OwnedValue) -> (String, String, String) {
    let meta: HashMap<String, OwnedValue> = HashMap::try_from(meta.clone()).unwrap_or_default();
    let text = |k: &str| meta.get(k).and_then(bus::text).unwrap_or_default().trim().to_owned();
    let artist = match meta.get("xesam:artist").map(|v| &**v) {
        Some(Value::Array(_)) => meta.get("xesam:artist").map(|v| bus::texts(v).into_iter().filter(|a| !a.trim().is_empty()).collect::<Vec<_>>().join(", ")).unwrap_or_default(),
        _ => text("xesam:artist"),
    };
    (text("xesam:title"), artist.trim().to_owned(), text("mpris:artUrl"))
}

/// A player's name: its app's, or what it calls itself.
fn player_name(bus_name: &str) -> String {
    let about = bus::all(bus::session(), bus_name, PATH, "org.mpris.MediaPlayer2");
    let said = |k: &str| about.get(k).and_then(bus::text).filter(|t| !t.is_empty());
    let entry = said("DesktopEntry").and_then(|e| apps::app_of(&e, "")).and_then(|id| apps::app_name(&id));
    entry.or_else(|| said("Identity")).unwrap_or_else(|| short_name(bus_name))
}

/// "org.mpris.MediaPlayer2.firefox.instance_1_23" is Firefox.
fn short_name(bus_name: &str) -> String {
    let id = bus_name.strip_prefix(PREFIX).unwrap_or(bus_name);
    apps::program_name(id.split(".instance").next().unwrap_or(id))
}

/// Saves the art behind an address: a local file (copied: players remove theirs) or a picture
/// on the web, as Spotify gives them.
fn save_art(url: &str, file: &Path) -> Option<()> {
    const MOST: u64 = 8 << 20;
    std::fs::create_dir_all(file.parent()?).ok()?;
    if let Some(path) = os::file_of(url) {
        let small = std::fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() <= MOST);
        return small.then(|| std::fs::copy(path, file).ok()).flatten().map(|_| ());
    }
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return None;
    }
    let got = std::process::Command::new("curl").args(["-sfL", "--max-time", "5", "--max-filesize"]).arg(MOST.to_string()).arg("-o").arg(file).arg("--").arg(url).status();
    if !got.is_ok_and(|s| s.success()) {
        let _ = std::fs::remove_file(file);
        return None;
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_are_read_from_their_metadata() {
        let meta = |artist: Value<'static>| {
            let m: HashMap<String, Value<'static>> = HashMap::from([("xesam:title".into(), Value::from(" Night Drive ")), ("xesam:artist".into(), artist), ("mpris:artUrl".into(), Value::from("file:///tmp/a.png"))]);
            OwnedValue::try_from(Value::from(m)).expect("a value")
        };
        assert_eq!(track(&meta(Value::from(vec!["Glass", "Ensemble"]))), ("Night Drive".into(), "Glass, Ensemble".into(), "file:///tmp/a.png".into()));
        assert_eq!(track(&meta(Value::from("Glass"))).1, "Glass", "some players give one name, not a list");
    }

    #[test]
    fn players_are_named_from_their_bus_names() {
        assert_eq!(short_name("org.mpris.MediaPlayer2.spotify"), "Spotify");
        assert_eq!(short_name("org.mpris.MediaPlayer2.firefox.instance_1_23"), "Firefox");
        assert_eq!(short_name("org.mpris.MediaPlayer2.vlc"), "Vlc");
    }

    #[test]
    fn local_art_is_copied() {
        let dir = std::env::temp_dir().join(format!("glassbar-art-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("made");
        let (from, to) = (dir.join("a b.png"), dir.join("cache/art.img"));
        std::fs::write(&from, b"picture").expect("written");
        assert!(save_art(&os::file_uri(&from.to_string_lossy()), &to).is_some());
        assert_eq!(std::fs::read(&to).expect("read"), b"picture");
        assert!(save_art("data:image/png;base64,AAAA", &dir.join("x")).is_none() && save_art("", &dir.join("x")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
