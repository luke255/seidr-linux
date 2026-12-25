//! The sleep timer: set from Now Playing's menu, and carried out here on whatever plays the music. Not kept over a restart.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::broadcast::error::RecvError;
use tokio::sync::watch;

use crate::clock::{boottime, now_ms, until};
use crate::queue::Queue;
use crate::sound::{How, News};
use crate::{Pace, Task, Worker};

/// How long the music takes to fade away. It ends at the time that was set.
pub const FADE: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sleep {
    /// By [`boottime`], so time spent suspended counts.
    At {
        at: Duration,
        /// The same as a time of day, to show: ms since 1970.
        clock: i64,
    },
    /// When the song that's playing then ends.
    EndOfSong,
}

pub struct SleepTimer {
    now: watch::Sender<Option<Sleep>>,
    pace: Pace,
}

impl SleepTimer {
    /// What the menu offers, in minutes, besides the end of the song.
    pub const CHOICES: [u32; 5] = [15, 30, 45, 60, 90];

    pub(crate) fn new(pace: Pace) -> Arc<SleepTimer> {
        Arc::new(SleepTimer { now: watch::Sender::default(), pace })
    }

    /// None while it's off, which it is from the moment the last fade begins.
    pub fn watch(&self) -> watch::Receiver<Option<Sleep>> {
        self.now.subscribe()
    }

    /// In place of whatever was set. Gives when that is, to say so.
    pub fn stop_in(&self, minutes: u32) -> Sleep {
        let wait = self.pace.of(Duration::from_secs(60) * minutes);
        let to = Sleep::At { at: boottime() + wait, clock: now_ms() + wait.as_millis() as i64 };
        self.now.send_replace(Some(to));
        to
    }

    pub fn stop_at_end_of_song(&self) {
        self.now.send_replace(Some(Sleep::EndOfSong));
    }

    pub fn cancel(&self) {
        self.now.send_replace(None);
    }

    /// It's been done: off, unless it's been set again since.
    fn done(&self, was: Sleep) {
        self.now.send_if_modified(|now| now.take_if(|n| *n == was).is_some());
    }

    pub(crate) fn start(self: &Arc<Self>, queue: &Queue, work: &Worker) -> Task<()> {
        let (me, mut set, mut players) = (self.clone(), self.watch(), queue.players());
        work.spawn(async move {
            loop {
                let mode = *set.borrow_and_update();
                let player = players.borrow_and_update().clone();
                let mut news = player.news();
                // Only said while it matters: a player that's never played isn't woken for it.
                let at_end = mode == Some(Sleep::EndOfSong);
                if at_end {
                    player.pause_at_end(true);
                }
                let carried_out = async {
                    match mode {
                        None => std::future::pending().await,
                        Some(Sleep::At { at, .. }) => {
                            let fade = me.pace.of(FADE);
                            until(at.saturating_sub(fade)).await;
                            // Another device fades its own way.
                            player.pause(How::Over(fade));
                        }
                        // Another device's player pauses as the next song begins, and says so the same way.
                        Some(Sleep::EndOfSong) => loop {
                            match news.recv().await {
                                Ok(News::PausedAtEnd) => break,
                                Err(RecvError::Closed) => std::future::pending().await,
                                _ => {}
                            }
                        },
                    }
                };
                tokio::select! {
                    () = carried_out => {
                        if let Some(was) = mode {
                            me.done(was);
                        }
                        continue;
                    }
                    r = set.changed() => if r.is_err() { return },
                    r = players.changed() => if r.is_err() { return },
                }
                if at_end {
                    player.pause_at_end(false);
                }
            }
        })
    }
}
