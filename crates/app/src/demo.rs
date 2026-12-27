//! The build for the README's and the app store's pictures (`cargo build -p seidr --features demo`), so two runs give the same
//! picture: what's different each time is fixed here, and shuffles and presets are in the engine and the visualiser under
//! the same feature. No other build has any of it. Turn the desktop's animations off for it, or nothing that moves stands still.

use seidr_core::connect::message::Peer;

/// In place of the server's own address.
pub const HOST: &str = "music.example.com";
/// This computer's name.
pub const NAME: &str = "Laptop";

/// Whether songs move on as they do for anyone: for a film of the lyrics (`scripts/film.py`).
pub fn plays() -> bool {
    static PLAYS: std::sync::LazyLock<bool> =
        std::sync::LazyLock::new(|| std::env::var_os("SEIDR_DEMO_PLAYS").is_some());
    *PLAYS
}

/// Where every song is: a good part of the way in.
pub fn position(at: f64, length: f64) -> f64 {
    if plays() { at } else { length * 0.38 }
}

/// The other devices Play on lists, in place of whoever's real ones.
pub fn devices() -> Vec<Peer> {
    [("Pixel", "phone"), ("Living room", "tv")]
        .into_iter()
        .map(|(name, kind)| {
            let told = serde_json::json!({ "id": name, "name": name, "hosts": [], "port": 0, "kind": kind });
            serde_json::from_value(told).expect("a device")
        })
        .collect()
}
