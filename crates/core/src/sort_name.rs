//! What a name is sorted by: without a "The" in front, so The Beatles are under B. What's shown never changes. Android's
//! `SortName`, with the same cases.

use std::sync::{PoisonError, RwLock};

/// Navidrome's own list, until the server has said its.
const DEFAULT: &str = "The El La Los Las Le Les Os As O A";

static ARTICLES: RwLock<Option<Vec<String>>> = RwLock::new(None);

/// The server's list of words not to sort by (`ignoredArticles`, spaces between). None: it didn't say. An empty one means none.
pub fn listen(said: Option<&str>) {
    *ARTICLES.write().unwrap_or_else(PoisonError::into_inner) = Some(read(said.unwrap_or(DEFAULT)));
}

fn read(words: &str) -> Vec<String> {
    words.split_whitespace().map(str::to_lowercase).collect()
}

fn with<T>(sort: impl FnOnce(&[String]) -> T) -> T {
    if let Some(articles) = &*ARTICLES.read().unwrap_or_else(PoisonError::into_inner) {
        return sort(articles);
    }
    sort(&read(DEFAULT))
}

/// Compares an album's, artist's or song's names with `names`: nor by any punctuation they start with ("...And Justice for All").
pub fn titles<T>(a: &str, b: &str, names: impl FnOnce(&str, &str) -> T) -> T {
    with(|articles| names(title(a, articles), title(b, articles)))
}

/// The same for playlists'. People put a "!" or "_" in front of those to have them first, so that counts.
pub fn playlists<T>(a: &str, b: &str, names: impl FnOnce(&str, &str) -> T) -> T {
    with(|articles| names(playlist(a, articles), playlist(b, articles)))
}

fn title<'a>(name: &'a str, articles: &[String]) -> &'a str {
    bare(playlist(bare(name), articles))
}

fn playlist<'a>(name: &'a str, articles: &[String]) -> &'a str {
    let trimmed = name.trim_start();
    // "The The" is under T, and a band called just "A" under A.
    let Some((word, rest)) = trimmed.split_once(char::is_whitespace) else { return name };
    let rest = rest.trim_start();
    if rest.is_empty() || !articles.contains(&word.to_lowercase()) { name } else { rest }
}

/// All punctuation ("!!!") stays as it is.
fn bare(name: &str) -> &str {
    let rest = name.trim_start_matches(|c: char| c.is_whitespace() || is_punctuation(c));
    if rest.is_empty() { name } else { rest }
}

/// Unicode's, for what names begin with. Symbols aren't punctuation: "$" may well be an S.
fn is_punctuation(c: char) -> bool {
    match c {
        '$' | '+' | '<' | '=' | '>' | '^' | '`' | '|' | '~' => false,
        '\u{2044}' | '\u{2052}' => false,
        '¡' | '§' | '«' | '¶' | '·' | '»' | '¿' => true,
        '\u{2010}'..='\u{2027}' | '\u{2030}'..='\u{205E}' => true,
        '\u{3001}'..='\u{3003}' | '\u{3008}'..='\u{3011}' | '\u{3014}'..='\u{301F}' | '\u{30FB}' => true,
        // The wide ones are the ASCII ones, moved.
        '\u{FF01}'..='\u{FF5E}' => is_punctuation(char::from(((c as u32) - 0xFF01 + 0x21) as u8)),
        '\u{FF5F}'..='\u{FF65}' => true,
        c => c.is_ascii_punctuation(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn titled(name: &str) -> &str {
        title(name, &read(DEFAULT))
    }

    fn listed(name: &str) -> &str {
        playlist(name, &read(DEFAULT))
    }

    #[test]
    fn the_is_ignored() {
        for (name, by) in [
            ("The Beatles", "Beatles"),
            ("the  Beatles", "Beatles"),
            ("A Perfect Circle", "Perfect Circle"),
            ("Los Fabulosos Cadillacs", "Fabulosos Cadillacs"),
        ] {
            assert_eq!(titled(name), by);
        }
        assert_eq!(listed("The 90s"), "90s");
    }

    #[test]
    fn only_a_whole_word_with_something_after_it() {
        for same in ["Theory of a Deadman", "Thea", "The", "A", "Abba", ""] {
            assert_eq!(titled(same), same);
        }
        assert_eq!(titled("The The"), "The");
        assert_eq!(listed("The "), "The ");
    }

    #[test]
    fn punctuation_in_front_is_ignored_but_not_for_playlists() {
        for (name, by) in [
            ("...And Justice for All", "And Justice for All"),
            ("(What's the Story", "What's the Story"),
            ("The 'Burbs", "Burbs"),
            ("“The Wall", "Wall"),
            ("（Ａ", "Ａ"),
            ("!!!", "!!!"),
            ("$uicideboy$", "$uicideboy$"),
        ] {
            assert_eq!(titled(name), by);
        }
        assert_eq!(listed("!First"), "!First");
    }

    #[test]
    fn the_servers_own_list_wins() {
        assert_eq!(title("Die Ärzte", &read("Die Der Das")), "Ärzte");
        assert_eq!(title("The Beatles", &read("Die Der Das")), "The Beatles");
        assert_eq!(title("The Beatles", &read("")), "The Beatles");
    }

    #[test]
    fn sorts() {
        let mut names = ["Los Lobos", "Cher", "The Beatles", "ABBA"];
        names.sort_by(|a, b| titles(a, b, Ord::cmp));
        assert_eq!(names, ["ABBA", "The Beatles", "Cher", "Los Lobos"]);
    }
}
