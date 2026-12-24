//! Time as a person counts it. Tokio's timers and Rust's `Instant` stop while the computer sleeps; these don't.

use std::io;
use std::os::fd::OwnedFd;
use std::sync::Arc;
use std::time::Duration;

use rustix::time::{
    ClockId, Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags, Timespec, clock_gettime, timerfd_create,
    timerfd_settime,
};
use tokio::io::unix::AsyncFd;
use tokio::sync::watch;

use crate::http::Http;

fn read(id: ClockId) -> Duration {
    let t = clock_gettime(id);
    Duration::new(t.tv_sec.unsigned_abs(), u32::try_from(t.tv_nsec).unwrap_or(0))
}

/// Since the computer started, sleep included.
pub fn boottime() -> Duration {
    read(ClockId::Boottime)
}

/// How long it has slept altogether since then.
fn asleep() -> Duration {
    boottime().saturating_sub(read(ClockId::Monotonic))
}

/// Epoch milliseconds.
pub fn now_ms() -> i64 {
    let t = clock_gettime(ClockId::Realtime);
    t.tv_sec * 1000 + t.tv_nsec / 1_000_000
}

struct Timer(AsyncFd<OwnedFd>);

impl Timer {
    fn set(clock: TimerfdClockId, flags: TimerfdTimerFlags, at: Duration) -> io::Result<Timer> {
        let fd = timerfd_create(clock, TimerfdFlags::NONBLOCK | TimerfdFlags::CLOEXEC)?;
        // Zero would switch the timer off.
        let at = at.max(Duration::from_nanos(1));
        let it_value =
            Timespec { tv_sec: at.as_secs().try_into().unwrap_or(i64::MAX), tv_nsec: at.subsec_nanos().into() };
        let none = Timespec { tv_sec: 0, tv_nsec: 0 };
        timerfd_settime(&fd, TimerfdTimerFlags::ABSTIME | flags, &Itimerspec { it_interval: none, it_value })?;
        #[expect(deprecated, reason = "unsound only for a type that lies about its descriptor, which OwnedFd can't")]
        let fd = AsyncFd::new(fd)?;
        Ok(Timer(fd))
    }

    /// Until it goes off, or (as an error) the clock it's on was changed under it.
    async fn wait(&self) -> io::Result<()> {
        loop {
            let mut ready = self.0.readable().await?;
            if let Ok(r) = ready.try_io(|fd| Ok(rustix::io::read(fd.get_ref(), &mut [0u8; 8])?)) {
                return r.map(|_| ());
            }
        }
    }
}

/// Waits until [`boottime`] says `deadline`. If that passes while the computer's asleep, it's over on waking.
pub async fn until(deadline: Duration) {
    if boottime() >= deadline {
        return;
    }
    match Timer::set(TimerfdClockId::Boottime, TimerfdTimerFlags::empty(), deadline) {
        Ok(timer) => {
            if timer.wait().await.is_ok() {
                return;
            }
        }
        Err(e) => log::warn!("no sleep-proof timer: {e}"),
    }
    // Out of file descriptors, say: late after a sleep is better than never.
    while let Some(left) = deadline.checked_sub(boottime()).filter(|d| !d.is_zero()) {
        tokio::time::sleep(left.min(Duration::from_secs(10))).await;
    }
}

/// Counts wakes on `tx` until nobody listens. Waking moves the wall clock against the running one, and a timer on the
/// wall clock can ask to be told of that. It's told of the clock being set as well, so what counts is time slept.
pub(crate) async fn watch_wakes(tx: watch::Sender<u32>, http: Arc<Http>) {
    let mut before = asleep();
    loop {
        let changed = async {
            let far = Duration::from_secs(u64::from(u32::MAX) * 2);
            match Timer::set(TimerfdClockId::Realtime, TimerfdTimerFlags::CANCEL_ON_SET, far) {
                Ok(timer) => drop(timer.wait().await),
                Err(_) => std::future::pending().await,
            }
        };
        tokio::select! {
            () = changed => {}
            // In case it isn't told.
            () = tokio::time::sleep(Duration::from_secs(30)) => {}
            () = tx.closed() => return,
        }
        let now = asleep();
        if slept(before, now) {
            log::info!("awake after {} s", now.saturating_sub(before).as_secs());
            // Before anybody asks for anything on a connection that died in the night.
            http.renew();
            tx.send_modify(|n| *n = n.wrapping_add(1));
        }
        before = now;
    }
}

/// The two clocks are read one after the other, so they drift by microseconds.
fn slept(before: Duration, now: Duration) -> bool {
    now.saturating_sub(before) > Duration::from_secs(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn waits_until_the_deadline_and_not_for_one_thats_passed() {
        let start = boottime();
        until(start).await;
        until(Duration::ZERO).await;
        assert!(boottime() - start < Duration::from_millis(50));
        until(start + Duration::from_millis(80)).await;
        let took = boottime() - start;
        assert!(took >= Duration::from_millis(80) && took < Duration::from_millis(500), "{took:?}");
    }

    #[test]
    fn only_real_sleep_counts() {
        let s = Duration::from_secs(100);
        assert!(!slept(s, s + Duration::from_millis(3)) && !slept(s, s - Duration::from_millis(3)));
        assert!(slept(s, s + Duration::from_secs(5)));
    }

    #[tokio::test]
    async fn the_clock_change_timer_can_be_set_and_stays_quiet() {
        let far = boottime() + Duration::from_secs(u64::from(u32::MAX) * 2);
        let timer = Timer::set(TimerfdClockId::Realtime, TimerfdTimerFlags::CANCEL_ON_SET, far).expect("timer");
        assert!(tokio::time::timeout(Duration::from_millis(50), timer.wait()).await.is_err());
    }
}
