//! The sound pop-up's second page: which output plays the sound, and each app's volume. What is
//! playing where is kept by the `sound` thread (`linux/sound.rs`); a QA run has made-up devices
//! and apps (`Mixer::qa`) and never gets as far as the setters.

use crate::linux::sound;

/// What a sound output is, for its icon.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// HDMI or DisplayPort: a TV or monitor.
    Screen,
    Headphones,
    Speakers,
}

impl Kind {
    pub fn icon(self) -> &'static str {
        match self {
            Kind::Screen => "tv",
            Kind::Headphones => "headphones",
            Kind::Speakers => "speaker",
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Output {
    /// The sink's name, and the port's when it has several to choose from.
    pub id: String,
    /// "LG TV", "Headphones".
    pub name: String,
    pub kind: Kind,
}

/// One program playing sound (all its streams), or the system sounds.
#[derive(Clone, PartialEq, Debug)]
pub struct AppSound {
    /// The app's ID or its program's name in lower case, or `SYSTEM`.
    pub key: String,
    pub name: String,
    /// What its icon is found by (`apps::program_icon`); None for the system sounds.
    pub exe: Option<String>,
    /// 0 to 100.
    pub volume: u32,
    pub muted: bool,
}

pub const SYSTEM: &str = "system";

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Mixer {
    pub outputs: Vec<Output>,
    /// The default output's id.
    pub default: Option<String>,
    /// The system sounds first, then programs by name.
    pub apps: Vec<AppSound>,
}

impl Mixer {
    pub fn read() -> Mixer {
        sound::mixer()
    }

    /// Made-up devices and apps for QA runs.
    pub fn qa() -> Mixer {
        let out = |id: &str, name: &str, kind| Output { id: id.into(), name: name.into(), kind };
        let app = |key: &str, name: &str, volume, muted| AppSound { key: key.into(), name: name.into(), exe: None, volume, muted };
        Mixer {
            outputs: vec![out("qa-speakers", "Speakers", Kind::Speakers), out("qa-headphones", "Headphones", Kind::Headphones), out("qa-tv", "LG TV", Kind::Screen)],
            default: Some("qa-speakers".into()),
            apps: vec![app(SYSTEM, "System sounds", 100, false), app("qa-music", "Music", 80, false), app("qa-browser", "Browser", 45, true)],
        }
    }
}

/// Makes `id` the output everything plays on.
pub fn set_output(id: &str) -> bool {
    sound::set_output(id);
    true
}

/// Sets a program's volume (0 to 100), unmuting it above 0.
pub fn set_app_volume(key: &str, pct: u32) {
    sound::set_app_volume(key, pct.min(100));
}

pub fn set_app_mute(key: &str, muted: bool) {
    sound::set_app_mute(key, muted);
}
