//! The Cast v2 JSON messages Seiðr uses, after pychromecast and Google's published receiver docs. What's built is a
//! [`Value`]: `to_string` it for [`super::CastMessage::payload`]. What's read is `Err` where Android throws too (a list
//! where a number goes): leave that message out.

use std::collections::BTreeMap;

use crate::connect::json::{Error, Value};

pub const CONNECTION: &str = "urn:x-cast:com.google.cast.tp.connection";
pub const HEARTBEAT: &str = "urn:x-cast:com.google.cast.tp.heartbeat";
pub const RECEIVER: &str = "urn:x-cast:com.google.cast.receiver";
pub const MEDIA: &str = "urn:x-cast:com.google.cast.media";

pub const PLATFORM: &str = "receiver-0";
/// Google's Default Media Receiver: needs no registration.
pub const DEFAULT_RECEIVER: &str = "CC1AD845";
/// The speaker starts preloading the next song this many seconds before the end.
pub const PRELOAD_S: i64 = 20;

type Out = Value<'static>;
type Fields = Vec<(&'static str, Out)>;

fn object(fields: Fields) -> Out {
    Value::Map(fields.into_iter().map(|(k, v)| (k.into(), v)).collect())
}

fn seconds(s: f64) -> Out {
    Value::Bare(if s.is_finite() { s.to_string().into() } else { "0".into() })
}

/// A message with nothing in it but its type: `CONNECT`, `CLOSE`, `PING`, `PONG`.
pub fn plain(kind: &str) -> Out {
    object(vec![("type", Value::text(kind))])
}

fn ask(kind: &str, request: i64, more: Fields) -> Out {
    let mut fields = vec![("type", Value::text(kind)), ("requestId", Value::number(request))];
    fields.extend(more);
    object(fields)
}

fn of(kind: &str, request: i64, session: i64, mut more: Fields) -> Out {
    more.insert(0, ("mediaSessionId", Value::number(session)));
    ask(kind, request, more)
}

/// What the speaker plays for one queue entry. `key` comes back as `contentId`, so its status names the entry.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Item {
    pub key: String,
    /// The relay's, never the server's.
    pub url: String,
    pub content_type: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub art: Option<String>,
    pub duration_s: i32,
}

pub fn item(i: &Item, autoplay: bool, start_s: f64) -> Out {
    let mut metadata = vec![
        ("metadataType", Value::number(3)), // MusicTrackMediaMetadata
        ("title", Value::text(&*i.title)),
        ("artist", Value::text(&*i.artist)),
        ("albumName", Value::text(&*i.album)),
    ];
    if let Some(art) = &i.art {
        metadata.push(("images", Value::List(vec![object(vec![("url", Value::text(&**art))])])));
    }
    let mut media = vec![
        ("contentId", Value::text(&*i.key)),
        ("contentUrl", Value::text(&*i.url)),
        ("streamType", Value::text("BUFFERED")),
        ("contentType", Value::text(&*i.content_type)),
    ];
    if i.duration_s > 0 {
        media.push(("duration", Value::number(i.duration_s.into())));
    }
    media.push(("metadata", object(metadata)));
    let mut out =
        vec![("media", object(media)), ("autoplay", Value::bool(autoplay)), ("preloadTime", Value::number(PRELOAD_S))];
    if start_s > 0.0 {
        out.push(("startTime", seconds(start_s)));
    }
    object(out)
}

/// The first item carries where to start and whether to play; the rest play when their turn comes.
pub fn queue_load(request: i64, items: &[Item], play: bool, start_s: f64, repeat_one: bool) -> Out {
    let items = items.iter().enumerate().map(|(n, i)| item(i, n > 0 || play, if n == 0 { start_s } else { 0.0 }));
    ask(
        "QUEUE_LOAD",
        request,
        vec![
            ("items", Value::List(items.collect())),
            ("startIndex", Value::number(0)),
            ("repeatMode", repeat_mode(repeat_one)),
        ],
    )
}

pub fn queue_insert(request: i64, session: i64, items: &[Item]) -> Out {
    let items = items.iter().map(|i| item(i, true, 0.0)).collect();
    of("QUEUE_INSERT", request, session, vec![("items", Value::List(items))])
}

pub fn queue_remove(request: i64, session: i64, item_ids: &[i32]) -> Out {
    of("QUEUE_REMOVE", request, session, vec![ids(item_ids)])
}

pub fn queue_repeat(request: i64, session: i64, one: bool) -> Out {
    of("QUEUE_UPDATE", request, session, vec![("repeatMode", repeat_mode(one))])
}

/// Plays an item already in the speaker's queue.
pub fn queue_jump(request: i64, session: i64, item_id: i32, position_s: f64) -> Out {
    let mut more = vec![("currentItemId", Value::number(item_id.into()))];
    if position_s > 0.0 {
        more.push(("currentTime", seconds(position_s)));
    }
    of("QUEUE_UPDATE", request, session, more)
}

pub fn queue_item_ids(request: i64, session: i64) -> Out {
    of("QUEUE_GET_ITEM_IDS", request, session, Vec::new())
}

pub fn queue_items(request: i64, session: i64, item_ids: &[i32]) -> Out {
    of("QUEUE_GET_ITEMS", request, session, vec![ids(item_ids)])
}

/// `PLAY`, `PAUSE`, `STOP` or `GET_STATUS` to the media session.
pub fn media_command(kind: &str, request: i64, session: i64) -> Out {
    of(kind, request, session, Vec::new())
}

pub fn seek(request: i64, session: i64, position_s: f64) -> Out {
    of("SEEK", request, session, vec![("currentTime", seconds(position_s))])
}

pub fn set_volume(request: i64, level: f64) -> Out {
    ask("SET_VOLUME", request, vec![("volume", object(vec![("level", seconds(level.clamp(0.0, 1.0)))]))])
}

pub fn launch(request: i64, app_id: &str) -> Out {
    ask("LAUNCH", request, vec![("appId", Value::text(app_id))])
}

/// Stops the receiver app itself.
pub fn stop(request: i64, session_id: &str) -> Out {
    ask("STOP", request, vec![("sessionId", Value::text(session_id))])
}

/// A `GET_STATUS` for the receiver (or, before there's a session, the app).
pub fn get_status(request: i64) -> Out {
    ask("GET_STATUS", request, Vec::new())
}

fn ids(item_ids: &[i32]) -> (&'static str, Out) {
    ("itemIds", Value::List(item_ids.iter().map(|i| Value::number((*i).into())).collect()))
}

/// Repeat-all is ours: it keeps feeding the speaker from the top.
fn repeat_mode(one: bool) -> Out {
    Value::text(if one { "REPEAT_SINGLE" } else { "REPEAT_OFF" })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct App {
    pub app_id: String,
    pub session_id: String,
    /// Where media messages go.
    pub transport_id: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReceiverStatus {
    pub apps: Vec<App>,
    pub volume: Option<f64>,
    pub muted: bool,
    pub step: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MediaStatus {
    pub media_session_id: i64,
    /// IDLE, PLAYING, PAUSED or BUFFERING.
    pub player_state: String,
    /// With IDLE: FINISHED, CANCELLED, INTERRUPTED or ERROR. A fresh load is IDLE without one first: not the end.
    pub idle_reason: Option<String>,
    pub current_time_s: f64,
    pub current_item_id: Option<i32>,
    /// The playing entry's key; absent when the speaker didn't send the media again.
    pub content_id: Option<String>,
    pub duration_s: Option<f64>,
}

/// A field that's a word or a number: None if it's missing or null, `Err` for a list or an object.
fn word<'v>(of: &'v Value<'_>, key: &str) -> Result<Option<&'v str>, Error> {
    match of.get(key) {
        Some(v @ (Value::List(_) | Value::Map(_))) => Err(v.wrong()),
        v => Ok(v.and_then(Value::as_word)),
    }
}

fn double(of: &Value<'_>, key: &str) -> Result<Option<f64>, Error> {
    Ok(word(of, key)?.and_then(|w| w.parse::<f64>().ok()).filter(|n| n.is_finite()))
}

fn int(of: &Value<'_>, key: &str) -> Result<Option<i32>, Error> {
    word(of, key)?;
    Ok(of.get(key).and_then(Value::as_long).and_then(|n| i32::try_from(n).ok()))
}

pub fn receiver_status(msg: &Value<'_>) -> Result<Option<ReceiverStatus>, Error> {
    let Some(status) = msg.get("status").filter(|s| s.as_map().is_some()) else { return Ok(None) };
    let mut out = ReceiverStatus::default();
    for a in status.get("applications").and_then(Value::as_list).unwrap_or_default() {
        let part = |k| word(a, k).map(|w| w.map(str::to_owned));
        if let (Some(app_id), Some(session_id), Some(transport_id)) =
            (part("appId")?, part("sessionId")?, part("transportId")?)
        {
            out.apps.push(App { app_id, session_id, transport_id });
        }
    }
    if let Some(v) = status.get("volume") {
        out.volume = double(v, "level")?;
        out.muted = word(v, "muted")?.is_some_and(|m| m.eq_ignore_ascii_case("true"));
        out.step = double(v, "stepInterval")?;
    }
    Ok(Some(out))
}

/// None when the media session is gone.
pub fn media_status(msg: &Value<'_>) -> Result<Option<MediaStatus>, Error> {
    let Some(s) = msg.get("status").and_then(Value::as_list).and_then(<[_]>::first) else { return Ok(None) };
    word(s, "mediaSessionId")?;
    let Some(media_session_id) = s.get("mediaSessionId").and_then(Value::as_long) else { return Ok(None) };
    let media = s.get("media");
    let text = |k| word(s, k).map(|w| w.map(str::to_owned));
    Ok(Some(MediaStatus {
        media_session_id,
        player_state: text("playerState")?.unwrap_or_else(|| "IDLE".into()),
        idle_reason: text("idleReason")?,
        current_time_s: double(s, "currentTime")?.unwrap_or_default(),
        current_item_id: int(s, "currentItemId")?,
        content_id: media.map_or(Ok(None), |m| word(m, "contentId"))?.map(str::to_owned),
        duration_s: media.map_or(Ok(None), |m| double(m, "duration"))?,
    }))
}

/// QUEUE_ITEM_IDS: the speaker's queue, in order.
pub fn item_ids(msg: &Value<'_>) -> Vec<i32> {
    let ids = msg.get("itemIds").and_then(Value::as_list).unwrap_or_default();
    ids.iter().filter_map(|i| i32::try_from(i.as_long()?).ok()).collect()
}

/// QUEUE_ITEMS: item id to the key it plays.
pub fn item_keys(msg: &Value<'_>) -> BTreeMap<i32, String> {
    let items = msg.get("items").and_then(Value::as_list).unwrap_or_default();
    let one = |e: &Value<'_>| Some((int(e, "itemId").ok()??, word(e.get("media")?, "contentId").ok()??.to_owned()));
    items.iter().filter_map(one).collect()
}
