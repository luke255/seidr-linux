//! A line over Bluetooth LE with no pairing: an L2CAP channel, which BlueZ has nothing for on D-Bus. What goes over it is
//! sealed by the app itself (`connect::wire`), so it's left at the lowest security, which is what the kernel starts with:
//! asking for more is what makes a device ask to pair.
#![expect(
    unsafe_code,
    reason = "the kernel's Bluetooth addresses, which no crate here knows, and waiting on its sockets"
)]

use std::io;
use std::os::fd::AsRawFd;
use std::time::Duration;

use socket2::{Domain, SockAddr, SockAddrStorage, Socket, Type};
use tokio::io::Interest;
use tokio::io::unix::AsyncFd;

use super::{Address, Air};

/// `struct sockaddr_l2` in the kernel's `bluetooth/l2cap.h`.
#[repr(C)]
#[derive(Clone, Copy)]
struct L2 {
    family: libc::sa_family_t,
    /// The channel's number, little-endian.
    psm: u16,
    /// Backwards.
    address: [u8; 6],
    cid: u16,
    kind: u8,
}

const PUBLIC: u8 = 1;
const RANDOM: u8 = 2;
const SOL_BLUETOOTH: libc::c_int = 274;
const BT_SNDMTU: libc::c_int = 12;
/// What every LE device takes, whatever it said.
const LEAST: usize = 23;
const BACKLOG: i32 = 4;

pub(super) struct L2cap;

fn socket() -> io::Result<Socket> {
    Socket::new(Domain::from(libc::AF_BLUETOOTH), Type::STREAM, None)
}

/// None: whichever adapter it comes by. Channel 0: the kernel picks one, between 0x80 and 0xff.
fn at(address: Option<Address>, psm: u8) -> SockAddr {
    let (mut bytes, random) = address.map_or(([0; 6], false), |a| (a.bytes, a.random));
    bytes.reverse();
    let l2 = L2 {
        family: libc::AF_BLUETOOTH as libc::sa_family_t,
        psm: u16::from(psm).to_le(),
        address: bytes,
        cid: 0,
        kind: if random { RANDOM } else { PUBLIC },
    };
    let mut storage = SockAddrStorage::zeroed();
    // SAFETY: L2 is one of this system's addresses: plain numbers that fit in the storage, which is aligned for any of them.
    unsafe { *storage.view_as::<L2>() = l2 };
    // SAFETY: the family says Bluetooth, and that's what's in it, and how long.
    unsafe { SockAddr::new(storage, size_of::<L2>() as libc::socklen_t) }
}

fn psm(of: SockAddr) -> u16 {
    let mut storage = of.as_storage();
    // SAFETY: as above, and any bytes make an L2. The caller's socket is a Bluetooth one.
    u16::from_le(unsafe { storage.view_as::<L2>() }.psm)
}

impl Air for L2cap {
    fn allowed(&self) -> bool {
        socket().is_ok()
    }

    fn listen(&self) -> io::Result<(Socket, u8)> {
        let socket = socket()?;
        socket.bind(&at(None, 0))?;
        socket.listen(BACKLOG)?;
        let psm = u8::try_from(psm(socket.local_addr()?)).map_err(io::Error::other)?;
        Ok((socket, psm))
    }

    fn dial(&self, from: Address, to: Address, psm: u8, limit: Duration) -> io::Result<Socket> {
        let socket = socket()?;
        // How long the connect may take, too.
        socket.set_write_timeout(Some(limit))?;
        socket.bind(&at(Some(from), 0))?;
        socket.connect(&at(Some(to), psm))?;
        Ok(socket)
    }

    fn most(&self, socket: &Socket) -> usize {
        let mut most = 0u16;
        let mut size = size_of::<u16>() as libc::socklen_t;
        // SAFETY: the socket's open for as long as it's borrowed, and the kernel writes `size` bytes at most, which `most` has.
        let failed = unsafe {
            libc::getsockopt(socket.as_raw_fd(), SOL_BLUETOOTH, BT_SNDMTU, (&raw mut most).cast(), &raw mut size)
        } != 0;
        if failed { LEAST } else { usize::from(most).max(LEAST) }
    }
}

/// A socket that takes calls, to wait for them on: tokio has listeners only for the kinds it knows.
pub(super) fn waits(socket: Socket) -> io::Result<AsyncFd<Socket>> {
    socket.set_nonblocking(true)?;
    // SAFETY: a `Socket` owns its descriptor, and it's neither replaced nor closed until the `AsyncFd` that has it goes.
    Ok(unsafe { AsyncFd::register_with_interest(socket, Interest::READABLE) }?)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only what's written down: no socket's opened, as this computer's Bluetooth isn't a test's to use.
    #[test]
    fn an_address_is_as_the_kernel_has_it() {
        let of = Address { bytes: [0xaa, 1, 2, 3, 4, 5], random: true };
        let whole = at(Some(of), 0x85);
        assert_eq!((whole.len(), whole.domain()), (14, Domain::from(31)));
        assert_eq!(psm(whole.clone()), 0x85);
        let mut storage = whole.as_storage();
        // SAFETY: as in `psm`.
        let l2 = unsafe { *storage.view_as::<L2>() };
        assert_eq!((l2.address, l2.cid, l2.kind), ([5, 4, 3, 2, 1, 0xaa], 0, RANDOM));
    }
}
