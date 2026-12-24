//! `CHANGELOG.md`, the one source for What's new, AppStream's releases and release notes.
//!
//! `## <version>` headings, each with a list of `- ` items; continuation lines are indented. `**bold**` markers
//! are dropped and anything else is ignored, as on Android (`update/Changelog.kt`). One addition, which Android's
//! parser would ignore: `<!-- released: 2027-01-31 -->` in a section, because AppStream wants a date.

use crate::version::Version;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub items: Vec<String>,
    /// `YYYY-MM-DD`, once it's out.
    pub date: Option<String>,
}

pub fn parse(text: &str) -> Vec<Release> {
    let mut releases: Vec<Release> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim_end();
        if let Some(version) = line.strip_prefix("## ") {
            releases.push(Release { version: version.trim().to_owned(), ..Release::default() });
            continue;
        }
        let Some(release) = releases.last_mut() else {
            continue;
        };
        if let Some(item) = line.strip_prefix("- ") {
            release.items.push(item.trim().to_owned());
        } else if let Some(date) = line.strip_prefix("<!-- released: ").and_then(|l| l.strip_suffix(" -->")) {
            release.date = Some(date.trim().to_owned());
        } else if line.starts_with(char::is_whitespace)
            && let Some(item) = release.items.last_mut()
        {
            item.push(' ');
            item.push_str(line.trim());
        }
    }
    for item in releases.iter_mut().flat_map(|r| &mut r.items) {
        *item = item.replace("**", "");
    }
    releases
}

/// The section for `version`: a beta's is its release's.
pub fn section(releases: &[Release], version: Version) -> Option<&Release> {
    let name = version.base().to_string();
    releases.iter().find(|r| r.version == name)
}

/// What stops `version` being built from this changelog, if anything. A newer section on top is fine: notes
/// being written ahead of the next release.
pub fn problem(releases: &[Release], version: Version) -> Option<String> {
    let base = version.base();
    let Some(mine) = section(releases, version) else {
        return Some(format!("CHANGELOG.md has no '## {base}' section"));
    };
    if mine.items.is_empty() {
        return Some(format!("CHANGELOG.md's '## {base}' has no entries"));
    }
    let mut above: Option<Version> = None;
    for release in releases {
        let name = &release.version;
        let Some(v) = Version::parse(name) else {
            return Some(format!("CHANGELOG.md: '## {name}' isn't a version"));
        };
        if v.is_beta() {
            return Some(format!("CHANGELOG.md: '## {name}' is a beta; its notes go under its release"));
        }
        if above.is_some_and(|a| a <= v) {
            return Some(format!("CHANGELOG.md isn't newest first at '## {name}'"));
        }
        above = Some(v);
    }
    let top = &releases.first()?.version;
    (Version::parse(top)? < base).then(|| format!("CHANGELOG.md's top section, {top}, is older than {base}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "\
# What's new

Intro text, ignored.

## 1.2.0

- **Update everything.** Then
  carry on.
- Second

## 1.1.0
<!-- released: 2026-12-01 -->

- Only one
";

    fn v(name: &str) -> Version {
        Version::parse(name).unwrap()
    }

    #[test]
    fn parses_headings_bullets_and_continuation_lines() {
        let releases = parse(TEXT);
        assert_eq!(
            vec![
                Release {
                    version: "1.2.0".into(),
                    items: vec!["Update everything. Then carry on.".into(), "Second".into()],
                    date: None,
                },
                Release { version: "1.1.0".into(), items: vec!["Only one".into()], date: Some("2026-12-01".into()) },
            ],
            releases
        );
        assert_eq!(None, section(&releases, v("9.9.9")));
        assert_eq!("1.2.0", section(&releases, v("1.2.0-beta.4")).unwrap().version);
    }

    #[test]
    fn a_version_needs_notes_in_order() {
        let problem = |text: &str, version| problem(&parse(text), v(version)).unwrap_or_default();
        assert_eq!("", problem(TEXT, "1.2.0"));
        assert_eq!("", problem(TEXT, "1.2.0-beta.1"));
        // Notes written ahead.
        assert_eq!("", problem(TEXT, "1.1.0"));
        assert!(problem(TEXT, "1.3.0").contains("no '## 1.3.0' section"));
        assert!(problem("## 1.0.0\n\nWords.\n", "1.0.0").contains("no entries"));
        assert!(problem("## 1.0.0\n- a\n## 1.1.0\n- b\n", "1.0.0").contains("newest first"));
        assert!(problem("## 1.0.0\n- a\n## 1.0.0\n- b\n", "1.0.0").contains("newest first"));
        assert!(problem("## 1.0.0\n- a\n## soon\n- b\n", "1.0.0").contains("isn't a version"));
        assert!(problem("## 1.1.0-beta.1\n- a\n## 1.0.0\n- b\n", "1.0.0").contains("is a beta"));
    }

    /// The gate on every push: a version can't be bumped without notes.
    #[test]
    fn changelog_has_an_entry_for_this_version() {
        let releases = parse(include_str!("../../../CHANGELOG.md"));
        assert_eq!(None, problem(&releases, v(env!("CARGO_PKG_VERSION"))));
    }
}
