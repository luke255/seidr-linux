use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::ask::{ClaimChange, DAY_MS, Gone, Held, Theirs, Wanted, judge};
use super::model::{
    AlbumFetch, Download, DownloadState, FetchError, PlaylistFetch, PlaylistInfo, ServerTrack, Source, SourceType,
    StoreError,
};
use super::planner::{Doomed, plan_files};
use super::trust::{FetchRecord, Listing, StrictReply, TrackGate, Trusted, Vanished};

/// Timestamps don't move when songs are re-tagged, so everything is fetched whole at least this often.
pub const FULL_RECHECK_MS: i64 = 24 * 60 * 60 * 1000;

/// By now a change made here shows on the server: Navidrome works a folder's songs out again only some seconds after it last
/// did.
const ARRIVED_MS: i64 = 60_000;

/// What the engine asks of the server, always as one account, whoever is in use by then. The login is looked up at each
/// call, as its password may have changed; once signed out, every call fails.
pub trait SyncServer: Sync {
    /// The strict client's own reply. It can't be a kept copy: see [`StrictReply`].
    type Reply<T: Send>: StrictReply<Of = T> + Send;

    /// Once a pass has fetched the lists, before it looks at what the person took out of them themselves: that may still be
    /// being worked out.
    fn before_judging(&self) -> impl Future<Output = ()> + Send {
        async {}
    }

    fn playlist_listing(&self) -> impl Future<Output = Result<Self::Reply<Vec<PlaylistInfo>>, FetchError>> + Send;
    fn playlist(&self, id: &str) -> impl Future<Output = Result<Self::Reply<PlaylistFetch>, FetchError>> + Send;
    fn album(&self, id: &str) -> impl Future<Output = Result<Self::Reply<AlbumFetch>, FetchError>> + Send;
    fn starred_songs(&self) -> impl Future<Output = Result<Self::Reply<Vec<ServerTrack>>, FetchError>> + Send;

    /// A built-in playlist, made of `allowed` alone for a kid. One that can't be worked out is an error, never empty.
    fn stock(
        &self,
        key: &str,
        allowed: Option<&HashSet<String>>,
    ) -> impl Future<Output = Result<Self::Reply<Vec<ServerTrack>>, FetchError>> + Send;

    /// The songs a kid may have, fetched for this pass. None if the login isn't a kid's. A list that can't be fetched
    /// whole is an error, and then the pass changes nothing.
    fn approved(&self) -> impl Future<Output = Result<Option<Self::Reply<HashSet<String>>>, FetchError>> + Send;
}

/// One server's files, whoever wants them. Each method is all or nothing.
pub trait PoolStore {
    fn pool(&self) -> &str;
    /// Claimed by **anyone** on this server, signed in or not, syncing or not: files outside it are deleted.
    fn claimed(&self) -> Result<HashSet<String>, StoreError>;
    fn downloads(&self) -> Result<Vec<Download>, StoreError>;
    /// Adds rows, or replaces the ones there.
    fn save_downloads(&self, rows: &[Download]) -> Result<(), StoreError>;
    /// Called before the files go: from here on the rows don't claim to have one, so a crash half-way can't leave a
    /// song marked as downloaded with no file. They keep their path.
    fn letting_go(&self, files: &[Doomed]) -> Result<(), StoreError>;
    /// Called once they've gone.
    fn forget(&self, files: &[Doomed]) -> Result<(), StoreError>;
    /// Failed downloads get another go.
    fn retry_failed(&self) -> Result<(), StoreError>;
}

/// And one account's sources and claims.
pub trait SyncStore: PoolStore {
    fn sources(&self) -> Result<Vec<Source>, StoreError>;
    fn claims(&self, source: &str) -> Result<HashSet<String>, StoreError>;
    /// Does nothing if the source was switched off meanwhile.
    fn set_cover(&self, source: &str, cover: &str) -> Result<(), StoreError>;
    /// Does nothing if the source was switched off meanwhile.
    fn apply(&self, change: &ClaimChange) -> Result<(), StoreError>;
    /// Does nothing if the source was switched off meanwhile.
    fn fetched(&self, records: &[FetchRecord]) -> Result<(), StoreError>;
    /// Takes away the source and its claims.
    fn drop_gone(&self, gone: &Gone) -> Result<(), StoreError>;
    /// The user switches Download on: added, or if it's there, to be fetched afresh. Force it in the next pass.
    fn switch_on(&self, source: &Source) -> Result<(), StoreError>;
    /// The user switches Download off. [`sweep`] sees to the files: at once in [`switch_off`], or once a pass is over.
    fn remove_source(&self, source: &str) -> Result<(), StoreError>;
    /// What's waiting for an answer (see `ask.rs`), and what's lately gone without one.
    fn held(&self) -> Result<Option<Held>, StoreError>;
    fn set_held(&self, held: Option<&Held>) -> Result<(), StoreError>;
    /// Songs passes took from them since then.
    fn lost_since(&self, since: i64) -> Result<HashSet<String>, StoreError>;
    /// Those from before `since` can be forgotten.
    fn note_lost(&self, songs: &BTreeSet<String>, now: i64, since: i64) -> Result<(), StoreError>;
    /// Songs the person took out of `source` on this computer.
    fn by_hand(&self, source: &str) -> Result<HashSet<String>, StoreError>;
    /// Those have now been let go of. So are any from `before` then: the list has been seen since, and still has them.
    fn by_hand_done(&self, source: &str, songs: &BTreeSet<String>, before: i64) -> Result<(), StoreError>;
}

/// Deletes from disk: the finished file and any part of one.
pub trait FileRemover {
    /// An error leaves the row, so the next pass tries again. A file that isn't there is no error.
    fn remove(&mut self, file: &Doomed) -> Result<(), String>;
}

/// The right to delete files. There's one per process, inside one lock that every account's engine and the downloader
/// share. It's borrowed for a whole pass, so claims and the deletions that follow from them never interleave: without the
/// lock there's nothing to pass to [`SyncEngine::sync`], [`sweep`] or [`switch_off`].
pub struct Files<R>(R);

impl<R: FileRemover> Files<R> {
    pub fn new(remover: R) -> Files<R> {
        Files(remover)
    }
}

/// What the engine needs to know about here and now.
pub trait Around: Sync {
    /// Songs playing from files here, on this computer or through it (Cast): never deleted.
    fn playing(&self) -> HashSet<String>;
    /// Epoch milliseconds.
    fn now(&self) -> i64;
    /// It's the guest's account, so there's nobody to ask (a kid's shows by its approved list).
    fn nobody_to_ask(&self) -> bool {
        false
    }
}

/// What a pass did. Sources are by id.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncReport {
    pub ok: Vec<String>,
    pub unchanged: Vec<String>,
    /// And why, in English, for the log.
    pub failed: BTreeMap<String, String>,
    pub gone: Vec<String>,
    pub queued: usize,
    pub redownload: usize,
    pub deleted: Vec<String>,
    /// Songs that would go, if it weren't most of what they have: it's to be asked.
    pub held: usize,
    /// Nobody wants them, but they're playing.
    pub deferred: Vec<String>,
    /// Nobody wants them, but they couldn't be deleted.
    pub stuck: BTreeMap<String, String>,
}

impl SyncReport {
    pub fn needs_downloads(&self) -> bool {
        self.queued > 0 || self.redownload > 0
    }
}

enum Outcome {
    Complete(Trusted),
    Unchanged,
    Gone(Vanished),
    Failed(String),
}

/// One account's sync. Claims are only ever taken away on the word of a whole, believed fetch; any error leaves a source's
/// claims, and so its files, exactly as they were. Files go only in the file pass, and only those nobody claims.
pub struct SyncEngine<V, S, A> {
    server: V,
    store: S,
    around: A,
    /// The approved list whose every consequence has been dealt with.
    gate_done: Option<HashSet<String>>,
}

impl<V: SyncServer, S: SyncStore + Sync, A: Around> SyncEngine<V, S, A> {
    pub fn new(server: V, store: S, around: A) -> Self {
        SyncEngine { server, store, around, gate_done: None }
    }

    /// One pass. Sources in `force` are fetched whole even if their timestamp hasn't moved. Dropping the future half-way is
    /// safe: what was fetched is fetched again next time.
    pub async fn sync<R: FileRemover + Send>(
        &mut self,
        files: &mut Files<R>,
        force: &HashSet<String>,
    ) -> Result<SyncReport, StoreError> {
        let (server, store) = (&self.server, &self.store);
        let mut sources = store.sources()?;
        sources.retain(|s| s.enabled);
        let mut report = SyncReport::default();

        let gate = match self.gate().await? {
            Ok(gate) => gate,
            Err(why) => {
                let why = format!("kids' lists unavailable: {why}");
                report.failed = sources.into_iter().map(|s| (s.id, why.clone())).collect();
                return Ok(report);
            }
        };
        // It may let in songs of playlists whose timestamps haven't moved.
        let new_gate = gate.as_ref().is_some_and(|g| self.gate_done.as_ref() != Some(g.allowed()));

        let listing = if sources.iter().any(|s| s.kind == SourceType::Playlist) {
            server.playlist_listing().await.map(Listing::new)
        } else {
            Err(FetchError::Failed("not asked for".into()))
        };

        // A list that's asked about is looked at again each time, though its own time hasn't moved: songs can leave the
        // server's library without that, and taken as unchanged it would withdraw the question.
        let held = store.held()?.map(|h| h.songs).unwrap_or_default();
        let asks = |source: &Source| -> Result<bool, StoreError> {
            Ok(!held.is_empty() && store.claims(&source.id)?.iter().any(|s| held.contains(s)))
        };

        let mut known: Vec<ServerTrack> = Vec::new();
        let mut records = Vec::new();
        let mut heard = Vec::new();
        for source in &sources {
            let outcome = match &source.kind {
                SourceType::Playlist => match &listing {
                    Ok(listing) => {
                        // Its picture follows the listing, whatever becomes of the rest.
                        let cover = listing.get(&source.server_id).and_then(|p| p.cover_art.as_deref());
                        if let Some(cover) = cover.filter(|c| source.cover_art.as_deref() != Some(*c)) {
                            store.set_cover(&source.id, cover)?;
                        }
                        let whole = new_gate || force.contains(&source.id) || asks(source)?;
                        self.playlist(source, listing, whole).await?
                    }
                    Err(e) => Outcome::Failed(format!("playlist listing failed: {e}")),
                },
                SourceType::Album => self.album(source).await,
                SourceType::Starred => self.starred(source).await?,
                SourceType::Stock => self.stock(source, gate.as_ref()).await?,
                SourceType::Unknown(kind) => Outcome::Failed(format!("unknown source type {kind}")),
            };
            match outcome {
                Outcome::Failed(why) => {
                    report.failed.insert(source.id.clone(), why);
                }
                Outcome::Unchanged => report.unchanged.push(source.id.clone()),
                outcome => heard.push((source, outcome)),
            }
        }

        if !heard.is_empty() {
            server.before_judging().await;
        }
        // Nothing's been taken away yet, and from here on nothing waits. So the lists are put to the claims only now: a
        // source switched off and on again while others were fetched has none left.
        let mut wanted = Vec::new();
        for (source, outcome) in heard {
            match outcome {
                Outcome::Gone(gone) => wanted.push(Wanted::Gone(gone)),
                Outcome::Complete(list) => {
                    let (change, tracks, record) = list.settle(&store.claims(&source.id)?, gate.as_ref());
                    wanted.push(Wanted::Change(change));
                    known.extend(tracks);
                    records.push(record);
                    report.ok.push(source.id.clone());
                }
                Outcome::Failed(_) | Outcome::Unchanged => {}
            }
        }
        let mut theirs = Theirs {
            claims: HashMap::new(),
            names: HashMap::new(),
            here: store.downloads()?.into_iter().filter(|d| d.path.is_some()).map(|d| d.track.id).collect(),
            by_hand: HashMap::new(),
            lately: store.lost_since(self.around.now() - DAY_MS)?,
            held: store.held()?,
            failed: report.failed.keys().cloned().collect(),
            nobody_to_ask: gate.is_some() || self.around.nobody_to_ask(),
            now: self.around.now(),
        };
        let asked: HashSet<String> = wanted.iter().map(|w| w.source().to_owned()).collect();
        for source in store.sources()? {
            let claims = store.claims(&source.id)?;
            if let Some(gate) = gate.as_ref().filter(|_| !asked.contains(&source.id)) {
                wanted.push(Wanted::Change(gate.strip(&source.id, &claims)));
            }
            theirs.by_hand.insert(source.id.clone(), store.by_hand(&source.id)?);
            theirs.names.insert(source.id.clone(), source.name);
            theirs.claims.insert(source.id, claims);
        }
        let verdict = judge(wanted, &theirs);
        if verdict.held != theirs.held {
            store.set_held(verdict.held.as_ref())?;
        }
        if !verdict.lost.is_empty() {
            // First: gone and not counted is worse than counted and still here.
            store.note_lost(&verdict.lost, theirs.now, theirs.now - DAY_MS)?;
        }
        for gone in &verdict.gone {
            store.drop_gone(gone)?;
            report.gone.push(gone.source().into());
        }
        for change in &verdict.changes {
            if !change.is_empty() {
                store.apply(change)?;
            }
            if theirs.by_hand.get(change.source()).is_some_and(|b| !b.is_empty()) {
                let seen = asked.contains(change.source());
                let before = if seen { theirs.now - ARRIVED_MS } else { i64::MIN };
                store.by_hand_done(change.source(), change.remove(), before)?;
            }
        }
        records.retain(|r| !verdict.waiting.contains(r.source()));
        if !verdict.waiting.is_empty() {
            report.held = verdict.held.as_ref().map_or(0, |h| h.songs.len());
        }

        // A whole pass is a good moment to give failed downloads another go.
        store.retry_failed()?;
        file_pass(files, store, &known, &self.around, &mut report)?;

        // Only now: a pass cut short before its downloads were queued must fetch these again, or they'd look up to date.
        store.fetched(&records)?;
        if report.failed.is_empty() && verdict.waiting.is_empty() {
            self.gate_done = gate.map(|g| g.allowed().clone());
        } else if new_gate {
            // Not even the one before: this one's losses are already gone, so going back to it means fetching again.
            self.gate_done = None;
        }
        Ok(report)
    }

    /// Deletes what nobody wants, asking the server nothing. Run when the song changes, so one taken away while it played
    /// goes once it's over.
    pub fn sweep<R: FileRemover>(&self, files: &mut Files<R>) -> Result<SyncReport, StoreError> {
        sweep(files, &self.store, &self.around)
    }

    async fn gate(&self) -> Result<Result<Option<TrackGate>, String>, StoreError> {
        let first = match self.server.approved().await {
            Ok(Some(first)) => first,
            Ok(None) => return Ok(Ok(None)),
            Err(e) => return Ok(Err(e.to_string())),
        };
        let mut claims = 0;
        for source in self.store.sources()? {
            claims += self.store.claims(&source.id)?.len();
        }
        let once = match TrackGate::new(first, claims) {
            Ok(gate) => return Ok(Ok(Some(gate))),
            Err(once) => once,
        };
        Ok(match self.server.approved().await {
            Ok(Some(second)) => match TrackGate::empty(once, second) {
                Some(gate) => Ok(Some(gate)),
                None => Err("the approved list came back empty".into()),
            },
            Ok(None) => Err("no longer a kid's login".into()),
            Err(e) => Err(e.to_string()),
        })
    }

    async fn playlist(&self, source: &Source, listing: &Listing, force: bool) -> Result<Outcome, StoreError> {
        let Some(info) = listing.get(&source.server_id) else {
            return Ok(match self.server.playlist(&source.server_id).await {
                Ok(_) => Outcome::Failed("playlist missing from listing but still loads".into()),
                Err(e) => match listing.gone(source, &e) {
                    Some(gone) => Outcome::Gone(gone),
                    None => Outcome::Failed(e.to_string()),
                },
            });
        };
        // A fetch in the future means the clock was wrong then: it says nothing about how old it is.
        let age = self.around.now().saturating_sub(source.last_full_fetch);
        let fresh = (0..=FULL_RECHECK_MS).contains(&age);
        if !force && fresh && info.changed.is_some() && info.changed == source.changed {
            return Ok(Outcome::Unchanged);
        }
        let reply = match self.server.playlist(&source.server_id).await {
            Ok(reply) => reply,
            Err(FetchError::NotFound) => return Ok(Outcome::Failed("playlist listed but not found".into())),
            Err(e) => return Ok(Outcome::Failed(e.to_string())),
        };
        let claims = self.store.claims(&source.id)?.len();
        Ok(believed(Trusted::playlist(source, info, reply, claims, self.around.now())))
    }

    async fn album(&self, source: &Source) -> Outcome {
        let first = match self.server.album(&source.server_id).await {
            Ok(reply) => return believed(Trusted::album(source, reply, self.around.now())),
            Err(FetchError::NotFound) => FetchError::NotFound,
            Err(e) => return Outcome::Failed(e.to_string()),
        };
        match self.server.album(&source.server_id).await {
            Ok(_) => Outcome::Failed("album not-found was not repeatable".into()),
            Err(second) => match Vanished::album(source, &first, &second) {
                Some(gone) => Outcome::Gone(gone),
                None => Outcome::Failed(second.to_string()),
            },
        }
    }

    async fn starred(&self, source: &Source) -> Result<Outcome, StoreError> {
        let first = match self.server.starred_songs().await {
            Ok(reply) => reply,
            Err(e) => return Ok(Outcome::Failed(e.to_string())),
        };
        let claims = self.store.claims(&source.id)?.len();
        let once = match Trusted::starred(source, first, claims, self.around.now()) {
            Ok(list) => return Ok(Outcome::Complete(list)),
            Err(once) => once,
        };
        Ok(match self.server.starred_songs().await {
            Ok(second) => believed(Trusted::starred_empty(source, once, second, self.around.now())),
            Err(e) => Outcome::Failed(e.to_string()),
        })
    }

    async fn stock(&self, source: &Source, gate: Option<&TrackGate>) -> Result<Outcome, StoreError> {
        let reply = match self.server.stock(&source.server_id, gate.map(TrackGate::allowed)).await {
            Ok(reply) => reply,
            Err(e) => return Ok(Outcome::Failed(e.to_string())),
        };
        let claims = self.store.claims(&source.id)?.len();
        Ok(Trusted::stock(source, reply, claims, self.around.now()).map_or(Outcome::Unchanged, Outcome::Complete))
    }
}

fn believed(list: Result<Trusted, String>) -> Outcome {
    list.map_or_else(Outcome::Failed, Outcome::Complete)
}

/// Deletes what nobody on this server wants, for whoever: it only looks at everyone's claims.
pub fn sweep<R: FileRemover>(
    files: &mut Files<R>,
    store: &impl PoolStore,
    around: &impl Around,
) -> Result<SyncReport, StoreError> {
    let mut report = SyncReport::default();
    file_pass(files, store, &[], around, &mut report)?;
    Ok(report)
}

/// The Download switch, off, with the files free at once: the source and its claims go, and then the files nobody else wants. No network.
pub fn switch_off<R: FileRemover>(
    files: &mut Files<R>,
    store: &impl SyncStore,
    source: &str,
    around: &impl Around,
) -> Result<SyncReport, StoreError> {
    store.remove_source(source)?;
    sweep(files, store, around)
}

/// The only place a downloaded song is deleted. It never waits for anything, so it can't be cut short by a cancelled pass.
fn file_pass<R: FileRemover>(
    files: &mut Files<R>,
    store: &impl PoolStore,
    known: &[ServerTrack],
    around: &impl Around,
    report: &mut SyncReport,
) -> Result<(), StoreError> {
    let rows = store.downloads()?;
    let claimed = store.claimed()?;
    let plan = plan_files(store.pool(), &claimed, &rows, known, &around.playing());

    if !plan.delete.is_empty() {
        store.letting_go(&plan.delete)?;
        let mut deleted = Vec::new();
        for file in plan.delete {
            match files.0.remove(&file) {
                Ok(()) => deleted.push(file),
                Err(why) => {
                    report.stuck.insert(file.track().into(), why);
                }
            }
        }
        store.forget(&deleted)?;
        report.deleted = deleted.iter().map(|f| f.track().into()).collect();
    }

    let now = around.now();
    let row: HashMap<&str, &Download> = rows.iter().map(|r| (r.track.id.as_str(), r)).collect();
    let mut save: Vec<Download> = plan.queue.iter().map(|t| Download::queued(t, now)).collect();
    // The old file stays, and plays, until the new one takes its place: a re-tag mustn't leave a song streaming, or
    // unplayable offline, until the next download.
    save.extend(plan.redownload.iter().map(|t| {
        let path = row.get(t.id.as_str()).and_then(|r| r.path.clone());
        Download { path, ..Download::queued(t, now) }
    }));
    // Kept files take the server's latest details: Navidrome's cover ids change whenever the album does.
    let latest: HashMap<&str, &ServerTrack> = known.iter().map(|t| (t.id.as_str(), t)).collect();
    let again: HashSet<&str> = plan.redownload.iter().map(|t| t.id.as_str()).collect();
    // Only claimed ones: a row that has just gone must stay gone.
    let kept = |r: &&Download| claimed.contains(&r.track.id) && !again.contains(r.track.id.as_str());
    for r in rows.iter().filter(|r| r.state == DownloadState::Done).filter(kept) {
        if let Some(t) = latest.get(r.track.id.as_str()) {
            // Its own size and suffix, which are the file's.
            let track = ServerTrack { size: r.track.size, suffix: r.track.suffix.clone(), ..(*t).clone() };
            if track != r.track {
                save.push(Download { track, ..r.clone() });
            }
        }
    }
    if !save.is_empty() {
        store.save_downloads(&save)?;
    }
    report.queued = plan.queue.len();
    report.redownload = plan.redownload.len();
    report.deferred = plan.deferred;
    Ok(())
}
