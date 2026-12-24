//! Playlists that carry Seiðr's own messages, not music. The names are how devices find them, on every platform:
//! never translated, never changed.

pub const LISTENING: &str = "Seidr: Listening";
pub const PROFILE: &str = "Seidr: Profile";
pub const SETTINGS: &str = "Seidr: Settings";
pub const QUEUE: &str = "Seidr: Queue";

/// Messages between devices: never shown, kept in history or synced, and their changes reload nothing.
pub fn is_hidden(name: &str) -> bool {
    [LISTENING, PROFILE, SETTINGS, QUEUE].contains(&name.trim())
}

/// "Bad: Songs" and the like, where songs are reported to whoever looks after the server.
pub fn is_bad_list(name: &str) -> bool {
    name.trim_start().get(..4).is_some_and(|n| n.eq_ignore_ascii_case("bad:"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_four() {
        assert!([LISTENING, PROFILE, SETTINGS, " Seidr: Queue "].into_iter().all(is_hidden));
        for music in ["Seidr: Kids Approved", "Bad: Songs", "Seidr: Wrapped! 2026 (luke)", "seidr: queue", "Queue"] {
            assert!(!is_hidden(music), "{music}");
        }
    }

    #[test]
    fn bad_lists() {
        assert!(["Bad: Songs", "  bad:art", "BAD:"].into_iter().all(is_bad_list));
        assert!(!["Bad Songs", "Not Bad: x", "Bad", "", "åäö"].into_iter().any(is_bad_list));
    }
}
