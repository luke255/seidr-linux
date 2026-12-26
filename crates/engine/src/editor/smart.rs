//! Smart playlists' rules, through Navidrome's own API. A save checks that they're still what was opened, and whatever
//! they were goes into the history first, so an edit can always be taken back.

use std::collections::HashSet;
use std::sync::Arc;

use seidr_core::server::Error;
use seidr_core::server::native::Playlist;
use seidr_core::smart::Object;
use serde_json::Value;

use super::{Client, Deleted, Editor, Place};
use crate::history::rules_of;
use crate::sync_store::Version;

/// A smart playlist's, as the server has them, with its own name.
#[derive(Clone, Debug, PartialEq)]
pub struct Rules {
    pub name: String,
    pub rules: Object,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Saved {
    /// As the server has them now, for Undo.
    Done(Rules),
    /// Somebody changed them since: theirs. Nothing was written.
    Conflict(Rules),
}

/// Navidrome has no rules for it: it isn't smart, or not any more.
const NO_RULES: Error = Error::NativeRefused(400);

impl Editor {
    /// The playlist's rules now. [`Error::NativeRefused`] if it isn't smart.
    pub async fn rules(&self, playlist: &str) -> Result<Rules, Error> {
        let client = self.grown_up()?;
        self.rules_now(&client, playlist).await
    }

    /// Only if the rules are still what was `seen`. `name`: its own, if that's to change too.
    pub async fn save_rules(
        self: &Arc<Self>,
        playlist: &str,
        seen: Object,
        rules: Object,
        name: Option<String>,
    ) -> Result<Saved, Error> {
        self.write_rules(playlist, Some(seen), rules, name).await
    }

    /// Puts an earlier version's back, whatever they are now, with the name it had (docs/DECISIONS.md #19).
    pub async fn restore_rules(self: &Arc<Self>, playlist: &str, v: &Version) -> Result<Saved, Error> {
        let rules = rules_of(v).ok_or(NO_RULES)?;
        let name = self.p.library.folders().borrow().former(playlist, &v.name);
        self.write_rules(playlist, None, rules, Some(name)).await
    }

    async fn write_rules(
        self: &Arc<Self>,
        playlist: &str,
        seen: Option<Object>,
        rules: Object,
        name: Option<String>,
    ) -> Result<Saved, Error> {
        let (client, id) = (self.grown_up()?, playlist.to_owned());
        self.see_through(async move |me| {
            let turn = me.turn(&client);
            let _one = turn.lock().await;
            me.send_waiting(&client, Some((&id, None))).await?;
            let now = me.rules_now(&client, &id).await?;
            let name = name.filter(|n| *n != now.name);
            if now.rules == rules && name.is_none() {
                // A try before this one got there after all.
                return Ok(Saved::Done(now));
            }
            if seen.is_some_and(|seen| seen != now.rules && now.rules != rules) {
                return Ok(Saved::Conflict(now));
            }
            let renamed = name.is_some();
            let saved = me.put_rules(&client, &id, rules, name).await;
            if renamed {
                me.ring(&client).await;
            }
            me.afterwards(&client, [id].into());
            saved.map(Saved::Done)
        })
        .await
    }

    /// A new one with these, for nobody else to see. Its id.
    pub async fn create_smart(self: &Arc<Self>, name: &str, rules: Object) -> Result<String, Error> {
        let (client, name) = (self.grown_up()?, name.trim().to_owned());
        self.see_through(async move |me| {
            let id = me.make_smart(&client, &name, rules, "", false).await?;
            me.came(&client, &id);
            Ok(id)
        })
        .await
    }

    /// Makes a deleted playlist again from its last version, called `name`. Its earlier ones go with it.
    pub async fn bring_back(self: &Arc<Self>, v: &Version, name: String) -> Result<String, Error> {
        let rules = v.rules.is_some().then(|| rules_of(v).ok_or(NO_RULES)).transpose()?;
        let (id, songs) = (v.playlist.clone(), v.songs.clone());
        self.undelete(Deleted { id, name, songs, shared: false, rules, place: Place::default() }).await
    }

    /// Whoever's in use, if they're a grown-up of this computer's.
    pub(super) fn grown_up(&self) -> Result<Arc<Client>, Error> {
        self.client().and_then(|c| if c.who().login.is_limited() { Err(Error::ReadOnly) } else { Ok(c) })
    }

    pub(super) async fn rules_now(&self, client: &Client, playlist: &str) -> Result<Rules, Error> {
        let p = client.native()?.playlist(playlist).await?;
        self.note_rules(client, &p);
        let name = self.p.library.folders().borrow().short_of(playlist, &p.name);
        Ok(Rules { name, rules: p.rules.ok_or(NO_RULES)? })
    }

    pub(super) fn note_rules(&self, client: &Client, p: &Playlist) {
        if let Some(rules) = p.rules.as_ref().filter(|_| crate::history::is_own(client.who(), p)) {
            self.p.history.seen_rules(client.who(), &p.id, &p.name, rules);
        }
    }

    /// Writes them, and gives what the server made of that. Hold their turn.
    pub(super) async fn put_rules(
        &self,
        client: &Client,
        playlist: &str,
        rules: Object,
        name: Option<String>,
    ) -> Result<Rules, Error> {
        let mut fields = Object::new();
        fields.insert("rules".into(), Value::Object(rules));
        if let Some(name) = name {
            let tree = self.p.library.folders().borrow().clone();
            fields.insert("name".into(), (tree.prefix_in(tree.parent(playlist)) + name.trim()).into());
        }
        let before = self.songs_followed(client, playlist).await;
        let sent = client.native()?.update_playlist(playlist, fields).await;
        // Navidrome works its songs out afresh the first time it's fetched after that. What they were and what they are now is
        // this change's doing; anything else that goes, a sync asks about.
        if let Some(before) = before
            && sent.as_ref().map_or_else(Error::maybe_done, |()| true)
            && let Some(after) = self.songs_followed(client, playlist).await
        {
            let after: HashSet<_> = after.into_iter().collect();
            let taken: Vec<_> = before.into_iter().filter(|s| !after.contains(s)).collect();
            self.took_out(client, playlist, &taken);
        }
        sent?;
        match self.rules_now(client, playlist).await {
            Err(NO_RULES) => Err(Error::Incomplete("the rules didn't stick")),
            now => now,
        }
    }

    pub(super) async fn make_smart(
        &self,
        client: &Client,
        name: &str,
        rules: Object,
        comment: &str,
        shared: bool,
    ) -> Result<String, Error> {
        let native = client.native()?;
        let fields: [(&str, Value); 4] =
            [("name", name.into()), ("comment", comment.into()), ("public", shared.into()), ("rules", rules.into())];
        let id = native.create_playlist(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()).await?;
        match native.playlist(&id).await {
            Ok(p) if p.rules.is_none() => {
                // Something else than was asked for.
                if let Err(e) = native.delete_playlist(&id).await {
                    log::warn!("a playlist made without its rules is still there: {e}");
                }
                return Err(Error::Incomplete("made without rules"));
            }
            Ok(p) => self.note_rules(client, &p),
            Err(e) => log::warn!("a new smart playlist can't be looked at: {e}"),
        }
        Ok(id)
    }
}
