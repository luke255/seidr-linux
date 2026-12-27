//! Playlist folders ([`seidr_core::folders`]): making, moving, renaming and deleting them, and moving playlists between them.
//!
//! Each needs the server, works from a listing fetched there and then, and is seen through whatever page is left. **A move
//! adds before it takes away, and names come last**, so one that's cut short leaves a playlist in both places or oddly
//! named, never lost. The names are written down like any rename, so those still to go wait for the server.

use std::collections::BTreeSet;
use std::sync::{Arc, Weak};
use std::time::Duration;

use seidr_core::folders::{self, Tree, mark};
use seidr_core::names::is_hidden;
use seidr_core::server::model::Playlist;
use seidr_core::server::{Error, PlaylistChange, native};
use seidr_core::smart::Object;
use seidr_core::sync::edits::Edit;

use super::taken::Before;
use super::{Change, Client, Editor, Outcome, stops_all, write_down};
use crate::bus::{Edited, Heard};
use crate::session::Who;
use crate::task::Task;

/// Navidrome works a smart playlist's songs out again 5 s after it last did at the soonest, unless its admin changed that.
pub(super) const SETTLE: Duration = Duration::from_secs(6);

/// Where a playlist was: the folders that went along with it, innermost first, and the one that stayed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Place {
    gone: Vec<Gone>,
    folder: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Gone {
    name: String,
    shared: bool,
    combined: bool,
}

impl Place {
    pub(super) fn of(tree: &Tree, playlist: &str) -> Place {
        let gone = tree.emptied(playlist, tree.parent(playlist), None);
        let folder = tree.parent(gone.last().map_or(playlist, String::as_str)).map(str::to_owned);
        let was = |f: &String| Gone {
            name: tree.short(f),
            shared: tree.get(f).is_some_and(|p| p.public),
            combined: !tree.is_plain(f),
        };
        Place { gone: gone.iter().map(was).collect(), folder }
    }
}

/// What's in these changed, and the wait until the folders they're in are looked at.
#[derive(Default)]
pub(super) struct Unsettled {
    of: Option<Who>,
    ids: BTreeSet<String>,
    wait: Option<Task<()>>,
}

impl Editor {
    /// Puts `ids`, playlists or folders, in `folder`, or at the top.
    pub async fn move_to(self: &Arc<Self>, ids: Vec<String>, folder: Option<String>) -> Outcome {
        let touched = ids.iter().chain(&folder).cloned().collect();
        self.fold(touched, async move |me, client| {
            for id in &ids {
                me.place(&client, id, folder.as_deref()).await?;
            }
            Ok(())
        })
        .await
    }

    /// A new folder of `ids`, itself in `folder`. `combined`: it plays as one. Its id.
    pub async fn create_folder(
        self: &Arc<Self>,
        name: &str,
        ids: Vec<String>,
        combined: bool,
        folder: Option<String>,
    ) -> Result<String, Error> {
        let name = name.trim().to_owned();
        let touched = ids.iter().cloned().collect();
        self.fold_for(touched, async move |me, client| {
            me.make_folder(&client, &name, &ids, combined, folder.as_deref(), false).await
        })
        .await
    }

    /// Whether it plays as one, with its songs on its page, or only keeps its playlists together.
    pub async fn combine(self: &Arc<Self>, folder: &str, on: bool) -> Outcome {
        let id = folder.to_owned();
        self.fold([id.clone()].into(), async move |_, client| {
            let comment = PlaylistChange { comment: Some(mark(on).into()), ..PlaylistChange::default() };
            client.strict.update_playlist(&id, &comment).await
        })
        .await
    }

    /// What's in it moves up to where it was.
    pub async fn delete_folder(self: &Arc<Self>, folder: &str) -> Outcome {
        let id = folder.to_owned();
        let above = self.p.library.folders().borrow().parent(folder).map(str::to_owned);
        self.fold([id.clone()].into_iter().chain(above).collect(), async move |me, client| {
            let tree = me.tree(&client).await?;
            if !tree.is_folder(&id) {
                return Err(Error::Incomplete("no such folder"));
            }
            let (above, inside) = (tree.parent(&id), tree.children(&id));
            if inside.is_empty() {
                me.take(&client, &tree, &id, None, tree.holders(&id)).await?;
            } else if let Some(above) = above {
                me.change(&client, above, |rules| folders::replace(rules, Some(&id), inside)).await?;
            }
            me.folder_off_the_server(&client, &id).await?;
            let prefix = tree.prefix_in(above);
            let names = inside.iter().flat_map(|p| tree.renames(p, &(prefix.clone() + &tree.short(p)))).collect();
            me.name(&client, names).await
        })
        .await
    }

    pub(super) async fn rename_folder(self: &Arc<Self>, folder: &str, name: &str) -> Outcome {
        let (id, name) = (folder.to_owned(), name.to_owned());
        self.fold([id.clone()].into(), async move |me, client| {
            let tree = me.tree(&client).await?;
            me.name(&client, tree.renames(&id, &(tree.prefix_in(tree.parent(&id)) + &name))).await
        })
        .await
    }

    pub(super) async fn share_folder(self: &Arc<Self>, folder: &str, on: bool) -> Outcome {
        let id = folder.to_owned();
        self.fold([id.clone()].into(), async move |me, client| {
            let tree = me.tree(&client).await?;
            share(&client, &tree, &id, on).await
        })
        .await
    }

    /// `playlist` has just been deleted, and leaves its folder's rules too. `before`: the folders as they were. Whether that
    /// leaves one with nothing goes by the server now, as another device may just have added to it.
    pub(super) async fn leave_folders(self: &Arc<Self>, client: &Arc<Client>, before: &Tree, playlist: &str) {
        let holders = before.holders(playlist);
        if holders.is_empty() {
            return;
        }
        let left = async {
            let tree = self.tree(client).await?;
            let holders = holders.into_iter().filter(|f| tree.is_folder(f)).collect();
            self.take(client, &tree, playlist, None, holders).await
        };
        if let Err(e) = left.await {
            log::warn!("a deleted playlist is still in its folder's rules: {e}");
        }
        self.settle(client.who(), before.ancestors(playlist));
    }

    /// A deleted playlist made again as `playlist` goes back where it was.
    pub(super) async fn put_back(self: &Arc<Self>, client: &Arc<Client>, playlist: &str, place: Place) {
        if place == Place::default() {
            return;
        }
        let _one = self.turn(client).await;
        let back = async {
            let mut last = playlist.to_owned();
            for f in place.gone {
                last = self.make_folder(client, &f.name, &[last], f.combined, None, f.shared).await?;
            }
            match &place.folder {
                Some(folder) => self.place(client, &last, Some(folder)).await,
                None => Ok(()),
            }
        };
        if let Err(e) = back.await {
            log::warn!("a playlist made again isn't back in its folder: {e}");
        }
        self.done_folding(client, [playlist.to_owned()].into()).await;
    }

    // -- how

    async fn fold<F: Future<Output = Result<(), Error>> + Send + 'static>(
        self: &Arc<Self>,
        touched: BTreeSet<String>,
        work: impl FnOnce(Arc<Self>, Arc<Client>) -> F + Send + 'static,
    ) -> Outcome {
        self.fold_for(touched, work).await.map_or_else(Outcome::Failed, |()| Outcome::Applied)
    }

    /// One at a time, after whatever waits. Then every list and open page sees it, however it went.
    async fn fold_for<T: Send + 'static, F: Future<Output = Result<T, Error>> + Send + 'static>(
        self: &Arc<Self>,
        touched: BTreeSet<String>,
        work: impl FnOnce(Arc<Self>, Arc<Client>) -> F + Send + 'static,
    ) -> Result<T, Error> {
        let client = self.grown_up()?;
        self.see_through(async move |me| {
            let _one = me.turn(&client).await;
            // A rename still to come would undo the path in a name.
            if let Err(e) = me.send_waiting(&client, None).await
                && stops_all(&e)
            {
                return Err(e);
            }
            let done = work(me.clone(), client.clone()).await;
            me.done_folding(&client, touched).await;
            done
        })
        .await
    }

    async fn done_folding(self: &Arc<Self>, client: &Arc<Client>, touched: BTreeSet<String>) {
        if let Err(e) = self.p.library.list_natively(client).await {
            log::info!("folders not fetched after an edit: {e}");
        }
        self.ring(client).await;
        // Waited for: the next name to be given starts with the folders' as they are here.
        if self.p.clients.who_now().as_ref() == Some(client.who())
            && let Err(e) = self.p.library.refresh_playlists().await
        {
            log::info!("listing not fetched after an edit: {e}");
        }
        self.announce(client, &touched);
        self.settle(client.who(), touched);
    }

    /// The folders as the server has them now.
    async fn tree(&self, client: &Client) -> Result<Tree, Error> {
        let all = self.p.library.list_natively(client).await?;
        self.takes.listed(client, all.iter().map(|p| (p.id.clone(), p.rules.clone())).collect());
        let shown: Vec<_> = all.iter().filter(|p| !is_hidden(&p.name)).map(plain).collect();
        Ok(Tree::new(&shown, &folders::listed(&all)))
    }

    async fn folder_off_the_server(&self, client: &Arc<Client>, folder: &str) -> Result<(), Error> {
        let rules = self.takes.rules_of(client, folder);
        self.off_the_server(client, folder, Change::Deleted { rules, songs: None }).await
    }

    /// Makes one change to a folder's rules, as they are now.
    async fn change(
        &self,
        client: &Arc<Client>,
        folder: &str,
        edit: impl FnOnce(&Object) -> Object,
    ) -> Result<(), Error> {
        let now = self.rules_now(client, folder).await?.rules;
        let next = edit(&now);
        if next != now {
            self.put_rules(client, folder, (now, Before::default()), next, None).await?;
        }
        Ok(())
    }

    async fn make_folder(
        &self,
        client: &Arc<Client>,
        name: &str,
        ids: &[String],
        combined: bool,
        folder: Option<&str>,
        shared: bool,
    ) -> Result<String, Error> {
        let id = self.make_smart(client, name, folders::rules_of(ids), mark(combined), shared).await?;
        self.came(client, &id);
        // In its place first, so that one of `ids` leaving `folder` doesn't empty it.
        if let Some(folder) = folder {
            self.change(client, folder, |rules| folders::add(rules, &id)).await?;
        }
        for one in ids {
            self.place(client, one, Some(&id)).await?;
        }
        if folder.is_some() {
            self.place(client, &id, folder).await?;
        }
        Ok(id)
    }

    async fn place(&self, client: &Arc<Client>, id: &str, folder: Option<&str>) -> Result<(), Error> {
        let tree = self.tree(client).await?;
        if tree.get(id).is_none() {
            return Err(Error::Incomplete("the playlist's gone"));
        }
        if let Some(folder) = folder {
            if !tree.can_move(id, folder) {
                return Err(Error::Incomplete("it can't go in there"));
            }
            self.change(client, folder, |rules| folders::add(rules, id)).await?;
        }
        self.take(client, &tree, id, folder, tree.holders(id)).await?;
        // What a shared folder holds is shared.
        let shared = match folder.and_then(|f| tree.get(f)) {
            Some(f) if f.public => share(client, &tree, id, true).await,
            _ => Ok(()),
        };
        self.name(client, tree.renames(id, &(tree.prefix_in(folder) + &tree.short(id)))).await?;
        shared
    }

    /// Takes `id` out of every one of `holders` but `to`, and deletes any that leaves with nothing.
    async fn take(
        &self,
        client: &Arc<Client>,
        tree: &Tree,
        id: &str,
        to: Option<&str>,
        holders: Vec<String>,
    ) -> Result<(), Error> {
        for holder in holders.iter().filter(|h| Some(h.as_str()) != to) {
            let gone = tree.emptied(id, Some(holder), to);
            let left = if gone.is_empty() { Some(holder.as_str()) } else { gone.last().and_then(|f| tree.parent(f)) };
            if let Some(left) = left {
                let out = gone.last().map_or(id, String::as_str);
                self.change(client, left, |rules| folders::remove(rules, out)).await?;
            }
            // The outermost first: the server won't have one that's empty.
            for folder in gone.iter().rev() {
                self.folder_off_the_server(client, folder).await?;
            }
        }
        Ok(())
    }

    /// Writes all the names down, and sends them. Those the server's out of reach for wait.
    async fn name(&self, client: &Arc<Client>, names: Vec<(String, String)>) -> Result<(), Error> {
        let Some(store) = self.edits(client) else { return Err(Error::ReadOnly) };
        let mut written = vec![];
        for (id, name) in names {
            let ids = write_down(&store, &id, &[Edit::Rename { name }])?;
            written.push((id, ids));
        }
        let mut done = Ok(());
        for (id, ids) in written {
            if let (Outcome::Failed(e), _) = self.send_written(client, &id, &ids).await {
                log::warn!("one in a folder isn't renamed: {e}");
                done = Err(e);
            }
        }
        done
    }

    /// The folders over `ids` are fetched once the server can have worked them out again: open pages load again, and
    /// downloads follow. From the last change of a burst.
    pub(super) fn settle(self: &Arc<Self>, who: &Who, ids: impl IntoIterator<Item = String>) {
        let mut waiting = crate::lock(&self.unsettled);
        if waiting.of.as_ref() != Some(who) {
            *waiting = Unsettled { of: Some(who.clone()), ..Unsettled::default() };
        }
        waiting.ids.extend(ids);
        let (me, wait) = (Arc::downgrade(self), self.p.pace.of(SETTLE));
        waiting.wait = Some(self.p.work.spawn(async move {
            tokio::time::sleep(wait).await;
            if let Some(me) = me.upgrade() {
                me.settled().await;
            }
        }));
    }

    async fn settled(&self) {
        let (of, due) = {
            let mut waiting = crate::lock(&self.unsettled);
            (waiting.of.clone(), std::mem::take(&mut waiting.ids))
        };
        let here = || of.is_some() && self.p.clients.who_now() == of;
        let tree = self.p.library.folders().borrow().clone();
        let over = due.iter().flat_map(|id| std::iter::once(id.clone()).chain(tree.ancestors(id)));
        let stale: BTreeSet<String> = over.filter(|id| tree.is_folder(id)).collect();
        if stale.is_empty() || !here() {
            return;
        }
        // Fetching the outermost has the server work out every one inside it first.
        for folder in stale.iter().filter(|f| tree.parent(f).is_none()) {
            if let Err(e) = self.p.library.playlist(folder).await {
                log::info!("a folder not fetched: {e}");
            }
        }
        if here() {
            stale.iter().for_each(|f| self.p.bus.edited(f));
            if let Err(e) = self.p.library.refresh_playlists().await {
                log::info!("listing not fetched after a folder: {e}");
            }
        }
    }
}

/// Whatever changes a playlist in a folder, here or elsewhere, the folder changes with it.
pub(super) async fn follow(editor: Weak<Editor>, mut edits: Heard<Edited>) {
    while let Some(edit) = edits.next().await {
        let Some(me) = editor.upgrade() else { return };
        let tree = me.p.library.folders().borrow().clone();
        let changed = match edit {
            Edited::One(id) if !tree.is_folder(&id) && tree.parent(&id).is_some() => vec![id],
            Edited::One(_) => continue,
            Edited::Any => tree.folders().to_vec(),
        };
        if let Some(who) = me.p.clients.who_now().filter(|w| w.id().is_some() && !changed.is_empty()) {
            me.settle(&who, changed);
        }
    }
}

/// It and everything in it, or no longer. All that will, if one won't.
async fn share(client: &Client, tree: &Tree, id: &str, on: bool) -> Result<(), Error> {
    let mut done = Ok(());
    for one in std::iter::once(id.to_owned()).chain(tree.descendants(id)) {
        if tree.get(&one).is_none_or(|p| p.public == on) {
            continue;
        }
        let public = PlaylistChange { public: Some(on), ..PlaylistChange::default() };
        if let Err(e) = client.strict.update_playlist(&one, &public).await {
            log::warn!("one in a folder isn't shared, or still is: {e}");
            done = Err(e);
        }
    }
    done
}

fn plain(p: &native::Playlist) -> Playlist {
    Playlist {
        id: p.id.clone(),
        name: p.name.clone(),
        owner: p.owner.clone(),
        comment: p.comment.clone(),
        public: p.public,
        readonly: p.rules.is_some(),
        ..Playlist::default()
    }
}
