//! A server that answers however a test likes, only on this computer, and a keyring that does the same.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, watch};
use tokio::task::{JoinHandle, JoinSet};

use crate::lock;
use crate::secrets::NoKey;

/// A request, as it came.
#[derive(Clone, Debug)]
pub struct Asked {
    pub method: String,
    pub path: String,
    /// From the address.
    pub query: Vec<(String, String)>,
    /// Names in lowercase.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Asked {
    /// The last part of the path, without `.view`: `getPlaylists`, `login`.
    pub fn what(&self) -> &str {
        let last = self.path.rsplit('/').next().unwrap_or_default();
        last.strip_suffix(".view").unwrap_or(last)
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    /// The form a write carries.
    pub fn form(&self) -> Vec<(String, String)> {
        url::form_urlencoded::parse(&self.body).into_owned().collect()
    }

    /// From the address or the form.
    pub fn field(&self, name: &str) -> Option<String> {
        self.query.iter().cloned().chain(self.form()).find(|(n, _)| n == name).map(|(_, v)| v)
    }
}

pub struct Answer {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    wait: Duration,
    rest: Rest,
}

enum Rest {
    Whole,
    /// It says the body's longer than it is, and hangs up.
    Cut,
    /// It never says anything.
    Hang,
    /// It hangs up without a word.
    Drop,
    /// More as it comes, until the sender's gone.
    Stream(broadcast::Receiver<Vec<u8>>),
}

impl Answer {
    pub fn new(status: u16, kind: &str, body: impl Into<Vec<u8>>) -> Answer {
        let headers = vec![("content-type".to_owned(), kind.to_owned())];
        Answer { status, headers, body: body.into(), wait: Duration::ZERO, rest: Rest::Whole }
    }

    pub fn json(body: impl Into<Vec<u8>>) -> Answer {
        Answer::new(200, "application/json", body)
    }

    /// A Subsonic "ok" with `fields` (`"playlists":{…}`) in it.
    pub fn ok(fields: &str) -> Answer {
        let comma = if fields.is_empty() { "" } else { "," };
        Answer::json(format!(
            r#"{{"subsonic-response":{{"status":"ok","version":"1.16.1","type":"fake","serverVersion":"1","openSubsonic":true{comma}{fields}}}}}"#
        ))
    }

    /// The server's own no.
    pub fn refused(code: i64, message: &str) -> Answer {
        Answer::json(format!(
            r#"{{"subsonic-response":{{"status":"failed","version":"1.16.1","error":{{"code":{code},"message":"{message}"}}}}}}"#
        ))
    }

    pub fn status(status: u16) -> Answer {
        Answer::new(status, "text/plain", "")
    }

    pub fn moved(status: u16, to: &str) -> Answer {
        Answer::status(status).header("location", to)
    }

    pub fn hang() -> Answer {
        Answer { rest: Rest::Hang, ..Answer::status(200) }
    }

    pub fn hang_up() -> Answer {
        Answer { rest: Rest::Drop, ..Answer::status(200) }
    }

    pub fn stream(kind: &str, from: broadcast::Receiver<Vec<u8>>) -> Answer {
        Answer { rest: Rest::Stream(from), ..Answer::new(200, kind, "") }
    }

    /// Cut short: the connection breaks half-way through.
    pub fn cut(self) -> Answer {
        Answer { rest: Rest::Cut, ..self }
    }

    pub fn after(self, wait: Duration) -> Answer {
        Answer { wait, ..self }
    }

    pub fn header(mut self, name: &str, value: &str) -> Answer {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }
}

type Handler = dyn Fn(&Asked) -> Answer + Send + Sync;

struct Inside {
    answers: Mutex<Arc<Handler>>,
    asked: Mutex<Vec<Asked>>,
    connections: AtomicUsize,
}

pub struct Server {
    port: u16,
    inside: Arc<Inside>,
    task: Option<JoinHandle<()>>,
}

impl Server {
    pub async fn start(answers: impl Fn(&Asked) -> Answer + Send + Sync + 'static) -> Server {
        let inside = Inside {
            answers: Mutex::new(Arc::new(answers)),
            asked: Mutex::default(),
            connections: AtomicUsize::new(0),
        };
        let mut s = Server { port: 0, inside: Arc::new(inside), task: None };
        s.up().await;
        s
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Answers otherwise from now on.
    pub fn answer(&self, answers: impl Fn(&Asked) -> Answer + Send + Sync + 'static) {
        *lock(&self.inside.answers) = Arc::new(answers);
    }

    /// Switched off: connections break, and new ones are refused.
    pub async fn down(&mut self) {
        if let Some(t) = self.task.take() {
            t.abort();
            let _ = t.await;
        }
    }

    /// Back, at the same address.
    pub async fn up(&mut self) {
        let listener = TcpListener::bind(("127.0.0.1", self.port)).await.expect("a port");
        self.port = listener.local_addr().expect("an address").port();
        let inside = self.inside.clone();
        self.task = Some(tokio::spawn(async move {
            let mut open = JoinSet::new();
            while let Ok((socket, _)) = listener.accept().await {
                inside.connections.fetch_add(1, Ordering::SeqCst);
                open.spawn(serve(socket, inside.clone()));
            }
        }));
    }

    pub fn asked(&self) -> Vec<Asked> {
        lock(&self.inside.asked).clone()
    }

    /// How many times `what` (`getPlaylists`) has been asked for.
    pub fn count(&self, what: &str) -> usize {
        lock(&self.inside.asked).iter().filter(|a| a.what() == what).count()
    }

    pub fn last(&self, what: &str) -> Asked {
        self.asked().into_iter().rfind(|a| a.what() == what).unwrap_or_else(|| panic!("{what} was never asked for"))
    }

    pub fn connections(&self) -> usize {
        self.inside.connections.load(Ordering::SeqCst)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(t) = &self.task {
            t.abort();
        }
    }
}

async fn serve(socket: TcpStream, inside: Arc<Inside>) {
    let _ = socket.set_nodelay(true);
    let mut socket = BufReader::new(socket);
    while let Some(asked) = read(&mut socket).await {
        lock(&inside.asked).push(asked.clone());
        let answers = lock(&inside.answers).clone();
        let answer = answers(&asked);
        tokio::time::sleep(answer.wait).await;
        if write(&mut socket, answer).await.is_none() {
            return;
        }
    }
}

async fn read(socket: &mut BufReader<TcpStream>) -> Option<Asked> {
    let mut first = String::new();
    socket.read_line(&mut first).await.ok().filter(|n| *n > 0)?;
    let mut first = first.split(' ');
    let (method, target) = (first.next()?.to_owned(), first.next()?);
    let target = url::Url::parse("http://x").ok()?.join(target).ok()?;
    let mut headers = vec![];
    loop {
        let mut line = String::new();
        socket.read_line(&mut line).await.ok().filter(|n| *n > 0)?;
        let Some((name, value)) = line.trim_end().split_once(':') else { break };
        headers.push((name.to_ascii_lowercase(), value.trim().to_owned()));
    }
    let length = headers.iter().find(|(n, _)| n == "content-length").and_then(|(_, v)| v.parse().ok()).unwrap_or(0);
    let mut body = vec![0; length];
    socket.read_exact(&mut body).await.ok()?;
    let query = target.query_pairs().into_owned().collect();
    Some(Asked { method, path: target.path().to_owned(), query, headers, body })
}

/// None: hang up.
async fn write(socket: &mut BufReader<TcpStream>, answer: Answer) -> Option<()> {
    let mut head = format!("HTTP/1.1 {} X\r\n", answer.status);
    for (name, value) in &answer.headers {
        head += &format!("{name}: {value}\r\n");
    }
    let length = match answer.rest {
        Rest::Hang => std::future::pending().await,
        Rest::Drop => return None,
        Rest::Whole => Some(answer.body.len()),
        Rest::Cut => Some(answer.body.len() * 2 + 10),
        Rest::Stream(_) => None,
    };
    head += &length.map_or("connection: close\r\n\r\n".into(), |n| format!("content-length: {n}\r\n\r\n"));
    socket.write_all(head.as_bytes()).await.ok()?;
    socket.write_all(&answer.body).await.ok()?;
    socket.flush().await.ok()?;
    match answer.rest {
        Rest::Whole => Some(()),
        Rest::Stream(mut from) => {
            loop {
                tokio::select! {
                    piece = from.recv() => {
                        socket.write_all(&piece.ok()?).await.ok()?;
                        socket.flush().await.ok()?;
                    }
                    // They've hung up.
                    _ = socket.read_u8() => return None,
                }
            }
        }
        _ => None,
    }
}

/// Waits (15 s at most) until `is` says so.
pub async fn until(what: &str, mut is: impl FnMut() -> bool) {
    for _ in 0..1500 {
        if is() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never happened: {what}");
}

/// A keyring that does as it's told. Starts open.
pub struct FakeKeys {
    now: watch::Sender<Keys>,
    asked: AtomicUsize,
}

#[derive(Clone, Copy)]
enum Keys {
    Key(u8),
    /// Its password box is up.
    Waiting,
    Refused,
    /// Not there for this many more asks.
    Missing(usize),
}

impl FakeKeys {
    pub fn open() -> Arc<FakeKeys> {
        Arc::new(FakeKeys { now: watch::Sender::new(Keys::Key(1)), asked: AtomicUsize::new(0) })
    }

    /// Open, with this key: another number is another keyring.
    pub fn give(&self, key: u8) {
        self.now.send_replace(Keys::Key(key));
    }

    pub fn wait(&self) {
        self.now.send_replace(Keys::Waiting);
    }

    pub fn refuse(&self) {
        self.now.send_replace(Keys::Refused);
    }

    pub fn missing(&self) {
        self.now.send_replace(Keys::Missing(usize::MAX));
    }

    pub fn missing_at_first(&self, times: usize) {
        self.now.send_replace(Keys::Missing(times));
    }

    pub fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }
}

impl crate::secrets::Keys for FakeKeys {
    fn key(&self) -> crate::Boxed<'_, Result<Vec<u8>, NoKey>> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {
            let mut now = self.now.subscribe();
            let now = *now.wait_for(|k| !matches!(k, Keys::Waiting)).await.expect("the keyring");
            match now {
                Keys::Key(n) => Ok(vec![n; 64]),
                Keys::Refused | Keys::Waiting => Err(NoKey::Refused),
                Keys::Missing(0) => Ok(vec![1; 64]),
                Keys::Missing(n) => {
                    self.now.send_replace(Keys::Missing(n - 1));
                    Err(NoKey::NotThere)
                }
            }
        })
    }
}
