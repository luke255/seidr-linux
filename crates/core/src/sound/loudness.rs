//! Even out volume: ReplayGain. It only ever turns down, so nothing can clip and a positive gain plays as recorded.

/// Songs without tags are turned down by this much, about where tagged modern music sits, so they don't jump out.
pub const UNTAGGED_DB: f32 = -8.0;
/// How many random songs say how much of the library is tagged.
pub const SAMPLE: u32 = 500;
/// Mostly tagged.
const MOST: f32 = 0.8;
/// Milliseconds between samples of one server, and after a scan.
const DAY: i64 = 24 * 60 * 60 * 1000;
const SOON: i64 = 10 * 60 * 1000;

/// A volume from 0 to 1 for a song with these gains, in dB. `album`: whether the album's level is wanted.
pub fn volume(track: Option<f32>, album_gain: Option<f32>, album: bool) -> f32 {
    let db = if album { album_gain.or(track) } else { track.or(album_gain) }.unwrap_or(UNTAGGED_DB);
    10f64.powf(f64::from(db.min(0.0) / 20.0)) as f32
}

/// The album's level while an album plays in order: the song before or after in the queue is from the same one.
pub fn album_mode(album: Option<&str>, before: Option<&str>, after: Option<&str>) -> bool {
    album.is_some() && (album == before || album == after)
}

/// On by itself when most of the library is tagged. `tagged` is from 0 to 1, None until it's been measured.
pub fn should_even_out(tagged: Option<f32>) -> bool {
    tagged.is_some_and(|t| t >= MOST)
}

/// Whether to measure again. `scanned`: the library has just been scanned.
pub fn due(now: i64, last: Option<i64>, scanned: bool) -> bool {
    // A clock that's been put back counts as never.
    last.is_none_or(|last| !(0..if scanned { SOON } else { DAY }).contains(&(now - last)))
}
