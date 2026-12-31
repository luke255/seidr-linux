//! Playlist folders. A folder is a smart playlist of any of the playlists in it, with [`MARK`] as its comment, so it plays
//! and downloads as all of them together in any app. **Its rules are the only record of what's in it.** One marked [`PLAIN`]
//! only keeps them together: it isn't played, and its songs don't show.
//!
//! On the server a playlist in a folder is named with its path ("Decades - 90s - Alt"), for other apps' sake. That's only a
//! label: here its folder's own name is taken off, and one renamed elsewhere is still in its folder.

use std::collections::{BTreeSet, HashMap, HashSet};

use serde_json::Value;

use crate::server::model::Playlist;
use crate::server::native;
use crate::smart::{Criteria, Group, Node, Object, Rule};

pub const MARK: &str = "Seidr: folder";
pub const PLAIN: &str = "Seidr: plain folder";
/// Between a folder's name and what's in it, on the server.
pub const SEPARATOR: &str = " - ";

pub fn mark(combined: bool) -> &'static str {
    if combined { MARK } else { PLAIN }
}

/// What each folder's rules name, by the folder's id.
pub type Listed = HashMap<String, Vec<String>>;

fn rule(id: &str) -> Node {
    Node::Rule(Rule { test: "inPlaylist".into(), field: "id".into(), value: id.into() })
}

fn id_of(node: &Node) -> Option<&str> {
    match node {
        Node::Rule(r) if r.test == "inPlaylist" && r.field.eq_ignore_ascii_case("id") => r.value.as_str(),
        _ => None,
    }
}

/// What's in the folder, or None if it isn't one.
pub fn children(p: &native::Playlist) -> Option<Vec<String>> {
    p.comment.as_deref().is_some_and(|c| [MARK, PLAIN].contains(&c.trim())).then(|| named_in(p.rules.as_ref()?))?
}

fn named_in(rules: &Object) -> Option<Vec<String>> {
    let c = Criteria::parse(rules).filter(|c| c.root.any)?;
    let mut seen = HashSet::new();
    Some(c.root.items.iter().filter_map(id_of).filter(|id| seen.insert(*id)).map(str::to_owned).collect())
}

/// The playlists `id`'s songs come from: itself, unless its rules only name others. `rules`: everybody's that's there, none for
/// an ordinary one. None if what's in it now doesn't say what will be: rules that go by playlists in some other way, a
/// limit, or chance.
pub fn made_of(rules: &HashMap<String, Option<Object>>, id: &str) -> Option<BTreeSet<String>> {
    let (mut all, mut seen, mut next) = (BTreeSet::new(), HashSet::new(), vec![id.to_owned()]);
    while let Some(id) = next.pop() {
        if !seen.insert(id.clone()) {
            continue;
        }
        let Some(Some(own)) = rules.get(&id) else {
            all.insert(id);
            continue;
        };
        if let Some(named) = only_names(own) {
            next.extend(named);
            continue;
        }
        let text = Value::Object(own.clone()).to_string().to_lowercase();
        if text.contains("inplaylist") || text.contains("random") {
            return None;
        }
        all.insert(id);
    }
    Some(all)
}

fn only_names(rules: &Object) -> Option<Vec<String>> {
    let c = Criteria::parse(rules).filter(|c| c.root.any && c.limit.is_none())?;
    let plain = |k: &String| ["order", "sort", "name", "comment"].contains(&k.as_str());
    c.extra.keys().all(plain).then(|| c.root.items.iter().map(|n| id_of(n).map(str::to_owned)).collect())?
}

pub fn listed(all: &[native::Playlist]) -> Listed {
    all.iter().filter_map(|p| Some((p.id.clone(), children(p)?))).collect()
}

/// A new folder's. Navidrome refuses an empty one, so there has to be something.
pub fn rules_of(ids: &[String]) -> Object {
    let root = Group { any: true, items: ids.iter().map(|id| rule(id)).collect() };
    Criteria { root, sort: None, limit: None, extra: Object::new() }.write()
}

/// With `ids` in place of `old`, or on the end. Those there already stay where they are. Never left empty: the folder itself
/// goes first ([`Tree::emptied`]).
pub fn replace(rules: &Object, old: Option<&str>, ids: &[String]) -> Object {
    let Some(mut c) = Criteria::parse(rules).filter(|c| c.root.any) else { return rules.clone() };
    let is_old = |n: &Node| old.is_some() && id_of(n) == old;
    let have: HashSet<&str> = c.root.items.iter().filter(|n| !is_old(n)).filter_map(id_of).collect();
    let new: Vec<Node> = ids.iter().filter(|id| !have.contains(id.as_str())).map(|id| rule(id)).collect();
    let at = c.root.items.iter().position(is_old).unwrap_or(c.root.items.len());
    let after: Vec<Node> = c.root.items[at..].iter().filter(|n| !is_old(n)).cloned().collect();
    let next: Vec<Node> = c.root.items[..at].iter().cloned().chain(new).chain(after).collect();
    if next.is_empty() {
        return rules.clone();
    }
    c.root.items = next;
    c.write()
}

pub fn add(rules: &Object, id: &str) -> Object {
    replace(rules, None, &[id.to_owned()])
}

pub fn remove(rules: &Object, id: &str) -> Object {
    replace(rules, Some(id), &[])
}

/// One of [`Tree::rows`]: how many folders deep it is, and whether it's one itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch {
    pub id: String,
    pub depth: u32,
    pub folder: bool,
}

/// Which playlist is in which folder. Each has one folder at most and there are no loops, whatever the rules say: other
/// apps can write those too. It has the names the server has.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tree {
    by_id: HashMap<String, Playlist>,
    /// What each folder's rules name that's there, and the same person's.
    named: HashMap<String, Vec<String>>,
    /// The folders, as listed.
    order: Vec<String>,
    parents: HashMap<String, String>,
    inside: HashMap<String, Vec<String>>,
    /// Those with a picture somebody gave them, rather than the server's mosaic.
    chosen: BTreeSet<String>,
}

impl Tree {
    pub fn new(lists: &[Playlist], listed: &Listed) -> Tree {
        let by_id: HashMap<String, Playlist> =
            lists.iter().map(|p| (p.id.clone(), Playlist { entry: vec![], ..p.clone() })).collect();
        let owner = |id: &str| by_id.get(id).map(|p| p.owner.as_ref().map(|o| o.to_lowercase()));
        let there = |folder: &str, id: &str| id != folder && owner(id).is_some() && owner(id) == owner(folder);
        let named: HashMap<_, Vec<_>> = (listed.iter().filter(|(f, _)| by_id.contains_key(*f)))
            .map(|(f, ids)| (f.clone(), ids.iter().filter(|id| there(f, id)).cloned().collect()))
            .collect();
        let order: Vec<_> = lists.iter().map(|p| p.id.clone()).filter(|id| named.contains_key(id)).collect();
        let mut tree = Tree { by_id, named, order, ..Tree::default() };
        for p in lists {
            // In several: the one it's named after, else the first.
            let mut holders = tree.holders(&p.id);
            holders.sort_by_key(|f| !p.name.starts_with(&tree.prefix_in(Some(f))));
            let fits = |f: &String| *f != p.id && !tree.chain(f).contains(&p.id.as_str());
            if let Some(f) = holders.into_iter().find(fits) {
                tree.parents.insert(p.id.clone(), f);
            }
        }
        for (f, ids) in &tree.named {
            let own = ids.iter().filter(|id| tree.parents.get(*id) == Some(f)).cloned().collect();
            tree.inside.insert(f.clone(), own);
        }
        tree
    }

    pub fn with_pictures(self, chosen: &BTreeSet<String>) -> Tree {
        Tree { chosen: chosen.clone(), ..self }
    }

    pub fn is_empty(&self) -> bool {
        self.named.is_empty()
    }

    pub fn folders(&self) -> &[String] {
        &self.order
    }

    pub fn get(&self, id: &str) -> Option<&Playlist> {
        self.by_id.get(id)
    }

    pub fn is_folder(&self, id: &str) -> bool {
        self.named.contains_key(id)
    }

    /// Only there to keep its playlists together.
    pub fn is_plain(&self, id: &str) -> bool {
        self.is_folder(id) && self.get(id).and_then(|p| p.comment.as_deref()).is_some_and(|c| c.trim() == PLAIN)
    }

    /// The picture chosen for it, or for the nearest folder it's in that has one. None: its mosaic will do.
    pub fn picture(&self, id: &str) -> Option<String> {
        let one = self.chain(id).into_iter().find(|id| self.chosen.contains(*id))?;
        self.get(one)?.cover_art.clone()
    }

    /// Every playlist with a [`Tree::picture`].
    pub fn pictured(&self) -> BTreeSet<String> {
        self.by_id.keys().filter(|id| self.picture(id).is_some()).cloned().collect()
    }

    /// Its picture or cover, or a folder's that has neither, that of the first thing in it with one: Navidrome 0.66 can look for a new
    /// folder's before it has worked out its songs, and then says for good that there's none.
    pub fn cover(&self, id: &str) -> Option<String> {
        let own = |id: &str| self.get(id).and_then(|p| p.cover_art.clone());
        self.picture(id).or_else(|| own(id)).or_else(|| self.descendants(id).iter().find_map(|id| own(id)))
    }

    /// The folder it's in.
    pub fn parent(&self, id: &str) -> Option<&str> {
        self.parents.get(id).map(String::as_str)
    }

    pub fn children(&self, folder: &str) -> &[String] {
        self.inside.get(folder).map(Vec::as_slice).unwrap_or_default()
    }

    /// Every folder whose rules name it, which other apps can make more than one.
    pub fn holders(&self, id: &str) -> Vec<String> {
        self.order.iter().filter(|f| self.named[*f].iter().any(|i| i == id)).cloned().collect()
    }

    fn chain<'a>(&'a self, id: &'a str) -> Vec<&'a str> {
        std::iter::successors(Some(id), |id| self.parent(id)).collect()
    }

    /// Rows for picking from `choices`: what's `listed` at the top, in that order, and under each folder in `open` what's in
    /// it. A folder with none of them in it isn't there.
    pub fn rows(&self, listed: &[String], choices: &HashSet<String>, open: &HashSet<String>) -> Vec<Branch> {
        let top: Vec<String> = listed.iter().filter(|id| self.parent(id).is_none()).cloned().collect();
        let mut rows = vec![];
        self.branch(&top, 0, choices, open, &mut rows);
        rows
    }

    fn branch(
        &self,
        ids: &[String],
        depth: u32,
        choices: &HashSet<String>,
        open: &HashSet<String>,
        rows: &mut Vec<Branch>,
    ) {
        for id in ids {
            let folder = self.is_folder(id);
            let there =
                if folder { self.descendants(id).iter().any(|d| choices.contains(d)) } else { choices.contains(id) };
            if !there {
                continue;
            }
            rows.push(Branch { id: id.clone(), depth, folder });
            if folder && open.contains(id) {
                self.branch(self.children(id), depth + 1, choices, open, rows);
            }
        }
    }

    /// The folders it's in, innermost first.
    pub fn ancestors(&self, id: &str) -> Vec<String> {
        self.chain(id).into_iter().skip(1).map(str::to_owned).collect()
    }

    /// Everything under it, each folder before what's in it.
    pub fn descendants(&self, id: &str) -> Vec<String> {
        let below = |id: &String| std::iter::once(id.clone()).chain(self.descendants(id)).collect::<Vec<_>>();
        self.children(id).iter().flat_map(below).collect()
    }

    /// What a name starts with on the server, in that folder or at the top.
    pub fn prefix_in(&self, folder: Option<&str>) -> String {
        folder.map(|f| format!("{}{SEPARATOR}", self.name(f))).unwrap_or_default()
    }

    fn name(&self, id: &str) -> &str {
        self.get(id).map(|p| p.name.as_str()).unwrap_or_default()
    }

    /// Its own name, without its folder's.
    pub fn short(&self, id: &str) -> String {
        self.short_of(id, self.name(id))
    }

    /// The same for a name fetched since.
    pub fn short_of(&self, id: &str, name: &str) -> String {
        let prefix = self.prefix_in(self.parent(id));
        name.strip_prefix(&prefix).filter(|rest| !rest.trim().is_empty()).unwrap_or(name).to_owned()
    }

    /// Its own name in an earlier version, called `old` on the server then. One that's only been in another folder since is
    /// called what it is now.
    pub fn former(&self, id: &str, old: &str) -> String {
        let (now, old) = (self.short(id), self.short_of(id, old));
        if old.strip_suffix(&now).is_some_and(|before| before.ends_with(SEPARATOR)) { now } else { old }
    }

    /// The folders it's in, outermost first ("Decades › 90s"). None at the top.
    pub fn path(&self, id: &str) -> Option<String> {
        let names: Vec<_> = self.ancestors(id).iter().rev().map(|f| self.short(f)).collect();
        (!names.is_empty()).then(|| names.join(" › "))
    }

    /// The names to write so that it's called `name` on the server, and everything under it follows.
    pub fn renames(&self, id: &str, name: &str) -> Vec<(String, String)> {
        let own = (self.name(id) != name).then(|| (id.to_owned(), name.to_owned()));
        let below = self.children(id).iter();
        let below = below.flat_map(|c| self.renames(c, &format!("{name}{SEPARATOR}{}", self.short(c))));
        own.into_iter().chain(below).collect()
    }

    /// The folders with nothing left in them once `id` goes from `folder` to `to`, innermost first. A folder can't be
    /// empty, so they go too.
    pub fn emptied(&self, id: &str, folder: Option<&str>, to: Option<&str>) -> Vec<String> {
        let (mut gone, mut last, mut at) = (Vec::<String>::new(), id, folder);
        while let Some(f) = at.filter(|f| at != to && !gone.iter().any(|g| g == f)) {
            if self.named.get(f).is_some_and(|ids| ids.iter().any(|i| i != last)) {
                break;
            }
            gone.push(f.to_owned());
            (last, at) = (f, self.parent(f));
        }
        gone
    }

    /// Not into itself, nor anything under it.
    pub fn can_move(&self, id: &str, folder: &str) -> bool {
        self.is_folder(folder) && !self.chain(folder).contains(&id)
    }

    /// `ids` without those that go along with a folder that's among them.
    pub fn outermost(&self, ids: &[String]) -> Vec<String> {
        let all: BTreeSet<&String> = ids.iter().collect();
        ids.iter().filter(|id| !self.ancestors(id).iter().any(|f| all.contains(f))).cloned().collect()
    }

    /// Whether it's for a row of what was `last` played: what's in a folder is once it's been played itself.
    pub fn on_shelf(&self, id: &str, last: &HashMap<String, i64>) -> bool {
        self.parent(id).is_none() || last.contains_key(id)
    }

    /// When each was last played, a folder as lately as anything in it.
    pub fn last_played(&self, last: &HashMap<String, i64>) -> HashMap<String, i64> {
        let mut out = last.clone();
        for (id, at) in last {
            for f in self.ancestors(id) {
                let folder = out.entry(f).or_insert(*at);
                *folder = (*folder).max(*at);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    //! Android's FolderRulesTest.
    use serde_json::Value;

    use super::*;

    fn text(rules: &Object) -> String {
        Value::Object(rules.clone()).to_string()
    }

    fn json(text: &str) -> Object {
        serde_json::from_str(text).expect("an object")
    }

    fn native(rules: Option<&str>, comment: &str) -> native::Playlist {
        native::Playlist {
            id: "f".into(),
            name: "f".into(),
            owner: Some("luke".into()),
            comment: Some(comment.into()),
            public: false,
            rules: rules.map(json),
            has_picture: false,
        }
    }

    fn list(id: &str, name: &str) -> Playlist {
        Playlist { id: id.into(), name: name.into(), owner: Some("luke".into()), ..Playlist::default() }
    }

    fn ids(all: &[&str]) -> Vec<String> {
        all.iter().map(|s| (*s).to_owned()).collect()
    }

    fn holds(all: &[(&str, &[&str])]) -> Listed {
        all.iter().map(|(f, inside)| ((*f).to_owned(), ids(inside))).collect()
    }

    /// Decades › 90s › Alt, Grunge; Decades › 80s; Gym at the top.
    fn lists() -> Vec<Playlist> {
        [
            ("d", "Decades"),
            ("90", "Decades - 90s"),
            ("alt", "Decades - 90s - Alt"),
            ("gr", "Decades - 90s - Grunge"),
            ("80", "Decades - 80s"),
            ("gym", "Gym"),
        ]
        .map(|(id, name)| list(id, name))
        .to_vec()
    }

    fn inside() -> Listed {
        holds(&[("d", &["90", "80"]), ("90", &["alt", "gr"])])
    }

    fn tree() -> Tree {
        Tree::new(&lists(), &inside())
    }

    #[test]
    fn only_a_marked_playlist_of_playlists_is_a_folder() {
        let rules = r#"{"any":[{"inPlaylist":{"id":"a"}},{"inPlaylist":{"id":"b"}}]}"#;
        assert_eq!(children(&native(Some(rules), MARK)), Some(ids(&["a", "b"])));
        assert_eq!(children(&native(Some(rules), "")), None);
        assert_eq!(children(&native(None, MARK)), None);
        assert_eq!(children(&native(Some(r#"{"all":[{"inPlaylist":{"id":"a"}}]}"#), MARK)), None);
    }

    #[test]
    fn a_plain_folder_is_a_folder_that_isnt_played() {
        let rules = r#"{"any":[{"inPlaylist":{"id":"alt"}}]}"#;
        assert_eq!(children(&native(Some(rules), PLAIN)), Some(ids(&["alt"])));
        let mut lists = lists();
        lists[1].comment = Some(mark(false).into());
        let t = Tree::new(&lists, &inside());
        assert_eq!(["90", "d", "alt"].map(|id| t.is_plain(id)), [true, false, false]);
        assert_eq!(t.path("alt").as_deref(), Some("Decades › 90s"));
    }

    #[test]
    fn a_folder_the_server_has_no_cover_for_borrows_one_from_whats_in_it() {
        let mut lists = lists();
        lists[2].cover_art = Some("pl-alt".into());
        let t = Tree::new(&lists, &inside());
        assert_eq!((t.cover("90").as_deref(), t.cover("d").as_deref()), (Some("pl-alt"), Some("pl-alt")));
        lists[0].cover_art = Some("pl-d".into());
        assert_eq!(Tree::new(&lists, &inside()).cover("d").as_deref(), Some("pl-d"));
    }

    #[test]
    fn one_with_no_picture_chosen_for_it_has_its_nearest_folders() {
        let mut lists = lists();
        lists.iter_mut().for_each(|p| p.cover_art = Some(format!("pl-{}", p.id)));
        let with = |chosen: &[&str]| {
            Tree::new(&lists, &inside()).with_pictures(&chosen.iter().map(|id| (*id).to_owned()).collect())
        };
        let covers = |t: &Tree, of: &[&str]| of.iter().filter_map(|id| t.cover(id)).collect::<Vec<_>>().join(" ");
        let top = with(&["d"]);
        assert_eq!(covers(&top, &["d", "90", "alt", "gym"]), "pl-d pl-d pl-d pl-gym");
        assert_eq!((top.picture("gym"), top.pictured().len()), (None, 5));
        assert_eq!(covers(&with(&["d", "90", "80"]), &["alt", "80"]), "pl-90 pl-80");
        assert_eq!(covers(&with(&["d", "alt"]), &["alt"]), "pl-alt");
        assert_eq!(covers(&with(&[]), &["alt"]), "pl-alt");
    }

    #[test]
    fn a_row_of_what_was_played_has_that_not_its_folder() {
        let (t, last) = (tree(), HashMap::from([("alt".to_owned(), 5)]));
        let on: Vec<_> = lists().into_iter().map(|p| p.id).filter(|id| t.on_shelf(id, &last)).collect();
        assert_eq!(on, ["d", "alt", "gym"]);
    }

    #[test]
    fn rules_round_trip_and_an_edit_leaves_the_rest_alone() {
        assert_eq!(text(&rules_of(&ids(&["a"]))), r#"{"any":[{"inPlaylist":{"id":"a"}}]}"#);
        let mixed = json(
            r#"{"any":[{"inPlaylist":{"id":"a"}},{"is":{"loved":true}},{"inPlaylist":{"id":"b"}}],"sort":"title","new":1}"#,
        );
        assert_eq!(
            text(&add(&mixed, "c")),
            r#"{"any":[{"inPlaylist":{"id":"a"}},{"is":{"loved":true}},{"inPlaylist":{"id":"b"}},{"inPlaylist":{"id":"c"}}],"sort":"title","new":1}"#
        );
        assert_eq!(add(&mixed, "a"), mixed);
        assert_eq!(
            text(&remove(&mixed, "a")),
            r#"{"any":[{"is":{"loved":true}},{"inPlaylist":{"id":"b"}}],"sort":"title","new":1}"#
        );
        assert_eq!(
            text(&replace(&mixed, Some("a"), &ids(&["x", "y", "b"]))),
            r#"{"any":[{"inPlaylist":{"id":"x"}},{"inPlaylist":{"id":"y"}},{"is":{"loved":true}},{"inPlaylist":{"id":"b"}}],"sort":"title","new":1}"#
        );
    }

    #[test]
    fn rules_never_end_up_empty() {
        let one = rules_of(&ids(&["a"]));
        assert_eq!(remove(&one, "a"), one);
    }

    #[test]
    fn the_tree_its_names_and_its_paths() {
        let tree = tree();
        assert_eq!((tree.parent("alt"), tree.parent("d")), (Some("90"), None));
        assert_eq!(tree.short("alt"), "Alt");
        assert_eq!((tree.path("alt").as_deref(), tree.path("gym")), (Some("Decades › 90s"), None));
        assert_eq!(tree.descendants("d"), ids(&["90", "alt", "gr", "80"]));
        assert_eq!(tree.prefix_in(Some("90")), "Decades - 90s - ");
        assert_eq!(tree.outermost(&ids(&["alt", "90", "gym"])), ids(&["90", "gym"]));
    }

    #[test]
    fn what_it_was_called_whichever_folder_it_was_in() {
        let t = tree();
        let was = |id, old| t.former(id, old);
        assert_eq!((was("alt", "Alt"), was("alt", "Rock - Alt")), ("Alt".into(), "Alt".into()));
        assert_eq!((was("alt", "Decades - 90s - Noise"), was("gym", "Run")), ("Noise".into(), "Run".into()));
        assert_eq!(was("gym", "Sport - Gym"), "Gym");
    }

    #[test]
    fn a_name_is_only_shortened_by_its_own_folders() {
        let lists =
            [list("f", "Rock"), list("a", "AC - DC - Live"), list("b", "Rock - Live"), list("c", "Rock - Loud")];
        let t = Tree::new(&lists, &holds(&[("f", &["a", "c"])]));
        assert_eq!(["a", "b", "c"].map(|id| t.short(id)), ["AC - DC - Live", "Rock - Live", "Loud"]);
    }

    #[test]
    fn loops_strangers_and_missing_playlists_are_left_out() {
        let holly = Playlist { owner: Some("holly".into()), ..list("x", "X") };
        let lists = [list("a", "A"), list("b", "B"), list("s", "S"), holly];
        let t = Tree::new(&lists, &holds(&[("a", &["b", "a", "gone", "x"]), ("b", &["a"]), ("s", &["s"])]));
        assert_eq!(["a", "b"].iter().filter(|id| t.parent(id).is_none()).count(), 1);
        assert_eq!((t.parent("x"), t.parent("s")), (None, None));
        for id in ["a", "b", "s"] {
            t.descendants(id);
            t.ancestors(id);
        }
    }

    #[test]
    fn in_two_folders_the_one_its_named_after_has_it() {
        let t = Tree::new(
            &[list("f", "One"), list("g", "Two"), list("p", "Two - P")],
            &holds(&[("f", &["p"]), ("g", &["p"])]),
        );
        assert_eq!(t.parent("p"), Some("g"));
        assert!(t.children("f").is_empty());
        assert_eq!(t.holders("p"), ids(&["f", "g"]));
    }

    #[test]
    fn renaming_a_folder_renames_everything_in_it() {
        let to = |id: &str, name: &str| (id.to_owned(), name.to_owned());
        assert_eq!(
            tree().renames("90", "Decades - Nineties"),
            [
                to("90", "Decades - Nineties"),
                to("alt", "Decades - Nineties - Alt"),
                to("gr", "Decades - Nineties - Grunge")
            ]
        );
        assert!(tree().renames("90", "Decades - 90s").is_empty());
    }

    #[test]
    fn folders_left_with_nothing_go_up_to_one_that_has_something() {
        let gone = |t: &Tree, id: &str, to| t.emptied(id, t.parent(id), to);
        assert!(gone(&tree(), "alt", None).is_empty());
        let t = Tree::new(&lists(), &holds(&[("d", &["90"]), ("90", &["alt"])]));
        assert_eq!(gone(&t, "alt", None), ids(&["90", "d"]));
        // Moving it up a level leaves something in the outer one.
        assert_eq!(gone(&t, "alt", Some("d")), ids(&["90"]));
        assert!(gone(&t, "gym", None).is_empty());
    }

    #[test]
    fn a_playlist_already_deleted_still_empties_its_folder_unless_something_else_is_there() {
        let there: Vec<_> = lists().into_iter().filter(|p| p.id != "alt").collect();
        let t = Tree::new(&there, &holds(&[("d", &["90", "80"]), ("90", &["alt"])]));
        assert_eq!(t.emptied("alt", Some("90"), None), ids(&["90"]));
        assert!(Tree::new(&there, &inside()).emptied("alt", Some("90"), None).is_empty());
    }

    #[test]
    fn a_folders_songs_come_from_the_playlists_under_it() {
        let object = |t: &str| serde_json::from_str::<Object>(t).expect("rules");
        let mut rules: HashMap<_, _> = ["alt", "80", "gym"].map(|id| (id.to_owned(), None)).into();
        rules.insert("d".into(), Some(rules_of(&ids(&["90", "80"]))));
        rules.insert("90".into(), Some(rules_of(&ids(&["alt", "d", "gone"]))));
        let of = |rules: &HashMap<_, _>, id: &str| made_of(rules, id).map(|all| all.into_iter().collect::<Vec<_>>());
        assert_eq!(of(&rules, "gym"), Some(ids(&["gym"])));
        assert_eq!(of(&rules, "d"), Some(ids(&["80", "alt", "gone"])));
        // A smart one is its own.
        rules.insert("80".into(), Some(object(r#"{"any":[{"is":{"loved":true}}],"limit":5}"#)));
        assert_eq!(of(&rules, "d"), Some(ids(&["80", "alt", "gone"])));
        // What these have now says nothing of later.
        for unsure in [
            r#"{"all":[{"notInPlaylist":{"id":"alt"}}]}"#,
            r#"{"any":[{"inPlaylist":{"id":"alt"}},{"is":{"loved":true}}]}"#,
            r#"{"any":[{"inPlaylist":{"id":"alt"}}],"limit":5}"#,
            r#"{"any":[{"inPlaylist":{"id":"alt"}}],"limitPercent":5}"#,
            r#"{"all":[{"is":{"loved":true}}],"sort":"random"}"#,
        ] {
            rules.insert("80".into(), Some(object(unsure)));
            assert_eq!((of(&rules, "80"), of(&rules, "d")), (None, None), "{unsure}");
        }
    }

    /// Android's FolderRulesTest has the same case.
    #[test]
    fn picking_a_playlist_goes_through_the_folders() {
        let list = |id: &str, name: &str| Playlist { id: id.into(), name: name.into(), ..Playlist::default() };
        let lists = [
            ("f", "Rock"),
            ("a", "Rock - Live"),
            ("g", "Rock - Old"),
            ("b", "Rock - Old - 70s"),
            ("e", "Smart"),
            ("s", "Smart - One"),
            ("z", "Gym"),
        ]
        .map(|(id, name)| list(id, name));
        let t = Tree::new(&lists, &holds(&[("f", &["a", "g"]), ("g", &["b"]), ("e", &["s"])]));
        let set = |of: &[&str]| of.iter().map(|id| (*id).to_owned()).collect::<HashSet<_>>();
        let rows = |open: &[&str]| {
            let rows = t.rows(&ids(&["f", "a", "g", "b", "e", "s", "z"]), &set(&["a", "b", "z"]), &set(open));
            let said = rows.iter().map(|r| format!("{}{}{}", r.id, r.depth, if r.folder { "+" } else { "" }));
            said.collect::<Vec<_>>().join(" ")
        };
        // Nothing in Smart can be picked, so it isn't there.
        assert_eq!(rows(&[]), "f0+ z0");
        assert_eq!(rows(&["f"]), "f0+ a1 g1+ z0");
        assert_eq!(rows(&["f", "g"]), "f0+ a1 g1+ b2 z0");
        assert_eq!(rows(&["g"]), "f0+ z0");
    }

    #[test]
    fn nothing_goes_inside_itself() {
        let t = tree();
        let can = [("d", "90"), ("d", "d"), ("alt", "gym"), ("90", "d"), ("gym", "90")].map(|(a, b)| t.can_move(a, b));
        assert_eq!(can, [false, false, false, true, true]);
    }

    #[test]
    fn a_folder_is_as_recent_as_whats_in_it() {
        let last = tree().last_played(&[("alt".into(), 5), ("80".into(), 9), ("90".into(), 7)].into());
        assert_eq!((last["d"], last["90"], last.get("gym")), (9, 7, None));
    }
}
