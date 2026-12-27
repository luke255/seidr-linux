//! What goes over a line, and the pieces it's made of. Read and written with [`super::json`]: what's at its default is
//! left out, as Android does, so an older app never sees a field it would choke on. A new op or message drops an older
//! peer's line, so check `Hello::version` first.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

use super::json::{self, is_default};
use crate::share::{Ask, Member, OwnNote, ShareNote};

/// This version of the protocol.
pub const PROTOCOL: i32 = 7;
/// The first that tells this person's other devices what it plays. What plays on an older one, its sender tells them.
pub const OWN: i32 = 6;
/// The first whose devices run the session themselves. Nothing older can be played on.
pub const SESSION: i32 = 5;
/// The first whose host asks before taking a sign-in, so its sender waits longer.
pub const SIGN_IN_PROMPT: i32 = 4;
/// The first that knows kids' logins. An older host would drop `kid_of` and not filter, so it's never sent one.
pub const KIDS: i32 = 3;
/// A hello that doesn't say is read as the oldest that can still connect, so the checks above fail safe.
pub const UNSTATED: i32 = 2;

/// A password. Wiped when done with, and never in a `Debug`.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(String);

impl Secret {
    pub fn new(s: impl Into<String>) -> Secret {
        Secret(s.into())
    }

    pub fn reveal(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(…)")
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

/// A song in a queue, as devices tell each other of it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueEntry {
    /// `<song id>|<something unique>`: what ops name it by.
    pub key: String,
    pub song_id: String,
    pub title: String,
    /// This and the album are always sent, even empty: a receiver may not expect them missing.
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub album: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_art: Option<String>,
    /// Seconds.
    #[serde(default, skip_serializing_if = "is_default")]
    pub duration: i32,
    /// Queued by hand ("Next in queue").
    #[serde(default, skip_serializing_if = "is_default")]
    pub user: bool,
    /// Its place in what it came from, to undo shuffle. -1 for one queued by hand.
    #[serde(default = "no_index", skip_serializing_if = "is_no_index")]
    pub ctx_index: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ctx_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ctx_playlist: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ctx_art: Option<String>,
    /// ReplayGain, in dB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track_gain: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album_gain: Option<f32>,
    /// Who added it, when someone else in a shared queue did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
}

fn no_index() -> i32 {
    -1
}

fn is_no_index(n: &i32) -> bool {
    *n == -1
}

impl QueueEntry {
    pub fn new(key: impl Into<String>, song_id: impl Into<String>, title: impl Into<String>) -> QueueEntry {
        QueueEntry {
            key: key.into(),
            song_id: song_id.into(),
            title: title.into(),
            artist: String::new(),
            album: String::new(),
            album_id: None,
            artist_id: None,
            cover_art: None,
            duration: 0,
            user: false,
            ctx_index: -1,
            ctx_name: None,
            ctx_playlist: None,
            ctx_art: None,
            track_gain: None,
            album_gain: None,
            by: None,
        }
    }
}

pub const PHONE: &str = "phone";
pub const TV: &str = "tv";
pub const HEADSET: &str = "headset";
pub const SPEAKER: &str = "speaker";
pub const SPEAKER_GROUP: &str = "group";
pub const COMPUTER: &str = "computer";

/// A device on the network, as discovery found it (or as this one last knew it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Peer {
    pub id: String,
    pub name: String,
    pub hosts: Vec<String>,
    pub port: i32,
    /// [`PHONE`], [`TV`] and so on, for the icon; anything else shows as a phone.
    #[serde(default = "phone", skip_serializing_if = "is_phone")]
    pub kind: String,
    /// Takes guests: anyone can play on it, or sign it in.
    #[serde(default, skip_serializing_if = "is_default")]
    pub guest: bool,
    /// A Cast device, not a Seiðr.
    #[serde(default, skip_serializing_if = "is_default")]
    pub cast: bool,
    /// Someone's signed in on it and using it: it can be played on if it takes guests, but not signed in.
    #[serde(default, skip_serializing_if = "is_default")]
    pub in_use: bool,
    /// One of this person's, from before protocol 7: it has to be updated before anything can be played on it.
    #[serde(default, skip_serializing_if = "is_default")]
    pub old: bool,
    /// Somebody at its lock has forgotten the code, and asks for the lock to be taken off from another device.
    #[serde(default, skip_serializing_if = "is_default")]
    pub forgot: bool,
}

fn phone() -> String {
    PHONE.into()
}

fn is_phone(s: &str) -> bool {
    s == PHONE
}

/// What a sender asks the playing device to do. Indexes are into the host's queue, and may be nonsense: check them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all_fields = "camelCase")]
pub enum RemoteOp {
    /// Replaces the queue, and sets the rest too when given.
    #[serde(rename = "set")]
    SetQueue {
        entries: Vec<QueueEntry>,
        index: i32,
        position_ms: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        play: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shuffle: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repeat: Option<i32>,
    },
    #[serde(rename = "add")]
    Add { index: i32, entries: Vec<QueueEntry> },
    /// `from` up to but not including `to`, to `new_index` of what's left.
    #[serde(rename = "move")]
    Move { from: i32, to: i32, new_index: i32 },
    #[serde(rename = "remove")]
    Remove { from: i32, to: i32 },
    /// `command` is one of `SEEK_…`, so next and previous keep the host's own rules; none means exactly there.
    #[serde(rename = "seek")]
    Seek {
        index: i32,
        position_ms: i64,
        #[serde(default, skip_serializing_if = "is_default")]
        command: i32,
    },
    #[serde(rename = "play")]
    Play { play: bool },
    #[serde(rename = "prepare")]
    Prepare,
    #[serde(rename = "stop")]
    Stop,
    #[serde(rename = "repeat")]
    Repeat { mode: i32 },
    /// Seiðr's shuffle flag; the reordering itself comes as queue ops.
    #[serde(rename = "shuffle")]
    Shuffle { on: bool },
    /// In the host's own steps. For a press of a key, `step` is which way (1 or -1).
    #[serde(rename = "volume")]
    Volume {
        volume: i32,
        #[serde(default, skip_serializing_if = "is_default")]
        step: i32,
    },
    /// The sender's done: stop, and forget the session. `to`: the device it carries on at.
    #[serde(rename = "release")]
    Release {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<String>,
    },
    #[serde(rename = "private")]
    Private { on: bool },
    /// Lets in, or turns away, someone who's asked to join.
    #[serde(rename = "answer")]
    Answer { session: String, let_in: bool },
    /// Takes someone who joined out of the queue; none: everyone.
    #[serde(rename = "letgo")]
    LetGo {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<String>,
    },
}

// Media3's Player.COMMAND_SEEK_TO_…, which is what's on the wire.
pub const SEEK_PREVIOUS_ITEM: i32 = 6;
pub const SEEK_PREVIOUS: i32 = 7;
pub const SEEK_NEXT_ITEM: i32 = 8;
pub const SEEK_NEXT: i32 = 9;

// And its Player.STATE_….
pub const IDLE: i32 = 1;
pub const BUFFERING: i32 = 2;
pub const READY: i32 = 3;
pub const ENDED: i32 = 4;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Message {
    #[serde(rename = "hello")]
    Hello(Hello),
    /// On a visit: this person's settings, by the name of the list each is kept in (`synced`).
    #[serde(rename = "synced")]
    Synced { lists: BTreeMap<String, String> },
    /// On a visit: what this person's other device is playing, or wants this one to.
    #[serde(rename = "own")]
    Own { note: Box<OwnNote> },
    /// Between a shared queue's devices: what the sender's list on the server says, or will.
    #[serde(rename = "shared")]
    Shared { note: Box<ShareNote> },
    /// Over Bluetooth, guest to host: who's here, and `ask` once they want in. `places` shows they're on the same server.
    #[serde(rename = "knock")]
    Knock {
        user: String,
        places: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ask: Option<Box<Ask>>,
    },
    /// Over Bluetooth, host to guest: whose queue this is.
    #[serde(rename = "here")]
    Here { user: String, id: String, name: String, kind: String, places: Vec<String> },
    #[serde(rename = "guest")]
    Guest(Box<Guest>),
    #[serde(rename = "signin")]
    SignIn(SignIn),
    /// How a sign-in went. No error: signed in.
    #[serde(rename = "signedin")]
    SignedIn {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// This link is over and isn't worth retrying; `reason` is for the user, and blank for nothing to say.
    #[serde(rename = "vouch")]
    Vouch { user: String },
    #[serde(rename = "locked")]
    Locked { account: String, id: String, name: String },
    #[serde(rename = "unlock")]
    Unlock,
    #[serde(rename = "ended")]
    Ended { reason: String },
    #[serde(rename = "op")]
    Op { seq: i64, op: RemoteOp },
    #[serde(rename = "state")]
    State(Box<State>),
}

impl Message {
    pub fn read(text: &str) -> Result<Message, json::Error> {
        json::from_str(text)
    }

    pub fn write(&self) -> Result<String, json::Error> {
        json::to_string(self)
    }
}

/// The first thing each side says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub id: String,
    pub name: String,
    /// Always sent: [`PROTOCOL`].
    #[serde(default = "unstated")]
    pub version: i32,
    /// Sender to a guest host: show the code.
    #[serde(default, skip_serializing_if = "is_default")]
    pub verify: bool,
    /// Not here to control anything: only to say something to another of the same person's devices.
    #[serde(default, skip_serializing_if = "is_default")]
    pub visit: bool,
    /// To another of the same person's devices only: this one's long-term public key ([`crate::share::notes::key_text`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

fn unstated() -> i32 {
    UNSTATED
}

/// Play here for this login, which is kept in memory only.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Guest {
    pub url: String,
    pub username: String,
    pub password: Secret,
    /// Names this visit; made by the sender.
    pub session: String,
    /// Coming back to it: if it isn't the one running, nothing's touched and the answer is `Ended`.
    #[serde(default, skip_serializing_if = "is_default")]
    pub resume: bool,
    /// The sender's colour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    /// A kid's login: whose Approved list its songs keep to, for whoever joins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kid_of: Option<String>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub private: bool,
    /// Over as soon as its queue is.
    #[serde(default, skip_serializing_if = "is_default")]
    pub once: bool,
    /// Anyone near may join without being asked about.
    #[serde(default, skip_serializing_if = "is_default")]
    pub open: bool,
    /// Who's in the queue already, where it's coming from.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<Member>,
}

/// Sign in with this login.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignIn {
    pub url: String,
    pub username: String,
    pub password: Secret,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kid_of: Option<String>,
    /// It's the shared, read-only one.
    #[serde(default, skip_serializing_if = "is_default")]
    pub guest_account: bool,
}

/// Someone asking to join a queue. `session` says which visit it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub session: String,
    pub user: String,
    pub kid: bool,
}

/// How the playing device is.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    /// The last op from this sender that's been done.
    pub ack: i64,
    /// Which queue it is.
    pub version: i32,
    /// None: unchanged since the last this sender got. Not the same as an empty one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue: Option<Vec<QueueEntry>>,
    pub index: i32,
    pub position_ms: i64,
    #[serde(default, skip_serializing_if = "is_default")]
    pub buffered_ms: i64,
    #[serde(default, skip_serializing_if = "is_default")]
    pub duration_ms: i64,
    pub play_when_ready: bool,
    /// [`IDLE`], [`BUFFERING`], [`READY`] or [`ENDED`].
    pub playback_state: i32,
    /// 0 off, 1 one, 2 all.
    pub repeat: i32,
    pub shuffle: bool,
    #[serde(default, skip_serializing_if = "is_default")]
    pub volume: i32,
    #[serde(default, skip_serializing_if = "is_default")]
    pub max_volume: i32,
    /// The volume can only be nudged a step at a time, and may be a stand-in ([`super::VolumeRules`]).
    #[serde(default, skip_serializing_if = "is_default")]
    pub volume_steps: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// Who's joined the queue. None at all: it can't be joined. Empty: it can, and nobody has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub members: Option<Vec<Member>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requests: Vec<Request>,
}
