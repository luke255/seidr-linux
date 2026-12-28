//! What's written in a `Seidr: Queue` list's comment: a prefix, then Base64 of gzip of JSON. Always whole, so a reader may
//! miss any number of them and still be right.

use std::collections::BTreeMap;
use std::io::{Read, Write};

use base64::Engine;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use flate2::Compression;
use flate2::bufread::GzDecoder;
use flate2::write::GzEncoder;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::connect::json::{self, is_default};
use crate::connect::message::{ENDED, IDLE, Peer, QueueEntry};
use crate::connect::text::{trim, user_key};

/// The one version there is, of either note.
pub const VERSION: i32 = 1;
const SHARED: &str = "seidr1:";
/// Tells an own queue's note from a shared one's, in a list of the same name.
const OWN: &str = "seidr-own1:";
/// Unpacked. Anyone on the server can write one of these.
const MAX_SHARED: usize = 2_000_000;
const MAX_OWN: usize = 4_000_000;

/// What a guest wants done to the queue. Full control, except a kid's: `Add`, and `Remove` of their own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all_fields = "camelCase")]
pub enum ShareOp {
    /// Plays something else: at most [`super::rules::MAX_SET`] songs, from the one to start with.
    #[serde(rename = "set")]
    Set {
        entries: Vec<QueueEntry>,
        #[serde(default, skip_serializing_if = "is_default")]
        position_ms: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shuffle: Option<bool>,
    },
    /// After the entry `after`; None: at the very start.
    #[serde(rename = "add")]
    Add {
        #[serde(deserialize_with = "json::given")]
        after: Option<String>,
        entries: Vec<QueueEntry>,
    },
    #[serde(rename = "move")]
    Move {
        keys: Vec<String>,
        #[serde(deserialize_with = "json::given")]
        after: Option<String>,
    },
    #[serde(rename = "rm")]
    Remove { keys: Vec<String> },
    /// To a song in the queue; None: within the current one.
    #[serde(rename = "go")]
    Go {
        #[serde(deserialize_with = "json::given")]
        key: Option<String>,
        position_ms: i64,
    },
    /// `from`: what was playing, so two people skipping one song skip it once.
    #[serde(rename = "skip")]
    Skip {
        next: bool,
        #[serde(deserialize_with = "json::given")]
        from: Option<String>,
    },
    #[serde(rename = "play")]
    Play { play: bool },
    #[serde(rename = "repeat")]
    Repeat { mode: i32 },
    /// The host does the reordering: a guest sees only part of a long queue.
    #[serde(rename = "shuffle")]
    Shuffle { on: bool },
    /// `step`: which way, for a press of a key.
    #[serde(rename = "vol")]
    Volume {
        volume: i32,
        #[serde(default, skip_serializing_if = "is_default")]
        step: i32,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NumberedOp {
    pub n: i64,
    pub o: ShareOp,
}

/// A guest's side.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ask {
    /// One visit: asking again is a new one.
    pub session: String,
    pub device: String,
    pub to_user: String,
    /// The host device's Connect id.
    pub to_device: String,
    /// A kid's login (and the grown-up it answers to). The host also knows its own kids by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kid_of: Option<String>,
    /// Not done yet, as far as they know, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ops: Vec<NumberedOp>,
    /// Changes now and then, so the host can tell they're still there.
    #[serde(default, skip_serializing_if = "is_default")]
    pub beat: i64,
    /// This device's long-term public key, for a direct line ([`key_text`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// This device knows [`NO_TURNS`].
    #[serde(default, skip_serializing_if = "is_default")]
    pub turns: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    pub session: String,
    pub user: String,
    pub device: String,
    #[serde(default, skip_serializing_if = "is_default")]
    pub kid: bool,
    /// False: turned away, or removed.
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub ok: bool,
    /// The last of their ops that's been done.
    #[serde(default, skip_serializing_if = "is_default")]
    pub ack: i64,
    /// The last one that couldn't be, or not all of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no: Option<Refusal>,
    /// When they were let in, by the host's clock: plays from then on are theirs too.
    #[serde(default, skip_serializing_if = "is_default")]
    pub since: i64,
}

fn yes() -> bool {
    true
}

fn is_yes(b: &bool) -> bool {
    *b
}

impl Member {
    pub fn new(session: impl Into<String>, user: impl Into<String>, device: impl Into<String>) -> Member {
        Member {
            session: session.into(),
            user: user.into(),
            device: device.into(),
            kid: false,
            ok: true,
            ack: 0,
            no: None,
            since: 0,
        }
    }
}

/// Op `n` added less than was asked. `why` is [`NO_SIGNAL`], [`NO_APPROVAL`] or [`NO_TURNS`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refusal {
    pub n: i64,
    pub why: String,
}

/// The host has no signal, and the song isn't downloaded there.
pub const NO_SIGNAL: &str = "signal";
/// Not on the kids' list of whoever's queue it is.
pub const NO_APPROVAL: &str = "approval";
/// A kid who has as many waiting as they may. Only for a guest whose [`Ask::turns`] says it knows this one: older ones take
/// any they don't know for [`NO_SIGNAL`].
pub const NO_TURNS: &str = "turns";

/// A song played for long enough to count, by the host's clock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Played {
    #[serde(rename = "k")]
    pub key: String,
    #[serde(rename = "s")]
    pub started: i64,
    #[serde(rename = "c")]
    pub counted: i64,
}

impl Played {
    /// One play, to remember it was logged.
    pub fn id(&self) -> String {
        format!("{}@{}", self.key, self.started)
    }
}

/// What's playing at the host's. `entries` is the part of the queue around the current song; `index` may be nonsense.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SharedState {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub entries: Vec<QueueEntry>,
    #[serde(skip_serializing_if = "is_default")]
    pub index: i32,
    #[serde(skip_serializing_if = "is_default")]
    pub position_ms: i64,
    /// The host's clock when `position_ms` was right.
    #[serde(skip_serializing_if = "is_default")]
    pub at: i64,
    #[serde(skip_serializing_if = "is_default")]
    pub duration_ms: i64,
    #[serde(skip_serializing_if = "is_default")]
    pub play: bool,
    /// `connect::message::IDLE` and so on.
    #[serde(skip_serializing_if = "is_idle")]
    pub playback: i32,
    #[serde(skip_serializing_if = "is_default")]
    pub repeat: i32,
    #[serde(skip_serializing_if = "is_default")]
    pub shuffle: bool,
    #[serde(skip_serializing_if = "is_default")]
    pub volume: i32,
    #[serde(skip_serializing_if = "is_default")]
    pub max_volume: i32,
    #[serde(skip_serializing_if = "is_default")]
    pub volume_steps: bool,
}

fn is_idle(n: &i32) -> bool {
    *n == IDLE
}

impl Default for SharedState {
    fn default() -> SharedState {
        SharedState {
            entries: Vec::new(),
            index: 0,
            position_ms: 0,
            at: 0,
            duration_ms: 0,
            play: false,
            playback: IDLE,
            repeat: 0,
            shuffle: false,
            volume: 0,
            max_volume: 0,
            volume_steps: false,
        }
    }
}

/// A host's side.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Room {
    pub device: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<Member>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub state: SharedState,
    #[serde(default, skip_serializing_if = "is_default")]
    pub beat: i64,
    /// As [`Ask::key`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// Goes up with every note: one that went straight over may be ahead of the server's.
    #[serde(default, skip_serializing_if = "is_default")]
    pub rev: i64,
    /// What it's advertised as over Bluetooth, if it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    /// Lately, oldest first: at most [`super::rules::PLAYS`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub played: Vec<Played>,
    /// The music's gone to another device, and everyone here with it: that one has a room of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved_to: Option<String>,
}

impl Room {
    /// Everyone who's in, each once.
    pub fn people(&self) -> Vec<&str> {
        let mut seen = std::collections::HashSet::new();
        self.members.iter().filter(|m| m.ok && seen.insert(user_key(&m.user))).map(|m| m.user.as_str()).collect()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShareNote {
    /// Always written, though Android leaves it out: a reader shouldn't have to guess.
    #[serde(default = "version")]
    pub v: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<Ask>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<Room>,
}

fn version() -> i32 {
    VERSION
}

impl ShareNote {
    pub fn ask(ask: Ask) -> ShareNote {
        ShareNote { v: VERSION, ask: Some(ask), room: None }
    }

    pub fn room(room: Room) -> ShareNote {
        ShareNote { v: VERSION, ask: None, room: Some(room) }
    }

    pub fn to_comment(&self) -> Result<String, json::Error> {
        encode(SHARED, self)
    }

    /// None for anything else, or from a version that can't be followed.
    pub fn from_comment(comment: &str) -> Option<ShareNote> {
        decode::<ShareNote>(comment, SHARED, MAX_SHARED).filter(|n| n.v == VERSION)
    }
}

/// The queue's at this device, and plays here (or on a speaker it looks after: `through`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hold {
    /// When play was last pressed, or something picked, by this device's clock.
    pub chosen: i64,
    pub state: SharedState,
    /// It can be controlled there until then. After that it's only where they left off.
    pub until: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub through: Option<Peer>,
    /// Other people in it, who go where it goes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<Member>,
    /// The last op done, by [`OwnAsk::session`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub acks: BTreeMap<String, i64>,
}

impl Hold {
    pub fn live(&self, now: i64) -> bool {
        now < self.until
    }

    pub fn playing(&self, now: i64) -> bool {
        self.live(now) && self.state.play && self.state.playback != ENDED && self.state.playback != IDLE
    }

    /// How far into the song it is at `now`.
    pub fn position_at(&self, now: i64) -> i64 {
        let on = if self.playing(now) { now.saturating_sub(self.state.at).max(0) } else { 0 };
        let at = self.state.position_ms.saturating_add(on);
        if self.state.duration_ms > 0 { at.min(self.state.duration_ms) } else { at }
    }
}

/// What another of this person's devices wants done at `to`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OwnAsk {
    pub to: String,
    /// One visit: ops are numbered within it.
    pub session: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ops: Vec<NumberedOp>,
    /// Changes now and then, so the other knows it's still being watched.
    #[serde(default, skip_serializing_if = "is_default")]
    pub beat: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OwnNote {
    pub device: String,
    pub name: String,
    pub kind: String,
    /// Goes up with every note: one that went straight over may be ahead of the server's.
    pub rev: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold: Option<Hold>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<OwnAsk>,
    /// Always written, as [`ShareNote::v`].
    #[serde(default = "version")]
    pub v: i32,
}

impl OwnNote {
    pub fn to_comment(&self) -> Result<String, json::Error> {
        encode(OWN, self)
    }

    /// Whether a comment is one of these rather than a shared queue's, readable or not.
    pub fn is_one(comment: &str) -> bool {
        trim(comment).starts_with(OWN)
    }

    pub fn from_comment(comment: &str) -> Option<OwnNote> {
        decode::<OwnNote>(comment, OWN, MAX_OWN).filter(|n| n.v == VERSION)
    }
}

/// Java's Base64: standard letters, padded or not, nothing else in it.
const BASE64: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);

/// A long-term public key as [`Ask::key`] and [`Room::key`] have it.
pub fn key_text(public: &[u8]) -> String {
    BASE64.encode(public)
}

pub fn key_bytes(text: &str) -> Option<Vec<u8>> {
    BASE64.decode(text).ok()
}

fn encode<T: Serialize>(prefix: &str, note: &T) -> Result<String, json::Error> {
    let mut z = GzEncoder::new(Vec::new(), Compression::default());
    // Into memory, which doesn't fail.
    let _ = z.write_all(json::to_string(note)?.as_bytes());
    Ok(format!("{prefix}{}", BASE64.encode(z.finish().unwrap_or_default())))
}

fn decode<T: DeserializeOwned>(comment: &str, prefix: &str, max: usize) -> Option<T> {
    let packed = BASE64.decode(trim(comment).strip_prefix(prefix)?).ok()?;
    json::from_str(&String::from_utf8_lossy(&gunzip(&packed, max)?)).ok()
}

/// None if it isn't gzip, is damaged, or comes to more than `max`. As Java reads it: several one after another count as
/// one, and what follows the last is ignored.
fn gunzip(packed: &[u8], max: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut left = packed;
    loop {
        let mut z = GzDecoder::new(left);
        let room = max.saturating_sub(out.len()).saturating_add(1);
        match z.by_ref().take(u64::try_from(room).ok()?).read_to_end(&mut out) {
            Ok(_) if out.len() > max => return None,
            Ok(_) => left = z.into_inner(),
            // Not another one: whatever it is, it isn't ours to read.
            Err(_) if z.header().is_none() && left.len() < packed.len() => return Some(out),
            Err(_) => return None,
        }
        if left.is_empty() {
            return Some(out);
        }
    }
}
