//! Even out volume: whether it's on. The user's own choice once they've made one, until then on when most of the library
//! has ReplayGain tags, which a random sample says.

use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use seidr_core::load::Change;
use seidr_core::sound::loudness::{SAMPLE, due, should_even_out};
use tokio::sync::watch;

use super::Sound;
use crate::bus::Bus;
use crate::clock::now_ms;
use crate::db::{Prefs, Store};
use crate::server::Clients;
use crate::session::InUse;
use crate::{Pace, Task, Worker, lock};

/// Per device: nothing until it's chosen.
const CHOICE: &str = "replay_gain";
/// How often to look whether a day's passed. A desktop's window can stay open for weeks.
const LOOK: Duration = Duration::from_secs(60 * 60);

/// What Settings shows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Levels {
    /// In effect now, whoever decided.
    pub on: bool,
    /// The user has decided.
    pub chosen: bool,
    /// The share of the library that's tagged, from 0 to 1, once it's been measured.
    pub tagged: Option<f32>,
}

pub struct Evenly {
    prefs: Prefs,
    clients: Arc<Clients>,
    in_use: watch::Receiver<InUse>,
    sound: Weak<Sound>,
    now: watch::Sender<Levels>,
    turn: Mutex<()>,
}

impl Evenly {
    pub(crate) fn new(
        prefs: Prefs,
        clients: Arc<Clients>,
        in_use: watch::Receiver<InUse>,
        sound: &Arc<Sound>,
    ) -> Arc<Evenly> {
        let me = Evenly {
            prefs,
            clients,
            in_use,
            sound: Arc::downgrade(sound),
            now: watch::Sender::default(),
            turn: Mutex::default(),
        };
        me.work_out();
        Arc::new(me)
    }

    pub fn now(&self) -> Levels {
        *self.now.borrow()
    }

    pub fn watch(&self) -> watch::Receiver<Levels> {
        self.now.subscribe()
    }

    /// The switch. There's no way back to the library's choice, as on Android.
    /// None: it's worked out again.
    pub fn choose(&self, on: Option<bool>) {
        self.prefs.set(Store::Device, CHOICE, on.map(|on| if on { "true" } else { "false" }));
        self.work_out();
    }

    fn url(&self) -> Option<String> {
        self.in_use.borrow().now().map(|w| w.login.url.clone())
    }

    fn work_out(&self) {
        // One at a time, or an older answer could come last.
        let _turn = lock(&self.turn);
        let choice = self.prefs.get(Store::Device, CHOICE).map(|v| v == "true");
        let tagged = self.url().and_then(|u| self.prefs.get(Store::Device, &format!("rg_fraction:{u}"))?.parse().ok());
        let on = choice.unwrap_or_else(|| should_even_out(tagged));
        self.now.send_if_modified(|was| {
            let now = Levels { on, chosen: choice.is_some(), tagged };
            std::mem::replace(was, now) != now
        });
        if let Some(s) = self.sound.upgrade() {
            s.set_even_out(on);
        }
    }

    /// Samples the library, if it's time to.
    async fn measure(&self, scanned: bool) {
        let Ok(client) = self.clients.now() else { return };
        let url = client.who().login.url.clone();
        let checked = format!("rg_checked:{url}");
        let last = self.prefs.get(Store::Device, &checked).and_then(|t| t.parse().ok());
        if !due(now_ms(), last, scanned) {
            return;
        }
        let Ok(songs) = client.strict.random_songs(SAMPLE).await else { return };
        if songs.is_empty() {
            return;
        }
        let tagged = songs.iter().filter(|s| {
            let gain = s.replay_gain.as_ref();
            gain.is_some_and(|g| g.track_gain.is_some() || g.album_gain.is_some())
        });
        let share = tagged.count() as f32 / songs.len() as f32;
        self.prefs.set(Store::Device, &format!("rg_fraction:{url}"), Some(&share.to_string()));
        self.prefs.set(Store::Device, &checked, Some(&now_ms().to_string()));
        self.work_out();
    }

    /// Measures when somebody signs in or the server changes, after a scan, and daily for as long as the app's open.
    pub(crate) fn start(self: &Arc<Evenly>, worker: &Worker, bus: &Bus, pace: Pace) -> Task<()> {
        let (me, mut in_use, mut changes) = (self.clone(), self.in_use.clone(), bus.changes());
        worker.spawn(async move {
            let mut scanned = false;
            loop {
                me.work_out();
                me.measure(std::mem::take(&mut scanned)).await;
                tokio::select! {
                    r = in_use.changed() => if r.is_err() { return },
                    change = changes.next() => match change {
                        None => return,
                        Some(change) => scanned = change == Change::Music,
                    },
                    () = tokio::time::sleep(pace.of(LOOK)) => {}
                }
            }
        })
    }
}
