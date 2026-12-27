//! A connection's handshake and its sealed frames, without the connection: bytes go in and come out, whatever carries them.
//!
//! The four handshakes (`docs/parity/areas/CON.notes.md` has the bytes):
//!
//! - **account** (`SLC3`): between one person's devices, with a key each makes for the one call. Another account, or an old
//!   password, shows on the first frame, as [`LineError::WrongAccount`]. (`SLC2`, up to protocol 6, was from the password
//!   alone, so it's never answered.)
//! - **guest** (`SLG1`): with a device that takes anyone. Compare [`With::Guest`]'s code if its key has changed. One that
//!   doesn't now finishes it all the same ([`With::Refused`]), to say so where nobody else can.
//! - **share** (`SLS1`): with someone in the same queue; each has the other's key from the server.
//! - **meet** (`SLB1`): both show their long-term keys. Over Bluetooth, with someone never seen before; over the network only
//!   while a code's been forgotten here, with whoever can take the lock off ([`crate::lock_reset`]).

use std::fmt;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use flate2::write::ZlibEncoder;
use flate2::{Compression, Decompress, FlushDecompress, Status};
use std::io::Write;
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use super::keys::{self, Bytes32, Identity, OwnKeys};
use super::message::Message;

const ACCOUNT: &[u8; 4] = b"SLC3";
const OLD_ACCOUNT: &[u8; 4] = b"SLC2";
const GUEST: &[u8; 4] = b"SLG1";
const SHARE: &[u8; 4] = b"SLS1";
const MEET: &[u8; 4] = b"SLB1";

const MAX_BLOB: usize = 1024;
/// Sixteen fresh random bytes for each handshake.
pub type HandshakeNonce = [u8; 16];
/// Twelve fresh random bytes for each frame.
pub type FrameNonce = [u8; 12];
const FRAME_NONCE: usize = 12;
const TAG: usize = 16;

/// A queue of tens of thousands of songs still fits, packed.
const MAX_FRAME: usize = 8 * 1024 * 1024;
const MAX_PLAIN: usize = 32 * 1024 * 1024;
/// The first message, and everything from someone unknown until they're let in: a greeting, a login, a knock.
const SMALL_FRAME: usize = 256 * 1024;
const SMALL_PLAIN: usize = 2 * 1024 * 1024;

/// Why a line is over. None is worth carrying on after: hang up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineError {
    /// It doesn't speak this.
    NotSeidr,
    /// It wanted the other handshake: it signed in or out since it was found.
    SignedInOrOut,
    /// Its first frame doesn't open: it's signed in as someone else, or with an old password.
    WrongAccount,
    /// Nobody was let in as that session.
    Nobody,
    BadHandshake,
    /// Not a P-256 public key.
    BadKey,
    /// The nonce isn't the one it promised: someone's between the two.
    NotPromised,
    BadFrame,
    NotVerified,
    TooBig,
    /// Not packed as it should be, or not a message this version knows.
    Unreadable,
}

impl fmt::Display for LineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            LineError::NotSeidr => "not a Seiðr device",
            LineError::SignedInOrOut => "signed in or out since it was found",
            LineError::WrongAccount => "not the same account",
            LineError::Nobody => "nobody's here as that",
            LineError::BadHandshake => "bad handshake",
            LineError::BadKey => "bad key",
            LineError::NotPromised => "handshake didn't verify",
            LineError::BadFrame => "bad frame",
            LineError::NotVerified => "frame didn't verify",
            LineError::TooBig => "message too large",
            LineError::Unreadable => "unreadable message",
        })
    }
}

impl std::error::Error for LineError {}

/// The public key of whoever was let in as a session, if anyone was.
pub type KeyOf = Box<dyn Fn(&str) -> Option<Vec<u8>> + Send>;

/// Which handshakes a host takes.
pub struct Takes {
    own: Option<(OwnKeys, Identity)>,
    guests: bool,
    near: bool,
    meets: bool,
    key_of: KeyOf,
}

impl fmt::Debug for Takes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Takes {{ own: {}, guests: {}, near: {}, meets: {} }}",
            self.own.is_some(),
            self.guests,
            self.near,
            self.meets
        )
    }
}

impl Takes {
    /// Over the network. `own`: the account's keys, and one made for this one call; None while nobody's signed in, or their
    /// keys aren't known yet. `guests`: nobody's signed in, the picker is up, or anyone may play here. Whoever's in the queue
    /// (`key_of`), always.
    pub fn network(own: Option<(OwnKeys, Identity)>, guests: bool, key_of: KeyOf) -> Takes {
        Takes { own, guests, near: false, meets: false, key_of }
    }

    /// The same, and with `forgot`, whoever can take a forgotten code's lock off.
    pub fn or_for_a_lock(self, forgot: bool) -> Takes {
        Takes { meets: self.meets || forgot, ..self }
    }

    /// Over Bluetooth: someone in the queue already, or someone new.
    pub fn near(key_of: KeyOf) -> Takes {
        Takes { own: None, guests: false, near: true, meets: true, key_of }
    }
}

/// What the handshake settled about the other end.
#[derive(Clone, PartialEq, Eq)]
pub enum With {
    /// Another of this person's devices, once its first frame opens.
    Account,
    /// `host_key`: the host's long-term key, to remember ([`keys::fingerprint`]). `code`: what both screens show.
    Guest { host_key: Vec<u8>, code: String },
    /// Host: a guest, and there's no taking them now. Read their hello, say [`Message::Ended`], and hang up.
    Refused,
    /// Someone in the same queue, as this session.
    Share { session: String },
    /// Someone near, or at a lock's other end. `key`: their long-term key. `salt`: only these two have it (`share::places`).
    Met { key: Vec<u8>, salt: Vec<u8> },
}

/// Neither the code nor the salt, which are for these two only.
impl fmt::Debug for With {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            With::Account => "Account",
            With::Guest { .. } => "Guest(…)",
            With::Refused => "Refused",
            With::Share { .. } => "Share(…)",
            With::Met { .. } => "Met(…)",
        })
    }
}

/// An open line. Its two halves are apart so that one task can read while others send.
#[derive(Debug)]
pub struct Line {
    pub send: Sealer,
    pub receive: Opener,
    pub with: With,
}

enum Stage {
    AccountDialled(OwnKeys),
    GuestDialled,
    GuestPromised {
        h_key: Vec<u8>,
        promise: Vec<u8>,
    },
    ShareDialled {
        session: String,
        host_key: Vec<u8>,
    },
    Met,
    // The host's.
    Magic(Takes),
    AccountAnswered(OwnKeys, Identity),
    /// One of an account's that can only be told to call as a guest, once all it's sent is read: hanging up on something
    /// unread can lose the answer.
    Turned {
        old: bool,
    },
    GuestCalled {
        refused: bool,
    },
    GuestAnswered {
        c_key: Vec<u8>,
        refused: bool,
    },
    ShareCalled(KeyOf),
    MetCalled,
    Over,
}

/// One side of a handshake: [`Handshake::feed`] it what arrives and send what's [`Handshake::outgoing`], until it gives a
/// [`Line`]. Give up on one that takes too long (5 s for a host, 15 s for a sender).
pub struct Handshake {
    stage: Stage,
    /// The long-term key, or a guest's or account's dial's fresh one.
    mine: Option<Identity>,
    nonce: HandshakeNonce,
    heard: Vec<u8>,
    out: Vec<u8>,
}

impl fmt::Debug for Handshake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Handshake(…)")
    }
}

impl Handshake {
    fn new(stage: Stage, mine: Option<Identity>, nonce: HandshakeNonce) -> Handshake {
        Handshake { stage, mine, nonce, heard: Vec::new(), out: Vec::new() }
    }

    /// Calls another of this person's devices, with a key made for this one call.
    pub fn dial_account(own: &OwnKeys, fresh: Identity) -> Handshake {
        let mut h = Handshake::new(Stage::AccountDialled(own.clone()), None, [0; 16]);
        h.out.extend(ACCOUNT);
        h.blob(fresh.public());
        h.mine = Some(fresh);
        h
    }

    /// Calls a device that takes guests, with a key made for this one call.
    pub fn dial_guest(fresh: Identity, nonce: HandshakeNonce) -> Handshake {
        let mut h = Handshake::new(Stage::GuestDialled, None, nonce);
        h.out.extend(GUEST);
        h.blob(fresh.public());
        h.mine = Some(fresh);
        h
    }

    /// Calls the device whose queue this one is in, as `session`. `host_key` is from its list on the server.
    pub fn dial_share(session: &str, identity: Identity, host_key: &[u8], nonce: HandshakeNonce) -> Handshake {
        let stage = Stage::ShareDialled { session: session.into(), host_key: host_key.into() };
        let mut h = Handshake::new(stage, Some(identity), nonce);
        h.out.extend(SHARE);
        h.blob(session.as_bytes());
        h.blob(&nonce);
        h
    }

    /// Calls someone found over Bluetooth, who may or may not be on the same server.
    pub fn meet(identity: Identity, nonce: HandshakeNonce) -> Handshake {
        let mut h = Handshake::new(Stage::Met, None, nonce);
        h.out.extend(MEET);
        h.blob(identity.public());
        h.blob(&nonce);
        h.mine = Some(identity);
        h
    }

    /// Answers a call. `identity`: this device's long-term key.
    pub fn answer(takes: Takes, identity: Identity, nonce: HandshakeNonce) -> Handshake {
        Handshake::new(Stage::Magic(takes), Some(identity), nonce)
    }

    /// What's to be sent now. Also after [`Handshake::feed`] fails, and after it gives a line, before anything sealed.
    pub fn outgoing(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.out)
    }

    /// Takes what's arrived. None: it needs more. Anything after the handshake is passed on to the line.
    pub fn feed(&mut self, bytes: &[u8]) -> Result<Option<Line>, LineError> {
        self.heard.extend(bytes);
        loop {
            match self.step() {
                Ok(Next::More) => return Ok(None),
                Ok(Next::Again) => {}
                Ok(Next::Done(line)) => return Ok(Some(*line)),
                Err(e) => {
                    self.stage = Stage::Over;
                    return Err(e);
                }
            }
        }
    }

    fn step(&mut self) -> Result<Next, LineError> {
        match std::mem::replace(&mut self.stage, Stage::Over) {
            Stage::Over => Err(LineError::BadHandshake),

            Stage::AccountDialled(own) => {
                if !self.magic(ACCOUNT)? {
                    return Ok(self.wait(Stage::AccountDialled(own)));
                }
                let Some([h_key]) = self.blobs(4)? else { return Ok(self.wait(Stage::AccountDialled(own))) };
                let mine = self.mine()?;
                let shared = mine.agree(&h_key).ok_or(LineError::BadKey)?;
                let key = keys::own_session(&own, &shared, mine.public(), &h_key);
                Ok(self.done(key, With::Account, false, false))
            }

            Stage::GuestDialled => {
                if !self.magic(GUEST)? {
                    return Ok(self.wait(Stage::GuestDialled));
                }
                let Some([h_key, promise]) = self.blobs(4)? else { return Ok(self.wait(Stage::GuestDialled)) };
                let nonce = self.nonce;
                self.blob(&nonce);
                self.stage = Stage::GuestPromised { h_key, promise };
                Ok(Next::Again)
            }
            Stage::GuestPromised { h_key, promise } => {
                let Some([h_nonce]) = self.blobs(0)? else {
                    return Ok(self.wait(Stage::GuestPromised { h_key, promise }));
                };
                let mine = self.mine()?;
                let c_key = mine.public().to_vec();
                if !bool::from(promise.ct_eq(&keys::commit(&h_nonce, &c_key, &h_key)[..])) {
                    return Err(LineError::NotPromised);
                }
                let shared = mine.agree(&h_key).ok_or(LineError::BadKey)?;
                let nonce = self.nonce;
                let code = keys::code(&c_key, &h_key, &nonce, &h_nonce);
                let key = keys::guest_session(&shared, &c_key, &h_key, &nonce, &h_nonce);
                Ok(self.done(key, With::Guest { host_key: h_key, code }, false, false))
            }

            Stage::ShareDialled { session, host_key } => {
                if !self.magic(SHARE)? {
                    return Ok(self.wait(Stage::ShareDialled { session, host_key }));
                }
                let Some([h_nonce]) = self.blobs(4)? else {
                    return Ok(self.wait(Stage::ShareDialled { session, host_key }));
                };
                let shared = self.mine()?.agree(&host_key).ok_or(LineError::BadKey)?;
                let key = keys::share_session(&shared, &session, &self.nonce, &h_nonce);
                Ok(self.done(key, With::Share { session }, false, false))
            }

            Stage::Met => {
                if !self.magic(MEET)? {
                    return Ok(self.wait(Stage::Met));
                }
                let Some([theirs, h_nonce]) = self.blobs(4)? else { return Ok(self.wait(Stage::Met)) };
                let shared = self.mine()?.agree(&theirs).ok_or(LineError::BadKey)?;
                let nonce = self.nonce;
                Ok(self.met(&shared, theirs, &nonce, &h_nonce, false))
            }

            Stage::Magic(takes) => {
                let Some(magic) = self.heard.first_chunk::<4>().copied() else {
                    return Ok(self.wait(Stage::Magic(takes)));
                };
                self.heard.drain(..4);
                self.stage = match (&magic, takes) {
                    (ACCOUNT, Takes { own: Some((own, fresh)), near: false, .. }) => {
                        // Before the other's key is in: it's owed one either way.
                        self.out.extend(ACCOUNT);
                        self.blob(fresh.public());
                        Stage::AccountAnswered(own, fresh)
                    }
                    (ACCOUNT | OLD_ACCOUNT, Takes { near: false, .. }) => Stage::Turned { old: &magic == OLD_ACCOUNT },
                    (GUEST, Takes { guests, near: false, .. }) => Stage::GuestCalled { refused: !guests },
                    (SHARE, Takes { key_of, .. }) => Stage::ShareCalled(key_of),
                    (MEET, Takes { meets: true, .. }) => Stage::MetCalled,
                    _ => return Err(LineError::NotSeidr),
                };
                Ok(Next::Again)
            }
            Stage::AccountAnswered(own, fresh) => {
                let Some([c_key]) = self.blobs(0)? else { return Ok(self.wait(Stage::AccountAnswered(own, fresh))) };
                let shared = fresh.agree(&c_key).ok_or(LineError::BadKey)?;
                let key = keys::own_session(&own, &shared, &c_key, fresh.public());
                Ok(self.done(key, With::Account, true, false))
            }
            Stage::Turned { old } => {
                let all = if old { self.heard.len() >= self.nonce.len() } else { self.blobs::<1>(0)?.is_some() };
                if !all {
                    return Ok(self.wait(Stage::Turned { old }));
                }
                self.out.extend(GUEST);
                Err(LineError::SignedInOrOut)
            }
            Stage::GuestCalled { refused } => {
                let Some([c_key]) = self.blobs(0)? else { return Ok(self.wait(Stage::GuestCalled { refused })) };
                let h_key = self.mine()?.public().to_vec();
                let promise = keys::commit(&self.nonce, &c_key, &h_key);
                self.out.extend(GUEST);
                self.blob(&h_key);
                self.blob(&promise[..]);
                self.stage = Stage::GuestAnswered { c_key, refused };
                Ok(Next::Again)
            }
            Stage::GuestAnswered { c_key, refused } => {
                let Some([c_nonce]) = self.blobs(0)? else {
                    return Ok(self.wait(Stage::GuestAnswered { c_key, refused }));
                };
                let nonce = self.nonce;
                self.blob(&nonce);
                let mine = self.mine()?;
                let h_key = mine.public().to_vec();
                let shared = mine.agree(&c_key).ok_or(LineError::BadKey)?;
                let code = keys::code(&c_key, &h_key, &c_nonce, &nonce);
                let key = keys::guest_session(&shared, &c_key, &h_key, &c_nonce, &nonce);
                let with = if refused { With::Refused } else { With::Guest { host_key: h_key, code } };
                Ok(self.done(key, with, true, true))
            }
            Stage::ShareCalled(key_of) => {
                let Some([session, c_nonce]) = self.blobs(0)? else { return Ok(self.wait(Stage::ShareCalled(key_of))) };
                let session = String::from_utf8_lossy(&session).into_owned();
                let theirs = key_of(&session).ok_or(LineError::Nobody)?;
                let nonce = self.nonce;
                self.out.extend(SHARE);
                self.blob(&nonce);
                let shared = self.mine()?.agree(&theirs).ok_or(LineError::BadKey)?;
                let key = keys::share_session(&shared, &session, &c_nonce, &nonce);
                Ok(self.done(key, With::Share { session }, true, false))
            }
            Stage::MetCalled => {
                let Some([theirs, c_nonce]) = self.blobs(0)? else { return Ok(self.wait(Stage::MetCalled)) };
                let nonce = self.nonce;
                let public = self.mine()?.public().to_vec();
                self.out.extend(MEET);
                self.blob(&public);
                self.blob(&nonce);
                let shared = self.mine()?.agree(&theirs).ok_or(LineError::BadKey)?;
                Ok(self.met(&shared, theirs, &c_nonce, &nonce, true))
            }
        }
    }

    fn mine(&self) -> Result<&Identity, LineError> {
        self.mine.as_ref().ok_or(LineError::BadHandshake)
    }

    fn wait(&mut self, stage: Stage) -> Next {
        self.stage = stage;
        Next::More
    }

    /// Sender: whether the answer's four bytes are here, and the right ones. They stay until what follows them is in.
    fn magic(&self, wanted: &[u8; 4]) -> Result<bool, LineError> {
        match self.heard.first_chunk::<4>() {
            None => Ok(false),
            Some(m) if m == wanted => Ok(true),
            Some(ACCOUNT | OLD_ACCOUNT | GUEST) => Err(LineError::SignedInOrOut),
            Some(_) => Err(LineError::NotSeidr),
        }
    }

    fn blob(&mut self, b: &[u8]) {
        // A session's name is the only one that isn't of a fixed size; one too long is refused by the other end.
        self.out.extend(u16::try_from(b.len()).unwrap_or(u16::MAX).to_be_bytes());
        self.out.extend(b);
    }

    /// The next `N` blobs from `at`, all or none. One that's too long is refused as soon as it says so.
    fn blobs<const N: usize>(&mut self, mut at: usize) -> Result<Option<[Vec<u8>; N]>, LineError> {
        let mut out = std::array::from_fn(|_| Vec::new());
        for blob in &mut out {
            let Some(len) = self.heard.get(at..).and_then(|b| b.first_chunk::<2>()) else { return Ok(None) };
            let len = usize::from(u16::from_be_bytes(*len));
            if len > MAX_BLOB {
                return Err(LineError::BadHandshake);
            }
            let from = at.saturating_add(2);
            let to = from.saturating_add(len);
            let Some(b) = self.heard.get(from..to) else { return Ok(None) };
            *blob = b.to_vec();
            at = to;
        }
        self.heard.drain(..at);
        Ok(Some(out))
    }

    fn met(&mut self, shared: &Bytes32, theirs: Vec<u8>, c_nonce: &[u8], h_nonce: &[u8], host: bool) -> Next {
        let key = keys::share_session(shared, "met", c_nonce, h_nonce);
        let salt = keys::share_session(shared, "places", c_nonce, h_nonce).to_vec();
        self.done(key, With::Met { key: theirs, salt }, host, host)
    }

    fn done(&mut self, key: Bytes32, with: With, host: bool, stranger: bool) -> Next {
        let heard = std::mem::take(&mut self.heard);
        Next::Done(Box::new(Line::new(&key, with, host, stranger, heard)))
    }
}

enum Next {
    More,
    Again,
    Done(Box<Line>),
}

impl Line {
    fn new(key: &Bytes32, with: With, host: bool, stranger: bool, heard: Vec<u8>) -> Line {
        Line {
            send: Sealer { cipher: Aes256Gcm::new((&**key).into()), side: side(host), sent: 0 },
            receive: Opener {
                cipher: Aes256Gcm::new((&**key).into()),
                side: side(!host),
                received: 0,
                greeted: false,
                stranger,
                heard,
                over: None,
            },
            with,
        }
    }
}

fn side(host: bool) -> char {
    if host { 'h' } else { 'c' }
}

fn aad(side: char, seq: u64) -> Vec<u8> {
    format!("seidr-connect/1/{side}/{seq}").into_bytes()
}

/// The sending half: seals messages in the order they're to arrive, so seal and write under one lock.
pub struct Sealer {
    cipher: Aes256Gcm,
    side: char,
    sent: u64,
}

impl fmt::Debug for Sealer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Sealer({})", self.sent)
    }
}

impl Sealer {
    /// `message` as bytes to send. An error means nothing was sealed (something in it can't be written, or it's bigger than
    /// the other side takes) and the line's still good.
    pub fn seal(&mut self, message: &Message, nonce: FrameNonce) -> Result<Vec<u8>, LineError> {
        let text = Zeroizing::new(message.write().map_err(|_| LineError::Unreadable)?);
        if text.len() > MAX_PLAIN {
            return Err(LineError::TooBig);
        }
        self.seal_packed(&pack(text.as_bytes()), nonce)
    }

    fn seal_packed(&mut self, packed: &[u8], nonce: FrameNonce) -> Result<Vec<u8>, LineError> {
        let len = packed.len().saturating_add(FRAME_NONCE).saturating_add(TAG);
        if len > MAX_FRAME {
            return Err(LineError::TooBig);
        }
        let aad = aad(self.side, self.sent);
        let sealed = self
            .cipher
            .encrypt(&Nonce::from(nonce), Payload { msg: packed, aad: &aad })
            .map_err(|_| LineError::TooBig)?;
        self.sent = self.sent.saturating_add(1);
        let mut out = u32::try_from(len).map_err(|_| LineError::TooBig)?.to_be_bytes().to_vec();
        out.extend(nonce);
        out.extend(sealed);
        Ok(out)
    }
}

/// The receiving half.
pub struct Opener {
    cipher: Aes256Gcm,
    /// Whose frames these are.
    side: char,
    received: u64,
    greeted: bool,
    /// A host doesn't know who this is yet: anyone near can get as far as talking to it.
    stranger: bool,
    heard: Vec<u8>,
    over: Option<LineError>,
}

impl fmt::Debug for Opener {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Opener({})", self.received)
    }
}

impl Opener {
    /// Host: they've shown they belong here (their Guest was accepted, or they were let in), so they may send whole queues.
    pub fn trust(&mut self) {
        self.stranger = false;
    }

    /// Takes what's arrived. Follow it with [`Opener::next`] until that says None, before reading more: that's what stops a
    /// frame that's too long before there's room made for it.
    pub fn feed(&mut self, bytes: &[u8]) {
        if self.over.is_none() {
            self.heard.extend(bytes);
        }
    }

    /// The next whole message. None: not all here yet. After an error the line's over, and says the same again.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<Option<Message>, LineError> {
        if let Some(e) = self.over {
            return Err(e);
        }
        self.open().inspect_err(|e| {
            self.over = Some(*e);
            self.heard = Vec::new();
        })
    }

    fn open(&mut self) -> Result<Option<Message>, LineError> {
        let Some(len) = self.heard.first_chunk::<4>() else { return Ok(None) };
        let small = !self.greeted || self.stranger;
        let (bad, unopened) = if self.greeted {
            (LineError::BadFrame, LineError::NotVerified)
        } else {
            (LineError::WrongAccount, LineError::WrongAccount)
        };
        let len = usize::try_from(u32::from_be_bytes(*len)).map_err(|_| bad)?;
        if !(FRAME_NONCE.saturating_add(TAG)..=if small { SMALL_FRAME } else { MAX_FRAME }).contains(&len) {
            return Err(bad);
        }
        let end = len.saturating_add(4);
        let Some((nonce, sealed)) = self.heard.get(4..end).and_then(|f| f.split_first_chunk::<FRAME_NONCE>()) else {
            return Ok(None);
        };
        let aad = aad(self.side, self.received);
        let plain = Zeroizing::new(
            self.cipher.decrypt(&Nonce::from(*nonce), Payload { msg: sealed, aad: &aad }).map_err(|_| unopened)?,
        );
        self.heard.drain(..end);
        self.received = self.received.saturating_add(1);
        self.greeted = true;
        let text = unpack(&plain, if small { SMALL_PLAIN } else { MAX_PLAIN })?;
        Message::read(&String::from_utf8_lossy(&text)).map(Some).map_err(|_| LineError::Unreadable)
    }
}

fn pack(text: &[u8]) -> Vec<u8> {
    let mut z = ZlibEncoder::new(Vec::new(), Compression::fast());
    // Into memory, which doesn't fail.
    let _ = z.write_all(text);
    z.finish().unwrap_or_default()
}

fn unpack(packed: &[u8], max: usize) -> Result<Zeroizing<Vec<u8>>, LineError> {
    let mut z = Decompress::new(true);
    let mut out = Zeroizing::new(Vec::new());
    let mut chunk = Zeroizing::new([0u8; 16 * 1024]);
    let mut left = packed;
    loop {
        let (read, wrote) = (z.total_in(), z.total_out());
        let status = z.decompress(left, &mut chunk[..], FlushDecompress::None).map_err(|_| LineError::Unreadable)?;
        let used = usize::try_from(z.total_in().saturating_sub(read)).unwrap_or(usize::MAX);
        let made = usize::try_from(z.total_out().saturating_sub(wrote)).unwrap_or(usize::MAX);
        left = left.get(used..).unwrap_or_default();
        out.extend(chunk.get(..made).unwrap_or_default());
        if out.len() > max {
            return Err(LineError::TooBig);
        }
        if status == Status::StreamEnd {
            return Ok(out);
        }
        if used == 0 && made == 0 {
            return Err(LineError::Unreadable);
        }
    }
}

#[cfg(test)]
impl Line {
    /// One whose key is known, for the vectors.
    pub(crate) fn with_key(key: [u8; 32], host: bool, stranger: bool) -> Line {
        Line::new(&Zeroizing::new(key), With::Account, host, stranger, Vec::new())
    }
}

#[cfg(test)]
impl Sealer {
    pub(crate) fn seal_bytes(&mut self, packed: &[u8], nonce: FrameNonce) -> Vec<u8> {
        self.seal_packed(packed, nonce).unwrap()
    }

    pub(crate) fn skip_to(&mut self, seq: u64) {
        self.sent = seq;
    }
}

#[cfg(test)]
impl Opener {
    pub(crate) fn skip_to(&mut self, seq: u64) {
        self.received = seq;
        self.greeted = seq > 0;
    }
}
