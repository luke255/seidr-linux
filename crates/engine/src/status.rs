//! Whether the server's there, as everything in the app sees it. The rules are in `seidr_core::status`.

use std::sync::atomic::{AtomicBool, Ordering};

pub use seidr_core::status::Status;
use tokio::sync::watch;

pub struct ServerStatus {
    now: watch::Sender<Status>,
    network: AtomicBool,
    /// The server's on this computer, so it needs no network.
    here: AtomicBool,
    doubts: watch::Sender<u32>,
}

impl Default for ServerStatus {
    fn default() -> ServerStatus {
        ServerStatus {
            now: watch::Sender::new(Status::default()),
            network: AtomicBool::new(true),
            here: AtomicBool::new(false),
            doubts: watch::Sender::new(0),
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
        self.change(|s| s.set_reachable(true));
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
