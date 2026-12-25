//! Asking the server whether it's there, when there's reason to wonder. Ordinary requests say the rest.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;

use crate::bus::{Bus, SyncAsk};
use crate::engine::Pace;
use crate::http::Http;
use crate::server::Clients;
use crate::session::InUse;
use crate::status::ServerStatus;

/// Networks change in bursts: Wi-Fi going, a VPN following.
const SETTLE: Duration = Duration::from_millis(1500);
const AGAIN: Duration = Duration::from_secs(30);

pub(crate) struct Reach {
    pub clients: Arc<Clients>,
    pub status: Arc<ServerStatus>,
    pub http: Arc<Http>,
    pub bus: Arc<Bus>,
    pub pace: Pace,
    pub in_use: watch::Receiver<InUse>,
    pub wakes: watch::Receiver<u32>,
    pub networks: watch::Receiver<u32>,
}

impl Reach {
    /// Everything that comes while one ping is going is answered by the next, so ten asks make one more.
    pub async fn run(mut self) {
        self.status.set_wait(self.pace.of(AGAIN));
        let mut status = self.status.watch();
        let mut doubts = self.status.doubts();
        let mut returns = self.status.now().returns;
        let mut look = true;
        loop {
            // Whatever's been asked since the last ping began, this one answers.
            look |= doubts.has_changed().unwrap_or(false) || self.in_use.has_changed().unwrap_or(false);
            doubts.borrow_and_update();
            self.in_use.borrow_and_update();
            let now = *status.borrow_and_update();
            if now.returns != returns {
                returns = now.returns;
                self.bus.sync(SyncAsk::All);
            }
            let client = self.clients.now().ok();
            if let Some(client) = client.filter(|_| look && now.network) {
                let ping = async {
                    match client.strict.ping().await {
                        Ok(_) => log::debug!("the server's there"),
                        Err(e) => log::info!("no answer to a ping: {e}"),
                    }
                };
                look = tokio::select! {
                    () = ping => false,
                    // A dead connection could hold it for a minute, so these start it over.
                    _ = self.in_use.changed() => true,
                    _ = self.wakes.changed() => true,
                    _ = self.networks.changed() => { self.settle().await; true }
                };
                continue;
            }
            look = false;
            let trying = now.network && !now.reachable && self.in_use.borrow().now().is_some();
            let owes = self.status.owes();
            tokio::select! {
                gone = self.in_use.changed() => {
                    if gone.is_err() { return }
                    look = true;
                }
                _ = doubts.changed() => look = true,
                _ = self.wakes.changed() => look = true,
                _ = self.networks.changed() => { self.settle().await; look = true }
                _ = status.changed() => {}
                () = tokio::time::sleep(self.pace.of(AGAIN)), if trying => look = true,
                () = tokio::time::sleep(owes.unwrap_or_default()), if owes.is_some() => self.status.pay(),
            }
        }
    }

    async fn settle(&mut self) {
        while let Ok(Ok(())) = tokio::time::timeout(self.pace.of(SETTLE), self.networks.changed()).await {}
        self.http.renew();
    }
}
