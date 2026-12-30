//! A line to another device: `core::connect`'s handshake and frames, over TCP or Bluetooth.

use std::fmt;
use std::time::Duration;

use seidr_core::connect::{Handshake, LineError, Message, Opener, Sealer, With};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::bluetooth;

/// Why a line didn't come about, or is over. Nothing here names the other device, or holds what it said.
#[derive(Debug)]
pub enum Trouble {
    /// No address of theirs answered, or it stopped.
    Io(std::io::Error),
    /// They hung up.
    Gone,
    Late,
    /// It can't be called, and couldn't call back.
    KeptOut,
    Line(LineError),
    /// Something other than what comes next.
    Unexpected,
    /// It answered as itself, and takes nobody now.
    Refused,
    /// Nobody's signed in here.
    NobodyHere,
    /// The server hasn't been asked yet for what this account's devices know each other by.
    NotKnownYet,
    /// One of this account's, from before protocol 7.
    TooOld,
    /// It isn't the device its advert said.
    SomeoneElse,
    /// It isn't known by that key, and nobody's to be asked.
    KeyUnknown,
    /// Somebody else is on it.
    Busy,
    /// It wants what can't be: a server's address that isn't one.
    NoSense,
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Trouble::Io(e) => e.fmt(f),
            Trouble::Gone => f.write_str("it hung up"),
            Trouble::Late => f.write_str("it took too long"),
            Trouble::KeptOut => f.write_str("something keeps calls from it, and to it"),
            Trouble::Line(e) => e.fmt(f),
            Trouble::Unexpected => f.write_str("it said something else than what comes next"),
            Trouble::Refused => f.write_str("it takes nobody now"),
            Trouble::NobodyHere => f.write_str("nobody's signed in here"),
            Trouble::NotKnownYet => f.write_str("the server hasn't been asked for the account's secret yet"),
            Trouble::TooOld => f.write_str("its Seiðr is too old"),
            Trouble::SomeoneElse => f.write_str("it isn't the device its advert said"),
            Trouble::KeyUnknown => f.write_str("it isn't known by that key"),
            Trouble::Busy => f.write_str("somebody else is on it"),
            Trouble::NoSense => f.write_str("it asked for what can't be"),
        }
    }
}

impl From<std::io::Error> for Trouble {
    fn from(e: std::io::Error) -> Trouble {
        Trouble::Io(e)
    }
}

impl From<LineError> for Trouble {
    fn from(e: LineError) -> Trouble {
        Trouble::Line(e)
    }
}

/// Fresh from the system each time: a nonce that came twice would give a line's key away.
pub(crate) fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).expect("the system's random numbers");
    bytes
}

pub(crate) struct Mouth {
    out: Way,
    sealer: Sealer,
}

type Hears = Box<dyn AsyncRead + Send + Sync + Unpin>;

/// Out, so much at a time at most.
struct Way {
    to: Box<dyn AsyncWrite + Send + Sync + Unpin>,
    most: usize,
}

impl Way {
    async fn send(&mut self, bytes: &[u8]) -> Result<(), Trouble> {
        for part in bytes.chunks(self.most) {
            self.to.write_all(part).await?;
        }
        Ok(())
    }
}

impl Mouth {
    /// Not to be cancelled half-way: what's left of a message would spoil the next.
    pub async fn say(&mut self, message: &Message) -> Result<(), Trouble> {
        let frame = self.sealer.seal(message, random())?;
        self.out.send(&frame).await
    }
}

pub(crate) struct Ear {
    from: Hears,
    opener: Opener,
}

impl Ear {
    /// The next thing they say. Can be cancelled, and nothing's lost.
    pub async fn next(&mut self) -> Result<Message, Trouble> {
        let mut bytes = [0; 16 * 1024];
        loop {
            if let Some(message) = self.opener.next()? {
                return Ok(message);
            }
            match self.from.read(&mut bytes).await? {
                0 => return Err(Trouble::Gone),
                n => self.opener.feed(&bytes[..n]),
            }
        }
    }

    pub async fn next_within(&mut self, wait: Duration) -> Result<Message, Trouble> {
        tokio::time::timeout(wait, self.next()).await.unwrap_or(Err(Trouble::Late))
    }

    /// Someone who's been let in may send as much as one of this account's own devices.
    pub fn trust(&mut self) {
        self.opener.trust();
    }
}

/// Goes through `handshake` on `stream`. Give it a time limit.
pub(crate) async fn shake(stream: TcpStream, handshake: Handshake) -> Result<(Mouth, Ear, With), Trouble> {
    stream.set_nodelay(true)?;
    socket2::SockRef::from(&stream).set_keepalive(true)?;
    let (from, to) = stream.into_split();
    greet(Box::new(from), Way { to: Box::new(to), most: usize::MAX }, handshake).await
}

/// The same over Bluetooth.
pub(crate) async fn shake_near(line: bluetooth::Line, handshake: Handshake) -> Result<(Mouth, Ear, With), Trouble> {
    let (from, to) = line.stream.into_split();
    greet(Box::new(from), Way { to: Box::new(to), most: line.most }, handshake).await
}

async fn greet(mut from: Hears, mut out: Way, mut handshake: Handshake) -> Result<(Mouth, Ear, With), Trouble> {
    let mut bytes = [0; 4096];
    let line = loop {
        out.send(&handshake.outgoing()).await?;
        let n = from.read(&mut bytes).await?;
        if n == 0 {
            return Err(Trouble::Gone);
        }
        match handshake.feed(&bytes[..n]) {
            Ok(Some(line)) => break line,
            Ok(None) => {}
            Err(e) => {
                // It may be owed an answer: which kind of device this is now.
                out.send(&handshake.outgoing()).await?;
                return Err(e.into());
            }
        }
    };
    out.send(&handshake.outgoing()).await?;
    Ok((Mouth { out, sealer: line.send }, Ear { from, opener: line.receive }, line.with))
}
