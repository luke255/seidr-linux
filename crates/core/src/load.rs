//! What a page shows while it loads and reloads, and when it does so by itself.

use std::time::Duration;

use crate::server::Error;

#[derive(Clone, Debug, PartialEq)]
pub enum Load<T> {
    Loading,
    Failed(Error),
    Ready(T),
}

impl<T> Load<T> {
    pub fn ready(&self) -> Option<&T> {
        if let Load::Ready(t) = self { Some(t) } else { None }
    }

    /// The state after loading again. A `quiet` reload (a live update) that fails keeps what's showing, unless the
    /// thing is gone. One that was cancelled or overtaken never gets here: drop its task and start another.
    pub fn reloaded(self, result: Result<T, Error>, quiet: bool) -> Load<T> {
        match result {
            Ok(t) => Load::Ready(t),
            Err(e) if quiet && matches!(self, Load::Ready(_)) && !e.gone() => self,
            Err(e) => Load::Failed(e),
        }
    }
}

/// Something changed on the server that open pages may show.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Change {
    /// A scan added, changed or removed music.
    Music,
    /// Plays or stars; a burst for each song played.
    Annotations,
    /// A kid's rules changed: the same music, seen through new lists.
    Kids,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Home,
    /// Library, and an album, artist or playlist, built-in ones included.
    Other,
}

impl Page {
    /// How long after the last such change this page loads again, or None if it doesn't. Scans come in bursts, one
    /// for each folder the server saw change.
    pub fn waits(self, change: Change) -> Option<Duration> {
        match (self, change) {
            (Page::Home, Change::Annotations) => Some(Duration::from_secs(20)),
            (Page::Other, Change::Annotations) => None,
            (Page::Other, Change::Music) => Some(Duration::from_secs(3)),
            (Page::Home, Change::Music) | (_, Change::Kids) => Some(Duration::ZERO),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::Why;

    fn offline() -> Error {
        Error::OutOfReach { why: Why::Connect, sent: false }
    }

    fn gone() -> Error {
        Error::Refused { code: 70, message: "data not found".into() }
    }

    #[test]
    fn a_quiet_reload_that_fails_keeps_what_shows() {
        assert_eq!(Load::Ready(1).reloaded(Err(offline()), true), Load::Ready(1));
        assert_eq!(Load::Ready(1).reloaded(Ok(2), true), Load::Ready(2));
        assert_eq!(Load::Ready(1).reloaded(Err(offline()), false), Load::Failed(offline()));
    }

    #[test]
    fn nothing_is_kept_of_what_is_gone() {
        for e in [gone(), Error::Hidden] {
            assert_eq!(Load::Ready(1).reloaded(Err(e.clone()), true), Load::Failed(e));
        }
    }

    #[test]
    fn with_nothing_showing_a_failure_shows() {
        assert_eq!(Load::<i32>::Loading.reloaded(Err(offline()), true), Load::Failed(offline()));
        assert_eq!(Load::<i32>::Failed(gone()).reloaded(Err(offline()), true), Load::Failed(offline()));
    }

    #[test]
    fn when_pages_load_again() {
        let s = |n| Some(Duration::from_secs(n));
        let all = [Change::Music, Change::Kids, Change::Annotations];
        assert_eq!(all.map(|c| Page::Home.waits(c)), [s(0), s(0), s(20)]);
        assert_eq!(all.map(|c| Page::Other.waits(c)), [s(3), s(0), None]);
    }
}
