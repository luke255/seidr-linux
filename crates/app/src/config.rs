//! Which Seiðr this is. The id comes from `data/app-id` through `build.rs`, and nothing else spells it out:
//! what's kept on disk, on the bus or on the network is named from here, so both can be installed side by side.

pub const APP_ID: &str = env!("APP_ID");
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DEVEL: bool = cfg!(devel);
/// Never translated.
pub const NAME: &str = if DEVEL { "Seiðr (development)" } else { "Seiðr" };
pub const RESOURCES: &str = "/eu/bradshaw/Seidr";
