//! Which Seiðr this is. The id comes from `data/app-id` through `build.rs`, and nothing else spells it out:
//! what's kept on disk, on the bus or on the network is named from here, so both can be installed side by side.

pub const APP_ID: &str = env!("APP_ID");
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DEVEL: bool = cfg!(devel);
/// Never translated.
pub const NAME: &str = if DEVEL { "Seiðr (development)" } else { "Seiðr" };
pub const RESOURCES: &str = "/eu/bradshaw/Seidr";

/// The Flatpak's commit, which `flatpak info` shows too, or the source's. Bug reports ask for it.
pub fn build() -> Option<String> {
    let flatpak = std::fs::read_to_string("/.flatpak-info").ok();
    let commit = flatpak.as_deref().and_then(|info| info.lines().find_map(|line| line.strip_prefix("app-commit=")));
    let commit = commit.map_or(env!("BUILD"), |c| c.get(..12).unwrap_or(c));
    Some(commit.to_owned()).filter(|c| !c.is_empty())
}
