//! Getting past a firewall. Most let a computer call out and nobody call in, so a device behind one is found and can't be
//! called. Then the caller asks it to call back (`core::connect::discovery::CALL_BACK_SERVICE`), and the handshake goes as
//! if the first call had got through: who's calling and who answers stay the same.
//!
//! **Both ends use the ports of the call that failed**: it went from P to L, and the call back goes from L to P. To the
//! caller's own firewall, if it has one, that's the answer to its call. Android's `CallBack.kt` asks the same way; only this
//! app answers, as phones and TVs have no firewall.

use std::collections::VecDeque;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use seidr_core::connect::Peer;
use seidr_core::connect::discovery::{CallBack, Found, call_back_preface};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpSocket, TcpStream};
use tokio::time::{Instant, timeout};

use super::{Blocked, Connect, DIAL, Trouble, address, random};
use crate::lock;

/// For the first call, where a call back can be asked for: long enough for it to be tried twice.
const FIRST: Duration = Duration::from_millis(1500);
/// For the call back. It takes about a second.
const BACK: Duration = Duration::from_secs(5);
const PREFACE: Duration = Duration::from_millis(500);
/// Anyone near can ask, so there's a limit: this many in `EVERY`.
const MOST: usize = 30;
const EVERY: Duration = Duration::from_secs(60);
/// How long an advert is kept by whoever heard it, if its sender goes without a word. It can be heard afresh until then.
const KEPT: Duration = Duration::from_secs(75 * 60);

/// A socket at `port` of this computer, which others of ours may be at too. 0: any that's free.
pub(super) fn socket(to_v4: bool, port: u16) -> io::Result<TcpSocket> {
    let (socket, any): (_, IpAddr) = if to_v4 {
        (TcpSocket::new_v4()?, Ipv4Addr::UNSPECIFIED.into())
    } else {
        (TcpSocket::new_v6()?, Ipv6Addr::UNSPECIFIED.into())
    };
    socket.set_reuseaddr(true)?;
    socket.set_reuseport(true)?;
    socket.bind(SocketAddr::new(any, port))?;
    Ok(socket)
}

/// Calls `to` from the port `from`, which is set to the one it went from.
async fn call(from: &mut u16, to: SocketAddr) -> io::Result<TcpStream> {
    let socket = socket(to.is_ipv4(), *from)?;
    *from = socket.local_addr()?.port();
    socket.connect(to).await
}

/// The requests that were answered lately, each with when.
#[derive(Default)]
pub(super) struct Answered(VecDeque<(String, Instant)>);

impl Answered {
    /// Whether `request` is to be answered: it's new, and there haven't been too many. An advert is heard several times.
    fn takes(&mut self, request: &str, now: Instant) -> bool {
        while self.0.front().is_some_and(|(_, at)| now.duration_since(*at) > KEPT) {
            self.0.pop_front();
        }
        let lately = self.0.iter().rev().take_while(|(_, at)| now.duration_since(*at) < EVERY).count();
        let new = lately < MOST && !self.0.iter().any(|(r, _)| r == request);
        if new {
            self.0.push_back((request.to_owned(), now));
        }
        new
    }
}

impl Connect {
    /// A line to `peer`: by the first of its addresses that answers, or by a call back from it.
    pub(super) async fn reach(&self, peer: &Peer) -> Result<TcpStream, Trouble> {
        let calls_back = self.calls_back(&peer.id);
        // `closed`: turned away by the computer itself, at any of them, so Seiðr isn't open there.
        let (mut last, mut from, mut closed) = (Trouble::Late, 0, false);
        for host in &peer.hosts {
            let Some(address) = address(host, peer.port) else { continue };
            // Given up on, its socket's closed: the call back couldn't come to its port otherwise.
            match timeout(if calls_back { FIRST } else { DIAL }, call(&mut from, address)).await {
                Ok(Ok(stream)) => return Ok(stream),
                Ok(Err(e)) => {
                    closed |= e.kind() == io::ErrorKind::ConnectionRefused;
                    last = e.into();
                }
                Err(_) => last = Trouble::Late,
            }
        }
        if calls_back && from != 0 {
            log::info!("a device can't be called ({last}): asking it to call back");
            match timeout(BACK, self.asks_back(&peer.id, from)).await {
                Ok(Ok(stream)) => return Ok(stream),
                Ok(Err(e)) => log::info!("can't be called back: {e}"),
                Err(_) => log::info!("it hasn't called back"),
            }
            return Err(if closed { Trouble::Io(io::ErrorKind::ConnectionRefused.into()) } else { Trouble::KeptOut });
        }
        Err(last)
    }

    pub(super) fn calls_back(&self, id: &str) -> bool {
        lock(&self.call_back).contains(id)
    }

    async fn asks_back(&self, id: &str, port: u16) -> io::Result<TcpStream> {
        // The one at `::` takes IPv4 as well, where the computer has both.
        let calls = socket(false, port).or_else(|_| socket(true, port))?.listen(8)?;
        let request: String = random::<16>().iter().map(|b| format!("{b:02x}")).collect();
        let _asks = self.near.ask(id, &request, port)?;
        let preface = call_back_preface(&request);
        loop {
            let (mut stream, _) = calls.accept().await?;
            let mut said = vec![0; preface.len()];
            if matches!(timeout(PREFACE, stream.read_exact(&mut said)).await, Ok(Ok(_))) && said == preface {
                return Ok(stream);
            }
        }
    }

    /// Hears those who couldn't call this computer, and calls them. Whoever it is, it's as if they had: they're strangers
    /// until the handshake shows who they are.
    pub(super) async fn call_back(self: Arc<Self>) {
        let (mut networks, mut wakes) = (self.p.networks.clone(), self.p.wakes.clone());
        if !self.p.nearby {
            return;
        }
        loop {
            let Some(requests) = self.near.requests() else {
                tokio::time::sleep(self.p.pace.of(Duration::from_secs(30))).await;
                continue;
            };
            loop {
                tokio::select! {
                    event = requests.recv_async() => match event {
                        Ok(event) => super::near::found(&event).into_iter().for_each(|f| self.asked(&f)),
                        Err(_) => {
                            // Not at once, or it could go round and round.
                            tokio::time::sleep(Duration::from_secs(1)).await;
                            break;
                        }
                    },
                    r = networks.changed() => if r.is_err() { return } else { break },
                    r = wakes.changed() => if r.is_err() { return } else { break },
                }
            }
            self.near.no_more_requests();
        }
    }

    /// Somebody's request, which may be for another device.
    pub(super) fn asked(&self, found: &Found) {
        let Some(asks) = found.call_back(&self.id, !self.p.nearby) else { return };
        let Some(me) = self.me.upgrade() else { return };
        if self.port() == 0 || !lock(&self.answered).takes(&asks.request, Instant::now()) {
            return;
        }
        self.p.work.spawn(async move { me.calls(asks).await }).detach();
    }

    async fn calls(self: Arc<Self>, asks: CallBack) {
        for ip in asks.addresses {
            let called = async {
                let mut stream = call(&mut self.port(), SocketAddr::new(ip, asks.port)).await?;
                stream.write_all(&call_back_preface(&asks.request)).await?;
                io::Result::Ok(stream)
            };
            match timeout(DIAL, called).await {
                Ok(Ok(stream)) => return self.serve(stream).await,
                Ok(Err(e)) => log::info!("couldn't call a device back: {e}"),
                Err(_) => log::info!("couldn't call a device back: no answer"),
            }
        }
        // Anyone near can bring this about, so it's for the app to say it quietly, and once.
        self.blocked.send_if_modified(|b| b.is_none() && b.replace(Blocked::Caller).is_none());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_request_is_answered_once_and_not_too_many() {
        let (mut answered, now) = (Answered::default(), Instant::now());
        assert!(answered.takes("a", now));
        assert!(!answered.takes("a", now), "it's heard again and again");
        for n in 1..MOST {
            assert!(answered.takes(&n.to_string(), now));
        }
        assert!(!answered.takes("one more", now));
        assert!(answered.takes("one more", now + EVERY));
        assert!(!answered.takes("a", now + EVERY), "it was only kept somewhere");
        assert!(answered.takes("a", now + KEPT * 2));
    }

    /// Two at one port: it's what a call back needs, from where this computer listens.
    #[tokio::test]
    async fn it_calls_from_the_port_it_listens_at() {
        let here = super::super::bind(true, None).await.expect("a port");
        let there = super::super::bind(false, None).await.expect("a port");
        let port = here.local_addr().expect("one").port();
        let mut from = port;
        let _line = call(&mut from, there.local_addr().expect("one")).await.expect("a line");
        let (_, caller) = there.accept().await.expect("a call");
        assert_eq!((from, caller.port()), (port, port));
    }
}
