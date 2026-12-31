//! Which of the server's playlists show. Every list, search and picker starts from this.

use std::collections::BTreeSet;

use jiff::civil::Date;

use crate::folders::{Listed, Tree};
use crate::kids::{KidRules, is_kids_list};
use crate::names::{is_bad_list, is_hidden};
use crate::server::model::Playlist;
use crate::wrapped::{self, Wrapped};

/// What Settings can bring back. Each is a person's own; off to begin with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Show {
    /// "Seidr: Kids …". Never for a kid.
    pub kids: bool,
    /// "Bad: …". Never for a kid.
    pub bad: bool,
    /// Other people's private ones, which the server gives an admin.
    pub others_private: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shelf {
    pub playlists: Vec<Playlist>,
    /// The user's own, newest year first. None of them is among the playlists: they're in a folder of their own
    /// (`wrapped::folder`).
    pub wrapped: Vec<Wrapped>,
    /// Which of `playlists` are folders, and what's in them, by the names the server has. In `playlists` each goes by its
    /// own name.
    pub folders: Tree,
}

/// Somebody else's, whether they share it or an admin's just able to see it.
pub fn is_others(p: &Playlist, user: &str) -> bool {
    !p.owned_by(user)
}

/// `listed`: what's in each folder. `chosen`: which have a picture of their own.
#[allow(clippy::too_many_arguments)]
pub fn shelve(
    all: &[Playlist],
    listed: &Listed,
    chosen: &BTreeSet<String>,
    user: &str,
    show: Show,
    kid: Option<&KidRules>,
    today: Date,
) -> Shelf {
    let extra = wrapped::extras(all, user);
    let for_kid = |p: Playlist| match kid {
        Some(rules) => rules.playlist(p),
        None => Some(p),
    };
    let (mut shelf, mut shown) = (Shelf::default(), vec![]);
    for p in all.iter().filter(|p| !extra.contains(&p.id)) {
        let others = is_others(p, user);
        if let Some(year) = wrapped::read(p, today).filter(|_| !others)
            && let Some(playlist) = for_kid(year.playlist)
        {
            shelf.wrapped.push(Wrapped { playlist, ..year });
        }
        let hidden = is_hidden(&p.name)
            || (is_kids_list(&p.name) && (!show.kids || kid.is_some()))
            || (is_bad_list(&p.name) && (!show.bad || kid.is_some()))
            || (others && !p.public && !show.others_private);
        if !hidden {
            shown.push(p.clone());
        }
    }
    shelf.folders = Tree::new(&shown, listed).with_pictures(chosen);
    for p in shown {
        // Someone else's is theirs to look at, whatever this login may see.
        if wrapped::read(&p, today).is_some() {
            continue;
        }
        let p = Playlist { name: shelf.folders.short(&p.id), cover_art: shelf.folders.cover(&p.id), ..p };
        shelf.playlists.extend(for_kid(p));
    }
    shelf.wrapped.sort_by_key(|w| std::cmp::Reverse(w.year));
    shelf
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;

    use super::*;

    const STATS: &str = r#"{"wrapped":1,"minutes":10}"#;

    fn p(name: &str, owner: &str) -> Playlist {
        Playlist { id: name.into(), name: name.into(), owner: Some(owner.into()), ..Playlist::default() }
    }

    fn public(p: Playlist) -> Playlist {
        Playlist { public: true, ..p }
    }

    fn wrapped(year: i16, user: &str) -> Playlist {
        Playlist { comment: Some(STATS.into()), ..public(p(&wrapped::name_for(year, user), user)) }
    }

    fn names(all: &[Playlist], show: Show, kid: Option<&KidRules>, today: Date) -> Vec<String> {
        shelve(all, &Listed::new(), &BTreeSet::new(), "robin", show, kid, today)
            .playlists
            .into_iter()
            .map(|p| p.name)
            .collect()
    }

    const TODAY: Date = date(2027, 1, 31);

    #[test]
    fn our_own_messages_never_show() {
        let ours = ["Seidr: Listening", "Seidr: Profile", "Seidr: Settings", "Seidr: Queue"].map(|n| p(n, "robin"));
        let every = Show { kids: true, bad: true, others_private: true };
        assert!(names(&ours, every, None, TODAY).is_empty());
    }

    #[test]
    fn kids_bad_and_others_private_lists_each_have_a_switch() {
        let all = [p("Mine", "ROBIN"), p("Seidr: Kids Approved", "robin"), p("Bad: Art", "robin"), p("Hers", "alex")];
        let all = [&all[..], &[public(p("Shared", "alex"))]].concat();
        assert_eq!(names(&all, Show::default(), None, TODAY), ["Mine", "Shared"]);
        let kids = Show { kids: true, ..Show::default() };
        assert_eq!(names(&all, kids, None, TODAY), ["Mine", "Seidr: Kids Approved", "Shared"]);
        let bad = Show { bad: true, ..Show::default() };
        assert_eq!(names(&all, bad, None, TODAY), ["Mine", "Bad: Art", "Shared"]);
        let others = Show { others_private: true, ..Show::default() };
        assert_eq!(names(&all, others, None, TODAY), ["Mine", "Hers", "Shared"]);
        // Whatever the switches say.
        let every = Show { kids: true, bad: true, others_private: false };
        assert_eq!(names(&all, every, Some(&KidRules::default()), TODAY), ["Mine", "Shared"]);
    }

    #[test]
    fn every_wrapped_is_kept_from_the_playlists() {
        let all = [wrapped(2025, "robin"), wrapped(2026, "robin"), wrapped(2026, "alex")];
        assert!(names(&all, Show::default(), None, TODAY).is_empty());
        let years: Vec<_> =
            shelve(&all, &Listed::new(), &BTreeSet::new(), "Robin", Show::default(), None, TODAY).wrapped;
        assert_eq!(years.iter().map(|w| w.year).collect::<Vec<_>>(), [2026, 2025]);
        assert_eq!(years[0].playlist.name, "Wrapped! 2026");
    }

    #[test]
    fn one_still_being_made_or_made_twice_doesnt_show() {
        let ours = |id: &str, stats: &str| {
            let comment = format!(r#"{{"by":"seidr"{stats}}}"#);
            Playlist { id: id.into(), comment: Some(comment), ..wrapped(2026, "robin") }
        };
        let done = r#","wrapped":1,"minutes":5"#;
        let shelf = shelve(
            &[ours("c", ""), ours("b", done), ours("a", done)],
            &Listed::new(),
            &BTreeSet::new(),
            "robin",
            Show::default(),
            None,
            TODAY,
        );
        assert!(shelf.playlists.is_empty());
        assert_eq!(shelf.wrapped.iter().map(|w| w.playlist.id.as_str()).collect::<Vec<_>>(), ["a"]);
    }

    #[test]
    fn named_like_one_but_not_one_stays_an_ordinary_playlist() {
        let odd = public(p("Seidr: Wrapped! 2026 (robin)", "alex"));
        assert_eq!(names(&[odd], Show::default(), None, TODAY), ["Seidr: Wrapped! 2026 (robin)"]);
    }
}
