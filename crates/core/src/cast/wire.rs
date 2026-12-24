//! The Cast v2 wire format, by hand: each message is a protobuf `CastMessage` (seven fields, so no protobuf library) after
//! a 4-byte big-endian length.

use std::fmt;

/// The receiver drops anything larger.
pub const MAX_MESSAGE: usize = 65_536;

/// A JSON payload on a namespace, between a sender and a receiver. Binary ones (only device authentication uses them)
/// arrive with none.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CastMessage {
    pub source: String,
    pub destination: String,
    pub namespace: String,
    pub payload: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireError {
    TooLarge,
    Truncated,
    Bad,
}

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            WireError::TooLarge => "Cast message too large",
            WireError::Truncated => "truncated Cast message",
            WireError::Bad => "bad Cast message",
        })
    }
}

impl std::error::Error for WireError {}

impl CastMessage {
    /// Ready to send, its length first.
    pub fn frame(&self) -> Result<Vec<u8>, WireError> {
        let mut body = vec![0x08, 0]; // protocol_version: CASTV2_1_0
        text(&mut body, 0x12, &self.source);
        text(&mut body, 0x1a, &self.destination);
        text(&mut body, 0x22, &self.namespace);
        body.extend([0x28, 0]); // payload_type: STRING
        text(&mut body, 0x32, self.payload.as_deref().unwrap_or_default());
        if body.len() > MAX_MESSAGE {
            return Err(WireError::TooLarge);
        }
        let mut out = u32::try_from(body.len()).map_err(|_| WireError::TooLarge)?.to_be_bytes().to_vec();
        out.append(&mut body);
        Ok(out)
    }

    /// One message, without its length.
    pub fn decode(body: &[u8]) -> Result<CastMessage, WireError> {
        let mut m = CastMessage::default();
        let mut left = body;
        while !left.is_empty() {
            let tag = varint(&mut left)?;
            match tag & 7 {
                0 => {
                    varint(&mut left)?;
                }
                1 => {
                    take(&mut left, 8)?;
                }
                2 => {
                    let n = varint(&mut left)?;
                    let v = String::from_utf8_lossy(take(&mut left, n)?).into_owned();
                    match tag >> 3 {
                        2 => m.source = v,
                        3 => m.destination = v,
                        4 => m.namespace = v,
                        6 => m.payload = Some(v),
                        _ => {}
                    }
                }
                5 => {
                    take(&mut left, 4)?;
                }
                _ => return Err(WireError::Bad),
            }
        }
        Ok(m)
    }
}

/// `tag`: the field and its kind (length first).
fn text(out: &mut Vec<u8>, tag: u8, s: &str) {
    out.push(tag);
    let mut n = s.len();
    while let Some(more) = Some(n >> 7).filter(|m| *m > 0) {
        out.push(u8::try_from(n & 0x7f).unwrap_or_default() | 0x80);
        n = more;
    }
    out.push(u8::try_from(n).unwrap_or_default());
    out.extend(s.as_bytes());
}

fn varint(left: &mut &[u8]) -> Result<u64, WireError> {
    let mut v: u64 = 0;
    // Ten bytes hold 64 bits; the last can only have one of its own, and Java lets the rest go.
    for shift in (0..70).step_by(7) {
        let (b, rest) = left.split_first().ok_or(WireError::Truncated)?;
        *left = rest;
        v |= u64::from(b & 0x7f).wrapping_shl(shift);
        if b & 0x80 == 0 {
            return Ok(v);
        }
    }
    Err(WireError::Bad)
}

fn take<'a>(left: &mut &'a [u8], n: u64) -> Result<&'a [u8], WireError> {
    let n = usize::try_from(n).map_err(|_| WireError::Truncated)?;
    let (taken, rest) = left.split_at_checked(n).ok_or(WireError::Truncated)?;
    *left = rest;
    Ok(taken)
}

/// Whole messages out of what arrives. After an error, hang up.
#[derive(Debug, Default)]
pub struct Deframer {
    heard: Vec<u8>,
}

impl Deframer {
    /// Follow it with [`Deframer::next`] until that says None, before reading more.
    pub fn feed(&mut self, bytes: &[u8]) {
        self.heard.extend(bytes);
    }

    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<Option<CastMessage>, WireError> {
        let Some(len) = self.heard.first_chunk::<4>() else { return Ok(None) };
        let len = usize::try_from(u32::from_be_bytes(*len)).map_err(|_| WireError::TooLarge)?;
        if len > MAX_MESSAGE {
            return Err(WireError::TooLarge);
        }
        let end = len.saturating_add(4);
        let Some(body) = self.heard.get(4..end) else { return Ok(None) };
        let m = CastMessage::decode(body)?;
        self.heard.drain(..end);
        Ok(Some(m))
    }
}
