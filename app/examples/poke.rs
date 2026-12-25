//! Moves the pointer, presses keys and takes pictures in a nested KWin, for the Linux QA runs
//! (`qa/qa.sh`, `qa/desktop.sh`), through KWin's fake input and screenshot interfaces. It is not
//! part of Glassbar and does nothing on Windows.
//!
//!     cargo run --example poke -- move 800 890 , wait 300 , click left
//!
//! Without a command it reads such lines from its input and answers each with "ok": the mouse
//! and the keyboard it stands for stay plugged in between them. "kwin <expression>" is answered
//! with what the expression is worth in KWin's scripting, as JSON.

#[cfg(not(target_os = "linux"))]
fn main() {}

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    match kwin::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("poke: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(target_os = "linux")]
mod kwin {
    use std::collections::HashMap;
    use std::io::{BufRead, Read, Write};
    use std::os::fd::{AsFd, OwnedFd};
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::time::Duration;
    use wayland_client::globals::{GlobalListContents, registry_queue_init};
    use wayland_client::protocol::wl_registry;
    use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, delegate_noop};
    use wayland_protocols_plasma::fake_input::client::org_kde_kwin_fake_input::OrgKdeKwinFakeInput;
    use zbus::zvariant::{Fd, OwnedValue, Value};

    struct State;

    impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
        fn event(_: &mut State, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<State>) {}
    }
    delegate_noop!(State: OrgKdeKwinFakeInput);

    struct Hands {
        input: OrgKdeKwinFakeInput,
        queue: EventQueue<State>,
        bus: Option<zbus::blocking::Connection>,
        /// What KWin's scripts say to us, and how many were asked.
        said: Option<Receiver<String>>,
        asked: u32,
    }

    /// Where a script in KWin leaves its answer.
    struct Ear(Sender<String>);

    #[zbus::interface(name = "glassbar.Poke")]
    impl Ear {
        fn say(&self, text: String) {
            let _ = self.0.send(text);
        }
    }

    /// Keys by the names the scripts use, as the kernel numbers them.
    fn key(name: &str) -> Result<u32, String> {
        const ROWS: [(u32, &str); 4] = [(2, "1234567890-="), (16, "qwertyuiop[]"), (30, "asdfghjkl;'"), (44, "zxcvbnm,./")];
        let named = [("esc", 1), ("backspace", 14), ("tab", 15), ("enter", 28), ("ctrl", 29), ("shift", 42), ("alt", 56), ("space", 57), ("f1", 59), ("home", 102), ("up", 103), ("left", 105), ("right", 106), ("end", 107), ("down", 108), ("delete", 111), ("meta", 125)];
        if let Some((_, code)) = named.iter().find(|(n, _)| *n == name) {
            return Ok(*code);
        }
        ROWS.iter().find_map(|(first, keys)| keys.find(name).filter(|_| name.len() == 1).map(|i| first + i as u32)).ok_or(format!("no key {name}"))
    }

    fn button(name: &str) -> u32 {
        match name {
            "right" => 0x111,
            "middle" => 0x112,
            _ => 0x110,
        }
    }

    impl Hands {
        fn new() -> Result<Hands, String> {
            let conn = Connection::connect_to_env().map_err(|e| e.to_string())?;
            let (globals, mut queue) = registry_queue_init::<State>(&conn).map_err(|e| e.to_string())?;
            let input: OrgKdeKwinFakeInput = globals.bind(&queue.handle(), 4..=5, ()).map_err(|e| format!("KWin's fake input: {e}"))?;
            input.authenticate("Glassbar QA".into(), "Automated tests".into());
            queue.roundtrip(&mut State).map_err(|e| e.to_string())?;
            Ok(Hands { input, queue, bus: zbus::blocking::Connection::session().ok(), said: None, asked: 0 })
        }

        /// What an expression is worth in KWin's scripting, as JSON.
        fn ask(&mut self, expression: &str) -> Result<String, String> {
            let bus = self.bus.as_ref().ok_or("no session bus")?;
            if self.said.is_none() {
                let (tx, rx) = channel();
                bus.object_server().at("/poke", Ear(tx)).map_err(|e| e.to_string())?;
                self.said = Some(rx);
            }
            let (said, me) = (self.said.as_ref().ok_or("no ear")?, bus.unique_name().ok_or("no name on the bus")?);
            self.asked += 1;
            let name = format!("glassbar-poke-{}-{}", std::process::id(), self.asked);
            let file = std::env::temp_dir().join(format!("{name}.js"));
            let script = format!("callDBus(\"{me}\", \"/poke\", \"glassbar.Poke\", \"Say\", (() => {{ try {{ return JSON.stringify({expression}) }} catch (e) {{ return JSON.stringify(String(e)) }} }})());\n");
            std::fs::write(&file, script).map_err(|e| e.to_string())?;
            let scripting = ("/Scripting", "org.kde.kwin.Scripting");
            let load = bus.call_method(Some("org.kde.KWin"), scripting.0, Some(scripting.1), "loadScript", &(file.to_string_lossy(), &name)).map_err(|e| e.to_string())?;
            let id: i32 = load.body().deserialize().map_err(|e| e.to_string())?;
            let ran = bus.call_method(Some("org.kde.KWin"), format!("/Scripting/Script{id}"), Some("org.kde.kwin.Script"), "run", &());
            let answer = ran.map_err(|e| e.to_string()).and_then(|_| said.recv_timeout(Duration::from_secs(5)).map_err(|_| "KWin's script said nothing".into()));
            let _ = bus.call_method(Some("org.kde.KWin"), scripting.0, Some(scripting.1), "unloadScript", &(&name,));
            let _ = std::fs::remove_file(file);
            answer
        }

        /// One command; the pointer's places are in the desktop's logical pixels.
        fn act(&mut self, words: &[&str]) -> Result<(), String> {
            let n = |i: usize| words.get(i).and_then(|w| w.parse::<f64>().ok()).unwrap_or(0.0);
            let arg = words.get(1).copied().unwrap_or("");
            match words.first().copied().unwrap_or("") {
                "" => {}
                "wait" => {
                    self.sync()?;
                    std::thread::sleep(Duration::from_millis(n(1) as u64));
                }
                "move" => self.input.pointer_motion_absolute(n(1), n(2)),
                // From where the pointer is told to start, in small steps, as a hand moves it.
                "glide" => {
                    for i in 0..=12 {
                        let k = f64::from(i) / 12.0;
                        self.input.pointer_motion_absolute(n(1) + (n(3) - n(1)) * k, n(2) + (n(4) - n(2)) * k);
                        self.sync()?;
                        std::thread::sleep(Duration::from_millis(16));
                    }
                }
                "press" => self.input.button(button(arg), 1),
                "release" => self.input.button(button(arg), 0),
                "click" => {
                    self.input.button(button(arg), 1);
                    self.sync()?;
                    std::thread::sleep(Duration::from_millis(40));
                    self.input.button(button(arg), 0);
                }
                "wheel" => self.input.axis(0, n(1) * 15.0),
                // Keys held together: "keys meta+1".
                "keys" => {
                    let held = arg.split('+').map(key).collect::<Result<Vec<_>, _>>()?;
                    for k in &held {
                        self.input.keyboard_key(*k, 1);
                        self.sync()?;
                        std::thread::sleep(Duration::from_millis(30));
                    }
                    for k in held.iter().rev() {
                        self.input.keyboard_key(*k, 0);
                    }
                }
                "down" => self.input.keyboard_key(key(arg)?, 1),
                "up" => self.input.keyboard_key(key(arg)?, 0),
                "type" => {
                    for c in arg.chars() {
                        let k = key(&c.to_string())?;
                        self.input.keyboard_key(k, 1);
                        self.input.keyboard_key(k, 0);
                    }
                }
                "touch" => {
                    self.input.touch_down(0, n(1), n(2));
                    self.input.touch_frame();
                    self.sync()?;
                    std::thread::sleep(Duration::from_millis(60));
                    self.input.touch_up(0);
                    self.input.touch_frame();
                }
                "shot" => self.shot(arg)?,
                other => return Err(format!("unknown command {other}")),
            }
            self.sync()
        }

        fn sync(&mut self) -> Result<(), String> {
            self.queue.roundtrip(&mut State).map(|_| ()).map_err(|e| e.to_string())
        }

        /// The whole desktop as it is on the screens, to a PNG.
        fn shot(&mut self, file: &str) -> Result<(), String> {
            let bus = self.bus.as_ref().ok_or("no session bus")?;
            let (read, write) = std::io::pipe().map_err(|e| e.to_string())?;
            let options = HashMap::from([("native-resolution", Value::from(true)), ("include-cursor", Value::from(false)), ("hide-caller-windows", Value::from(false))]);
            let write = OwnedFd::from(write);
            // (Read while KWin writes: the picture is larger than the pipe.)
            let reader = std::thread::spawn(move || {
                let (mut read, mut data) = (read, Vec::new());
                read.read_to_end(&mut data).map(|_| data)
            });
            let answer = bus.call_method(Some("org.kde.KWin"), "/org/kde/KWin/ScreenShot2", Some("org.kde.KWin.ScreenShot2"), "CaptureWorkspace", &(options, Fd::from(write.as_fd()))).map_err(|e| e.to_string())?;
            drop(write);
            let data = reader.join().map_err(|_| "reading failed")?.map_err(|e| e.to_string())?;
            let about: HashMap<String, OwnedValue> = answer.body().deserialize().map_err(|e| e.to_string())?;
            let n = |k: &str| about.get(k).and_then(|v| u32::try_from(v).ok()).unwrap_or(0);
            let (w, h, stride) = (n("width"), n("height"), n("stride") as usize);
            // (Formats 16 to 18 have red first, the others blue.)
            let swap = !(16..=18).contains(&n("format"));
            let mut picture = image::RgbImage::new(w, h);
            for (x, y, p) in picture.enumerate_pixels_mut() {
                let at = y as usize * stride + x as usize * 4;
                let c = data.get(at..at + 3).ok_or("the picture is too short")?;
                p.0 = if swap { [c[2], c[1], c[0]] } else { [c[0], c[1], c[2]] };
            }
            picture.save(file).map_err(|e| e.to_string())
        }

        fn line(&mut self, line: &str) -> Result<(), String> {
            line.split(" , ").try_for_each(|c| self.act(&c.split_whitespace().collect::<Vec<_>>()))
        }
    }

    pub fn run() -> Result<(), String> {
        let mut hands = Hands::new()?;
        let mut answer = |line: &str| match line.strip_prefix("kwin ") {
            Some(expression) => hands.ask(expression),
            None => hands.line(line).map(|_| "ok".to_owned()),
        };
        let args: Vec<String> = std::env::args().skip(1).collect();
        if !args.is_empty() {
            return answer(&args.join(" ")).map(|a| println!("{a}"));
        }
        for line in std::io::stdin().lock().lines() {
            let done = answer(&line.map_err(|e| e.to_string())?);
            let mut out = std::io::stdout();
            let _ = writeln!(out, "{}", done.unwrap_or_else(|e| e));
            let _ = out.flush();
        }
        Ok(())
    }
}
