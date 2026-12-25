//! A line to another device: `core::connect`'s handshake and frames over a TCP connection.

use std::fmt;
use std::time::Duration;

use seidr_core::connect::{Handshake, LineError, Message, Opener, Sealer, With};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};

/// Why a line didn't come about, or is over. Nothing here names the other device, or holds what it said.
#[derive(Debug)]
pub enum Trouble {
    /// No address of theirs answered, or it stopped.
    Io(std::io::Error),
    /// They hung up.
    Gone,
    Late,
    Line(LineError),
    /// Something other than what comes next.
    Unexpected,
    /// Nobody's signed in here.
    NobodyHere,
    /// It isn't known by that key, and nobody's to be asked.
    KeyUnknown,
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Trouble::Io(e) => e.fmt(f),
            Trouble::Gone => f.write_str("it hung up"),
            Trouble::Late => f.write_str("it took too long"),
            Trouble::Line(e) => e.fmt(f),
            Trouble::Unexpected => f.write_str("it said something else than what comes next"),
            Trouble::NobodyHere => f.write_str("nobody's signed in here"),
            Trouble::KeyUnknown => f.write_str("it isn't known by that key"),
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
    out: OwnedWriteHalf,
    sealer: Sealer,
}

impl Mouth {
    /// Not to be cancelled half-way: what's left of a message would spoil the next.
    pub async fn say(&mut self, message: &Message) -> Result<(), Trouble> {
        let frame = self.sealer.seal(message, random())?;
        Ok(self.out.write_all(&frame).await?)
    }
}

pub(crate) struct Ear {
    from: OwnedReadHalf,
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
pub(crate) async fn shake(mut stream: TcpStream, mut handshake: Handshake) -> Result<(Mouth, Ear, With), Trouble> {
    stream.set_nodelay(true)?;
    let mut bytes = [0; 4096];
    let line = loop {
        stream.write_all(&handshake.outgoing()).await?;
        let n = stream.read(&mut bytes).await?;
        if n == 0 {
            return Err(Trouble::Gone);
        }
        match handshake.feed(&bytes[..n]) {
            Ok(Some(line)) => break line,
            Ok(None) => {}
            Err(e) => {
                // It may be owed an answer: which kind of device this is now.
                stream.write_all(&handshake.outgoing()).await?;
                return Err(e.into());
            }
        }
    };
    stream.write_all(&handshake.outgoing()).await?;
    socket2::SockRef::from(&stream).set_keepalive(true)?;
    let (from, out) = stream.into_split();
    Ok((Mouth { out, sealer: line.send }, Ear { from, opener: line.receive }, line.with))
}
