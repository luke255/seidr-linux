//! Navidrome's own API (`/api`, what its web page uses), for the few things Subsonic has no call for. Callers take what
//! this returns as the whole truth, so one row that can't be read fails the lot.

use serde_json::{Map, Value, json};

use super::{Error, Secret, Why, same_user};

type Object = Map<String, Value>;

/// A playlist, with what Subsonic leaves out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Playlist {
    pub id: String,
    pub name: String,
    pub owner: Option<String>,
    pub comment: Option<String>,
    pub public: bool,
    /// A smart playlist's, exactly as the server has them.
    pub rules: Option<Object>,
    /// It has a picture of its own, uploaded or from an address.
    pub has_picture: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Playlists {
    pub list: Vec<Playlist>,
    /// The server takes pictures for playlists (Navidrome 0.61 or later).
    pub takes_pictures: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct User {
    pub id: String,
    pub username: String,
    pub is_admin: bool,
}

/// How often this login has played a song, and when last (epoch ms).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SongPlays {
    pub id: String,
    pub plays: u64,
    pub last: Option<i64>,
    /// Its file has gone.
    pub missing: bool,
}

/// One of this login's plays.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Play {
    pub id: String,
    pub song: String,
    /// Epoch milliseconds.
    pub at: i64,
}

/// A song as a year's statistics need it.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artist: String,
    /// Each artist's id, if there is one, and name.
    pub artists: Vec<(Option<String>, String)>,
    pub album_id: Option<String>,
    pub album: String,
    pub album_artist: String,
    pub genres: Vec<String>,
    pub seconds: f64,
    pub missing: bool,
}

/// Part of a list, and how long the whole of it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Page<T> {
    pub rows: Vec<T>,
    pub total: usize,
}

fn text(o: &Object, key: &str) -> Option<String> {
    match o.get(key)? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn filled(o: &Object, key: &str) -> Option<String> {
    text(o, key).filter(|s| !s.trim().is_empty())
}

fn flag(o: &Object, key: &str) -> bool {
    o.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn whole(o: &Object, key: &str) -> Option<i64> {
    text(o, key)?.parse().ok()
}

pub fn object(body: &[u8]) -> Result<Object, Error> {
    match serde_json::from_slice(body) {
        Ok(Value::Object(o)) => Ok(o),
        _ => Err(Error::of(Why::Garbled)),
    }
}

/// Every row, or an error.
pub fn list<T>(body: &[u8], row: impl Fn(&Object) -> Option<T>) -> Result<Vec<T>, Error> {
    let Ok(Value::Array(rows)) = serde_json::from_slice(body) else { return Err(Error::of(Why::Garbled)) };
    rows.iter().map(|r| r.as_object().and_then(&row)).collect::<Option<_>>().ok_or(Error::Incomplete("unreadable row"))
}

/// Rows `start` to `start + size` of a list the server says has `total`.
pub fn page<T>(
    body: &[u8],
    total: Option<&str>,
    (start, size): (usize, usize),
    row: impl Fn(&Object) -> Option<T>,
) -> Result<Page<T>, Error> {
    let total: usize = total.and_then(|t| t.trim().parse().ok()).ok_or(Error::Incomplete("no total"))?;
    let rows = list(body, row)?;
    if rows.len() != total.saturating_sub(start).min(size) {
        return Err(Error::Incomplete("missing rows"));
    }
    Ok(Page { rows, total })
}

pub fn playlist(o: &Object) -> Option<Playlist> {
    Some(Playlist {
        id: filled(o, "id")?,
        name: text(o, "name").unwrap_or_default(),
        owner: text(o, "ownerName"),
        comment: text(o, "comment"),
        public: flag(o, "public"),
        rules: o.get("rules").and_then(Value::as_object).cloned(),
        has_picture: ["uploadedImage", "externalImageUrl"].iter().any(|k| text(o, k).is_some_and(|s| !s.is_empty())),
    })
}

pub fn playlists(body: &[u8]) -> Result<Playlists, Error> {
    let rows = list(body, |o| Some((playlist(o)?, o.contains_key("uploadedImage"))))?;
    let takes_pictures = rows.is_empty() || rows.iter().any(|(_, pictures)| *pictures);
    Ok(Playlists { list: rows.into_iter().map(|(p, _)| p).collect(), takes_pictures })
}

/// The starred ones, by id, with when. Only rows that say so themselves: an older server ignores the filter and sends
/// every playlist.
pub fn starred(body: &[u8]) -> Result<Vec<(String, Option<String>)>, Error> {
    let rows = list(body, |o| Some((flag(o, "starred"), filled(o, "id")?, text(o, "starredAt"))))?;
    Ok(rows.into_iter().filter(|r| r.0).map(|(_, id, at)| (id, at)).collect())
}

pub fn song_plays(o: &Object) -> Option<SongPlays> {
    Some(SongPlays {
        id: filled(o, "id")?,
        plays: whole(o, "playCount").and_then(|n| n.try_into().ok()).unwrap_or(0),
        last: text(o, "playDate").and_then(|at| at.parse::<jiff::Timestamp>().ok()).map(|t| t.as_millisecond()),
        missing: flag(o, "missing"),
    })
}

pub fn play(o: &Object) -> Option<Play> {
    let at = whole(o, "submissionTime")?.checked_mul(1000)?;
    Some(Play { id: filled(o, "id")?, song: filled(o, "mediaFileId")?, at })
}

/// Newest first, as asked for. If they aren't, a page can't be trusted to follow on from the last.
pub fn in_order(plays: &[Play]) -> bool {
    plays.windows(2).all(|w| w[1].at <= w[0].at)
}

pub fn track(o: &Object) -> Option<Track> {
    let rows = |v: Option<&Value>| v.and_then(Value::as_array).cloned().unwrap_or_default();
    let artist = filled(o, "artist").unwrap_or_default();
    let mut artists: Vec<_> = rows(o.get("participants").and_then(|p| p.get("artist")))
        .iter()
        .filter_map(Value::as_object)
        .filter_map(|a| Some((filled(a, "id"), filled(a, "name")?)))
        .collect();
    if artists.is_empty() && !artist.is_empty() {
        artists.push((filled(o, "artistId"), artist.clone()));
    }
    let mut genres: Vec<_> =
        rows(o.get("genres")).iter().filter_map(Value::as_object).filter_map(|g| filled(g, "name")).collect();
    if genres.is_empty() {
        genres.extend(filled(o, "genre"));
    }
    Some(Track {
        id: filled(o, "id")?,
        title: filled(o, "title")?,
        artists,
        album_id: filled(o, "albumId"),
        album: filled(o, "album").unwrap_or_default(),
        album_artist: filled(o, "albumArtist").unwrap_or_else(|| artist.clone()),
        artist,
        genres,
        seconds: text(o, "duration").and_then(|s| s.parse().ok()).unwrap_or(0.0),
        missing: flag(o, "missing"),
    })
}

/// The user of that name, however it's typed.
pub fn user(body: &[u8], username: &str) -> Result<Option<User>, Error> {
    let all = list(body, |o| {
        Some(User {
            id: filled(o, "id")?,
            username: text(o, "userName").unwrap_or_default(),
            is_admin: flag(o, "isAdmin"),
        })
    })?;
    Ok(all.into_iter().find(|u| same_user(&u.username, username)))
}

pub fn sign_in(username: &str, password: &Secret) -> Vec<u8> {
    json!({ "username": username, "password": password.expose() }).to_string().into_bytes()
}

/// An ordinary user, never an admin.
pub fn new_user(username: &str, password: &Secret) -> Vec<u8> {
    let user = json!({
        "userName": username, "name": username, "email": "", "password": password.expose(), "isAdmin": false,
    });
    user.to_string().into_bytes()
}

/// `user` as the server has them now, all of it, with a new password: Navidrome clears whatever a save leaves out.
pub fn with_password(mut user: Object, password: &Secret) -> Vec<u8> {
    user.insert("password".into(), password.expose().into());
    Value::Object(user).to_string().into_bytes()
}

/// A picture's upload, and the type to send it as.
pub fn picture(jpeg: &[u8], boundary: &str) -> (String, Vec<u8>) {
    let head = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"image\"; filename=\"cover.jpg\"\r\nContent-Type: image/jpeg\r\n\r\n"
    );
    let body = [head.as_bytes(), jpeg, format!("\r\n--{boundary}--\r\n").as_bytes()].concat();
    (format!("multipart/form-data; boundary={boundary}"), body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plays(rows: usize) -> String {
        let row = |i| json!({ "id": format!("p{i}"), "mediaFileId": "s", "submissionTime": 1000 - i });
        Value::Array((0..rows).map(row).collect()).to_string()
    }

    #[test]
    fn a_short_page_is_an_error_not_a_short_list() {
        let read =
            |rows, total: Option<&str>, span| page(plays(rows).as_bytes(), total, span, play).map(|p| p.rows.len());
        assert_eq!(read(10, Some("10"), (0, 10)), Ok(10));
        assert_eq!(read(9, Some("10"), (0, 10)), Err(Error::Incomplete("missing rows")));
        assert_eq!(read(10, Some("1000"), (0, 10)), Ok(10));
        // The last page has what's left, and past the end there's nothing.
        assert_eq!(read(5, Some("25"), (20, 10)), Ok(5));
        assert_eq!(read(0, Some("25"), (30, 10)), Ok(0));
        assert_eq!(read(10, None, (0, 10)), Err(Error::Incomplete("no total")));
        assert_eq!(read(10, Some("many"), (0, 10)), Err(Error::Incomplete("no total")));
    }

    #[test]
    fn one_unreadable_row_fails_the_page() {
        let body = r#"[{"id":"a","mediaFileId":"s","submissionTime":5},{"id":"b","mediaFileId":"s"}]"#;
        assert_eq!(page(body.as_bytes(), Some("2"), (0, 10), play), Err(Error::Incomplete("unreadable row")));
        assert!(page(b"<html>", Some("2"), (0, 10), play).is_err_and(|e| e.out_of_reach()));
    }

    #[test]
    fn plays_are_in_seconds_and_order_is_checked() {
        let p = page(plays(3).as_bytes(), Some("3"), (0, 3), play).expect("page").rows;
        assert_eq!(p[0].at, 1_000_000);
        assert!(in_order(&p));
        assert!(!in_order(&[p[1].clone(), p[0].clone()]));
    }

    #[test]
    fn pictures_by_version() {
        let with = br#"[{"id":"a","uploadedImage":""},{"id":"b","uploadedImage":"b.jpg"},{"id":"c","uploadedImage":"","externalImageUrl":"http://x"}]"#;
        let p = playlists(with).expect("reads");
        assert!(p.takes_pictures);
        assert_eq!(p.list.iter().map(|p| p.has_picture).collect::<Vec<_>>(), [false, true, true]);
        // 0.60 has no such field; with no playlists there's no telling, so it may.
        assert!(!playlists(br#"[{"id":"a"}]"#).expect("reads").takes_pictures);
        assert!(playlists(b"[]").expect("reads").takes_pictures);
    }

    #[test]
    fn a_server_that_ignores_the_filter_stars_nothing() {
        let all = br#"[{"id":"a","starred":true,"starredAt":"2026-11-18T15:36:09.348179102Z"},{"id":"b","starred":false},{"id":"c"}]"#;
        assert_eq!(starred(all), Ok(vec![("a".into(), Some("2026-11-18T15:36:09.348179102Z".into()))]));
    }

    #[test]
    fn rules_are_kept_as_they_are() {
        let body = br#"{"id":"a","name":"N","ownerName":"luke","rules":{"all":[{"odd":{"x":1.50}}],"limit":0}}"#;
        let p = playlist(&object(body).expect("object")).expect("playlist");
        assert_eq!(
            p.rules.map(|r| Value::Object(r).to_string()).as_deref(),
            Some(r#"{"all":[{"odd":{"x":1.5}}],"limit":0}"#)
        );
    }

    #[test]
    fn song_plays_and_missing_files() {
        let body = br#"[{"id":"a","playCount":7,"playDate":"2026-12-01T10:00:00.5+01:00"},{"id":"b","missing":true,"playDate":"x"}]"#;
        let s = list(body, song_plays).expect("reads");
        assert_eq!((s[0].plays, s[0].last, s[0].missing), (7, Some(1_796_115_600_500), false));
        assert_eq!((s[1].plays, s[1].last, s[1].missing), (0, None, true));
    }

    #[test]
    fn tracks() {
        let body = br#"[{"id":"a","title":"T","artist":"A & B","album":"L","duration":61.5,"genre":"Pop",
            "participants":{"artist":[{"id":"1","name":"A"},{"name":"B"},{"id":"3"}]}},
            {"id":"b","title":"U","artist":"C","artistId":"9","albumArtist":"D","genres":[{"name":"Folk"},{"name":""}]}]"#;
        let t = list(body, track).expect("reads");
        assert_eq!(t[0].artists, [(Some("1".into()), "A".into()), (None, "B".into())]);
        assert_eq!(
            (t[0].album_artist.as_str(), t[0].seconds, &t[0].genres[..]),
            ("A & B", 61.5, &["Pop".to_owned()][..])
        );
        assert_eq!(t[1].artists, [(Some("9".into()), "C".into())]);
        assert_eq!((t[1].album_artist.as_str(), &t[1].genres[..]), ("D", &["Folk".to_owned()][..]));
    }

    #[test]
    fn users_in_any_case_and_a_new_password_sends_the_rest_back() {
        let body = br#"[{"id":"1","userName":"Luke","isAdmin":true},{"id":"2","userName":"kid"}]"#;
        assert_eq!(user(body, " LUKE ").expect("reads").map(|u| (u.id, u.is_admin)), Some(("1".into(), true)));
        assert_eq!(user(body, "bob"), Ok(None));
        let whole = object(br#"{"id":"2","userName":"kid","name":"Kiddo","libraryIds":[1,2]}"#).expect("object");
        let sent = object(&with_password(whole, &Secret::new("new"))).expect("object");
        assert_eq!(sent["name"], "Kiddo");
        assert_eq!(sent["libraryIds"], json!([1, 2]));
        assert_eq!(sent["password"], "new");
        let made = object(&new_user("kid", &Secret::new("p\"w"))).expect("object");
        assert_eq!(
            (&made["isAdmin"], &made["email"], &made["name"], &made["password"]),
            (&json!(false), &json!(""), &json!("kid"), &json!("p\"w"))
        );
    }

    #[test]
    fn a_pictures_upload() {
        let (kind, body) = picture(&[0xFF, 0xD8, 0x0D, 0x0A], "edge");
        assert_eq!(kind, "multipart/form-data; boundary=edge");
        let head = b"--edge\r\nContent-Disposition: form-data; name=\"image\"; filename=\"cover.jpg\"\r\nContent-Type: image/jpeg\r\n\r\n";
        assert_eq!(body, [head.as_slice(), &[0xFF, 0xD8, 0x0D, 0x0A], b"\r\n--edge--\r\n"].concat());
    }
}
