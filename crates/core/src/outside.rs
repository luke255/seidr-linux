//! What may be shown and started from outside the window: the desktop's media controls, media keys, the launcher and the
//! search in Activities (Android's `WidgetRules`).

/// The player as it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Playing<T> {
    pub song: Option<T>,
    /// It's playing, so its button is Pause.
    pub pause: bool,
    /// Paused moments ago, and still loaded.
    pub ready: bool,
}

/// Who's using the computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Who {
    pub signed_in: bool,
    /// Opening the window asks for a code, or who it is.
    pub asks: bool,
    /// Closing the window stops the music, and it's closed.
    pub stops_on_leaving: bool,
}

/// The song to show, which is also whether a button may do anything: what's playing, whoever it's for, or else where the
/// queue was left (`saved`, with no player). That one can be started by whoever's at the computer, so not if Seiðr
/// would first ask who they are, nor if music isn't to play with the window closed.
pub fn song<T>(playing: Option<Playing<T>>, saved: Option<T>, who: Who) -> Option<T> {
    let asks = !who.signed_in || who.asks;
    match playing {
        Some(p) if p.pause && p.song.is_some() => p.song,
        _ if who.stops_on_leaving => None,
        Some(p) if p.ready || !asks => p.song,
        None if !asks => saved,
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: Who = Who { signed_in: true, asks: false, stops_on_leaving: false };

    fn now(pause: bool, ready: bool) -> Option<Playing<&'static str>> {
        Some(Playing { song: Some("now"), pause, ready })
    }

    // Android's WidgetRulesTest.
    #[test]
    fn whats_playing_shows_whoever_its_for() {
        for who in [ME, Who { asks: true, ..ME }, Who { stops_on_leaving: true, ..ME }, Who { signed_in: false, ..ME }]
        {
            assert_eq!(song(now(true, true), Some("left"), who), Some("now"));
        }
    }

    #[test]
    fn with_the_app_closed_its_where_the_queue_was_left() {
        assert_eq!(song(None, Some("left"), ME), Some("left"));
        assert_eq!(song::<&str>(None, None, ME), None);
    }

    #[test]
    fn an_emptied_queue_isnt_filled_from_the_saved_one() {
        assert_eq!(song(Some(Playing { song: None, pause: false, ready: false }), Some("left"), ME), None);
    }

    #[test]
    fn a_locked_accounts_queue_cant_be_started_from_outside() {
        let locked = Who { asks: true, ..ME };
        assert_eq!(song(None, Some("left"), locked), None);
        assert_eq!(song(now(false, false), Some("left"), locked), None);
        assert_eq!(song(now(false, true), Some("left"), locked), Some("now"), "paused a moment ago");
    }

    #[test]
    fn nor_anything_where_leaving_stops_the_music() {
        let stops = Who { stops_on_leaving: true, ..ME };
        assert_eq!(song(None, Some("left"), stops), None);
        assert_eq!(song(now(false, true), Some("left"), stops), None);
    }

    #[test]
    fn nobody_signed_in_nothing_left() {
        assert_eq!(song(None, Some("left"), Who { signed_in: false, ..ME }), None);
    }
}
