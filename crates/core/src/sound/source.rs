//! Where a song comes from, decided when it's opened and not before. The rules come before any file, kept streams included.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Not on a kid's list, or clean mode's.
    NotApproved,
    /// The server's out of reach and it isn't downloaded.
    Offline,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source<F> {
    File(F),
    Stream,
}

/// Whatever route a song came by, it plays only if `allowed`. Then a downloaded file, even online; out of reach fails at
/// once.
pub fn source<F>(allowed: bool, file: Option<F>, online: bool) -> Result<Source<F>, Refused> {
    match file {
        _ if !allowed => Err(Refused::NotApproved),
        Some(file) => Ok(Source::File(file)),
        None if online => Ok(Source::Stream),
        None => Err(Refused::Offline),
    }
}
