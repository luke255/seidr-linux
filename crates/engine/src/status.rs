//! Whether the server's there, as everything in the app sees it. The rules are in `seidr_core::status`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

pub use seidr_core::status::Status;
use tokio::sync::watch;

use crate::clock::boottime;

pub struct ServerStatus {
    now: watch::Sender<Status>,
    network: AtomicBool,
    /// The server's on this computer, so it needs no network.
    here: AtomicBool,
    doubts: watch::Sender<u32>,
    flaps: Mutex<Flaps>,
}

/// A server that answers some requests and fails others seems to come and go many times a second. Each return has
/// everything asked for again, so without a wait that never ends. A few are let through at once: networks do flicker.
struct Flaps {
    wait: Duration,
    /// When the last few were.
    counted: [Option<Duration>; 3],
    /// It came back again too soon to count, so that's still to be said.
    owed: bool,
}

impl Default for ServerStatus {
    fn default() -> ServerStatus {
        ServerStatus {
            now: watch::Sender::new(Status::default()),
            network: AtomicBool::new(true),
            here: AtomicBool::new(false),
            doubts: watch::Sender::new(0),
            flaps: Mutex::new(Flaps { wait: Duration::from_secs(30), counted: [None; 3], owed: false }),
        }
    }
}

impl ServerStatus {
    pub fn now(&self) -> Status {
        *self.now.borrow()
    }

    pub fn online(&self) -> bool {
        self.now().online()
    }

    /// Changes as it does. Covers that failed try again when `returns` moves.
    pub fn watch(&self) -> watch::Receiver<Status> {
        self.now.subscribe()
    }

    /// The server answered.
    pub fn answered(&self) {
        self.change(|s| {
            let was = s.returns;
            s.set_reachable(true);
            if s.returns != was && !self.counts() {
                s.returns = was;
            }
        });
    }

    fn flaps(&self) -> std::sync::MutexGuard<'_, Flaps> {
        self.flaps.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn counts(&self) -> bool {
        let (mut f, now) = (self.flaps(), boottime());
        f.owed = f.counted[0].is_some_and(|at| now.saturating_sub(at) < f.wait);
        if !f.owed {
            f.counted.rotate_left(1);
            f.counted[2] = Some(now);
        }
        !f.owed
    }

    pub(crate) fn set_wait(&self, wait: Duration) {
        self.flaps().wait = wait;
    }

    /// How long until a return that came too soon is to be counted, with [`Self::pay`].
    pub(crate) fn owes(&self) -> Option<Duration> {
        // Before `flaps`: a change holds the status while it asks for them.
        let online = self.online();
        let f = self.flaps();
        let due = f.counted[0].unwrap_or_default() + f.wait;
        (f.owed && online).then(|| due.saturating_sub(boottime()))
    }

    pub(crate) fn pay(&self) {
        self.change(|s| {
            if s.online() && self.flaps().owed && self.counts() {
                s.returns = s.returns.wrapping_add(1);
            }
        });
    }

    /// It didn't: a request, or a stream that broke or stalled.
    pub fn failed(&self) {
        self.change(|s| s.set_reachable(false));
    }

    /// Something answered, but not as the server would, or there's other reason to wonder. Pings it.
    pub fn doubt(&self) {
        self.doubts.send_modify(|n| *n = n.wrapping_add(1));
    }

    pub(crate) fn doubts(&self) -> watch::Receiver<u32> {
        self.doubts.subscribe()
    }

    pub(crate) fn set_network(&self, there: bool, metered: bool) {
        self.network.store(there, Ordering::Relaxed);
        self.change(|s| s.metered = metered);
        self.count_network();
    }

    pub(crate) fn set_here(&self, here: bool) {
        self.here.store(here, Ordering::Relaxed);
        self.count_network();
    }

    fn count_network(&self) {
        let there = self.network.load(Ordering::Relaxed) || self.here.load(Ordering::Relaxed);
        self.change(|s| s.set_network(there));
    }

    fn change(&self, f: impl FnOnce(&mut Status)) {
        self.now.send_if_modified(|s| {
            let was = *s;
            f(s);
            if was.online() != s.online() {
                log::info!("{}", if s.online() { "online" } else { "offline" });
            }
            was != *s
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_that_comes_and_goes_counts_once_in_a_while() {
        let s = ServerStatus::default();
        for _ in 0..100 {
            s.failed();
            s.answered();
        }
        assert_eq!(s.now().returns, 3);
        assert!(s.online() && s.owes().is_some_and(|d| d > Duration::from_secs(20)));
        s.pay();
        assert_eq!(s.now().returns, 3, "not yet");
        s.set_wait(Duration::ZERO);
        s.pay();
        s.pay();
        assert_eq!((s.now().returns, s.owes()), (4, None), "the last of them, once");
    }

    #[test]
    fn a_server_on_this_computer_needs_no_network() {
        let s = ServerStatus::default();
        s.set_network(false, false);
        assert!(!s.online());
        s.set_here(true);
        assert!(s.online());
        s.failed();
        assert!(!s.online());
        s.set_here(false);
        s.answered();
        assert!(!s.online());
        s.set_network(true, true);
        assert!(s.online() && s.now().metered);
    }
}
