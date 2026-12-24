//! Save data on metered connections: whether a song streams as an MP3, and whether the server can make them.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use seidr_core::sound::quality::{self as rules, Choice};
use tokio::sync::watch;

use super::stream::Speed;
use crate::Worker;
use crate::db::{Prefs, Store};
use crate::lock;
use crate::server::Client;
use crate::status::ServerStatus;

/// Per device, off until it's switched on.
const SAVE: &str = "save_mobile_data";

pub struct Quality {
    prefs: Prefs,
    status: Arc<ServerStatus>,
    worker: Worker,
    pub(crate) speed: Arc<Speed>,
    save: watch::Sender<bool>,
    /// Moves when a server's answered.
    answers: watch::Sender<u32>,
    asking: Mutex<HashSet<String>>,
}

impl Quality {
    pub(crate) fn new(prefs: Prefs, status: Arc<ServerStatus>, worker: Worker, speed: Arc<Speed>) -> Arc<Quality> {
        let save = watch::Sender::new(prefs.get(Store::Device, SAVE).as_deref() == Some("true"));
        Arc::new(Quality {
            prefs,
            status,
            worker,
            speed,
            save,
            answers: watch::Sender::new(0),
            asking: Mutex::default(),
        })
    }

    /// The switch.
    pub fn save(&self) -> bool {
        *self.save.borrow()
    }

    pub fn set_save(&self, on: bool) {
        self.prefs.set(Store::Device, SAVE, on.then_some("true"));
        self.save.send_replace(on);
    }

    /// Whether `client`'s server can convert, None if it's never said.
    pub fn can(&self, client: &Client) -> Option<bool> {
        self.prefs.get(Store::Device, &key(client)).map(|v| v == "true")
    }

    /// Changes when a server's said whether it can.
    pub fn answers(&self) -> watch::Receiver<u32> {
        self.answers.subscribe()
    }

    /// Asks again, as Settings does whenever it shows the switch on. The old answer stands until there's a new one.
    pub fn check(self: &Arc<Quality>, client: &Arc<Client>) {
        let key = key(client);
        if !lock(&self.asking).insert(key.clone()) {
            return;
        }
        let (me, client) = (self.clone(), client.clone());
        let ask = async move {
            let can = client.can_convert().await;
            lock(&me.asking).remove(&key);
            if let Some(can) = can {
                me.prefs.set(Store::Device, &key, Some(if can { "true" } else { "false" }));
                me.answers.send_modify(|n| *n = n.wrapping_add(1));
            }
        };
        self.worker.spawn(ask).detach();
    }

    /// What a song that's being opened now streams as.
    pub(super) fn choose(self: &Arc<Quality>, client: &Arc<Client>) -> Choice {
        let choice = rules::choose(self.save(), self.status.now().metered, self.can(client), self.speed.now());
        if choice == Choice::Ask {
            self.check(client);
        }
        choice
    }
}

fn key(client: &Client) -> String {
    format!("transcode:{}", client.who().login.url)
}
