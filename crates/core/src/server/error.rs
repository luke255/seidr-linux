use std::fmt;

/// What went wrong with a request. What to do about it goes by the methods, not by matching: above all, a queued
/// play or edit is thrown away only when [`Error::refused_for_good`], and nothing is deleted on anything but
/// [`Error::not_found`] that's been confirmed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// Nobody's signed in, so nothing was asked.
    NotSignedIn,
    /// Another account took over while a screen's request was under way: the answer is nobody's now.
    AccountChanged,
    /// The server wasn't there to answer. `sent`: it may have had the request, and done it, all the same.
    OutOfReach { why: Why, sent: bool },
    /// The server's own refusal, in its own words.
    Refused { code: i64, message: String },
    /// An HTTP error that isn't one of [`UNAVAILABLE`](super::UNAVAILABLE).
    Http(u16),
    /// No `/auth/login`, or a web page in its place (LMS): the server hasn't got Navidrome's own API.
    NotNavidrome,
    /// Navidrome's own API turned it down (HTTP 4xx): asking again won't help.
    NativeRefused(u16),
    /// Answered, but not whole: a list with rows missing, or a reply without what was asked for.
    Incomplete(&'static str),
    /// Not there for this login (a kid's rules), though the server may have it.
    Hidden,
    /// The guest account changes nothing on the server.
    ReadOnly,
    /// A kid's or guest's login: what the server says to it has to go through their rules first.
    Limited,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    /// The address can't be read as one.
    BadAddress,
    Connect,
    Timeout,
    /// The line broke.
    Broken(String),
    /// There's no secure connection to be had, and what was said about it.
    Tls(Tls, String),
    /// A redirect from https to http, which would have shown the login to anyone listening.
    Downgrade,
    /// A proxy whose server is down or restarting (HTTP 502 to 504).
    Proxy(u16),
    /// A web page: a hotel's Wi-Fi, or something else at that address.
    WebPage,
    /// A reply cut short, or not one at all.
    Garbled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tls {
    /// The server wants a certificate of ours: it got none, or won't take the one it got.
    Ours,
    /// The server's own doesn't hold.
    Theirs,
    Other,
}

/// Subsonic's and OpenSubsonic's codes about the login rather than the request.
const LOGIN: std::ops::RangeInclusive<i64> = 40..=50;

impl Error {
    pub(crate) fn of(why: Why) -> Error {
        Error::OutOfReach { why, sent: true }
    }

    /// Nothing answered, or not the server. It says nothing about the request: ask again later.
    pub fn out_of_reach(&self) -> bool {
        matches!(self, Error::OutOfReach { .. })
    }

    /// The server says there's no such thing (Subsonic's code 70).
    pub fn not_found(&self) -> bool {
        matches!(self, Error::Refused { code: 70, .. })
    }

    /// What a page shows is no longer there for whoever's looking.
    pub fn gone(&self) -> bool {
        self.not_found() || *self == Error::Hidden
    }

    /// The server itself turned the request down, for a reason that isn't the login: it'd say so again, so
    /// something waiting to be sent can be dropped. False for everything unknown.
    pub fn refused_for_good(&self) -> bool {
        matches!(self, Error::Refused { code, .. } if !LOGIN.contains(code))
    }

    /// The login won't do: a wrong password, a kind of login it doesn't take, or a bad API key.
    pub fn login_refused(&self) -> bool {
        matches!(self, Error::Refused { code: 40 | 41 | 42 | 44, .. })
    }

    /// A write may have been done although it failed, so compare before doing it again.
    pub fn maybe_done(&self) -> bool {
        match self {
            Error::OutOfReach { sent, .. } => *sent,
            Error::Http(code) => *code >= 500,
            _ => false,
        }
    }
}

/// For logs. Screens word it themselves, translated.
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotSignedIn => f.write_str("Not logged in"),
            Error::AccountChanged => f.write_str("signed in as someone else"),
            Error::OutOfReach { why, .. } => match why {
                Why::BadAddress => f.write_str("not a server address"),
                Why::Connect => f.write_str("couldn't connect"),
                Why::Timeout => f.write_str("no answer in time"),
                Why::Broken(why) | Why::Tls(_, why) => f.write_str(why),
                Why::Downgrade => f.write_str("The server redirects from https to http"),
                Why::Proxy(code) => write!(f, "HTTP {code}"),
                Why::WebPage => f.write_str("a web page answered instead of the server"),
                Why::Garbled => f.write_str("unreadable reply"),
            },
            Error::Refused { message, .. } => f.write_str(message),
            Error::Http(code) | Error::NativeRefused(code) => write!(f, "HTTP {code}"),
            Error::NotNavidrome => f.write_str("not a Navidrome server"),
            Error::Incomplete(what) => write!(f, "incomplete reply: {what}"),
            Error::Hidden => f.write_str("not available"),
            Error::ReadOnly => f.write_str("the guest account is read-only"),
            Error::Limited => f.write_str("not for a kid's or guest's login"),
        }
    }
}

impl std::error::Error for Error {}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(code: i64) -> Error {
        Error::Refused { code, message: "no".into() }
    }

    #[test]
    fn only_the_servers_own_refusal_drops_what_waits() {
        for code in [0, 10, 70] {
            assert!(refused(code).refused_for_good(), "{code}");
        }
        // About the login, API keys included (44): a new password makes it work.
        for code in 40..=50 {
            assert!(!refused(code).refused_for_good(), "{code}");
        }
        let kept = [
            Error::of(Why::Proxy(502)),
            Error::of(Why::WebPage),
            Error::of(Why::Timeout),
            Error::Http(500),
            Error::Http(429),
            Error::Http(403),
            Error::Incomplete("playlist"),
            Error::AccountChanged,
            Error::NotSignedIn,
        ];
        for e in kept {
            assert!(!e.refused_for_good() && !e.gone(), "{e:?}");
        }
    }

    #[test]
    fn code_70_is_not_found() {
        assert!(refused(70).not_found() && refused(70).gone());
        assert!(!refused(0).not_found() && !Error::Http(404).not_found() && !Error::Hidden.not_found());
    }

    #[test]
    fn says_whether_a_write_may_have_been_done() {
        assert!(Error::of(Why::Timeout).maybe_done() && Error::of(Why::Proxy(504)).maybe_done());
        assert!(!Error::OutOfReach { why: Why::Connect, sent: false }.maybe_done());
        assert!(!refused(0).maybe_done());
    }
}
