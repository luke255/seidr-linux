//! Never reading more than asked, so nobody on the network and no file can fill the memory. Everything read from a
//! stranger goes through one of these, or through [`crate::http::Reply::up_to`].

use std::io::{self, Read};

use tokio::io::{AsyncRead, AsyncReadExt};

/// The biggest file a certificate may come in.
pub const CERTIFICATE: usize = 1024 * 1024;

/// At most `most` bytes of what's left, however few come at once.
pub async fn up_to(from: impl AsyncRead + Unpin, most: usize) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    from.take(most as u64).read_to_end(&mut out).await?;
    Ok(out)
}

/// All of it, or an error if there's more than `most`.
pub fn whole(from: impl Read, most: usize) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    from.take(most as u64 + 1).read_to_end(&mut out)?;
    if out.len() > most { Err(io::Error::new(io::ErrorKind::FileTooLarge, "too much to read")) } else { Ok(out) }
}

#[cfg(test)]
mod tests {
    use std::pin::Pin;
    use std::task::{Context, Poll};

    use tokio::io::ReadBuf;

    use super::*;

    /// Seven bytes at a time, for ever.
    struct Trickle(u8);

    impl AsyncRead for Trickle {
        fn poll_read(mut self: Pin<&mut Self>, _: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
            for _ in 0..buf.remaining().min(7) {
                buf.put_slice(&[self.0]);
                self.0 = self.0.wrapping_add(1);
            }
            Poll::Ready(Ok(()))
        }
    }

    // Android's OlderAndroidTest.
    #[tokio::test]
    async fn reads_no_more_than_asked_however_little_comes_at_once() {
        let bytes: Vec<u8> = (0..20_000).map(|n| n as u8).collect();
        assert_eq!(up_to(Trickle(0), 10_001).await.expect("reads"), bytes[..10_001]);
        assert_eq!(up_to(&bytes[..], 1_000_000).await.expect("reads"), bytes);
        assert!(up_to(&bytes[..], 0).await.expect("reads").is_empty());
    }

    #[test]
    fn too_much_is_an_error() {
        let bytes = [1u8; 100];
        assert_eq!(whole(&bytes[..], 100).expect("fits").len(), 100);
        assert_eq!(whole(&bytes[..], 99).map_err(|e| e.kind()), Err(io::ErrorKind::FileTooLarge));
    }
}
