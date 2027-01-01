//! What rules say: `Artist`, `contains`, `“Queen”`.

use gtk::glib;
use jiff::civil::Date;
use seidr_core::smart::{Field, FieldType, Given, Group, Node, RANDOM, Rule, Shape, Test, number_text};
use seidr_i18n::tr;

use crate::browse::line;

/// Every playlist this login can see, by id.
pub type Names = Vec<(String, String)>;

pub fn field(f: Field) -> &'static str {
    match f {
        Field::Title => tr!(smart_field_title),
        Field::Artist => tr!(smart_field_artist),
        Field::AlbumArtist => tr!(smart_field_album_artist),
        Field::Album => tr!(smart_field_album),
        Field::Genre => tr!(smart_field_genre),
        Field::Year => tr!(smart_field_year),
        Field::OriginalYear => tr!(smart_field_original_year),
        Field::ReleaseDate => tr!(smart_field_release_date),
        Field::DateAdded => tr!(smart_field_date_added),
        Field::LastPlayed => tr!(smart_field_last_played),
        Field::PlayCount => tr!(smart_field_play_count),
        Field::Loved => tr!(smart_field_loved),
        Field::DateLoved => tr!(smart_field_date_loved),
        Field::Rating => tr!(smart_field_rating),
        Field::Playlist => tr!(smart_field_playlist),
        Field::Duration => tr!(smart_field_duration),
        Field::TrackNumber => tr!(smart_field_track_number),
        Field::DiscNumber => tr!(smart_field_disc_number),
        Field::Compilation => tr!(smart_field_compilation),
        Field::ReleaseType => tr!(smart_field_release_type),
        Field::RecordLabel => tr!(smart_field_record_label),
        Field::Composer => tr!(smart_field_composer),
        Field::Mood => tr!(smart_field_mood),
        Field::Bpm => tr!(smart_field_bpm),
        Field::Comment => tr!(smart_field_comment),
        Field::Lyrics => tr!(smart_field_lyrics),
        Field::AlbumRating => tr!(smart_field_album_rating),
        Field::AlbumStarred => tr!(smart_field_album_starred),
        Field::AlbumPlayCount => tr!(smart_field_album_play_count),
        Field::ArtistRating => tr!(smart_field_artist_rating),
        Field::ArtistStarred => tr!(smart_field_artist_starred),
        Field::ArtistPlayCount => tr!(smart_field_artist_play_count),
        Field::DateModified => tr!(smart_field_date_modified),
        Field::Codec => tr!(smart_field_codec),
        Field::SampleRate => tr!(smart_field_sample_rate),
        Field::BitDepth => tr!(smart_field_bit_depth),
        Field::Language => tr!(smart_field_language),
        Field::HasCoverArt => tr!(smart_field_has_cover_art),
        Field::FileType => tr!(smart_field_file_type),
        Field::Bitrate => tr!(smart_field_bitrate),
        Field::FilePath => tr!(smart_field_file_path),
    }
}

pub fn test(t: Test) -> &'static str {
    match t {
        Test::Is => tr!(smart_op_is),
        Test::IsNot => tr!(smart_op_is_not),
        Test::Contains => tr!(smart_op_contains),
        Test::NotContains => tr!(smart_op_not_contains),
        Test::StartsWith => tr!(smart_op_starts_with),
        Test::EndsWith => tr!(smart_op_ends_with),
        Test::Gt => tr!(smart_op_gt),
        Test::Lt => tr!(smart_op_lt),
        Test::Before => tr!(smart_op_before),
        Test::After => tr!(smart_op_after),
        Test::InTheLast => tr!(smart_op_in_the_last),
        Test::NotInTheLast => tr!(smart_op_not_in_the_last),
        Test::InTheRange => tr!(smart_op_in_the_range),
        Test::InPlaylist => tr!(smart_op_in_playlist),
        Test::NotInPlaylist => tr!(smart_op_not_in_playlist),
        Test::IsMissing => tr!(smart_op_is_missing),
        Test::IsPresent => tr!(smart_op_is_present),
    }
}

/// What a sort goes by. One that isn't known says its own name.
pub fn sort(name: &str) -> String {
    if name.eq_ignore_ascii_case(RANDOM) {
        return tr!(smart_sort_random).into();
    }
    let known = match name.to_ascii_lowercase().as_str() {
        "artists" => Some(Field::Artist),
        "albumartists" => Some(Field::AlbumArtist),
        _ => Field::of(name).filter(|f| f.kind() != FieldType::Playlist),
    };
    known.map_or_else(|| name.to_owned(), |f| field(f).to_owned())
}

pub fn date(d: Date) -> String {
    let at = glib::DateTime::from_local(d.year().into(), d.month().into(), d.day().into(), 12, 0, 0.0);
    at.and_then(|at| at.format("%x")).map_or_else(|_| d.to_string(), String::from)
}

pub fn playlist(id: &str, names: &Names) -> String {
    let known = names.iter().find(|(i, _)| i == id).map(|(_, name)| name.as_str());
    known.unwrap_or(tr!(smart_unknown_playlist)).into()
}

fn value(v: &Given, names: &Names) -> String {
    match v {
        Given::Text(text) => tr!(smart_quoted, text),
        Given::Number(n) => number_text(*n),
        Given::Date(d) => date(*d),
        Given::Days(n) => tr!(smart_days, count = *n),
        Given::Bool(yes) => if *yes { tr!(smart_yes) } else { tr!(smart_no) }.into(),
        Given::Playlist(id) => playlist(id, names),
        Given::Range(a, b) => format!("{} – {}", value(a, names), value(b, names)),
    }
}

/// A rule's field, and its test and value. None for one that can't be read.
pub fn rule(r: &Rule, names: &Names) -> Option<(&'static str, String)> {
    let (f, t, v) = r.read()?;
    let said = match t.shape() {
        Shape::Nothing => test(t).to_owned(),
        _ => format!("{} {}", test(t), value(&v, names)),
    };
    Some((field(f), said))
}

/// One that can't be read, as it's written.
pub fn raw(node: &Node) -> String {
    match node {
        Node::Rule(r) => format!("{} {} {}", r.field, r.test, r.value),
        node => node.write().to_string(),
    }
}

/// Every rule at any depth, in one line.
pub fn summary(group: &Group, names: &Names) -> String {
    let mut said = vec![];
    for node in &group.items {
        said.push(match node {
            Node::Group(g) => summary(g, names),
            Node::Rule(r) => rule(r, names).map_or_else(|| raw(node), |(field, rest)| format!("{field} {rest}")),
            Node::Raw(_) => raw(node),
        });
    }
    line::dotted(said.iter().map(String::as_str))
}

#[cfg(test)]
mod tests {
    use seidr_core::smart::Criteria;
    use serde_json::json;

    use super::*;

    #[test]
    fn what_rules_say() {
        let rules = json!({"all": [{"inTheRange": {"year": [2000, 2009]}}, {"any": [{"is": {"loved": true}},
            {"inTheLast": {"dateadded": "7"}}, {"inPlaylist": {"id": "p"}}, {"notInPlaylist": {"id": "q"}}]},
            {"contains": {"lossysource": ""}}, {"contains": {"title": "Intro"}}, {"isMissing": {"genre": true}}, [1]]});
        let c = Criteria::parse(rules.as_object().expect("an object")).expect("rules");
        let names = vec![("p".to_owned(), "Mix".to_owned())];
        let said = seidr_i18n::in_language("en", || summary(&c.root, &names));
        assert_eq!(
            said,
            "Year is between 2000 – 2009 · Loved is Yes · Date added is in the last 7 days · Playlist is in Mix · \
             Playlist isn't in A playlist you can't see · lossysource contains \"\" · Title contains “Intro” · Genre is missing · [1]"
        );
        let sorts = seidr_i18n::in_language("en", || ["artists", "RANDOM", "year", "size", "id"].map(sort));
        assert_eq!(sorts, ["Artist", "Random", "Year", "size", "id"]);
    }
}
