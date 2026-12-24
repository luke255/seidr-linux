//! Version numbers, the same scheme as Android's (`update/Versions.kt`).
//!
//! A release is `major.minor.patch`; a beta of it is `major.minor.patch-beta.N` (N from 1 to 98), which comes
//! after everything before that release and before the release itself.

use std::fmt;

/// Where a release sorts among its own betas.
const RELEASE: u32 = 99;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
    pub beta: Option<u32>,
}

impl Version {
    /// `name` (a tag's leading `v` allowed), or `None` if it isn't a version this scheme can number.
    pub fn parse(name: &str) -> Option<Self> {
        let name = name.trim();
        let name = name.strip_prefix('v').unwrap_or(name);
        let (numbers, beta) = match name.split_once("-beta.") {
            Some((numbers, beta)) => (numbers, Some(number(beta)?)),
            None => (name, None),
        };
        let mut parts = numbers.split('.').map(number);
        let (major, minor, patch) = (parts.next()??, parts.next()??, parts.next()??);
        let numbered =
            parts.next().is_none() && minor < 100 && patch < 100 && beta.is_none_or(|n| (1..RELEASE).contains(&n));
        numbered.then_some(Self { major, minor, patch, beta })
    }

    /// Its place in the order of all versions.
    pub fn code(self) -> u64 {
        u64::from(self.major) * 1_000_000
            + u64::from(self.minor) * 10_000
            + u64::from(self.patch) * 100
            + u64::from(self.beta.unwrap_or(RELEASE))
    }

    /// The release this is, or is a beta of. Its `CHANGELOG.md` section goes by this name.
    pub fn base(self) -> Self {
        Self { beta: None, ..self }
    }

    pub fn is_beta(self) -> bool {
        self.beta.is_some()
    }

    /// AppStream's spelling. It sorts `1.0.0-beta.1` after `1.0.0`, but `1.0.0~beta.1` before it.
    pub fn appstream(self) -> String {
        self.to_string().replace("-beta.", "~beta.")
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.code().cmp(&other.code())
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        self.beta.map_or(Ok(()), |n| write!(f, "-beta.{n}"))
    }
}

/// Digits only: `parse` alone would also take `+1`. Bounded as Android's `toIntOrNull` is.
fn number(text: &str) -> Option<u32> {
    let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let n: i32 = digits.then(|| text.parse().ok())??;
    u32::try_from(n).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(name: &str) -> Version {
        Version::parse(name).unwrap()
    }

    #[test]
    fn codes_put_a_beta_after_what_came_before_its_release_and_before_the_release() {
        assert_eq!(1_170_199, v("1.17.1").code());
        assert_eq!(1_170_201, v("1.17.2-beta.1").code());
        assert!(v("1.17.1") < v("1.17.2-beta.1"));
        assert!(v("1.17.2-beta.1") < v("1.17.2-beta.2"));
        assert!(v("1.17.2-beta.98") < v("1.17.2"));
        assert!(v("1.17.2") < v("1.18.0-beta.1"));
        assert_eq!(v("1.17.1").code(), v("v1.17.1").code());
    }

    #[test]
    fn names_outside_the_scheme_dont_parse() {
        for bad in [
            "1.17",
            "1.100.0",
            "1.17.100",
            "1.17.2-beta.0",
            "1.17.2-beta.99",
            "1.17.2-rc.1",
            "1.17.2-beta",
            "nightly",
            // Not in Android's test, but its pattern refuses these too.
            "",
            "1.2.3.4",
            "+1.2.3",
            "vv1.2.3",
            "1.2.3-beta.1-beta.2",
            "99999999999.0.0",
        ] {
            assert_eq!(None, Version::parse(bad), "{bad}");
        }
    }

    #[test]
    fn a_beta_belongs_to_its_releases_notes() {
        assert_eq!("1.17.2", v("1.17.2-beta.3").base().to_string());
        assert_eq!("1.17.2", v("1.17.2").base().to_string());
        assert!(v("1.17.2-beta.3").is_beta());
        assert!(!v("1.17.2").is_beta());
    }

    #[test]
    fn spelt_as_it_was_read() {
        assert_eq!("1.17.2-beta.3", v("v1.17.2-beta.3").to_string());
        assert_eq!("1.17.2~beta.3", v("1.17.2-beta.3").appstream());
        assert_eq!("1.17.2", v("1.17.2").appstream());
    }

    #[test]
    fn this_builds_version_is_one() {
        assert!(Version::parse(env!("CARGO_PKG_VERSION")).is_some());
    }
}
