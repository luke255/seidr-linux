//! Text as Java treats it, where that differs from Rust: devices only find and recognise each other if both trim,
//! lowercase and cut a name alike.

/// Kotlin's `trim`: also takes U+001C to U+001F, and leaves U+0085.
pub fn trim(s: &str) -> &str {
    s.trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || ('\u{1c}'..='\u{1f}').contains(&c))
}

pub fn is_blank(s: &str) -> bool {
    trim(s).is_empty()
}

/// A username as keys are made from it.
pub fn user_key(name: &str) -> String {
    trim(name).to_lowercase()
}

/// Whether two usernames are one person's: servers take them in any case. Letter by letter, as Android's
/// `equalsIgnoreCase` does, so ß isn't ss.
pub fn same_user(a: &str, b: &str) -> bool {
    let (mut a, mut b) = (trim(a).chars(), trim(b).chars());
    loop {
        match (a.next(), b.next()) {
            (None, None) => return true,
            (Some(x), Some(y)) if x == y || (upper(x) == upper(y)) || lower(upper(x)) == lower(upper(y)) => {}
            _ => return false,
        }
    }
}

/// Java looks at one UTF-16 unit at a time, so letters beyond the first plane have only one case.
fn upper(c: char) -> char {
    let mut up = c.to_uppercase();
    match (up.next(), up.next()) {
        (Some(u), None) if c.len_utf16() == 1 => u,
        _ => c,
    }
}

fn lower(c: char) -> char {
    if c == 'İ' {
        return 'i';
    }
    let mut low = c.to_lowercase();
    match (low.next(), low.next()) {
        (Some(l), None) if c.len_utf16() == 1 => l,
        _ => c,
    }
}

/// The first `units` of its UTF-16; a pair cut in half becomes "?", as Java writes it.
pub fn cut(s: &str, units: usize) -> String {
    let mut out = String::new();
    let mut left = units;
    for c in s.chars() {
        match left.checked_sub(c.len_utf16()) {
            Some(rest) => {
                left = rest;
                out.push(c);
            }
            None => {
                if left > 0 {
                    out.push('?');
                }
                break;
            }
        }
    }
    out
}

/// Lowercase hex.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().flat_map(|b| [b >> 4, b & 15]).filter_map(|d| char::from_digit(d.into(), 16)).collect()
}

pub fn unhex(s: &str) -> Option<Vec<u8>> {
    let digits: Vec<u8> =
        s.chars().map(|c| c.to_digit(16).and_then(|d| u8::try_from(d).ok())).collect::<Option<_>>()?;
    let (pairs, []) = digits.as_chunks::<2>() else { return None };
    Some(pairs.iter().map(|[a, b]| a << 4 | b).collect())
}

/// How Java orders text: by UTF-16 unit, which puts U+FF5E after an emoji.
pub fn java_order(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}
