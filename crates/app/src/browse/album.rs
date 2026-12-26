//! An album's page.

use std::{cell::RefCell, rc::Rc};

use seidr_core::{
    load::{Load, Page as Which},
    picture_card::{Card, named},
    server::{Error, model::Album},
    star::Starrable,
    sync::{Source, SourceType},
};
use seidr_i18n::tr;

use super::{
    collection::{self, Collection},
    line::{self, Line},
    play::From,
    songs,
};
use crate::{backend, page::Page, picture_card, window::Window};

struct AlbumPage {
    id: String,
    base: Rc<Collection>,
    shown: RefCell<Load<Album>>,
}

pub fn album(window: &Window, id: &str) -> Page {
    let (page, base) = Collection::new(window, tr!(search_kind_album), false, true);
    let this = Rc::new(AlbumPage { id: id.to_owned(), base, shown: RefCell::new(Load::Loading) });
    if let Ok(engine) = backend::engine() {
        // One that's downloaded is looked at again; one that isn't, isn't.
        engine.bus.sync_source(&format!("album:{id}"));
    }
    let here = id.to_owned();
    this.base.show_listeners(Rc::new(move |others| others.from_album(&here)));
    collection::keep_fresh(&page, &this, |this| &this.base.going, Which::Other, None, load);
    page
}

fn load(this: &Rc<AlbumPage>, quiet: bool) {
    let (Ok(engine), Some(page)) = (backend::engine(), this.base.page.upgrade()) else { return };
    page.set_refreshing(!quiet && this.shown.borrow().ready().is_some());
    let (library, id) = (engine.library.clone(), this.id.clone());
    let asked = engine.spawn(async move { library.album(&id).await });
    let weak = Rc::downgrade(this);
    this.base.going.load(async move {
        let got = asked.await.map(|seen| seen.into_inner());
        if let Some(this) = weak.upgrade() {
            this.show(got, quiet);
        }
    });
}

/// The places its discs start at and their names, if it has more than one. A song that doesn't say which stays under the
/// heading it's below.
fn discs(album: &Album) -> Vec<(usize, String)> {
    let mut starts: Vec<(usize, Option<u32>)> = vec![];
    for (i, song) in album.song.iter().enumerate() {
        let last = starts.last().map(|s| s.1);
        if last.is_none() || (song.disc_number.is_some() && last != Some(song.disc_number)) {
            starts.push((i, song.disc_number));
        }
    }
    if starts.len() < 2 {
        return vec![];
    }
    let name = |disc: Option<u32>| disc.map(|n| tr!(album_disc, number = n)).unwrap_or_default();
    starts.into_iter().map(|(at, disc)| (at, name(disc))).collect()
}

impl AlbumPage {
    fn show(&self, got: Result<Album, Error>, quiet: bool) {
        let Some(page) = self.base.page.upgrade() else { return };
        page.set_refreshing(false);
        let before = self.shown.replace(Load::Loading);
        let now = before.clone().reloaded(got, quiet);
        match &now {
            Load::Ready(album) if before.ready() != Some(album) => self.fill(album),
            Load::Failed(why) => page.loader().failed(why),
            _ => {}
        }
        if now.ready().is_some() {
            page.loader().ready();
        }
        self.shown.replace(now);
    }

    fn fill(&self, album: &Album) {
        let base = &self.base;
        let [songs, approved, length] = collection::facts(album.song_count, &album.song, album.duration, base.kid());
        base.say(&album.name, &line::dotted([&line::year(album), &songs, &approved, &length].map(String::as_str)));
        collection::by(&base.hero, album.artist_line(), album.artist_id.as_deref());
        base.picture(album.cover_art.iter().cloned().collect(), album.cover_art.as_deref());
        let bare = Album { song: vec![], ..album.clone() };
        base.star(Starrable::Album(bare));
        let keys = songs::keys(&album.song);
        let row = |(s, key): (&_, String)| -> Line {
            let song: &seidr_core::server::model::Song = s;
            let line = line::song(key, song, false);
            match song.track.unwrap_or(0) {
                // The cover, if it isn't numbered.
                0 => line,
                number => Line { number, cover: None, icon: "", ..line },
            }
        };
        let lines: Vec<Line> = album.song.iter().zip(keys).map(row).collect();
        let from = From { name: album.name.clone(), ..From::default() };
        base.songs.show(album.song.clone(), &lines, &discs(album), from);
        base.can_play(&album.song);
        let source = Source::new(SourceType::Album, &album.id, &album.name);
        let artist = album.artist_line();
        let card = Card {
            title: album.name.clone(),
            line: Some(artist.to_owned()).filter(|a| !a.trim().is_empty()),
            facts: Some(line::dotted([line::year(album).as_str(), &line::songs(album.song_count as usize)])),
            covers: album.cover_art.iter().cloned().collect(),
            name: named(&album.name, artist),
            top: picture_card::top(&album.song, Some(artist)),
            ..Card::default()
        };
        base.offer_picture(Some(card));
        base.offer(Source { cover_art: album.cover_art.clone(), ..source }, album.cover_art.as_deref());
    }
}

#[cfg(test)]
mod tests {
    use seidr_core::server::model::Song;

    use super::*;

    #[test]
    fn discs_are_headed_only_when_there_are_several() {
        let of = |discs_: &[u32]| {
            let song = |d: &u32| Song { disc_number: Some(*d).filter(|d| *d > 0), ..Song::default() };
            let album = Album { song: discs_.iter().map(song).collect(), ..Album::default() };
            seidr_i18n::in_language("en", || discs(&album))
        };
        assert!(of(&[1, 1, 1]).is_empty() && of(&[]).is_empty() && of(&[0, 0]).is_empty());
        assert_eq!(of(&[1, 1, 2]), [(0, "Disc 1".into()), (2, "Disc 2".into())]);
        assert_eq!(of(&[0, 1, 2]), [(0, "".into()), (1, "Disc 1".into()), (2, "Disc 2".into())]);
        assert_eq!(of(&[1, 0, 2]), [(0, "Disc 1".into()), (2, "Disc 2".into())], "never \"Disc null\"");
    }
}
