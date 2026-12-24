//! What a screen shows while it loads something, and after loading it again.

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Load<T> {
    Loading,
    Failed(String),
    Ready(T),
}

/// Why a load failed, as far as a screen cares.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// Out of reach, or an answer that made no sense. The reason, for the reader.
    Reason(String),
    /// The server says there's no such thing, or it's no longer there for this login (a kid's rules).
    Gone(String),
    /// Somebody stopped it: a newer load, or leaving the screen. Neither a failure nor a success.
    Cancelled,
}

impl<T> Load<T> {
    /// The state after loading. A `quiet` one, which nobody asked for (a live update), keeps what's showing if it fails, unless
    /// the thing is gone.
    #[must_use]
    pub fn reloaded(self, result: Result<T, Failure>, quiet: bool) -> Self {
        match (result, self) {
            (Ok(value), _) => Self::Ready(value),
            (Err(Failure::Cancelled), before) => before,
            (Err(Failure::Reason(_)), before @ Self::Ready(_)) if quiet => before,
            (Err(Failure::Reason(why) | Failure::Gone(why)), _) => Self::Failed(why),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Failure::*, Load::*};

    #[test]
    fn a_quiet_reload_that_fails_keeps_whats_showing() {
        assert_eq!(Ready(1).reloaded(Err(Reason("down".into())), true), Ready(1));
        assert_eq!(Ready(1).reloaded(Err(Reason("down".into())), false), Failed("down".into()));
        assert_eq!(Loading::<i32>.reloaded(Err(Reason("down".into())), true), Failed("down".into()));
    }

    #[test]
    fn something_gone_goes_from_the_screen_however_it_was_asked_for() {
        assert_eq!(Ready(1).reloaded(Err(Gone("no such album".into())), true), Failed("no such album".into()));
    }

    #[test]
    fn a_cancelled_load_changes_nothing() {
        for before in [Loading, Failed("down".into()), Ready(1)] {
            assert_eq!(before.clone().reloaded(Err(Cancelled), false), before);
        }
    }

    #[test]
    fn success_always_shows() {
        assert_eq!(Failed("down".into()).reloaded(Ok(2), true), Ready(2));
    }
}
