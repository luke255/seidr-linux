//! A Wrapped! story's own music, on a player of its own ([`Sound::beside`]): the queue is never touched. Whatever it was
//! playing, here or on another device, fades to a pause for the story and fades back in after. These songs aren't counted
//! as plays, nobody's told of them, and they end with the story.
//!
//! The view says what's happened to it and may be gone the next moment: every fade is finished here.

use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use seidr_core::server::model::Song;
use tokio::sync::{broadcast, watch};

use crate::queue::Queue;
use crate::server::Clients;
use crate::session::Who;
use crate::sound::{How, Item, Line, News, Output, Player, Sound};
use crate::status::ServerStatus;
use crate::task::{Task, Worker};
use crate::{Pace, lock};

pub type MakeOutput = Arc<dyn Fn() -> Box<dyn Output> + Send + Sync>;

const QUEUE_OUT: Duration = Duration::from_millis(700);
const QUEUE_IN: Duration = Duration::from_millis(1500);
const IN: Duration = Duration::from_millis(700);
const OUT: Duration = Duration::from_millis(500);
const SKIP_OUT: Duration = Duration::from_millis(200);
const SKIP_IN: Duration = Duration::from_millis(350);
/// After a fade that something else waits for.
const REST: Duration = Duration::from_millis(100);
/// How long the queue has to be playing again.
const BACK: Duration = Duration::from_secs(2);
/// Songs that won't play before it gives up.
const MOST_FAILURES: u32 = 4;

pub(crate) struct Parts {
    pub sound: Arc<Sound>,
    pub queue: Arc<Queue>,
    pub clients: Arc<Clients>,
    pub status: Arc<ServerStatus>,
    pub work: Worker,
    pub pace: Pace,
    pub output: Option<MakeOutput>,
    /// A test that didn't ask for it: nothing's played.
    pub muted: bool,
}

#[derive(Default)]
struct Inside {
    items: Arc<[Item]>,
    /// The song it starts with.
    first: usize,
    sound: Option<Arc<Sound>>,
    /// Whose queue was playing, so it's to play again.
    owed: Option<Who>,
    /// The story can't be seen.
    held: bool,
    failures: u32,
    /// What's happening now: the queue fading out or in, or a fade here. Each new thing takes over from the last.
    job: Option<Task<()>>,
    follow: Option<Task<()>>,
}

pub struct StoryMusic {
    p: Parts,
    me: Weak<StoryMusic>,
    inside: Mutex<Inside>,
    on: watch::Sender<bool>,
}

impl StoryMusic {
    pub(crate) fn new(p: Parts) -> Arc<StoryMusic> {
        let (inside, on) = (Mutex::default(), watch::Sender::default());
        Arc::new_cyclic(|me| StoryMusic { p, me: me.clone(), inside, on })
    }

    /// The sound button: on unless it's been switched off, or something else has stopped the music.
    pub fn on(&self) -> watch::Receiver<bool> {
        self.on.subscribe()
    }

    /// `f` takes over from whatever's going on.
    fn go<F: Future<Output = ()> + Send + 'static>(&self, i: &mut Inside, f: impl FnOnce(Arc<StoryMusic>) -> F) {
        i.job = None;
        if let Some(me) = self.me.upgrade() {
            i.job = Some(self.p.work.spawn(f(me)));
        }
    }

    async fn wait(&self, long: Duration) {
        tokio::time::sleep(self.p.pace.of(long)).await;
    }

    /// Starts `songs` at `first`, once the queue has faded out. With nothing that can play, the queue is left alone.
    pub fn open(&self, songs: &[Song], first: Option<&str>) {
        let mut i = lock(&self.inside);
        (i.job, i.follow, i.sound) = (None, None, None);
        let who = self.p.clients.who_now().filter(|w| !w.login.guest && !self.p.muted);
        let online = self.p.status.online();
        let known = self.p.sound.songs();
        let plays = |s: &&Song| {
            who.is_some()
                && !s.locked
                && !self.p.queue.keeps_out(&s.id)
                && (online || known.file(&s.id).is_some())
        };
        let gain = |g: Option<f64>| g.map(|g| g as f32);
        // Without albums: each is levelled by itself.
        let item = |(n, s): (usize, &Song)| Item {
            key: format!("{}|{n}", s.id),
            song: s.id.clone(),
            album: None,
            track_gain: gain(s.replay_gain.as_ref().and_then(|r| r.track_gain)),
            album_gain: gain(s.replay_gain.as_ref().and_then(|r| r.album_gain)),
            secs: s.duration,
        };
        i.items = songs.iter().filter(plays).enumerate().map(item).collect();
        i.first = i.items.iter().position(|s| Some(s.song.as_str()) == first).unwrap_or(0);
        i.failures = 0;
        self.on.send_replace(!i.items.is_empty());
        if i.items.is_empty() {
            // Opened again as the last one was closing: the queue still gets to come back.
            if i.owed.is_some() {
                self.end(&mut i);
            }
            return;
        }
        let playing = self.p.queue.shown().playing;
        if playing {
            i.owed = who;
        }
        let wait = i.owed.is_some();
        self.go(&mut i, |me| async move {
            if wait {
                me.p.queue.player().pause(How::Over(QUEUE_OUT));
                me.wait(QUEUE_OUT + REST).await;
            }
            me.begin();
        });
    }

    fn begin(&self) {
        let mut i = lock(&self.inside);
        let sound = self.p.sound.beside(self.p.output.as_ref().map(|make| make()));
        let (news, me) = (sound.news(), self.me.clone());
        let queue = self.p.queue.watch();
        i.follow = Some(self.p.work.spawn(follow(me, news, queue)));
        let line = Line { items: i.items.clone(), client: self.p.clients.now().ok(), ..Line::default() };
        // Paused, so that it fades in as slowly as it's meant to.
        sound.load(line, i.first, 0.0, false);
        if *self.on.borrow() && !i.held {
            sound.play(How::Over(IN));
        }
        i.sound = Some(sound);
    }

    /// The story has reached `song`. If it isn't in the list, whatever's playing carries on.
    pub fn skip_to(&self, song: &str) {
        let mut i = lock(&self.inside);
        let Some(at) = i.items.iter().position(|s| s.song == song) else { return };
        let Some(sound) = i.sound.clone() else {
            // Still waiting for the queue to fade: it'll start there.
            i.first = at;
            return;
        };
        let key = i.items[at].key.clone();
        if sound.now().borrow().key.as_ref() == Some(&key) {
            return;
        }
        self.go(&mut i, |me| async move {
            if sound.now().borrow().playing {
                sound.pause(How::Over(SKIP_OUT));
                me.wait(SKIP_OUT + REST).await;
            }
            sound.jump(&key, 0.0, Some(false));
            me.play(&sound);
        });
    }

    /// If it's to be heard at all.
    fn play(&self, sound: &Sound) {
        let i = lock(&self.inside);
        if *self.on.borrow() && !i.held {
            sound.play(How::Over(SKIP_IN));
        }
    }

    /// The sound button.
    pub fn toggle(&self) {
        let mut i = lock(&self.inside);
        if i.items.is_empty() {
            return;
        }
        let on = !*self.on.borrow();
        self.on.send_replace(on);
        let Some(sound) = i.sound.clone() else { return };
        i.job = None;
        i.failures = 0;
        if !on {
            sound.pause(How::Over(SKIP_OUT));
        } else if !i.held {
            sound.play(How::Over(SKIP_IN));
        }
    }

    /// Waits while the story's out of sight.
    pub fn hold(&self, hold: bool) {
        let mut i = lock(&self.inside);
        if std::mem::replace(&mut i.held, hold) == hold {
            return;
        }
        let Some(sound) = &i.sound else { return };
        if hold {
            sound.pause(How::Fade);
        } else if *self.on.borrow() {
            sound.play(How::Fade);
        }
    }

    /// The story is over: its music fades away, and the queue comes back if it had been playing.
    pub fn close(&self) {
        self.end(&mut lock(&self.inside));
    }

    fn end(&self, i: &mut Inside) {
        i.follow = None;
        i.items = Arc::default();
        // Closed behind the user's back, out of sight: music shouldn't start up from nowhere.
        if i.held {
            i.owed = None;
        }
        self.on.send_replace(false);
        let sound = i.sound.take();
        self.go(i, |me| async move {
            if let Some(sound) = sound
                && sound.now().borrow().playing
            {
                sound.pause(How::Over(OUT));
                me.wait(OUT + REST).await;
            }
            let owed = lock(&me.inside).owed.clone();
            // Somebody else's queue isn't what was playing.
            if owed.is_some() && owed == me.p.clients.who_now() {
                me.p.queue.player().play(How::Over(QUEUE_IN));
                // Owed until it's really playing, in case a story opens again first.
                let mut shown = me.p.queue.watch();
                tokio::time::timeout(BACK, shown.wait_for(|s| s.playing)).await.ok();
            }
            lock(&me.inside).owed = None;
        });
    }

    /// It's not for the story to start anything again: headphones are out, or the queue itself is playing.
    fn give_way(&self, stop: bool) {
        let mut i = lock(&self.inside);
        i.owed = None;
        i.job = None;
        self.on.send_replace(false);
        if stop && let Some(sound) = &i.sound {
            sound.pause(How::Fade);
        }
    }

    fn failed(&self) {
        let mut i = lock(&self.inside);
        i.failures += 1;
        if i.failures >= MOST_FAILURES {
            self.on.send_replace(false);
            if let Some(sound) = &i.sound {
                sound.pause(How::Now);
            }
        }
    }
}

async fn follow(
    me: Weak<StoryMusic>,
    mut news: broadcast::Receiver<News>,
    mut queue: watch::Receiver<crate::queue::Shown>,
) {
    let mut playing = queue.borrow_and_update().playing;
    loop {
        let news = tokio::select! {
            news = news.recv() => match news {
                Ok(news) => Some(news),
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => return,
            },
            moved = queue.changed() => match moved {
                Ok(()) => None,
                Err(_) => return,
            },
        };
        let Some(me) = me.upgrade() else { return };
        match news {
            None => {
                let now = queue.borrow_and_update().playing;
                if now && !std::mem::replace(&mut playing, now) {
                    me.give_way(true);
                }
                playing = now;
            }
            Some(News::Unplugged | News::OtherApp) => me.give_way(false),
            Some(News::Failed { song, why, .. }) => {
                log::info!("a story can't play {song}: {why}");
                me.failed();
            }
            Some(News::GaveUp | News::Ended | News::NoOutput) => drop(me.on.send_replace(false)),
            Some(_) => {}
        }
    }
}

#[cfg(test)]
mod tests;
