//! The visualiser's rules: which preset's next (`run`), how well it's drawn (`autotune`) and when (`pace`), what's over it,
//! and how the logos move (`logo`). What draws is `crates/visualiser`.

pub mod autotune;
pub mod logo;
pub mod pace;
pub mod run;

use std::collections::BTreeSet;

use crate::kids::KidRules;
use crate::queue::Queue;
use crate::server::model::Playlist;

/// Over the picture, with none to begin with. Up goes on to the next and down back, both round through none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    /// The preset's name, with its buttons.
    Preset,
    Track,
    /// Only while a playlist with a picture of its own is playing.
    Playlist,
    Lyrics,
    Queue,
    Logo,
}

impl Page {
    pub const ALL: [Page; 6] = [Page::Preset, Page::Track, Page::Playlist, Page::Lyrics, Page::Queue, Page::Logo];

    /// The one after `from`, or before it.
    pub fn turn(from: Option<Page>, on: bool, playlist: bool) -> Option<Page> {
        let ring: Vec<_> = std::iter::once(None).chain(Page::ALL.map(Some)).collect();
        let mut at = ring.iter().position(|p| *p == from).unwrap_or(0);
        loop {
            at = (at + if on { 1 } else { ring.len() - 1 }) % ring.len();
            if playlist || ring[at] != Some(Page::Playlist) {
                return ring[at];
            }
        }
    }

    /// The song, its cover and how far it's got show in the corner, whoever wants them there (`always`) or not.
    pub fn has_card(page: Option<Page>, always: bool) -> bool {
        // These say it themselves.
        !matches!(page, Some(Page::Track | Page::Queue)) && (always || page == Some(Page::Preset))
    }
}

/// A preset's name: its file's, without `.milk`.
pub fn name(path: &str) -> &str {
    let file = path.rsplit('/').next().unwrap_or(path);
    file.strip_suffix(".milk").unwrap_or(file)
}

/// Its folders in the pack: `Sparkle / Explosions`.
pub fn folder(path: &str) -> String {
    path.rsplit_once('/').map_or(String::new(), |(folders, _)| folders.replace('/', " / "))
}

/// The playing playlist's own picture (a cover id), if it has one that may show. Where this login lists the playlist and
/// the server can be asked, that wins, so a picture changed meanwhile follows. Otherwise it's the one the queue came with.
pub fn playlist_picture(
    queue: &Queue,
    pictured: &BTreeSet<String>,
    asks: bool,
    playlists: &[Playlist],
    kid: Option<&KidRules>,
) -> Option<String> {
    let playing = queue.context()?;
    let id = playing.ctx_playlist.as_ref()?;
    if let Some(listed) = playlists.iter().find(|p| &p.id == id).filter(|_| asks) {
        return listed.cover_art.clone().filter(|_| pictured.contains(id));
    }
    playing.ctx_art.clone().filter(|art| kid.is_none_or(|k| k.cover_allowed(art)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kids::KidLists;
    use crate::queue::{Context, Keys};
    use crate::server::model::Song;

    // VisPageTest
    #[test]
    fn turns_through_every_page_and_none() {
        assert_eq!(Page::turn(None, true, true), Some(Page::Preset));
        assert_eq!(Page::turn(Some(Page::Track), true, true), Some(Page::Playlist));
        assert_eq!(Page::turn(Some(Page::Logo), true, true), None);
        assert_eq!(Page::turn(None, false, true), Some(Page::Logo));
    }

    #[test]
    fn passes_the_playlists_page_when_it_has_no_picture() {
        assert_eq!(Page::turn(Some(Page::Track), true, false), Some(Page::Lyrics));
        assert_eq!(Page::turn(Some(Page::Lyrics), false, false), Some(Page::Track));
        assert_eq!(Page::turn(Some(Page::Playlist), true, false), Some(Page::Lyrics));
        assert_eq!(Page::turn(Some(Page::Playlist), false, false), Some(Page::Track));
    }

    // VIS-104
    #[test]
    fn the_card_shows_where_nothing_else_says_it() {
        assert!(Page::has_card(None, true) && !Page::has_card(None, false));
        assert!(Page::has_card(Some(Page::Preset), false) && !Page::has_card(Some(Page::Lyrics), false));
        assert!(!Page::has_card(Some(Page::Track), true) && !Page::has_card(Some(Page::Queue), true));
    }

    #[test]
    fn a_presets_name_and_folders() {
        assert_eq!(name("Sparkle/Explosions/Geiss - Bang.milk"), "Geiss - Bang");
        assert_eq!(folder("Sparkle/Explosions/Geiss - Bang.milk"), "Sparkle / Explosions");
        assert_eq!((name("x.milk"), folder("x.milk").as_str()), ("x", ""));
    }

    // PlaylistPictureTest
    fn playing(playlist: Option<&str>, art: Option<&str>) -> Queue {
        let mut queue = Queue::default();
        let from = Context { name: "Mix".into(), playlist: playlist.map(Into::into), art: art.map(Into::into) };
        let song = Song { id: "s1".into(), title: "Song".into(), ..Song::default() };
        queue.start(Keys::new(1).context(&[song], &from), Some(0), None, &mut |_| 0);
        queue
    }

    fn mine() -> [Playlist; 1] {
        [Playlist { id: "p1".into(), name: "Mix".into(), cover_art: Some("pl-p1_new".into()), ..Playlist::default() }]
    }

    #[test]
    fn what_the_server_says_wins() {
        let (queue, own, none) =
            (playing(Some("p1"), Some("pl-p1_old")), BTreeSet::from(["p1".into()]), BTreeSet::new());
        assert_eq!(playlist_picture(&queue, &own, true, &mine(), None).as_deref(), Some("pl-p1_new"));
        assert_eq!(playlist_picture(&queue, &none, true, &mine(), None), None);
        // Signed out, another login's playlist, or a server that can't say: the queue's.
        assert_eq!(playlist_picture(&queue, &none, false, &[], None).as_deref(), Some("pl-p1_old"));
        assert_eq!(playlist_picture(&queue, &none, true, &[], None).as_deref(), Some("pl-p1_old"));
        assert_eq!(playlist_picture(&queue, &none, false, &mine(), None).as_deref(), Some("pl-p1_old"));
    }

    #[test]
    fn no_playlist_no_page() {
        assert_eq!(playlist_picture(&playing(None, None), &BTreeSet::from(["p1".into()]), true, &mine(), None), None);
        assert_eq!(playlist_picture(&playing(Some("p1"), None), &BTreeSet::new(), false, &[], None), None);
        assert_eq!(playlist_picture(&Queue::default(), &BTreeSet::new(), true, &mine(), None), None);
    }

    #[test]
    fn kids_see_only_chosen_pictures() {
        let queue = playing(Some("p1"), Some("pl-p1_old"));
        let allowed = KidRules::new(KidLists { pictures: vec!["p1".into()], ..KidLists::default() });
        let not = KidRules::new(KidLists::default());
        let picture = |kid| playlist_picture(&queue, &BTreeSet::new(), false, &[], Some(kid));
        assert_eq!(picture(&allowed).as_deref(), Some("pl-p1_old"));
        assert_eq!(picture(&not), None);
    }
}
