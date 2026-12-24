//! Listening now: who else is playing what. The server's own list says neither device, playlist nor pause, so each person
//! who shares keeps a public playlist, [`NAME`], whose comment is a [`StatusList`] of their devices. Everyone's comes in
//! with the playlist listing. The answers proved against are `vectors/sharing/listening.json` and
//! `vectors/notes/listening.json`.
//!
//! - Writing this device's own: [`until`], [`StatusList::with_device`], [`StatusList::to_comment`]. Read the list, change
//!   it, write it back.
//! - Reading everyone's: [`listeners`] (from a listing and the server's now playing), then [`cards`] for Home.
//!   [`Listener::position_at`] is how far on they are now.
//!
//! Whose a status is, is the owner of the list it's in, never what it says. One that can't be read says nothing at all.

#![cfg_attr(
    not(test),
    deny(
        clippy::arithmetic_side_effects,
        clippy::as_conversions,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic,
        clippy::string_slice,
        clippy::unreachable,
        clippy::unwrap_used
    )
)]

use std::collections::{HashMap, HashSet};
use std::fmt;

use serde::de::{MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::connect::json::{self, is_default};
use crate::connect::text::{is_blank, same_user, trim, user_key};
use crate::share::{self, Listing};

pub const NAME: &str = "Seidr: Listening";
/// Seiðr's client name (`c`), which the server's now-playing list gives as the player.
pub const CLIENT: &str = "seidr";

pub const HEADPHONES: &str = "headphones";
pub const BLUETOOTH: &str = "bluetooth";
pub const CAR: &str = "car";

/// A paused device stays listed this long.
pub const PAUSED_MS: i64 = 10 * 60_000;
/// Room for a slow next song, past the end of this one.
pub const GRACE_MS: i64 = 60_000;
/// A device's entry is dropped from its list once it's been over this long.
pub const KEEP_MS: i64 = 24 * 60 * 60_000;

pub const PLAY: &str = "play";
pub const PAUSE: &str = "pause";
pub const STOP: &str = "stop";

/// What one device is playing, as it tells everyone else. Times are its own clock's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceStatus {
    #[serde(rename = "n")]
    pub name: String,
    /// A Connect kind (`connect::message::PHONE`, …).
    #[serde(rename = "k")]
    pub kind: String,
    /// Where the sound goes, when it isn't the device's own speaker.
    #[serde(rename = "o", default, skip_serializing_if = "Option::is_none")]
    pub output: Option<Output>,
    #[serde(rename = "s", default, skip_serializing_if = "Option::is_none")]
    pub song: Option<String>,
    /// The playlist it's playing from. Only its id: a private one's name isn't shared.
    #[serde(rename = "p", default, skip_serializing_if = "Option::is_none")]
    pub playlist: Option<String>,
    /// [`PLAY`], [`PAUSE`] or [`STOP`]. Anything else counts as playing, as on Android.
    #[serde(rename = "st", default = "stop", skip_serializing_if = "is_stop")]
    pub state: String,
    /// Milliseconds into the song at `at`.
    #[serde(rename = "pos", default, skip_serializing_if = "is_default")]
    pub position: i64,
    #[serde(default, skip_serializing_if = "is_default")]
    pub at: i64,
    /// When it stops counting ([`until`]), so a device that vanishes drops out.
    #[serde(rename = "u", default, skip_serializing_if = "is_default")]
    pub until: i64,
    /// The version its queue can be joined with (`share::notes::VERSION`); 0: it can't be.
    #[serde(rename = "j", default, skip_serializing_if = "is_default")]
    pub join: i32,
}

fn stop() -> String {
    STOP.into()
}

fn is_stop(s: &str) -> bool {
    s == STOP
}

/// `kind` is [`HEADPHONES`], [`BLUETOOTH`], [`CAR`], or for a Cast device its Connect kind, with its name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Output {
    #[serde(rename = "k")]
    pub kind: String,
    #[serde(rename = "n", default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// A status list's comment: each of the user's devices, by Connect device id, in the order written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusList {
    /// Always written, though Android leaves it out. A later one is still read.
    #[serde(default = "one")]
    pub v: i32,
    #[serde(default, serialize_with = "write_devices", deserialize_with = "read_devices")]
    pub devices: Vec<(String, DeviceStatus)>,
}

fn one() -> i32 {
    1
}

fn write_devices<S: Serializer>(devices: &[(String, DeviceStatus)], s: S) -> Result<S::Ok, S::Error> {
    let mut m = s.serialize_map(Some(devices.len()))?;
    for (id, d) in devices {
        m.serialize_entry(id, d)?;
    }
    m.end()
}

fn read_devices<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<(String, DeviceStatus)>, D::Error> {
    struct V;
    impl<'de> Visitor<'de> for V {
        type Value = Vec<(String, DeviceStatus)>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("devices")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Self::Value, A::Error> {
            let mut out = Vec::new();
            while let Some(e) = a.next_entry()? {
                out.push(e);
            }
            Ok(out)
        }
    }
    d.deserialize_map(V)
}

impl Default for StatusList {
    fn default() -> StatusList {
        StatusList { v: 1, devices: Vec::new() }
    }
}

impl StatusList {
    pub fn from_comment(comment: &str) -> Option<StatusList> {
        json::from_str(comment).ok()
    }

    pub fn to_comment(&self) -> Result<String, json::Error> {
        json::to_string(self)
    }

    /// With this device's entry set (or, for None, taken away), and long-gone ones dropped. If none are left after taking
    /// one away, delete the list.
    pub fn with_device(&self, device_id: &str, status: Option<DeviceStatus>, now: i64) -> StatusList {
        let gone = now.saturating_sub(KEEP_MS);
        let mut devices: Vec<_> =
            self.devices.iter().filter(|(id, s)| id != device_id && s.until > gone).cloned().collect();
        devices.extend(status.map(|s| (device_id.to_owned(), s)));
        StatusList { v: 1, devices }
    }
}

pub fn is_status_list(name: &str) -> bool {
    trim(name) == NAME
}

/// How long a state counts for, from `now`: the rest of the song while playing.
pub fn until(state: &str, now: i64, position_ms: i64, duration_ms: i64) -> i64 {
    match state {
        PLAY => {
            let left = if duration_ms > 0 { duration_ms.saturating_sub(position_ms).max(0) } else { PAUSED_MS };
            now.saturating_add(left).saturating_add(GRACE_MS)
        }
        PAUSE => now.saturating_add(PAUSED_MS),
        _ => now,
    }
}

/// An entry in the server's now-playing list (`getNowPlaying`), as far as it's needed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Reported<'a> {
    pub username: &'a str,
    pub song_id: &'a str,
    pub minutes_ago: i64,
    /// Seconds; 0 if it isn't known.
    pub duration: i64,
    pub player_name: Option<&'a str>,
}

/// Someone else listening.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listener {
    /// Their username, as the server has it.
    pub user: String,
    pub song_id: String,
    /// The device's name; for another app, the app's.
    pub device: String,
    /// The device's Connect kind; None for another app.
    pub device_kind: Option<String>,
    pub output: Option<Output>,
    /// Theirs, which this login may not be able to see.
    pub playlist_id: Option<String>,
    pub paused: bool,
    /// Milliseconds into the song at `at`; None when the server's list is all there is.
    pub position: Option<i64>,
    pub at: i64,
    /// Who else is in their queue.
    pub with: Vec<String>,
    /// Its Connect id; None for another app.
    pub device_id: Option<String>,
    pub joinable: bool,
    /// Which entry of the server's list this came from, for the song's details. None: only its id is known, so ask.
    pub reported: Option<usize>,
}

impl Listener {
    pub fn is_app(&self) -> bool {
        self.device_kind.is_none()
    }

    /// How far into the song they are now. Not cut at the song's length, which isn't known here.
    pub fn position_at(&self, now: i64) -> Option<i64> {
        let on = if self.paused { 0 } else { now.saturating_sub(self.at).max(0) };
        self.position.map(|p| p.saturating_add(on))
    }
}

/// Everyone else listening at `now`, playing first, then the latest news. `me`: this login's username. `here`: this
/// device's id, as what someone else last played on it is nobody else listening. A Seiðr device's entry in the server's
/// list is left out when its user's status list is newer: that covers it, pause and stop included.
pub fn listeners(
    me: Option<&str>,
    lists: &[Listing<'_>],
    server: &[Reported<'_>],
    now: i64,
    here: Option<&str>,
) -> Vec<Listener> {
    let me = me.map(user_key);
    let mine = |user: &str| Some(user_key(user)) == me;
    let rooms = share::rooms(share::posts(lists), now);
    // By person, in the order they come, each with the name the first of their lists has.
    let mut people: Vec<(String, &str, Vec<&Listing<'_>>)> = Vec::new();
    let mut places: HashMap<String, usize> = HashMap::new();
    for p in lists.iter().filter(|p| is_status_list(p.name)) {
        let Some(owner) = p.owner.filter(|o| !mine(o)) else { continue };
        let key = user_key(owner);
        match places.get(&key).and_then(|i| people.get_mut(*i)) {
            Some(who) => who.2.push(p),
            None => {
                places.insert(key.clone(), people.len());
                people.push((key, trim(owner), vec![p]));
            }
        }
    }
    let mut out = Vec::new();
    let mut latest: HashMap<String, i64> = HashMap::new();
    for (key, owner, own) in people {
        for (id, s) in own.iter().filter_map(|p| StatusList::from_comment(p.comment?)).flat_map(|l| l.devices) {
            let last = latest.entry(key.clone()).or_default();
            *last = s.at.max(*last);
            let Some(song_id) = s.song else { continue };
            if s.state == STOP || s.until <= now || Some(id.as_str()) == here {
                continue;
            }
            let room = rooms.iter().find(|(who, r)| r.device == id && same_user(who, owner));
            out.push(Listener {
                user: owner.into(),
                song_id,
                device: s.name,
                device_kind: Some(s.kind),
                output: s.output,
                playlist_id: s.playlist,
                paused: s.state == PAUSE,
                position: Some(s.position),
                at: s.at,
                with: room.map(|(_, r)| r.people().into_iter().map(str::to_owned).collect()).unwrap_or_default(),
                device_id: Some(id),
                joinable: s.join == share::notes::VERSION,
                reported: None,
            });
        }
    }
    for (i, e) in server.iter().enumerate() {
        if is_blank(e.username) || mine(e.username) {
            continue;
        }
        let reported = now.saturating_sub(e.minutes_ago.saturating_mul(60_000));
        // The server keeps an entry long after the song's over; minutes are all it says.
        let length = if e.duration > 0 { e.duration.saturating_mul(1000) } else { PAUSED_MS };
        if reported.saturating_add(length).saturating_add(GRACE_MS) < now.saturating_sub(60_000) {
            continue;
        }
        let seidr = e.player_name.is_some_and(|p| p.eq_ignore_ascii_case(CLIENT));
        let told = latest.get(&user_key(e.username)).copied().unwrap_or(-1);
        if seidr && told >= reported.saturating_sub(60_000) {
            continue;
        }
        out.push(Listener {
            user: trim(e.username).into(),
            song_id: e.song_id.into(),
            device: e.player_name.filter(|p| !is_blank(p)).unwrap_or(CLIENT).into(),
            device_kind: None,
            output: None,
            playlist_id: None,
            paused: false,
            position: None,
            at: reported,
            with: Vec::new(),
            device_id: None,
            joinable: false,
            reported: Some(i),
        });
    }
    out.sort_by_key(|l| (l.paused, std::cmp::Reverse(l.at)));
    out
}

/// A Home card: one person with everything they're playing, the one to show first; or everyone sharing a queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    /// Never empty.
    pub all: Vec<Listener>,
}

impl Card {
    /// Whoever's queue it is, then those who joined, each once.
    pub fn people(&self) -> Vec<&str> {
        let mut seen = HashSet::new();
        self.all
            .first()
            .into_iter()
            .flat_map(|l| std::iter::once(&l.user).chain(&l.with))
            .filter(|u| seen.insert(user_key(u)))
            .map(String::as_str)
            .collect()
    }
}

/// One card for each person, in [`listeners`]' order. Someone who's joined another's queue is on that one's card.
pub fn cards(listeners: &[Listener]) -> Vec<Card> {
    let joined: HashSet<String> = listeners.iter().flat_map(|l| &l.with).map(|u| user_key(u)).collect();
    let mut cards: Vec<(String, Vec<Listener>)> = Vec::new();
    let mut places: HashMap<String, usize> = HashMap::new();
    for l in listeners {
        let key = user_key(&l.user);
        match places.get(&key).and_then(|i| cards.get_mut(*i)) {
            Some(c) => c.1.push(l.clone()),
            None => {
                places.insert(key.clone(), cards.len());
                cards.push((key, vec![l.clone()]));
            }
        }
    }
    cards
        .into_iter()
        .filter(|(who, own)| !joined.contains(who) || own.iter().any(|l| !l.with.is_empty()))
        .map(|(_, mut all)| {
            // Their shared queue, if they have one, is what the card's about; then what's playing, and Seiðr, which says
            // more than other apps.
            all.sort_by_key(|l| (l.with.is_empty(), l.paused, l.is_app()));
            Card { all }
        })
        .collect()
}

#[cfg(test)]
mod tests;
