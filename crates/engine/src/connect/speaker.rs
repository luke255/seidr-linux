//! Playing on a Cast device: finding one, and moving the music there and back. The Cast half of Android's
//! `ConnectSession.kt`; the device itself is [`crate::cast`]'s.
//!
//! The queue stays this computer's, which answers for it (`own`). The device plays what it's given and nothing by itself,
//! so it's made to stop whenever it's let go of: another device, another account, or quitting.

use std::sync::Arc;
use std::time::Duration;

use seidr_core::connect::Peer;

use super::away::Moved;
use super::{Blocked, Connect, Say};
use crate::cast::{Around, Cast, Said};
use crate::lock;
use crate::queue::Handed;
use crate::sound::{How, Player};

/// For it to have stopped, and heard that it's been hung up on.
const QUIT: Duration = Duration::from_millis(2200);

impl Connect {
    pub(super) fn cast(&self) -> Option<Arc<Cast>> {
        lock(&self.away.cast).clone()
    }

    /// The Cast device it plays through, if it does.
    pub fn casts_to(&self) -> Option<Peer> {
        self.cast().map(|c| c.peer().clone())
    }

    fn around_it(&self) -> Arc<Around> {
        let p = &self.p;
        Arc::new(Around {
            queue: p.queue.clone(),
            sound: p.sound.clone(),
            library: p.library.clone(),
            clients: p.clients.clone(),
            scrobbles: p.scrobbles.clone(),
            work: p.work.clone(),
            pace: p.pace,
            nearby: p.nearby,
            connect_port: self.fixed_port(),
        })
    }

    /// Connects first, so what's playing isn't touched if that fails. One move at a time, as in [`Connect::play_on`].
    pub(super) async fn cast_on(self: &Arc<Self>, to: Peer) -> Moved {
        let who = self.p.in_use.borrow().account.clone();
        let me = self.me.clone();
        let tell = Box::new(move |cast: &Arc<Cast>, said| {
            if let Some(me) = me.upgrade() {
                me.heard_of(cast, said);
            }
        });
        let next = match Cast::open(to.clone(), &self.around_it(), tell).await {
            Ok(next) => next,
            Err(e) => {
                log::info!("couldn't cast: {e}");
                return Moved::Not(Some(self.words(&Say::CantCast { device: to.name })));
            }
        };
        let (own, sharing) = (self.own(), self.sharing());
        let shown = own.as_ref().filter(|o| o.is_following());
        // The device can't answer for whoever's in the queue, so they come to this computer from wherever they are.
        let mut company = vec![];
        let from = match (self.let_go_of_cast(), self.link()) {
            (Some(handed), _) => handed,
            (None, Some(link)) => {
                company = sharing.as_ref().map(|s| s.members().borrow().to_vec()).unwrap_or_default();
                let handed = self.let_go_of(&link, (!company.is_empty()).then(|| self.id.clone())).await;
                self.forget_link(&link);
                handed
            }
            _ => shown.and_then(|own| own.take(true)).or_else(|| self.p.queue.handed()),
        };
        self.p.sound.pause(How::Fade);
        if self.p.in_use.borrow().account != who {
            // Somebody else came in meanwhile, and it's not theirs.
            next.leave().await;
            return Moved::Not(None);
        }
        let from = from.and_then(|h| self.may_go(h)).unwrap_or_default();
        next.expects(&from.entries, from.at, from.from, from.play);
        *lock(&self.away.cast) = Some(next.clone());
        self.p.queue.play_through(next, &from);
        self.away.active.send_replace(Some(to));
        if let Some(sharing) = sharing {
            sharing.adopt(company);
        }
        if let Some(own) = own {
            own.chose();
        }
        if self.is_own() {
            self.end(None).await;
        }
        Moved::Done
    }

    /// `h` without the songs that may not be sent from here.
    fn may_go(&self, h: Handed) -> Option<Handed> {
        let at = h.key().map(str::to_owned);
        let out = |song: &str| self.p.queue.keeps_out(song);
        let first = h.entries.iter().enumerate().skip(h.at).find(|(_, e)| !out(&e.song_id)).map(|(n, _)| n);
        let index = first.map_or(0, |f| h.entries[..f].iter().filter(|e| !out(&e.song_id)).count());
        let entries: Vec<_> = h.entries.iter().filter(|e| !out(&e.song_id)).cloned().collect();
        let same = entries.get(index).map(|e| &e.key) == at.as_ref();
        (!entries.is_empty()).then_some(Handed { entries, at: index, from: if same { h.from } else { 0.0 }, ..h })
    }

    /// The device stops, and this computer goes on without it. How it's to carry on elsewhere, or None within if there's
    /// nothing in the queue. None: there was none.
    pub(super) fn let_go_of_cast(&self) -> Option<Option<Handed>> {
        let cast = lock(&self.away.cast).take()?;
        // Read first: letting go of it stops it.
        let handed = self.p.queue.handed_now();
        self.p.work.spawn(async move { cast.leave().await }).detach();
        Some(handed)
    }

    /// The music's here again, from where it had got to.
    pub(super) fn end_cast(&self, play: bool) {
        if let Some(handed) = self.let_go_of_cast() {
            self.is_here_again(handed, play);
        }
    }

    fn is_here_again(&self, handed: Option<Handed>, play: bool) {
        self.p.queue.come_back(handed.map(|h| Handed { play: h.play && play, ..h }));
        self.away.active.send_replace(None);
    }

    /// The same, once the device has gone quiet: they're leaving, and what plays there is theirs.
    pub(super) async fn hush_cast(&self) {
        let Some(cast) = lock(&self.away.cast).take() else { return };
        self.is_here_again(self.p.queue.handed_now(), false);
        cast.leave().await;
    }

    fn heard_of(&self, cast: &Arc<Cast>, said: Said) {
        let device = cast.peer().name.clone();
        let say = match said.clone() {
            Said::CantPlay { song } => return self.say(&Say::CantPlay { device, song }),
            Said::Taken => Say::CastTaken { device },
            Said::Lost => Say::LostConnection { device },
            // The app has more to say of it than a message.
            Said::Blocked => Say::CantCast { device },
        };
        let was = {
            let mut now = lock(&self.away.cast);
            now.take_if(|c| Arc::ptr_eq(c, cast))
        };
        if was.is_some() {
            self.is_here_again(self.p.queue.handed_now(), false);
            if said == Said::Blocked {
                self.blocked.send_replace(Some(Blocked::Speaker(cast.peer().clone())));
            } else {
                self.say(&say);
            }
        }
    }

    /// Seiðr's quitting: the device stops, and the queue's kept as it had got to. On any thread but the engine's.
    pub(crate) fn finish(&self, runtime: &tokio::runtime::Runtime) {
        let hush = || runtime.block_on(async { tokio::time::timeout(QUIT, self.hush_cast()).await });
        if lock(&self.away.cast).is_some() && !std::thread::scope(|s| s.spawn(hush).join()).is_ok_and(|r| r.is_ok()) {
            log::info!("quit before the Cast device had stopped");
        }
    }

    /// The very last: it goes from others' lists. On any thread but the engine's.
    pub(crate) fn vanish(&self) {
        self.near.finish();
    }
}
