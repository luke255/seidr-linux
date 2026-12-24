//! Save data on metered connections.

/// A bitrate the connection carries comfortably (about a tenth of it, so a song gets well ahead of itself and survives a
/// dip).
pub fn kbps(bits_per_second: u64) -> u32 {
    match bits_per_second {
        3_200_000.. => 320,
        1_920_000.. => 192,
        _ => 128,
    }
}

/// What a song is streamed as when it's first opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    /// The file as it is on the server.
    Original,
    /// An MP3 at this many kbit/s.
    Mp3(u32),
    /// The original, and ask the server whether it can convert.
    Ask,
}

/// `can`: whether the server converts, None if it's not known. `speed` in bits a second, None before anything's been
/// measured: then it's taken to be a good one, as an ordinary connection is and as Android's guess has it.
pub fn choose(save: bool, metered: bool, can: Option<bool>, speed: Option<u64>) -> Choice {
    match can {
        _ if !save || !metered => Choice::Original,
        Some(true) => Choice::Mp3(kbps(speed.unwrap_or(3_200_000))),
        Some(false) => Choice::Original,
        None => Choice::Ask,
    }
}
