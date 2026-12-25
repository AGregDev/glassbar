//! Waiting: on a bell that other threads ring, and on any file descriptors at once.

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

/// A bell: `ring` from any thread wakes the one that waits for its descriptor.
pub struct Bell(OwnedFd);

impl Bell {
    pub fn new() -> Option<Bell> {
        // SAFETY: a new descriptor, owned here from now on.
        unsafe {
            let fd = libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK);
            (fd >= 0).then(|| Bell(OwnedFd::from_raw_fd(fd)))
        }
    }

    pub fn ring(&self) {
        let one = 1u64;
        // SAFETY: writes the eight bytes an eventfd takes. (Full means it is ringing already.)
        unsafe {
            libc::write(self.fd(), (&raw const one).cast(), 8);
        }
    }

    /// Stops the ringing.
    pub fn hush(&self) {
        let mut rung = 0u64;
        // SAFETY: reads eight bytes into a local.
        unsafe {
            libc::read(self.fd(), (&raw mut rung).cast(), 8);
        }
    }

    pub fn fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }
}

/// Waits until one of `fds` has something to read (or was closed at its other end), at most
/// `ms` milliseconds (-1: as long as it takes). Says which have; none after the time is up or a
/// signal.
pub fn wait(fds: &[RawFd], ms: i32) -> Vec<bool> {
    let mut polls: Vec<libc::pollfd> = fds.iter().map(|&fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 }).collect();
    // SAFETY: the array is ours and as long as said. (Negative descriptors are skipped.)
    let n = unsafe { libc::poll(polls.as_mut_ptr(), polls.len() as libc::nfds_t, ms) };
    polls.iter().map(|p| n > 0 && p.revents != 0).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bell_wakes_who_waits_for_it() {
        let (a, b) = (Bell::new().expect("a bell"), Bell::new().expect("a bell"));
        assert_eq!(wait(&[a.fd(), b.fd()], 0), [false, false]);
        b.ring();
        b.ring();
        assert_eq!(wait(&[a.fd(), b.fd(), -1], 1000), [false, true, false]);
        b.hush();
        assert_eq!(wait(&[b.fd()], 0), [false]);
    }
}
