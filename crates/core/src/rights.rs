//! Who can do what with a playlist.

/// Whoever's looking.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Looker {
    Grown,
    Kid,
    Guest,
}

/// What kind of playlist it is, to them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Kind {
    pub others: bool,
    /// Its songs come from its rules.
    pub smart: bool,
    pub wrapped: bool,
    /// A smart one too, whose rules are what's in it.
    pub folder: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rights {
    /// Which songs are in it, and their order.
    pub songs: bool,
    pub rename: bool,
    pub delete: bool,
    /// Its earlier versions.
    pub history: bool,
    /// A smart one's.
    pub rules: bool,
    /// Into and out of folders, on a server that has them.
    pub shelve: bool,
    /// With everybody on the server.
    pub share: bool,
    pub picture: bool,
    pub copy: bool,
    pub star: bool,
    pub download: bool,
}

pub fn of(looker: Looker, kind: Kind) -> Rights {
    if looker == Looker::Guest {
        return Rights::default();
    }
    let mine = !kind.others && !kind.wrapped;
    // A smart playlist is a grown-up's to change, even a kid's own.
    let whole = mine && !(kind.smart && looker == Looker::Kid);
    Rights {
        songs: mine && !kind.smart,
        rename: whole,
        delete: whole,
        history: whole && !kind.folder,
        rules: whole && kind.smart && !kind.folder,
        shelve: mine && looker == Looker::Grown,
        share: mine,
        picture: mine,
        copy: !mine,
        star: !kind.wrapped,
        download: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // LIB-168
    #[test]
    fn who_can_change_what() {
        let says = |looker, others, smart, wrapped| {
            let r = of(looker, Kind { others, smart, wrapped, folder: false });
            let all = [
                (r.songs, "songs"),
                (r.rename, "name"),
                (r.delete, "delete"),
                (r.history, "history"),
                (r.rules, "rules"),
                (r.shelve, "shelve"),
                (r.share, "share"),
                (r.picture, "picture"),
                (r.copy, "copy"),
                (r.star, "star"),
                (r.download, "download"),
            ];
            all.iter().filter(|(can, _)| *can).map(|(_, what)| *what).collect::<Vec<_>>().join(" ")
        };
        let (grown, kid, guest) = (Looker::Grown, Looker::Kid, Looker::Guest);
        for who in [grown, kid] {
            let shelve = if who == grown { "shelve " } else { "" };
            let all = format!("songs name delete history {shelve}share picture star download");
            assert_eq!(says(who, false, false, false), all);
            assert_eq!(says(who, true, false, false), "copy star download");
            assert_eq!(says(who, true, true, false), "copy star download");
            assert_eq!(says(who, false, false, true), "copy download");
        }
        assert_eq!(says(grown, false, true, false), "name delete history rules shelve share picture star download");
        assert_eq!(says(kid, false, true, false), "share picture star download");
        assert_eq!(says(guest, false, false, false), "");
        let folder = of(grown, Kind { smart: true, folder: true, ..Kind::default() });
        assert!(folder.shelve && folder.rename && folder.delete && !folder.rules && !folder.history && !folder.songs);
    }
}
