//! Pretend outputs. [`Paper`] has no clock: it takes sound as fast as it's made, and stops where the test says, so what's
//! asked for at a certain moment is asked at that moment however busy the computer is.

use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use super::output::{Block, Ear, Output};
use crate::lock;

/// What came out.
#[derive(Clone, Default)]
pub struct Taken {
    /// Left, right, left, right.
    pub data: Vec<f32>,
    /// (first frame, rate) each time it was opened.
    pub opens: Vec<(usize, u32)>,
    /// (first frame, rate) wherever the rate of what's written changed.
    pub rates: Vec<(usize, u32)>,
    /// The time of what's written next, in ns.
    pub upto: u64,
}

#[derive(Default)]
struct Page {
    taken: Taken,
    /// Nothing's taken past this time.
    gate: u64,
    asleep: bool,
    closed: bool,
}

#[derive(Default)]
struct Inside {
    page: Mutex<Page>,
    moved: Condvar,
}

/// The test's end of it.
#[derive(Clone, Default)]
pub struct Paper(Arc<Inside>);

/// The player's end.
pub struct Pen(Arc<Inside>);

impl Paper {
    pub fn pen(&self) -> Box<dyn Output> {
        Box::new(Pen(self.0.clone()))
    }

    /// Lets it write up to this many seconds since it began, and waits for that. False if it had nothing to write.
    pub fn run_to(&self, secs: f64) -> bool {
        let gate = (secs * 1e9) as u64;
        let mut page = lock(&self.0.page);
        page.gate = page.gate.max(gate);
        self.0.moved.notify_all();
        let deadline = Instant::now() + Duration::from_secs(60);
        while page.taken.upto < gate && Instant::now() < deadline {
            page = self.wait(page);
        }
        page.taken.upto >= gate
    }

    /// Lets it write whatever it has.
    pub fn run(&self) {
        lock(&self.0.page).gate = u64::MAX;
        self.0.moved.notify_all();
    }

    /// Lets it write this many seconds more, without waiting for that.
    pub fn go_on(&self, secs: f64) {
        let mut page = lock(&self.0.page);
        page.gate = page.gate.min(page.taken.upto + 1_000_000_000).saturating_add((secs * 1e9) as u64);
        self.0.moved.notify_all();
    }

    /// Stops it where it is, and says where that is, in seconds.
    pub fn hold(&self) -> f64 {
        let mut page = lock(&self.0.page);
        page.gate = page.taken.upto;
        page.gate as f64 / 1e9
    }

    fn wait<'a>(&self, page: MutexGuard<'a, Page>) -> MutexGuard<'a, Page> {
        let out = self.0.moved.wait_timeout(page, Duration::from_millis(50));
        out.unwrap_or_else(std::sync::PoisonError::into_inner).0
    }

    /// Everything so far.
    pub fn taken(&self) -> Taken {
        lock(&self.0.page).taken.clone()
    }

    /// Lets go of what's been kept, for a long run.
    pub fn forget(&self) {
        lock(&self.0.page).taken.data = vec![];
    }

    pub fn is_asleep(&self) -> bool {
        lock(&self.0.page).asleep
    }

    pub fn is_closed(&self) -> bool {
        lock(&self.0.page).closed
    }
}

impl Output for Pen {
    fn open(&mut self, rate: u32, at: u64) -> Result<(), String> {
        let mut page = lock(&self.0.page);
        let frame = page.taken.data.len() / 2;
        page.taken.opens.push((frame, rate));
        page.taken.upto = at;
        (page.asleep, page.closed) = (false, false);
        Ok(())
    }

    fn close(&mut self) {
        lock(&self.0.page).closed = true;
        self.0.moved.notify_all();
    }

    fn write(&mut self, block: Block) -> Result<(), String> {
        let mut page = lock(&self.0.page);
        while block.at >= page.gate {
            let waited = self.0.moved.wait_timeout(page, Duration::from_millis(50));
            page = waited.unwrap_or_else(std::sync::PoisonError::into_inner).0;
        }
        let frame = page.taken.data.len() / 2;
        if page.taken.rates.last().is_none_or(|r| r.1 != block.rate) {
            page.taken.rates.push((frame, block.rate));
        }
        page.taken.upto = block.at + block.data.len() as u64 / 2 * 1_000_000_000 / u64::from(block.rate);
        page.taken.data.extend(block.data);
        self.0.moved.notify_all();
        Ok(())
    }

    fn sleep(&mut self, asleep: bool) {
        lock(&self.0.page).asleep = asleep;
    }

    fn now(&self) -> Option<u64> {
        let page = lock(&self.0.page);
        (!page.closed).then_some(page.taken.upto)
    }

    fn ear(&self) -> Arc<dyn Ear> {
        self.0.clone()
    }

    fn is_live(&self) -> bool {
        false
    }
}

impl Ear for Inside {
    fn heard(&self) -> Option<u64> {
        let page = lock(&self.page);
        // What's just been written is heard at once.
        (!page.closed && !page.taken.opens.is_empty()).then(|| page.taken.upto.saturating_sub(1))
    }
}
