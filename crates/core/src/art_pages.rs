//! Which covers slide past in Now Playing's cover pager.
//!
//! At rest there's a page for each song ([`track_pages`]), so a swipe always steps one song. While the app slides the cover
//! itself it uses [`art_pages`], where songs in a row that share a cover share a page, so a slide never passes the same cover
//! twice.

/// What the pager needs to know about one song in the queue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueuedArt {
    /// This place in the queue: a song can be queued twice.
    pub key: String,
    pub album_id: Option<String>,
    pub cover: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtPage {
    pub key: String,
    /// Says which cover it is.
    pub art: String,
    /// The cover to load.
    pub cover: Option<String>,
    /// The place in the queue that swiping to this page skips to.
    pub land: usize,
}

/// The cover a song shows. Navidrome gives each song its own cover id (`mf-…`) even when it's the album's art, so the album
/// decides.
pub fn art_of(song: &QueuedArt) -> String {
    match (&song.album_id, &song.cover) {
        (Some(album), _) => format!("al:{album}"),
        (None, Some(cover)) => format!("ca:{cover}"),
        (None, None) => format!("q:{}", song.key),
    }
}

fn page(queue: &[QueuedArt], land: usize) -> ArtPage {
    let song = &queue[land];
    ArtPage { key: song.key.clone(), art: art_of(song), cover: song.cover.clone(), land }
}

/// A page for each song: the pager at rest.
pub fn track_pages(queue: &[QueuedArt]) -> Vec<ArtPage> {
    (0..queue.len()).map(|i| page(queue, i)).collect()
}

/// The pages while sliding, with the song at `current` playing. Each run of songs with the same cover is one page, except the
/// current one's, which splits into before, current and after, so swiping still steps a song at a time within an album.
/// Swiping to another run lands on its song nearest the current one: the first ahead, the last behind.
pub fn art_pages(queue: &[QueuedArt], current: Option<usize>) -> Vec<ArtPage> {
    let mut pages = Vec::new();
    let mut start = 0;
    while start < queue.len() {
        let art = art_of(&queue[start]);
        let run = queue[start..].iter().take_while(|song| art_of(song) == art).count();
        let end = start + run - 1;
        match current {
            Some(at) if (start..=end).contains(&at) => {
                if at > start {
                    pages.push(page(queue, at - 1));
                }
                pages.push(page(queue, at));
                if at < end {
                    pages.push(page(queue, at + 1));
                }
            }
            Some(at) if end < at => pages.push(page(queue, end)),
            _ => pages.push(page(queue, start)),
        }
        start = end + 1;
    }
    pages
}

/// How the pager gets to a song that started any other way than by a swipe.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Slide {
    /// The same cover, or too far to pass everything between: it's just there.
    Jump,
    /// Slide from the page `from` to the page `to` of `pages`: one cover over, or more if it was sliding already.
    Step { pages: Vec<ArtPage>, from: usize, to: usize },
}

/// From the page `shown` to the song at `current`. `moving`: it's still part-way through another slide, and goes on from
/// there.
pub fn slide(queue: &[QueuedArt], shown: &ArtPage, current: usize, moving: bool) -> Slide {
    let pages = art_pages(queue, Some(current));
    let Some(target) = pages.iter().position(|p| p.land == current) else { return Slide::Jump };
    let art = &pages[target].art;
    if shown.art == *art && !moving {
        return Slide::Jump;
    }
    let from = pages
        .iter()
        .position(|p| p.key == shown.key)
        .or_else(|| (0..pages.len()).filter(|&i| pages[i].art == shown.art).min_by_key(|&i| i.abs_diff(target)));
    let Some(from) = from else { return Slide::Jump };
    // The first page of the new cover on the way there.
    let to = if pages[from].art == *art {
        Some(from)
    } else if from < target {
        (from + 1..=target).find(|&i| pages[i].art == *art)
    } else {
        (target..from).rev().find(|&i| pages[i].art == *art)
    };
    match to {
        Some(to) if moving || to.abs_diff(from) == 1 => Slide::Step { pages, from, to },
        _ => Slide::Jump,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One song for each letter; the letter is the album.
    fn queue(albums: &str) -> Vec<QueuedArt> {
        let song = |(i, album): (usize, char)| QueuedArt {
            key: format!("k{i}"),
            album_id: Some(album.to_string()),
            cover: Some(format!("mf-{i}")),
        };
        albums.chars().enumerate().map(song).collect()
    }

    /// Each page as "album:where it lands".
    fn pages(albums: &str, current: Option<usize>) -> Vec<String> {
        art_pages(&queue(albums), current).iter().map(|p| format!("{}:{}", &p.art[3..], p.land)).collect()
    }

    // Android's ArtPagesTest.

    #[test]
    fn runs_collapse_and_the_current_run_splits() {
        assert_eq!(pages("XXXYYYYZ", Some(4)), ["X:2", "Y:3", "Y:4", "Y:5", "Z:7"]);
    }

    #[test]
    fn run_edges_have_no_empty_side() {
        assert_eq!(pages("XXXYYYYZ", Some(3)), ["X:2", "Y:3", "Y:4", "Z:7"]);
        assert_eq!(pages("XXXYYYYZ", Some(6)), ["X:2", "Y:5", "Y:6", "Z:7"]);
    }

    #[test]
    fn a_whole_album_still_swipes_track_by_track() {
        assert_eq!(pages("XXXXX", Some(1)), ["X:0", "X:1", "X:2"]);
    }

    #[test]
    fn no_current_means_runs_only() {
        assert_eq!(pages("XXYY", None), ["X:0", "Y:2"]);
    }

    #[test]
    fn keys_are_unique() {
        let p = art_pages(&queue("XXXYYYYZ"), Some(4));
        let keys: std::collections::HashSet<_> = p.iter().map(|p| &p.key).collect();
        assert_eq!(p.len(), keys.len());
    }

    // From here on, Android has no tests (the rules are ArtworkPager.kt's).

    fn slid(albums: &str, from: usize, to: usize) -> Option<(usize, usize)> {
        slid_while(false, albums, from, to)
    }

    fn slid_while(moving: bool, albums: &str, from: usize, to: usize) -> Option<(usize, usize)> {
        let queue = queue(albums);
        match slide(&queue, &track_pages(&queue)[from], to, moving) {
            Slide::Jump => None,
            Slide::Step { pages, from, to } => Some((pages[from].land, pages[to].land)),
        }
    }

    #[test]
    fn the_next_album_slides_in_and_the_same_one_stays() {
        assert_eq!(slid("XXYY", 1, 2), Some((1, 2)));
        assert_eq!(slid("XXYY", 2, 1), Some((2, 1)));
        assert_eq!(slid("XXYY", 0, 1), None);
    }

    #[test]
    fn a_long_way_within_the_next_album_passes_its_cover_once() {
        assert_eq!(slid("XXYYYY", 0, 4), Some((1, 3)));
    }

    #[test]
    fn past_another_cover_it_jumps() {
        assert_eq!(slid("XXYYZZ", 0, 5), None);
    }

    #[test]
    fn part_way_through_a_slide_it_goes_on_from_there() {
        assert_eq!(slid_while(true, "XXYYZZ", 0, 5), Some((1, 4)));
        // Back to the cover it had hardly left.
        assert_eq!(slid_while(true, "XXYY", 1, 1), Some((1, 1)));
    }

    #[test]
    fn the_album_decides_the_cover_then_the_cover_id_then_the_place() {
        let song = |album: Option<&str>, cover: Option<&str>| QueuedArt {
            key: "k".into(),
            album_id: album.map(Into::into),
            cover: cover.map(Into::into),
        };
        assert_eq!(art_of(&song(Some("a"), Some("mf-1"))), "al:a");
        assert_eq!(art_of(&song(None, Some("mf-1"))), "ca:mf-1");
        assert_eq!(art_of(&song(None, None)), "q:k");
    }
}
