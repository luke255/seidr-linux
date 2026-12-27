//! What the build and release scripts need, in Rust so that version and changelog rules exist only once.
//!
//! ```text
//! cargo xtask data DIR             the desktop file, AppStream metainfo, icons and search, as DIR/share/…
//! cargo xtask install PREFIX       those, and the built release binary
//! cargo xtask release-check TAG…   may this version be released, TAGs being out already? Prints its notes
//! ```
//!
//! `SEIDR_PROFILE=release` makes the real app; anything else the development one, as in `crates/app/build.rs`.

use std::{
    env,
    error::Error,
    fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
    time::{SystemTime, UNIX_EPOCH},
};

use seidr_core::{
    changelog::{self, Release},
    links,
    version::Version,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match args[..] {
        ["data", dir] => data(Path::new(dir)),
        ["install", prefix] => install(Path::new(prefix)),
        ["release-check", ref tags @ ..] => release_check(tags),
        _ => Err("usage: cargo xtask data DIR | install PREFIX | release-check TAG…".into()),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("xtask: {e}");
            ExitCode::FAILURE
        }
    }
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(path: &str) -> Result<String> {
    fs::read_to_string(root().join(path)).map_err(|e| format!("{path}: {e}").into())
}

fn version() -> Result<Version> {
    let name = env!("CARGO_PKG_VERSION");
    Version::parse(name).ok_or_else(|| format!("Cargo.toml's version isn't major.minor.patch(-beta.N): {name}").into())
}

/// This version's releases, once `CHANGELOG.md` is fit to build from.
fn releases(version: Version) -> Result<Vec<Release>> {
    let releases = changelog::parse(&read("CHANGELOG.md")?);
    match changelog::problem(&releases, version) {
        Some(problem) => Err(problem.into()),
        None => Ok(releases),
    }
}

fn data(dir: &Path) -> Result<()> {
    let version = version()?;
    let devel = env::var("SEIDR_PROFILE").as_deref() != Ok("release");
    let id = format!("{}{}", read("data/app-id")?.trim(), if devel { ".Devel" } else { "" });
    let name = if devel { "Seiðr (development)" } else { "Seiðr" };
    let fill = |text: String| {
        text.replace("@APP_ID@", &id)
            .replace("@NAME@", name)
            .replace("@WEBSITE@", links::WEBSITE)
            .replace("@REPO@", links::REPO)
            .replace("@ISSUES@", links::ISSUES)
    };

    let write = |path: String, text: String| -> Result<()> {
        let path = dir.join("share").join(path);
        fs::create_dir_all(path.parent().ok_or("no folder")?)?;
        fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()).into())
    };
    write(format!("applications/{id}.desktop"), fill(translated("seidr.desktop.in", dir)?))?;
    write(
        format!("gnome-shell/search-providers/{id}.search-provider.ini"),
        fill(read("data/search-provider.ini.in")?),
    )?;
    // So a search can start it.
    let service = format!("[D-BUS Service]\nName={id}\nExec={}/bin/seidr --gapplication-service\n", dir.display());
    write(format!("dbus-1/services/{id}.service"), service)?;
    let block = appstream_releases(&releases(version)?, version, &build_date()?);
    write(
        format!("metainfo/{id}.metainfo.xml"),
        fill(translated("seidr.metainfo.xml.in", dir)?).replace("@RELEASES@", &block),
    )?;
    let icon = if devel { "data/icons/devel.svg" } else { "data/icons/release.svg" };
    write(format!("icons/hicolor/scalable/apps/{id}.svg"), read(icon)?)?;
    write(format!("icons/hicolor/symbolic/apps/{id}-symbolic.svg"), read("data/icons/symbolic.svg")?)
}

/// A file from `data/` with its text in every language.
fn translated(name: &str, dir: &Path) -> Result<String> {
    fs::create_dir_all(dir)?;
    let out = dir.join(name);
    let done = Command::new("python3")
        .arg(root().join("tools/i18n/i18n.py"))
        .arg("metadata")
        .arg(root().join("data").join(name))
        .arg(&out)
        .status()?;
    if !done.success() {
        return Err(format!("data/{name} couldn't be translated").into());
    }
    let text = fs::read_to_string(&out)?;
    fs::remove_file(out)?;
    Ok(text)
}

fn install(prefix: &Path) -> Result<()> {
    data(prefix)?;
    let target = env::var_os("CARGO_TARGET_DIR").map_or_else(|| root().join("target"), PathBuf::from);
    let bin = prefix.join("bin");
    fs::create_dir_all(&bin)?;
    fs::copy(target.join("release/seidr"), bin.join("seidr"))
        .map_err(|e| format!("target/release/seidr (cargo build --release first): {e}"))?;
    Ok(())
}

/// AppStream's `<release>` elements. Sections newer than `version` are notes written ahead, so they're left out.
/// A beta is a development release with its release's notes. A version with no date yet gets `today`.
fn appstream_releases(releases: &[Release], version: Version, today: &str) -> String {
    let mut xml = String::new();
    for release in releases {
        let Some(mut v) = Version::parse(&release.version).filter(|v| *v <= version.base()) else {
            continue;
        };
        if v == version.base() {
            v = version;
        }
        let kind = if v.is_beta() { "development" } else { "stable" };
        let date = release.date.as_deref().unwrap_or(today);
        xml += &format!("    <release version=\"{}\" type=\"{kind}\" date=\"{date}\">\n", v.appstream());
        xml += "      <description>\n        <ul>\n";
        for item in &release.items {
            xml += &format!("          <li>{}</li>\n", escape(item));
        }
        xml += "        </ul>\n      </description>\n    </release>\n";
    }
    xml
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Today, or what `SOURCE_DATE_EPOCH` says (flatpak-builder sets it, so builds can be repeated).
fn build_date() -> Result<String> {
    let seconds = match env::var("SOURCE_DATE_EPOCH") {
        Ok(s) => s.parse()?,
        Err(_) => SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
    };
    Ok(date(seconds))
}

/// `YYYY-MM-DD` of a Unix time, in UTC (Howard Hinnant's `civil_from_days`, for days from 1970 on).
fn date(seconds: u64) -> String {
    let z = seconds / 86_400 + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (day, month) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

fn release_check(tags: &[&str]) -> Result<()> {
    let version = version()?;
    let releases = releases(version)?;
    let release = releasable(&releases, version, tags)?;
    for item in &release.items {
        println!("- {item}");
    }
    Ok(())
}

/// Stricter than what a build needs: this version on top, dated, and newer than everything out, betas included.
fn releasable<'a>(releases: &'a [Release], version: Version, tags: &[&str]) -> Result<&'a Release> {
    let base = version.base().to_string();
    let top = releases.first().ok_or("CHANGELOG.md is empty")?;
    if top.version != base {
        return Err(format!(
            "CHANGELOG.md's top section is {}, not {base}: write this version's notes first",
            top.version
        )
        .into());
    }
    if let Some(out) = tags.iter().find(|t| Version::parse(t).is_some_and(|t| t >= version)) {
        return Err(format!("{out} is already out, and {version} isn't newer: bump the version in Cargo.toml").into());
    }
    if top.date.is_none() {
        return Err(format!("CHANGELOG.md's {base} section needs its date: <!-- released: YYYY-MM-DD -->").into());
    }
    Ok(top)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(name: &str) -> Version {
        Version::parse(name).unwrap()
    }

    fn log() -> Vec<Release> {
        changelog::parse(
            "## 1.2.0\n- Ahead\n## 1.1.0\n- Yes & <no>\n## 1.0.0\n<!-- released: 2026-12-01 -->\n- First\n",
        )
    }

    #[test]
    fn a_beta_is_a_development_release_and_notes_ahead_stay_out() {
        let xml = appstream_releases(&log(), v("1.1.0-beta.2"), "2027-01-02");
        assert!(xml.contains(r#"<release version="1.1.0~beta.2" type="development" date="2027-01-02">"#), "{xml}");
        assert!(xml.contains(r#"<release version="1.0.0" type="stable" date="2026-12-01">"#), "{xml}");
        assert!(xml.contains("<li>Yes &amp; &lt;no&gt;</li>"), "{xml}");
        assert!(!xml.contains("Ahead"), "{xml}");
    }

    #[test]
    fn a_release_must_be_newest_on_top_and_dated() {
        let dated = changelog::parse("## 1.1.0\n<!-- released: 2027-01-02 -->\n- A\n");
        let refused = |releases: &[Release], version, tags: &[&str]| {
            releasable(releases, v(version), tags).err().map(|e| e.to_string()).unwrap_or_default()
        };
        assert_eq!("", refused(&dated, "1.1.0", &["v1.0.0", "v1.1.0-beta.3", "nightly"]));
        assert_eq!("", refused(&dated, "1.1.0-beta.4", &["v1.0.0", "v1.1.0-beta.3"]));
        assert!(refused(&dated, "1.1.0-beta.3", &["v1.1.0-beta.3"]).contains("already out"));
        assert!(refused(&dated, "1.1.0-beta.3", &["v1.1.0"]).contains("already out"));
        assert!(refused(&log(), "1.1.0", &[]).contains("top section is 1.2.0"));
        assert!(refused(&log(), "1.2.0", &[]).contains("needs its date"));
    }

    #[test]
    fn dates() {
        assert_eq!("1970-01-01", date(0));
        assert_eq!("2024-02-29", date(1_709_164_800));
        assert_eq!("2026-12-31", date(1_798_761_599));
        assert_eq!("2027-01-01", date(1_798_761_600));
    }
}
