//! Processes, from `/proc`: a process's program (a Wine or Proton game's own `.exe` as a Linux
//! path), its environment, and whether a program runs.

use std::os::fd::{FromRawFd, OwnedFd};
use std::path::Path;

/// Every process ID.
fn pids() -> Vec<u32> {
    std::fs::read_dir("/proc").map(|d| d.flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).collect()).unwrap_or_default()
}

/// The short name the kernel keeps for a process ("steam", "steamwebhelper").
pub fn comm(pid: u32) -> String {
    std::fs::read_to_string(format!("/proc/{pid}/comm")).map(|s| s.trim().to_owned()).unwrap_or_default()
}

fn nul_list(path: String) -> Vec<String> {
    std::fs::read(path).map(|b| b.split(|&c| c == 0).filter(|s| !s.is_empty()).map(|s| String::from_utf8_lossy(s).into_owned()).collect()).unwrap_or_default()
}

/// A process's command line.
pub fn args(pid: u32) -> Vec<String> {
    nul_list(format!("/proc/{pid}/cmdline"))
}

/// A variable from a process's environment (this user's processes only).
pub fn env(pid: u32, key: &str) -> Option<String> {
    let prefix = format!("{key}=");
    nul_list(format!("/proc/{pid}/environ")).into_iter().find_map(|kv| kv.strip_prefix(&prefix).map(str::to_owned))
}

/// A Windows path in a Wine prefix as a Linux path: `Z:\home\…` is `/home/…`; other drives
/// through the prefix's `dosdevices`.
fn wine_path(win: &str, prefix: Option<&str>) -> Option<String> {
    let b = win.as_bytes();
    if b.len() < 3 || b[1] != b':' || !(b[2] == b'\\' || b[2] == b'/') || !b[0].is_ascii_alphabetic() {
        return None;
    }
    let rest = win[3..].replace('\\', "/");
    let drive = (b[0] as char).to_ascii_lowercase();
    if drive == 'z' {
        return Some(format!("/{rest}"));
    }
    let base = std::fs::canonicalize(Path::new(prefix?).join("dosdevices").join(format!("{drive}:"))).ok()?;
    Some(format!("{}/{rest}", base.display()))
}

/// A process's program. For Wine (Proton) the program is the game's `.exe`, from its command
/// line, as a Linux path. Empty when it can't be read.
pub fn exe(pid: u32) -> String {
    if pid == 0 {
        return String::new();
    }
    let real = std::fs::read_link(format!("/proc/{pid}/exe")).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    // (An update replaces a running program's file.)
    let real = real.strip_suffix(" (deleted)").map(str::to_owned).unwrap_or(real);
    let base = real.rsplit('/').next().unwrap_or("").to_lowercase();
    if base.starts_with("wine") || base.contains("preloader") {
        let args = args(pid);
        if let Some(first) = args.first() {
            let prefix = env(pid, "WINEPREFIX");
            if let Some(p) = wine_path(first, prefix.as_deref()) {
                return p;
            }
            if first.starts_with('/') && first.to_lowercase().ends_with(".exe") {
                return first.clone();
            }
        }
    }
    real
}

/// The process of a program with this name, when one runs. (One that runs out of its AppImage is
/// called "AppRun": its file has the name.)
pub fn running(name: &str) -> Option<u32> {
    pids().into_iter().find(|&p| (comm(p).eq_ignore_ascii_case(name) || is_program(p, name)) && alive(p))
}

/// Whether the file a process runs has this name.
pub fn is_program(pid: u32, name: &str) -> bool {
    let file = std::fs::read_link(format!("/proc/{pid}/exe")).unwrap_or_default();
    let file = file.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    // (An update replaces a running program's file.)
    file.strip_suffix(" (deleted)").unwrap_or(&file).eq_ignore_ascii_case(name)
}

/// Something to wait for (`wake::wait`): it wakes when the process ends.
pub fn end_of(pid: u32) -> Option<OwnedFd> {
    // SAFETY: a new descriptor, owned here from now on.
    unsafe {
        let fd = libc::syscall(libc::SYS_pidfd_open, pid as libc::pid_t, 0);
        (fd >= 0).then(|| OwnedFd::from_raw_fd(fd as i32))
    }
}

/// Whether this process is still there.
pub fn alive(pid: u32) -> bool {
    // (A process that ended but was not waited for is gone too.)
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| s.rfind(')').is_some_and(|i| !s[i..].starts_with(") Z")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wine_paths_map_to_linux() {
        assert_eq!(wine_path(r"Z:\home\me\.local\share\Steam\steamapps\common\Game\Game.exe", None).as_deref(), Some("/home/me/.local/share/Steam/steamapps/common/Game/Game.exe"));
        assert_eq!(wine_path("not a path", None), None);
        assert_eq!(wine_path(r"C:\x.exe", None), None, "other drives need the prefix");
    }

    #[test]
    fn this_process_is_seen() {
        let me = std::process::id();
        assert!(alive(me) && !exe(me).is_empty() && !args(me).is_empty());
        assert!(!alive(u32::MAX - 7) && exe(0).is_empty());
    }

    #[test]
    fn the_end_of_a_process_wakes_who_waits_for_it() {
        use std::os::fd::AsRawFd;
        let mut child = std::process::Command::new("sleep").arg("30").spawn().expect("sleep");
        let end = end_of(child.id()).expect("a process to wait for");
        assert_eq!(super::super::wake::wait(&[end.as_raw_fd()], 0), [false]);
        let _ = child.kill();
        assert_eq!(super::super::wake::wait(&[end.as_raw_fd()], 5000), [true]);
        assert!(!alive(child.id()), "ended, though nobody waited for it yet");
        let _ = child.wait();
    }
}
