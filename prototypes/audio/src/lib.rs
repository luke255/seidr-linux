pub mod analyse; pub mod capsink; pub mod own; pub mod pwcard; pub mod server; pub mod signal; pub mod stock;
use std::time::Instant;

#[derive(Clone, Debug, Default)]
pub struct Song {
    pub id: u32,
    pub uri: String,
    /// Volume from ReplayGain, 0..1.
    pub gain: f32,
    /// A stream with no length that can't be seeked: ask again with `<uri>?timeOffset=<seconds>`.
    pub reopen: bool,
    /// Its exact length in seconds, if known (only used to trim such a stream).
    pub length: Option<f64>,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Event { Heard(u32), Buffering(bool), Error(u32, String), End }

/// What every design here can do, so the same cases run on each.
pub trait Player: Send {
    fn play(&self, songs: Vec<Song>, pos: f64);
    /// Replaces everything after the current song.
    fn set_next(&self, songs: Vec<Song>);
    fn pause(&self);
    fn resume(&self);
    fn seek(&self, pos: f64);
    fn skip(&self);
    /// The song and position being heard now.
    fn heard(&self) -> Option<(u32, f64)>;
    /// How far decoding is ahead of what's heard, in seconds: (what a tap gets, everything decoded).
    fn ahead(&self) -> (f64, f64);
    fn events(&self) -> Vec<(Instant, Event)>;
    fn stop(&self);
}
