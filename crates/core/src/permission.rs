//! When to ask for something the desktop has to allow. Here that's running in the background; its portal does the asking.

use std::time::Duration;

/// What to do about something that isn't allowed yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    Nothing,
    /// Say why, and then the system asks.
    Explain,
    JustAsk,
}

/// `missing`: not allowed. `answered`: it was explained before, whatever they said. `refused`: turned down without that.
/// `silent`: the system won't show anything, or says why itself.
pub fn next(missing: bool, answered: bool, refused: bool, silent: bool) -> Next {
    match (missing && !answered && !refused, silent) {
        (false, _) => Next::Nothing,
        (true, true) => Next::JustAsk,
        (true, false) => Next::Explain,
    }
}

/// A refusal this quick wasn't a person's: nobody was asked, as it's been turned down for good. Only the system's own
/// settings can change that.
pub fn nobody_was_asked(took: Duration) -> bool {
    took < Duration::from_millis(400)
}

#[cfg(test)]
mod tests {
    use super::*;

    // PermissionRulesTest, by its own names.
    #[test]
    fn explained_before_the_system_asks() {
        assert_eq!(next(true, false, false, false), Next::Explain);
    }

    #[test]
    fn nothing_to_ask_for() {
        assert_eq!(next(false, false, false, false), Next::Nothing);
        assert_eq!(next(false, false, false, true), Next::Nothing);
    }

    #[test]
    fn brought_up_once_whatever_they_said() {
        assert_eq!(next(true, true, false, false), Next::Nothing);
        assert_eq!(next(true, true, false, true), Next::Nothing);
    }

    #[test]
    fn a_no_from_before_it_explained_counts() {
        assert_eq!(next(true, false, true, false), Next::Nothing);
    }

    #[test]
    fn nothing_to_explain_when_the_system_wont_show_anything() {
        assert_eq!(next(true, false, false, true), Next::JustAsk);
    }

    #[test]
    fn a_person_takes_longer() {
        assert!(nobody_was_asked(Duration::from_millis(399)) && !nobody_was_asked(Duration::from_millis(400)));
    }
}
