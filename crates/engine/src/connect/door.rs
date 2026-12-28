//! Whoever has called and not been let in yet. Anyone near can call and then say nothing, and each one holds a socket: so
//! only so many may wait at once, and each has a time to be done by, however slowly it talks. With too many, whoever has
//! called most often goes first, oldest first: a real call takes a moment, and one address can't use up everybody's places.

use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::watch;
use tokio::time::Instant;

use crate::lock;

const MOST: usize = 24;
const EACH: usize = 8;

struct Here {
    n: u64,
    from: Option<IpAddr>,
    due: watch::Sender<Option<Instant>>,
}

pub(super) struct Door {
    most: usize,
    each: usize,
    /// Oldest first, and how many there have been.
    here: Mutex<(Vec<Here>, u64)>,
}

impl Default for Door {
    fn default() -> Door {
        Door { most: MOST, each: EACH, here: Mutex::default() }
    }
}

/// Dropped, they've gone.
pub(crate) struct Caller {
    door: Arc<Door>,
    n: u64,
    due: watch::Receiver<Option<Instant>>,
}

impl Door {
    /// Somebody at the address `from` has `wait` to be let in.
    pub fn come(self: &Arc<Self>, from: Option<IpAddr>, wait: Duration) -> Caller {
        let (sender, due) = watch::channel(Some(Instant::now() + wait));
        let mut all = lock(&self.here);
        all.1 += 1;
        let n = all.1;
        let here = &mut all.0;
        here.push(Here { n, from, due: sender });
        let of = |from: Option<IpAddr>| here.iter().filter(|h| h.from == from).count();
        let out = if of(from) > self.each {
            here.iter().position(|h| h.from == from)
        } else if here.len() > self.most {
            // The first of those with the most.
            let most = here.iter().map(|h| of(h.from)).max();
            here.iter().position(|h| Some(of(h.from)) == most)
        } else {
            None
        };
        if let Some(out) = out {
            here.remove(out).due.send_replace(Some(Instant::now()));
        }
        Caller { door: self.clone(), n, due }
    }
}

impl Caller {
    /// Hung up on in `wait`, rather than when it would have been, unless it's in by then.
    pub fn within(&self, wait: Duration) {
        if let Some(h) = lock(&self.door.here).0.iter().find(|h| h.n == self.n) {
            h.due.send_replace(Some(Instant::now() + wait));
        }
    }

    /// They're no stranger any more.
    pub fn let_in(&self) {
        let mut all = lock(&self.door.here);
        if let Some(i) = all.0.iter().position(|h| h.n == self.n) {
            all.0.remove(i).due.send_replace(None);
        }
    }

    /// Returns when they're to be hung up on: never, once they're in.
    pub async fn over(&self) {
        let mut due = self.due.clone();
        loop {
            let at = *due.borrow_and_update();
            let done = async {
                match at {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                biased;
                () = done => return,
                r = due.changed() => if r.is_err() { break },
            }
        }
        // Nobody can change it now.
        let at = *due.borrow();
        match at {
            Some(at) => tokio::time::sleep_until(at).await,
            None => std::future::pending().await,
        }
    }
}

impl Drop for Caller {
    fn drop(&mut self) {
        self.let_in();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WAIT: Duration = Duration::from_millis(300);

    fn address(n: u8) -> Option<IpAddr> {
        Some([192, 0, 2, n].into())
    }

    async fn is_over(c: &Caller) -> bool {
        tokio::time::timeout(Duration::from_millis(1), c.over()).await.is_ok()
    }

    #[tokio::test]
    async fn whoever_isnt_in_in_time_is_hung_up_on_whatever_theyve_said() {
        let door = Arc::new(Door::default());
        let (idle, real) = (door.come(address(1), WAIT), door.come(address(2), WAIT));
        real.let_in();
        // Somebody's comparing a code.
        let slow = door.come(address(3), WAIT);
        tokio::time::sleep(WAIT / 2).await;
        slow.within(WAIT * 2);
        tokio::time::sleep(WAIT).await;
        assert!(is_over(&idle).await && !is_over(&real).await && !is_over(&slow).await);
        tokio::time::sleep(WAIT * 2).await;
        assert!(is_over(&slow).await && !is_over(&real).await);
    }

    #[tokio::test]
    async fn one_address_cant_have_every_place() {
        let door = Arc::new(Door { most: 6, each: 3, here: Mutex::default() });
        let over = async |all: &[Caller]| {
            let mut n = 0;
            for c in all {
                n += usize::from(is_over(c).await);
            }
            n
        };
        let mallory: Vec<_> = (0..5).map(|_| door.come(address(1), WAIT)).collect();
        assert_eq!((over(&mallory[..2]).await, over(&mallory[2..]).await), (2, 0));
        // Whoever has most gives way, and with one each whoever's been here longest.
        let others: Vec<_> = (2..8).map(|n| door.come(address(n), WAIT)).collect();
        assert_eq!((over(&mallory).await, over(&others).await), (5, 0));
        // Too late to be given longer, and those who've gone have no place.
        mallory[0].within(WAIT);
        assert!(is_over(&mallory[0]).await);
        drop(others);
        assert!(lock(&door.here).0.is_empty());
    }
}
