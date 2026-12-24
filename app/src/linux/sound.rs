//! Sound on Linux: the outputs, the volume and what each program plays, through `pactl`, which
//! speaks to PulseAudio and to PipeWire's own Pulse server alike.
//!
//! One thread (`sound`) runs it. It hears of changes from `pactl subscribe`, reads everything
//! again when someone looks (`volume`, `mixer`), and carries out what is asked. The UI thread
//! only ever sees what was read last, or what it asked for itself: a slider never waits.

use super::proc;
use super::wake::{Bell, wait};
use crate::apps;
use crate::mixer::{AppSound, Kind, Mixer, Output, SYSTEM};
use serde_json::Value;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard, OnceLock};

/// The sound changed: the dock's icon and an open sound page show it (`linux/app.rs`).
pub const WM_SOUND: u32 = 0x8000 + 41;

/// How long after the last look changes are still read at once, in ms.
const LOOKING: f64 = 5000.0;

#[derive(Clone, Debug, PartialEq)]
enum Job {
    Volume(u32),
    Mute(bool),
    Output(String),
    AppVolume(String, u32),
    AppMute(String, bool),
    Look,
}

#[derive(Default)]
struct Shared {
    jobs: Vec<Job>,
    now: Now,
    /// Something changed since the last reading.
    stale: bool,
    /// When someone last looked.
    looked: f64,
}

/// Everything as it was read.
#[derive(Clone, Debug, Default, PartialEq)]
struct Now {
    volume: Option<(u32, bool)>,
    /// The default sink and its channels' volumes (their balance is kept).
    sink: String,
    channels: Vec<u32>,
    mixer: Mixer,
    /// The streams of each program, by `AppSound::key`.
    streams: Vec<(String, u64)>,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared { jobs: Vec::new(), now: Now { volume: None, sink: String::new(), channels: Vec::new(), mixer: Mixer { outputs: Vec::new(), default: None, apps: Vec::new() }, streams: Vec::new() }, stale: true, looked: 0.0 });

fn shared() -> MutexGuard<'static, Shared> {
    SHARED.lock().unwrap_or_else(|e| e.into_inner())
}

/// The thread's bell; the first use starts the thread.
fn bell() -> Option<&'static Bell> {
    static BELL: OnceLock<Option<Bell>> = OnceLock::new();
    static THREAD: OnceLock<()> = OnceLock::new();
    let bell = BELL.get_or_init(Bell::new).as_ref()?;
    THREAD.get_or_init(|| {
        let _ = std::thread::Builder::new().name("sound".into()).spawn(move || work(bell));
    });
    Some(bell)
}

fn ask(j: Job, change: impl FnOnce(&mut Now)) {
    {
        let mut s = shared();
        change(&mut s.now);
        // (A slider being dragged: only its last place counts.)
        s.jobs.retain(|o| match (o, &j) {
            (Job::AppVolume(a, _), Job::AppVolume(b, _)) | (Job::AppMute(a, _), Job::AppMute(b, _)) => a != b,
            (o, j) => std::mem::discriminant(o) != std::mem::discriminant(j),
        });
        s.jobs.push(j);
    }
    if let Some(b) = bell() {
        b.ring();
    }
}

/// Someone looks: what changed meanwhile is read now.
fn look() {
    let stale = {
        let mut s = shared();
        s.looked = crate::now();
        std::mem::take(&mut s.stale)
    };
    if stale {
        ask(Job::Look, |_| ());
    }
}

/// The default output's volume (0 to 100) and whether it is muted.
pub fn volume() -> Option<(u32, bool)> {
    look();
    shared().now.volume
}

/// The outputs and the programs playing.
pub fn mixer() -> Mixer {
    look();
    shared().now.mixer.clone()
}

/// Sets the volume, unmuting above 0.
pub fn set_volume(pct: u32) {
    ask(Job::Volume(pct), |n| n.volume = n.volume.map(|_| (pct, pct == 0)));
}

pub fn set_mute(muted: bool) {
    ask(Job::Mute(muted), |n| n.volume = n.volume.map(|(v, _)| (v, muted)));
}

pub fn set_output(id: &str) {
    ask(Job::Output(id.to_owned()), |n| n.mixer.default = Some(id.to_owned()));
}

pub fn set_app_volume(key: &str, pct: u32) {
    ask(Job::AppVolume(key.to_owned(), pct), |n| {
        for a in n.mixer.apps.iter_mut().filter(|a| a.key == key) {
            a.volume = pct;
            a.muted &= pct == 0;
        }
    });
}

pub fn set_app_mute(key: &str, muted: bool) {
    ask(Job::AppMute(key.to_owned(), muted), |n| {
        for a in n.mixer.apps.iter_mut().filter(|a| a.key == key) {
            a.muted = muted;
        }
    });
}

// ---------- The thread ----------

fn pactl() -> Command {
    let mut c = Command::new("pactl");
    // (Numbers with a point, whatever the language.)
    c.env("LC_ALL", "C.UTF-8").stdin(Stdio::null()).stderr(Stdio::null());
    c
}

fn json(args: &[&str]) -> Option<Value> {
    let out = pactl().args(["-f", "json"]).args(args).output().ok()?;
    serde_json::from_slice(&out.stdout).ok()
}

/// `pactl subscribe`: a line for every change. It ends with us.
fn subscribe() -> Option<Child> {
    use std::os::unix::process::CommandExt;
    let mut c = pactl();
    c.arg("subscribe").stdout(Stdio::piped());
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        c.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
    c.spawn().ok()
}

/// Whether a line of `pactl subscribe` tells of something shown here (not of programs that
/// only connect, or of microphones).
fn matters(line: &str) -> bool {
    line.split_once(" on ").is_some_and(|(_, on)| ["sink", "server", "card"].iter().any(|w| on.starts_with(w)))
}

fn work(bell: &Bell) {
    let mut ears: Option<Child> = None;
    // Without a sound server (yet): tried again, less and less often.
    let (mut retry_at, mut pause) = (0.0, 2000.0);
    let mut changed_at: Option<f64> = None;
    loop {
        if ears.is_none() && crate::now() >= retry_at {
            ears = subscribe();
            retry_at = crate::now() + pause;
            pause = (pause * 2.0).min(60_000.0);
        }
        let out = ears.as_ref().and_then(|c| c.stdout.as_ref()).map_or(-1, AsRawFd::as_raw_fd);
        // A burst of changes is read once, when it is over.
        let ms = match (changed_at, ears.is_some()) {
            (Some(_), _) => 30,
            (None, true) => -1,
            (None, false) => (retry_at - crate::now()).max(0.0) as i32 + 1,
        };
        let ready = wait(&[bell.fd(), out], ms);
        if ready[1] {
            let mut part = [0u8; 4096];
            match ears.as_mut().and_then(|c| c.stdout.as_mut()).map(|o| o.read(&mut part)) {
                Some(Ok(n)) if n > 0 => {
                    pause = 2000.0;
                    if String::from_utf8_lossy(&part[..n]).lines().any(matters) {
                        changed_at = changed_at.or(Some(crate::now()));
                    }
                }
                _ => {
                    // The sound server went away.
                    if let Some(mut c) = ears.take() {
                        let _ = c.kill();
                        let _ = c.wait();
                    }
                    changed_at = changed_at.or(Some(crate::now()));
                }
            }
        }
        let mut read = false;
        if ready[0] {
            bell.hush();
            loop {
                let Some(job) = ({
                    let mut s = shared();
                    (!s.jobs.is_empty()).then(|| s.jobs.remove(0))
                }) else {
                    break;
                };
                carry_out(&job);
                read = true;
            }
        }
        if changed_at.is_some_and(|t| !ready[1] || crate::now() - t > 200.0) {
            changed_at = None;
            let mut s = shared();
            read |= crate::now() - s.looked < LOOKING;
            s.stale |= !read;
        }
        if read {
            let now = read_all();
            let mut s = shared();
            // (Something was asked for meanwhile: this is out of date already.)
            if s.jobs.is_empty() && s.now != now {
                s.now = now;
                drop(s);
                super::app::notify(WM_SOUND);
            }
        }
    }
}

fn run(args: &[&str]) {
    let _ = pactl().args(args).stdout(Stdio::null()).status();
}

fn carry_out(j: &Job) {
    let (sink, channels, streams) = {
        let s = shared();
        let of = match j {
            Job::AppVolume(k, _) | Job::AppMute(k, _) => s.now.streams.iter().filter(|(key, _)| key == k).map(|(_, n)| n.to_string()).collect(),
            _ => Vec::new(),
        };
        (s.now.sink.clone(), s.now.channels.clone(), of)
    };
    let yes = |b: bool| if b { "1" } else { "0" };
    match j {
        Job::Look => {}
        Job::Volume(pct) => {
            let levels = balanced(&channels, *pct);
            let mut args = vec!["set-sink-volume", sink.as_str()];
            args.extend(levels.iter().map(String::as_str));
            run(&args);
            run(&["set-sink-mute", &sink, yes(*pct == 0)]);
        }
        Job::Mute(on) => run(&["set-sink-mute", &sink, yes(*on)]),
        Job::Output(id) => {
            let (sink, port) = id.split_once('\n').unwrap_or((id, ""));
            if !port.is_empty() {
                run(&["set-sink-port", sink, port]);
            }
            run(&["set-default-sink", sink]);
            // What plays moves along, also when it was sent somewhere else before.
            for n in json(&["list", "sink-inputs"]).as_ref().and_then(Value::as_array).into_iter().flatten().filter_map(|i| i["index"].as_u64()) {
                run(&["move-sink-input", &n.to_string(), sink]);
            }
        }
        Job::AppVolume(_, pct) => {
            for n in &streams {
                run(&["set-sink-input-volume", n, &format!("{pct}%")]);
                if *pct > 0 {
                    run(&["set-sink-input-mute", n, "0"]);
                }
            }
        }
        Job::AppMute(_, on) => {
            for n in &streams {
                run(&["set-sink-input-mute", n, yes(*on)]);
            }
        }
    }
}

/// A volume for each channel: the loudest gets `pct`, the others keep their share of it.
fn balanced(channels: &[u32], pct: u32) -> Vec<String> {
    let loudest = channels.iter().copied().max().unwrap_or(0);
    if loudest == 0 || channels.iter().all(|c| *c == loudest) {
        return vec![format!("{pct}%")];
    }
    channels.iter().map(|c| format!("{}%", (f64::from(*c) * f64::from(pct) / f64::from(loudest)).round())).collect()
}

fn read_all() -> Now {
    let list = |what: &str| json(&["list", what]).unwrap_or(Value::Null);
    let info = json(&["info"]).unwrap_or(Value::Null);
    describe(&list("sinks"), info["default_sink_name"].as_str().unwrap_or(""), &list("sink-inputs"))
}

/// What `pactl` listed, put together.
fn describe(sinks: &Value, default: &str, inputs: &Value) -> Now {
    let sinks: Vec<&Value> = sinks.as_array().into_iter().flatten().collect();
    let Some(main) = sinks.iter().find(|s| s["name"] == default).or(sinks.first()) else { return Now::default() };
    let channels = volumes(main);
    let loudest = channels.iter().copied().max().unwrap_or(0).min(100);
    let (apps, streams) = programs(inputs);
    let mixer = Mixer { outputs: outputs(&sinks), default: Some(id_of(main, text(main, "active_port"))), apps };
    Now { volume: Some((loudest, main["mute"] == true)), sink: text(main, "name").to_owned(), channels, mixer, streams }
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

fn prop<'a>(v: &'a Value, key: &str) -> &'a str {
    v["properties"][key].as_str().unwrap_or("")
}

/// Each channel's volume in percent, in the channels' order.
fn volumes(v: &Value) -> Vec<u32> {
    let percent = |c: &Value| c["value_percent"].as_str().and_then(|p| p.trim_end_matches('%').trim().parse::<u32>().ok());
    let Some(by_name) = v["volume"].as_object() else { return Vec::new() };
    let order: Vec<&str> = text(v, "channel_map").split(',').collect();
    if order.len() == by_name.len() && order.iter().all(|c| by_name.contains_key(*c)) {
        return order.iter().filter_map(|c| percent(&by_name[*c])).collect();
    }
    by_name.values().filter_map(percent).collect()
}

/// The ports sound can come out of now, as (name, description).
fn ports(sink: &Value) -> Vec<(&str, &str)> {
    sink["ports"].as_array().into_iter().flatten().filter(|p| p["availability"] != "not available").map(|p| (text(p, "name"), text(p, "description"))).collect()
}

/// What names an output: its sink, and the port where there are several to choose from.
fn id_of(sink: &Value, port: &str) -> String {
    let name = text(sink, "name");
    if ports(sink).len() > 1 && !port.is_empty() { format!("{name}\n{port}") } else { name.to_owned() }
}

fn outputs(sinks: &[&Value]) -> Vec<Output> {
    let mut list: Vec<(Output, &str)> = Vec::new();
    for s in sinks {
        let card = [prop(s, "alsa.card_name"), prop(s, "device.description"), text(s, "description")].into_iter().find(|c| !c.is_empty()).unwrap_or("");
        let open = ports(s);
        if open.len() > 1 {
            for (port, shown) in open {
                list.push((Output { id: id_of(s, port), name: shown.to_owned(), kind: kind(s, port, shown) }, card));
            }
        } else {
            let port = text(s, "active_port");
            let shown = s["ports"].as_array().into_iter().flatten().find(|p| p["name"] == port).map_or("", |p| text(p, "description"));
            let k = kind(s, port, shown);
            list.push((Output { id: id_of(s, port), name: output_name(s, k, shown), kind: k }, card));
        }
    }
    // Two outputs with the same name keep their card's.
    let names: Vec<String> = list.iter().map(|(o, _)| o.name.to_lowercase()).collect();
    for (i, (o, card)) in list.iter_mut().enumerate() {
        if names.iter().filter(|n| **n == names[i]).count() > 1 && !card.is_empty() && o.name != *card {
            o.name = format!("{} ({card})", o.name);
        }
    }
    list.into_iter().map(|(o, _)| o).collect()
}

fn kind(sink: &Value, port: &str, shown: &str) -> Kind {
    let form = prop(sink, "device.form_factor");
    let port = format!("{port} {shown}").to_lowercase();
    let all = format!("{} {}", text(sink, "name"), text(sink, "description")).to_lowercase();
    let head = |s: &str| s.contains("headphone") || s.contains("headset") || s.contains("earphone") || s.contains("earbuds");
    if port.contains("hdmi") || port.contains("displayport") || all.contains("hdmi") || form == "tv" {
        Kind::Screen
    } else if port.contains("speaker") || port.contains("lineout") || port.contains("line out") || form == "speaker" {
        Kind::Speakers
    } else if head(&port) || head(&all) || matches!(form, "headphone" | "headset" | "handset" | "hands-free") {
        Kind::Headphones
    } else {
        Kind::Speakers
    }
}

/// "LG TV", "WH-1000XM4", "Headphones", or the card's own name.
fn output_name(sink: &Value, kind: Kind, port: &str) -> String {
    let full = text(sink, "description");
    let short = short_name(full);
    if kind == Kind::Screen {
        // The screen's own name, which the port or the sink carries from it.
        let on_port = port.rsplit_once(" (").and_then(|(_, n)| n.strip_suffix(')'));
        let screen = [prop(sink, "device.product.name"), on_port.unwrap_or("")].into_iter().find(|n| !n.is_empty() && !n.to_lowercase().contains("hdmi"));
        return screen.map_or(short, str::to_owned);
    }
    // A sound card built in: what is plugged into it says more than the chip's name.
    let built_in = prop(sink, "device.bus") == "pci" || text(sink, "name").contains(".pci-");
    if built_in && !port.is_empty() && !port.starts_with("Analog") && !port.starts_with("Digital") { port.to_owned() } else { short }
}

/// A sink's description without the way it is wired ("Ryzen HD Audio Controller").
fn short_name(full: &str) -> String {
    let mut name = full.trim();
    for end in [" Analog Stereo", " Analog Surround 2.1", " Analog Surround 4.0", " Analog Surround 5.1", " Analog Surround 7.1", " Digital Stereo (IEC958)", " Digital Stereo (HDMI)", " Digital Surround 5.1 (HDMI)", " Digital Surround 7.1 (HDMI)", " Pro"] {
        name = name.strip_suffix(end).unwrap_or(name);
    }
    if name.is_empty() { "Speakers".into() } else { name.to_owned() }
}

/// The programs playing, the system sounds first, then by name; and the streams of each.
fn programs(inputs: &Value) -> (Vec<AppSound>, Vec<(String, u64)>) {
    let mut found: Vec<AppSound> = Vec::new();
    let mut streams = Vec::new();
    for i in inputs.as_array().into_iter().flatten() {
        let (Some(n), Some((key, name, exe))) = (i["index"].as_u64(), program(i)) else { continue };
        let volume = volumes(i).into_iter().max().unwrap_or(100).min(100);
        let muted = i["mute"] == true;
        streams.push((key.clone(), n));
        match found.iter_mut().find(|a| a.key == key) {
            // A program with several streams is muted only if all of them are.
            Some(a) => a.muted &= muted,
            None => found.push(AppSound { key, name, exe, volume, muted }),
        }
    }
    found.sort_by_key(|a| (a.key != SYSTEM, a.name.to_lowercase()));
    (found, streams)
}

/// Whose stream it is: (key, name, what its icon is found by). None for sound that no program
/// plays (what one output passes on to another).
fn program(input: &Value) -> Option<(String, String, Option<String>)> {
    if prop(input, "media.role") == "event" {
        return Some((SYSTEM.into(), "System sounds".into(), None));
    }
    // What programs built on others say they are: no name of their own.
    const NOT_NAMES: [&str; 6] = ["chromium", "chromium input", "webrtc voiceengine", "audio-src", "java", "electron"];
    let own = prop(input, "application.name");
    let binary = prop(input, "application.process.binary");
    let runs = binary.to_lowercase();
    let own_is_it = binary.is_empty() || runs.starts_with("wine") || runs.starts_with("java") || runs.starts_with("python");
    let program = if own_is_it { own } else { binary };
    if program.is_empty() {
        return None;
    }
    // (Inside a sandbox the number is another process's out here.)
    let exe = prop(input, "application.process.id").parse().map(proc::exe).ok().filter(|e| e.rsplit('/').next() == Some(binary)).unwrap_or_default();
    let ids = [prop(input, "pipewire.access.portal.app_id"), prop(input, "application.id"), program, prop(input, "application.icon_name")];
    if let Some(id) = ids.iter().filter(|i| !i.is_empty()).find_map(|i| apps::app_of(i, "")).or_else(|| apps::app_of("", &exe)) {
        let name = apps::app_name(&id).unwrap_or_else(|| apps::program_name(&id));
        return Some((id.to_lowercase(), name, Some(format!("icon:{id}"))));
    }
    let name = if own.is_empty() || NOT_NAMES.contains(&own.to_lowercase().as_str()) || own.starts_with("ALSA plug-in") { apps::program_name(program) } else { apps::program_name(own) };
    let icon = [prop(input, "application.icon_name"), program].into_iter().find(|i| !i.is_empty()).map(|i| format!("icon:{i}"));
    Some((program.to_lowercase(), name, if exe.is_empty() { icon } else { icon.or(Some(exe)) }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn volume(l: &str, r: &str) -> Value {
        json!({"front-left": {"value": 0, "value_percent": l, "db": "0.00 dB"}, "front-right": {"value": 0, "value_percent": r, "db": "0.00 dB"}})
    }

    fn sinks() -> Value {
        json!([
            {"index": 49, "name": "alsa_output.pci-0000_03_00.1.hdmi-stereo-extra1", "description": "Navi 31 HDMI/DP Audio Digital Stereo (HDMI)", "channel_map": "front-left,front-right", "mute": false, "volume": volume("40%", "40%"),
             "properties": {"alsa.card_name": "HDA ATI HDMI", "device.bus": "pci"}, "active_port": "hdmi-output-1",
             "ports": [{"name": "hdmi-output-1", "description": "HDMI / DisplayPort 2 (LG TV SSCR2)", "type": "HDMI", "availability": "available"}]},
            {"index": 50, "name": "alsa_output.pci-0000_0d_00.4.analog-stereo", "description": "Ryzen HD Audio Controller Analog Stereo", "channel_map": "front-left,front-right", "mute": true, "volume": volume("60%", "30%"),
             "properties": {"alsa.card_name": "HD-Audio Generic", "device.bus": "pci"}, "active_port": "analog-output-headphones",
             "ports": [{"name": "analog-output-lineout", "description": "Line Out", "availability": "available"}, {"name": "analog-output-headphones", "description": "Headphones", "availability": "available"}]},
            {"index": 51, "name": "bluez_output.AA_BB.1", "description": "WH-1000XM4", "channel_map": "front-left,front-right", "mute": false, "volume": volume("100%", "100%"),
             "properties": {"device.form_factor": "headphone", "device.bus": "bluetooth"}, "active_port": "headphone-output", "ports": [{"name": "headphone-output", "description": "Headphone", "availability": "available"}]},
            {"index": 52, "name": "alsa_output.pci-0000_0e_00.4.analog-stereo", "description": "Starship Audio Analog Stereo", "channel_map": "front-left,front-right", "mute": false, "volume": volume("10%", "10%"),
             "properties": {"device.bus": "pci"}, "active_port": "analog-output-speaker",
             "ports": [{"name": "analog-output-speaker", "description": "Speakers", "availability": "unknown"}, {"name": "analog-output-headphones", "description": "Headphones", "availability": "not available"}]}
        ])
    }

    #[test]
    fn sinks_become_outputs() {
        let now = describe(&sinks(), "alsa_output.pci-0000_0d_00.4.analog-stereo", &Value::Null);
        let shown: Vec<(&str, Kind)> = now.mixer.outputs.iter().map(|o| (o.name.as_str(), o.kind)).collect();
        assert_eq!(shown, [("LG TV SSCR2", Kind::Screen), ("Line Out", Kind::Speakers), ("Headphones", Kind::Headphones), ("WH-1000XM4", Kind::Headphones), ("Speakers", Kind::Speakers)]);
        assert_eq!(now.mixer.default.as_deref(), Some("alsa_output.pci-0000_0d_00.4.analog-stereo\nanalog-output-headphones"));
        assert!(now.mixer.outputs.iter().any(|o| Some(&o.id) == now.mixer.default.as_ref()));
        assert_eq!((now.volume, now.channels.as_slice()), (Some((60, true)), &[60, 30][..]));
        assert_eq!(describe(&Value::Null, "", &Value::Null), Now::default(), "no sound server");
    }

    #[test]
    fn outputs_with_one_name_keep_their_cards() {
        let one = |id: &str, card: &str| json!({"name": id, "description": "USB Audio", "properties": {"alsa.card_name": card}, "ports": []});
        let (a, b) = (one("a", "Scarlett"), one("b", "FiiO"));
        let names: Vec<String> = outputs(&[&a, &b]).into_iter().map(|o| o.name).collect();
        assert_eq!(names, ["USB Audio (Scarlett)", "USB Audio (FiiO)"]);
        assert_eq!(short_name("Ryzen HD Audio Controller Analog Stereo"), "Ryzen HD Audio Controller");
    }

    #[test]
    fn the_balance_stays() {
        assert_eq!(balanced(&[60, 30], 40), ["40%", "20%"]);
        assert_eq!(balanced(&[50, 50], 80), ["80%"]);
        assert_eq!(balanced(&[0, 0], 80), ["80%"]);
        assert_eq!(balanced(&[], 5), ["5%"]);
    }

    #[test]
    fn streams_group_by_program() {
        let input = |n: u64, pct: &str, mute: bool, props: Value| json!({"index": n, "channel_map": "front-left,front-right", "mute": mute, "volume": volume(pct, pct), "properties": props});
        let list = json!([
            input(70, "80%", false, json!({"application.name": "Firefox", "application.process.binary": "firefox", "application.icon_name": "firefox"})),
            input(71, "30%", true, json!({"application.name": "Firefox", "application.process.binary": "firefox"})),
            input(72, "45%", true, json!({"application.name": "Chromium", "application.process.binary": "discord"})),
            input(73, "100%", false, json!({"media.role": "event", "application.name": "plasmashell"})),
            input(74, "100%", false, json!({"application.name": "Portal2.exe", "application.process.binary": "wine64-preloader"})),
            input(75, "100%", false, json!({"media.name": "loopback"})),
        ]);
        let (apps, streams) = programs(&list);
        let shown: Vec<(&str, &str, u32, bool)> = apps.iter().map(|a| (a.key.as_str(), a.name.as_str(), a.volume, a.muted)).collect();
        assert_eq!(shown, [(SYSTEM, "System sounds", 100, false), ("discord", "Discord", 45, true), ("firefox", "Firefox", 80, false), ("portal2.exe", "Portal2", 100, false)]);
        assert_eq!(streams.iter().filter(|(k, _)| k == "firefox").map(|(_, n)| *n).collect::<Vec<_>>(), [70, 71]);
        assert_eq!(apps[2].exe.as_deref(), Some("icon:firefox"));
    }

    #[test]
    fn only_changes_that_show_count() {
        assert!(matters("Event 'change' on sink #49") && matters("Event 'new' on sink-input #70") && matters("Event 'change' on server #4294967295"));
        assert!(!matters("Event 'new' on client #90") && !matters("Event 'change' on source #51") && !matters(""));
    }
}
