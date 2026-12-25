//! Share a log: what's taken out of it, so it can be posted in public. Android's rules in Android's order, and this
//! computer's own names besides.

use std::sync::LazyLock;

use regex::{Captures, Regex};

pub const FILE_NAME: &str = "seidr-log.txt";
/// As many as are shown and shared.
pub const LINES: usize = 4000;

const GITHUB: [&str; 4] =
    ["github.com", "api.github.com", "objects.githubusercontent.com", "raw.githubusercontent.com"];
const HIDDEN: &str = "${1}<hidden>";

fn made(re: &str) -> Regex {
    Regex::new(re).expect("written here, and used by the tests")
}

static SECRET: LazyLock<Regex> =
    LazyLock::new(|| made(r#"(?i)([?&;](?:u|p|t|s|jwt|token|salt|password|apikey|p12)=)[^&\s"'<>]+"#));
static HEADER: LazyLock<Regex> = LazyLock::new(|| made(r"(?i)((?:x-nd-)?authorization:\s*)\S+(?:\s+\S+)?"));
static JWT: LazyLock<Regex> = LazyLock::new(|| made(r"eyJ[\w-]{5,}\.[\w-]{5,}\.[\w-]+"));
static URL: LazyLock<Regex> = LazyLock::new(|| made(r#"(?i)\b((?:https?|wss?)://)([^\s/"'<>?#]+)"#));
static EMAIL: LazyLock<Regex> = LazyLock::new(|| made(r"[\w.+-]+@[\w-]+(?:\.[\w-]+)+"));
static BUS: LazyLock<Regex> = LazyLock::new(|| {
    made(r#"\b(?:unix|tcp|nonce-tcp|unixexec):(?:path|abstract|dir|tmpdir|runtime|host|guid)=[^\s"']+"#)
});
static BLUETOOTH: LazyLock<Regex> = LazyLock::new(|| made(r"(?i)(?:[0-9a-f]{2}[:_-]){5}[0-9a-f]{2}"));
static IPV4: LazyLock<Regex> = LazyLock::new(|| made(r"(?:[0-9]{1,3}\.){3}[0-9]{1,3}"));
// Four or more colons, or a "::": a log's own timestamps (12:34:56) have two.
static IPV6: LazyLock<Regex> = LazyLock::new(|| made(r"(?i)(?:[0-9a-f]{1,4}:){4,7}[0-9a-f]{1,4}"));
static IPV6_SHORT: LazyLock<Regex> = LazyLock::new(|| {
    made(
        r"(?i)[0-9a-f]{1,4}(?::[0-9a-f]{1,4})*::(?:[0-9a-f]{1,4}(?::[0-9a-f]{1,4})*)?|::[0-9a-f]{1,4}(?::[0-9a-f]{1,4})*",
    )
});

/// `label` for each match that `whole` says stands by itself, given the characters on either side and what's after.
fn swap(text: &str, re: &Regex, label: &str, whole: impl Fn(Option<char>, &str) -> bool) -> String {
    let (mut out, mut done, mut from) = (String::with_capacity(text.len()), 0, 0);
    while let Some(m) = re.find_at(text, from) {
        if !m.is_empty() && whole(text[..m.start()].chars().next_back(), &text[m.end()..]) {
            out.push_str(&text[done..m.start()]);
            out.push_str(label);
            (done, from) = (m.end(), m.end());
        } else {
            // There may be one a character further on.
            let Some(next) = text[m.start()..].chars().next() else { break };
            from = m.start() + next.len_utf8();
        }
    }
    out.push_str(&text[done..]);
    out
}

fn word(c: Option<char>) -> bool {
    c.is_some_and(|c| c.is_alphanumeric() || c == '_')
}

/// Only what lets somebody in: passwords, tokens and salts, wherever they are.
pub fn hide_secrets(text: &str) -> String {
    let out = SECRET.replace_all(text, HIDDEN);
    let out = HEADER.replace_all(&out, HIDDEN);
    JWT.replace_all(&out, "<token>").into_owned()
}

/// Takes out logins, addresses and names. `known` is exact words (the server's address, usernames, device names) and what
/// goes in place of each: they're matched whole, ignoring case.
pub fn redact(text: &str, known: &[(String, &'static str)]) -> String {
    let mut known: Vec<_> = known.iter().filter(|(k, _)| !k.trim().is_empty()).collect();
    // Longest first, so a full address goes before the host inside it.
    known.sort_by_key(|(k, _)| std::cmp::Reverse(k.chars().count()));
    let mut out = text.to_owned();
    for (value, label) in known {
        let Ok(re) = Regex::new(&format!("(?i){}", regex::escape(value))) else { continue };
        out = swap(&out, &re, label, |before, after| {
            !before.is_some_and(char::is_alphanumeric) && !after.chars().next().is_some_and(char::is_alphanumeric)
        });
    }
    out = hide_secrets(&out);
    out = URL
        .replace_all(&out, |m: &Captures<'_>| {
            let after_login = m[2].rsplit('@').next().unwrap_or_default();
            let host = after_login.split(':').next().unwrap_or_default().to_lowercase();
            let kept = GITHUB.contains(&host.as_str()) || host == "<server>";
            format!("{}{}", &m[1], if kept { after_login } else { "<host>" })
        })
        .into_owned();
    out = EMAIL.replace_all(&out, "<email>").into_owned();
    out = BUS.replace_all(&out, "<bus>").into_owned();
    let hex = |c: Option<char>| c.is_some_and(|c| c.is_ascii_hexdigit() || c == ':');
    out = swap(&out, &BLUETOOTH, "<bluetooth>", |before, after| !hex(before) && !hex(after.chars().next()));
    // One at the end of a sentence too, which Android leaves in.
    out = swap(&out, &IPV4, "<ip>", |before, after| {
        let mut after = after.chars();
        let (first, second) = (after.next(), after.next());
        let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
        !digit(before) && before != Some('.') && !digit(first) && !(first == Some('.') && digit(second))
    });
    let apart = |before: Option<char>, after: &str| {
        let next = after.chars().next();
        !word(before) && before != Some(':') && !word(next) && next != Some(':')
    };
    out = swap(&out, &IPV6, "<ip>", apart);
    // A lone "::" is no address.
    swap(&out, &IPV6_SHORT, "<ip>", apart)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(text: &str) -> String {
        let known = [
            ("https://music.example.org", "<server>"),
            ("music.example.org", "<server>"),
            ("alice", "<user>"),
            ("bobby", "<kid>"),
            ("Alice's Fold", "<device>"),
        ];
        redact(text, &known.map(|(k, l)| (k.to_owned(), l)))
    }

    // LogExportTest, by its own names.
    #[test]
    fn known_values_go_whole_and_ignoring_case() {
        assert_eq!(r("playing for Alice from Alice's Fold"), "playing for <user> from <device>");
        assert_eq!(r("bobby and bobbysox"), "<kid> and bobbysox");
        assert_eq!(r("connect to https://music.example.org/rest/ping.view"), "connect to <server>/rest/ping.view");
    }

    #[test]
    fn auth_params_and_tokens_are_hidden() {
        let out = r("GET https://music.example.org/rest/stream.view?id=12&u=alice&t=abc123&s=salt99&v=1.16.1");
        assert_eq!(out, "GET <server>/rest/stream.view?id=12&u=<user>&t=<hidden>&s=<hidden>&v=1.16.1");
        assert_eq!(r("Authorization: Bearer abc.def x"), "Authorization: <hidden> x");
        assert_eq!(r("jwt eyJhbGciOiJIUzI1.eyJzdWIiOiJ4In0.sig-abc end"), "jwt <token> end");
        assert_eq!(r("?password=hunter2"), "?password=<hidden>");
    }

    #[test]
    fn unknown_hosts_and_addresses_are_hidden() {
        assert_eq!(r("failed: https://other.ts.net:4533/rest"), "failed: https://<host>/rest");
        assert_eq!(r("https://user:pw@host.lan/x"), "https://<host>/x");
        assert_eq!(r("Failed to connect to 192.168.1.20:4533"), "Failed to connect to <ip>:4533");
        assert_eq!(r("from /fe80::1c2b:3aff:fe4d:5e6f port"), "from /<ip> port");
        assert_eq!(r("addr 2001:db8:85a3:0:0:8a2e:370:7334"), "addr <ip>");
        assert_eq!(r("mail someone@example.com"), "mail <email>");
    }

    #[test]
    fn github_and_ordinary_log_text_stay() {
        for line in [
            "11-18 12:34:56.789  1234  5678 I Sync    : pass: ok=3 unchanged=40 failed=0 v1.6.12",
            "https://github.com/luke255/seidr/releases",
            "at eu.bradshaw.seidr.Foo.bar(Foo.kt:12)",
            "projectM::Engine::render",
            "12-25 10:02:03.456 W seidr_engine::live: a :: b",
        ] {
            assert_eq!(r(line), line);
        }
    }

    #[test]
    fn nothing_secret_survives_a_realistic_line() {
        let out = r(
            "W Playback: error on 42: HttpDataSourceException: https://music.example.org/rest/stream.view?u=alice&p=enc:7365637265&f=json from 10.0.0.5",
        );
        for secret in ["alice", "music.example.org", "7365637265", "10.0.0.5"] {
            assert!(!out.contains(secret), "{secret}");
        }
        assert!(out.contains("error on 42"));
    }

    // SET-127, what Linux adds.
    #[test]
    fn this_computers_own() {
        let known = [("/var/home/ann", "<home>"), ("ann", "<user>"), ("annsbox", "<device>"), ("Anné", "<kid>")];
        let known = known.map(|(k, l)| (k.to_owned(), l));
        let r = |text| redact(text, &known);
        assert_eq!(r("in /var/home/ann/.cache/x on annsbox"), "in <home>/.cache/x on <device>");
        assert_eq!(r("/run/user/ann ANNÉ anné2"), "/run/user/<user> <kid> anné2");
        assert_eq!(r("at unix:path=/run/user/1000/bus,guid=ab12 now"), "at <bus> now");
        assert_eq!(r("/org/bluez/hci0/dev_AA_BB_CC_DD_EE_0F gone"), "/org/bluez/hci0/dev_<bluetooth> gone");
        assert_eq!(r("AA:bb:CC:dd:EE:0f"), "<bluetooth>");
        assert_eq!(r("It was 192.168.1.20."), "It was <ip>.");
        assert_eq!(r("[::1]:80 and ::1"), "[<ip>]:80 and <ip>");
        assert_eq!(r("version 1.2.3.4.5"), "version 1.2.3.4.5");
    }
}
