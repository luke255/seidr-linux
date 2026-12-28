//! Finding a queue over Bluetooth, and showing it's on the same server without telling anyone else anything.

use super::notes::VERSION;
use super::rules::is_share_list;
use crate::connect::keys::sha256;
use crate::connect::text::{hex, trim, unhex};
use crate::server::model::Playlist;
use crate::synced::devices::is_theirs;

/// What a host's advert has its bytes under.
pub const SERVICE: &str = "7d1f6a52-3c0e-4b7b-9a53-5e1dd75e1d72";
const TAG: usize = 8;
/// How many of each kind of playlist are told of.
const PLACES: usize = 40;

/// A host's tag, from fresh random bytes: new each time its queue can be found, so nobody's followed about by it.
pub fn tag(random: [u8; TAG]) -> String {
    hex(&random)
}

/// What a host advertises: the version, the socket to connect to, its tag. All that fits: an advert holds 31 bytes, 18 of
/// them the service's id. None unless the tag is 8 bytes of hex.
pub fn advert(psm: u8, tag: &str) -> Option<Vec<u8>> {
    let tag = unhex(tag).filter(|t| t.len() == TAG)?;
    Some([&[version(), psm], &tag[..]].concat())
}

/// The socket and tag in an advert; None if it isn't one this version can follow.
pub fn read_advert(data: &[u8]) -> Option<(u8, String)> {
    let (&[v, psm], rest) = data.split_first_chunk()?;
    let tag = rest.first_chunk::<TAG>()?;
    (v == version()).then(|| (psm, hex(tag)))
}

/// What to look for, and which bits of it matter: any host, or the one that's `tag`.
pub fn filter(tag: Option<&str>) -> Option<(Vec<u8>, Vec<u8>)> {
    match tag {
        None => Some((vec![version()], vec![0xff])),
        Some(t) => Some((advert(0, t)?, [&[0xff, 0], &[0xff; TAG][..]].concat())),
    }
}

fn version() -> u8 {
    u8::try_from(VERSION).unwrap_or_default()
}

/// Which server this device is on, as hashes only another device on it can check: ids of playlists everyone there can see,
/// with `salt`, which only the two devices have (`connect::With::Met`). With more than fit, both sides pick the same ones.
/// Empty before the listing's loaded: don't knock, or answer, until it has.
pub fn places(lists: &[Playlist], salt: &[u8]) -> Vec<String> {
    let (ours, others): (Vec<&Playlist>, Vec<&Playlist>) = lists
        .iter()
        .filter(|p| p.public && !is_share_list(&p.name))
        .partition(|p| trim(&p.name).starts_with("Seidr: "));
    let pick = |from: Vec<&Playlist>| {
        let mut ids: Vec<(String, String)> =
            from.iter().map(|p| (hex(&*sha256(&[p.id.as_bytes()])), p.id.clone())).collect();
        ids.sort_by(|a, b| a.0.cmp(&b.0));
        ids.truncate(PLACES);
        ids
    };
    pick(ours)
        .into_iter()
        .chain(pick(others))
        .map(|(_, id)| hex(sha256(&[salt, id.as_bytes()]).get(..8).unwrap_or_default()))
        .collect()
}

/// Whether someone who's shown they hold `key` is who they say they are, `user` (with the device `device`, if they've said):
/// on this server by the places they `say`, and vouched for by their own list there. One that's only just signed in isn't,
/// until both have been online since.
pub fn is_who(
    lists: &[Playlist],
    user: &str,
    device: Option<&str>,
    met: (&[u8], &[u8]),
    say: &[String],
    now: i64,
) -> bool {
    let (key, salt) = met;
    same_server(&places(lists, salt), say) && is_theirs(lists, user, device, key, now)
}

/// Whether two devices have a place in common. A host that hasn't one with whoever's knocking hangs up without a word.
pub fn same_server(mine: &[String], theirs: &[String]) -> bool {
    let mine: std::collections::HashSet<&String> = mine.iter().collect();
    theirs.iter().any(|p| mine.contains(p))
}
