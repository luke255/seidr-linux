//! Plays on another Seiðr as a phone would, for checking the receiving side by hand (docs/TESTING.md, "Two devices").
//!
//! `connect_sender HOST:PORT < messages`: the first line is the Guest (or SignIn) message as JSON, each other one an op as
//! JSON (`{"type":"play","play":false}`), or `wait SECONDS`. It prints what comes back, and hangs up at the end.

use std::io::{BufRead, Read, Write};
use std::net::TcpStream;
use std::sync::mpsc;
use std::time::Duration;

use seidr_core::connect::message::{Hello, PROTOCOL};
use seidr_core::connect::{Handshake, Identity, Message, RemoteOp, json};

fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes)).expect("random numbers");
    bytes
}

fn main() {
    let at = std::env::args().nth(1).expect("HOST:PORT");
    let mut stream = TcpStream::connect(&at).expect("answers");
    let mut handshake = Handshake::dial_guest(Identity::new(&random()).expect("a key"), random());
    let mut bytes = [0; 65536];
    let mut line = loop {
        stream.write_all(&handshake.outgoing()).expect("sent");
        let n = stream.read(&mut bytes).expect("read");
        assert!(n > 0, "it hung up");
        match handshake.feed(&bytes[..n]) {
            Ok(Some(line)) => break line,
            Ok(None) => {}
            Err(e) => return println!("refused: {e}"),
        }
    };
    stream.write_all(&handshake.outgoing()).expect("sent");
    let (tx, ended) = mpsc::channel::<()>();
    let mut from = stream.try_clone().expect("a second handle");
    std::thread::spawn(move || {
        loop {
            while let Some(message) = line.receive.next().expect("opens") {
                println!("{}", json::to_string(&message).expect("json"));
            }
            match from.read(&mut bytes) {
                Ok(n) if n > 0 => line.receive.feed(&bytes[..n]),
                _ => return drop(tx),
            }
        }
    });
    let mut say = |message: &Message| stream.write_all(&line.send.seal(message, random()).expect("sealed"));
    let (id, name) = ("a-test-sender".into(), "Test phone".into());
    let hello = Hello { id, name, version: PROTOCOL, verify: false, visit: false, key: None };
    say(&Message::Hello(hello)).expect("sent");
    for (seq, text) in (0..).zip(std::io::stdin().lock().lines().map_while(Result::ok)) {
        if let Some(wait) = text.strip_prefix("wait ") {
            let wait = Duration::from_secs_f64(wait.trim().parse().expect("seconds"));
            if ended.recv_timeout(wait) == Err(mpsc::RecvTimeoutError::Disconnected) {
                return println!("it hung up");
            }
            continue;
        }
        let message = if seq == 0 {
            json::from_str::<Message>(&text).expect("a message")
        } else {
            Message::Op { seq, op: json::from_str::<RemoteOp>(&text).expect("an op") }
        };
        if say(&message).is_err() {
            return println!("it hung up");
        }
    }
}
