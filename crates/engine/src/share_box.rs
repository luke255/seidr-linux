//! This device's list on the server: the one thing it writes to about a queue. Made when it's needed, and gone afterwards.
//! Android's `ShareBox.kt`. Its name is `core::names::QUEUE`, so it's hidden everywhere.

use std::sync::{Arc, Mutex};

use seidr_core::names;
use seidr_core::server::{Error, PlaylistChange};

use crate::lock;
use crate::server::Client;

pub(crate) struct ShareBox {
    client: Arc<Client>,
    /// Others may read it. Not one that's only for this person's own devices.
    public: bool,
    id: Mutex<Option<String>>,
    /// One write at a time. True: it's over, and nothing's written any more.
    turn: tokio::sync::Mutex<bool>,
}

impl ShareBox {
    /// `id`: it's there already.
    pub fn new(client: Arc<Client>, public: bool, id: Option<String>) -> ShareBox {
        ShareBox { client, public, id: Mutex::new(id), turn: tokio::sync::Mutex::default() }
    }

    pub fn id(&self) -> Option<String> {
        lock(&self.id).clone()
    }

    /// `news`: worth telling everyone, not just a sign of life.
    pub async fn put(&self, comment: &str, news: bool) -> Result<(), Error> {
        let over = self.turn.lock().await;
        if *over { Ok(()) } else { self.write(comment, news).await }
    }

    /// The last it'll say: the list stays, and one that was on its way doesn't take this one's place.
    pub async fn finish(&self, comment: &str) -> Result<(), Error> {
        let mut over = self.turn.lock().await;
        *over = true;
        self.write(comment, true).await
    }

    async fn write(&self, comment: &str, news: bool) -> Result<(), Error> {
        let api = &self.client.strict;
        let mut again = true;
        loop {
            let id = match self.id() {
                Some(id) => id,
                None => {
                    let made = api
                        .create_playlist(names::QUEUE, &[])
                        .await?
                        .ok_or(Error::Incomplete("the list that was made"))?;
                    lock(&self.id).insert(made.id).clone()
                }
            };
            let change =
                PlaylistChange { public: Some(self.public), comment: Some(comment.to_owned()), ..Default::default() };
            match api.update_playlist(&id, &change).await {
                Ok(()) => {
                    if news {
                        api.ring(&id).await;
                    }
                    return Ok(());
                }
                // Someone deleted it.
                Err(e) if e.not_found() && again => {
                    again = false;
                    *lock(&self.id) = None;
                }
                Err(e) => return Err(e),
            }
        }
    }

    pub async fn close(&self) {
        let mut over = self.turn.lock().await;
        *over = true;
        let Some(id) = lock(&self.id).take() else { return };
        let api = &self.client.strict;
        // One that's deleted can't be rung, so it's blanked first: that reads the same as gone.
        let blank = PlaylistChange { comment: Some(String::new()), ..Default::default() };
        if api.update_playlist(&id, &blank).await.is_ok() {
            api.ring(&id).await;
        }
        if let Err(e) = api.delete_playlist(&id).await {
            log::info!("couldn't clear up after a queue: {e}");
        }
    }
}
