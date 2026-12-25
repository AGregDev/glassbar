//! The open windows the dock shows, as Plasma's own task bar picks them, and what can be done to
//! them. KWin tells of every change (`linux/wl.rs` keeps its list), and each change asks for a
//! pass over the list, batched by `linux/app.rs`. What takes looking up for a window (its
//! program, its desktop entry) is found once and kept.

use crate::linux::proc;
use crate::linux::wl::{self, state};
use std::cell::Cell;
use std::collections::HashMap;

/// A window the dock shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    /// Our number for it (`wl::Window::id`).
    pub hwnd: isize,
    pub title: String,
    pub pid: u32,
    /// The program's full path ("" when it can't be read).
    pub exe: String,
    /// The desktop entry it belongs to, or what the window calls itself.
    pub aumid: Option<String>,
    pub minimized: bool,
}

impl Task {
    /// The key windows are grouped under: their app ID, or their program.
    pub fn group(&self) -> String {
        group_key(self.aumid.as_deref(), &self.exe)
    }
}

pub fn group_key(aumid: Option<&str>, exe: &str) -> String {
    match aumid {
        Some(id) if !id.is_empty() => format!("id:{}", id.to_lowercase()),
        _ => format!("exe:{exe}"),
    }
}

/// What was looked up for a window that called itself `app`.
struct Fixed {
    app: String,
    pid: u32,
    exe: String,
    aumid: Option<String>,
    standin: bool,
}

#[derive(Default)]
pub struct Tracker {
    fixed: HashMap<isize, Fixed>,
    /// Windows in the order they first appeared (the dock keeps that order).
    pub tasks: Vec<Task>,
    /// Windows asking for attention, until they are brought forward.
    pub flashing: Vec<isize>,
    /// The window in front; 0 while the launcher is open.
    pub foreground: isize,
    /// QA runs list only their own stand-in windows.
    pub only_standins: bool,
}

thread_local! {
    static FRONT: Cell<isize> = const { Cell::new(0) };
}

/// The window in front. While a panel or the launcher has the keyboard, the one before.
pub fn front() -> Option<isize> {
    let now = wl::active();
    if now.is_some() || !wl::wants_keyboard() {
        FRONT.set(now.unwrap_or(0));
    }
    Some(FRONT.get()).filter(|w| *w != 0 && wl::window(*w).is_some_and(|w| w.flags & state::MINIMIZED == 0))
}

/// Whether a process is a stand-in of this QA run: our own program, but not us.
pub fn standin(pid: u32) -> bool {
    pid != std::process::id() && std::env::current_exe().is_ok_and(|me| proc::exe(pid) == me.to_string_lossy())
}

impl Tracker {
    /// Reads the windows again. Returns true when what the dock shows changed.
    pub fn refresh(&mut self) -> bool {
        let me = std::process::id();
        let mut now: Vec<Task> = Vec::new();
        let mut asking: Vec<isize> = Vec::new();
        for w in wl::windows() {
            // (A dialog belongs to its window's button.)
            if w.flags & state::SKIP_TASKBAR != 0 || w.parent || w.pid == me {
                continue;
            }
            if self.fixed.get(&w.id).is_none_or(|f| f.app != w.app || f.pid != w.pid) {
                let exe = proc::exe(w.pid);
                let aumid = crate::apps::app_of(&w.app, &exe).or_else(|| Some(w.app.clone()).filter(|a| !a.is_empty()));
                self.fixed.insert(w.id, Fixed { app: w.app.clone(), pid: w.pid, exe, aumid, standin: standin(w.pid) });
            }
            let Some(f) = self.fixed.get(&w.id) else { continue };
            if self.only_standins && !f.standin {
                continue;
            }
            if w.flags & state::ATTENTION != 0 {
                asking.push(w.id);
            }
            now.push(Task { hwnd: w.id, title: w.title, pid: f.pid, exe: f.exe.clone(), aumid: f.aumid.clone(), minimized: w.flags & state::MINIMIZED != 0 });
        }
        // The order windows first appeared in; new ones go last.
        let mut ordered: Vec<Task> = self.tasks.iter().filter_map(|old| now.iter().find(|t| t.hwnd == old.hwnd).cloned()).collect();
        ordered.extend(now.into_iter().filter(|t| !self.tasks.iter().any(|o| o.hwnd == t.hwnd)));
        self.fixed.retain(|w, _| ordered.iter().any(|t| t.hwnd == *w));
        let fg = if crate::os::launcher_up() { 0 } else { front().unwrap_or(0) };
        asking.retain(|w| *w != fg);
        let changed = ordered != self.tasks || fg != self.foreground || asking != self.flashing;
        (self.tasks, self.foreground, self.flashing) = (ordered, fg, asking);
        changed
    }

    /// The installed apps changed: whose each window is gets looked up again.
    pub fn forget_apps(&mut self) {
        self.fixed.clear();
    }
}

/// Brings a window forward, restoring it when minimized.
pub fn activate(window: isize) {
    if wl::window(window).is_some_and(|w| w.flags & state::MINIMIZED != 0) {
        wl::set_window(window, state::MINIMIZED, false);
    }
    wl::set_window(window, state::ACTIVE, true);
}

pub fn minimize(window: isize) {
    wl::set_window(window, state::MINIMIZED, true);
}

/// Asks a window to close, as its close button would.
pub fn close(window: isize) {
    wl::close_window(window);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_group_by_app_id_then_by_program() {
        let t = |exe: &str, id: Option<&str>| Task { hwnd: 1, title: "a".into(), pid: 1, exe: exe.into(), aumid: id.map(Into::into), minimized: false };
        assert_eq!(t("/usr/bin/firefox", Some("firefox")).group(), t("/usr/lib/firefox/firefox", Some("Firefox")).group(), "app IDs compare without case");
        assert_ne!(t("/opt/chrome", Some("google-chrome")).group(), t("/opt/chrome", Some("chrome-abc-Default")).group(), "a web app has its own button");
        assert_eq!(t("/opt/Thing/thing", None).group(), "exe:/opt/Thing/thing");
        assert_eq!(group_key(Some(""), "/x"), "exe:/x", "an empty app ID is no app ID");
    }

    #[test]
    fn this_program_is_not_its_own_standin() {
        assert!(!standin(std::process::id()) && !standin(1));
    }
}
