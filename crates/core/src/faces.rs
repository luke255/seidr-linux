//! Somebody's picture and colour, as the rest of the server sees them, and the colour behind an initial. Android's
//! `Avatar.kt` and `Avatars.kt`.

use std::collections::BTreeMap;

use crate::palette::Choice;
use crate::server::model::Playlist;
use crate::synced::{self, List};

/// Told apart at a glance, for whoever hasn't chosen a colour that has a hue.
const INITIALS: [Choice; 8] = [
    Choice::Red,
    Choice::Amber,
    Choice::Emerald,
    Choice::Sky,
    Choice::Violet,
    Choice::Pink,
    Choice::Teal,
    Choice::Orange,
];

fn chosen(theme: Option<&str>) -> Option<Choice> {
    theme.map(Choice::from_key).filter(|c| c.hue().is_some())
}

/// An account of this computer's: the colour they chose, else one for their place among the accounts, so no two match.
pub fn account_colour(theme: Option<&str>, place: usize) -> Choice {
    chosen(theme).unwrap_or(INITIALS[place % INITIALS.len()])
}

/// Anybody else's: the same on every device, so it goes by the name.
pub fn user_colour(theme: Option<&str>, name: &str) -> Choice {
    // As Java hashes a string, wrapping round.
    let hash = key(name).encode_utf16().fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(i32::from(c)));
    chosen(theme).unwrap_or(INITIALS[hash.rem_euclid(INITIALS.len() as i32) as usize])
}

/// What's drawn with no picture.
pub fn initial(name: &str) -> String {
    name.trim().chars().next().map_or_else(|| "?".to_owned(), |c| c.to_uppercase().collect())
}

/// Somebody on the server.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Face {
    /// The cover id of their picture.
    pub cover: Option<String>,
    /// A key of [`Choice`]'s, or one we don't know.
    pub theme: Option<String>,
}

/// How [`faces`] names people.
pub fn key(name: &str) -> String {
    name.trim().to_lowercase()
}

/// The profile lists of `owner`, the oldest first: that's the one that counts.
pub fn profiles<'a>(all: &'a [Playlist], owner: &str) -> Vec<&'a Playlist> {
    let mut mine: Vec<_> = all
        .iter()
        .filter(|p| List::of(&p.name) == Some(List::Profile))
        .filter(|p| p.owner.as_deref().is_some_and(|o| key(o) == key(owner)))
        .collect();
    mine.sort_by(|a, b| a.created.cmp(&b.created));
    mine
}

/// Everybody with a picture or a colour, from all the playlists there are.
pub fn faces(all: &[Playlist]) -> BTreeMap<String, Face> {
    let owners = all.iter().filter(|p| List::of(&p.name) == Some(List::Profile)).filter_map(|p| p.owner.as_deref());
    let face = |owner: &str| {
        let list = *profiles(all, owner).first()?;
        let comment = list.comment.as_deref();
        let set = synced::read(List::Profile, comment);
        Some(Face {
            cover: list.cover_art.clone().filter(|_| synced::has_picture(comment)),
            theme: set.get(synced::THEME).and_then(|t| t.value.as_word()).map(str::to_owned),
        })
    };
    owners.filter_map(|owner| Some((key(owner), face(owner)?))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(name: &str, owner: &str, created: &str, comment: &str) -> Playlist {
        Playlist {
            id: created.into(),
            name: name.into(),
            owner: Some(owner.into()),
            created: Some(created.into()),
            comment: Some(comment.into()),
            cover_art: Some(format!("pl-{created}")),
            ..Playlist::default()
        }
    }

    #[test]
    fn an_initial_is_on_the_colour_they_chose_or_one_of_eight() {
        assert_eq!(account_colour(Some("teal"), 0), Choice::Teal);
        for none in [None, Some("system"), Some("neutral"), Some("plaid")] {
            assert_eq!(
                [0, 1, 7, 8].map(|n| account_colour(none, n)),
                [Choice::Red, Choice::Amber, Choice::Orange, Choice::Red]
            );
        }
        // By Java's hashCode() these are 113631, 93902954 and -889734114.
        assert_eq!([" Sam ", "björn", "guest one"].map(|n| user_colour(None, n)), [7, 2, 6].map(|n| INITIALS[n]));
        assert_eq!(user_colour(None, "sam"), user_colour(None, "SAM"));
        assert_eq!(user_colour(Some("lime"), "sam"), Choice::Lime);
        assert_eq!([initial(" åsa"), initial("ßen"), initial(" ")], ["Å", "SS", "?"]);
    }

    #[test]
    fn a_face_is_the_oldest_lists_if_it_says_there_is_one() {
        let with = r#"{"v":1,"at":5,"set":{"picture":{"v":true,"t":5},"theme":{"v":"pink","t":5}}}"#;
        let without = r#"{"v":1,"at":5,"set":{"picture":{"v":false,"t":5}}}"#;
        let all = [
            list("Seidr: Profile", "Sam", "2026-02", without),
            list("Seidr: Profile", "sam ", "2026-01", with),
            list("Seidr: Profile", "ann", "2026-03", without),
            // From before there were settings: it was made for its picture.
            list("Seidr: Profile", "bob", "2026-04", ""),
            list("Mornings", "dan", "2026-05", with),
        ];
        let found = faces(&all);
        let face = |cover: Option<&str>, theme: Option<&str>| Face {
            cover: cover.map(str::to_owned),
            theme: theme.map(str::to_owned),
        };
        assert_eq!(found.keys().collect::<Vec<_>>(), ["ann", "bob", "sam"]);
        assert_eq!(found["sam"], face(Some("pl-2026-01"), Some("pink")));
        assert_eq!((&found["ann"], &found["bob"]), (&face(None, None), &face(Some("pl-2026-04"), None)));
        assert_eq!(profiles(&all, "SAM").len(), 2);
    }
}
