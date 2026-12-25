use std::sync::Arc;
use std::time::Duration;

use seidr_core::queue::Context;
use seidr_core::server::model::Song;

use crate::sound::Player;
use crate::sound::testing::Paper;
use crate::testing::{Answer, FakeKeys, Server, until};
use crate::tests::a_moment;
use crate::{Dirs, Engine, Pace, Setup};

/// Eight seconds of silence, as a WAV.
fn silence() -> Vec<u8> {
    let (rate, secs) = (8000u32, 8u32);
    let size = rate * secs * 2;
    let mut out = Vec::new();
    for part in [&b"RIFF"[..], &(36 + size).to_le_bytes(), b"WAVEfmt ", &16u32.to_le_bytes()] {
        out.extend_from_slice(part);
    }
    for n in [1u16, 1] {
        out.extend_from_slice(&n.to_le_bytes());
    }
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    for n in [2u16, 16] {
        out.extend_from_slice(&n.to_le_bytes());
    }
    out.extend_from_slice(b"data");
    out.extend_from_slice(&size.to_le_bytes());
    out.resize(44 + size as usize, 0);
    out
}

struct Rig {
    e: Engine,
    server: Server,
    _dir: tempfile::TempDir,
}

async fn rig() -> Rig {
    let server = Server::start(|a| match a.what() {
        "stream" if a.field("id").is_some_and(|id| id.starts_with("bad")) => Answer::status(404),
        "stream" => Answer::new(200, "audio/wav", silence()),
        _ => Answer::ok(""),
    })
    .await;
    let dir = tempfile::tempdir().expect("folder");
    let dirs = Dirs { data: dir.path().join("data"), cache: dir.path().join("cache") };
    let papers = [Paper::default(), Paper::default()];
    let story = papers[1].clone();
    let setup = Setup {
        limits: crate::server::tests::quick(),
        pace: Pace(20),
        output: Some(papers[0].pen()),
        story_output: Some(Arc::new(move || story.pen())),
        ..Setup::new(dirs, "test", FakeKeys::open())
    };
    let e = Engine::start(setup).expect("starts");
    e.sign_in_as(Some(crate::server::tests::alice(&server.url()))).expect("in");
    e.set_network(true, false);
    let clocks = papers.clone();
    tokio::spawn(async move {
        loop {
            clocks.iter().for_each(|p| p.go_on(0.03));
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    });
    Rig { e, server, _dir: dir }
}

fn songs(ids: &[&str]) -> Vec<Song> {
    ids.iter().map(|id| Song { id: (*id).into(), title: (*id).into(), duration: 8, ..Song::default() }).collect()
}

impl Rig {
    async fn plays_the_queue(&self) {
        assert!(self.e.queue.start(&songs(&["q1", "q2"]), None, &Context::default(), None));
        until("the queue plays", || self.e.queue.shown().playing).await;
    }

    fn story_song(&self) -> Option<String> {
        let i = crate::lock(&self.e.story.inside);
        i.sound.as_ref().and_then(|s| s.now().borrow().clone().song)
    }

    fn story_plays(&self) -> bool {
        let i = crate::lock(&self.e.story.inside);
        i.sound.as_ref().is_some_and(|s| s.now().borrow().playing)
    }
}

#[tokio::test]
async fn the_queue_makes_way_and_comes_back() {
    let r = rig().await;
    r.plays_the_queue().await;
    let queue = r.e.queue.shown().queue;
    r.e.story.open(&songs(&["s1", "s2", "s3"]), Some("s3"));
    until("the story plays", || r.story_plays()).await;
    assert_eq!((r.story_song().as_deref(), r.e.queue.shown().playing), (Some("s3"), false));
    r.e.story.skip_to("s1");
    until("number one", || r.story_song().as_deref() == Some("s1") && r.story_plays()).await;
    r.e.story.skip_to("nowhere");
    a_moment().await;
    assert_eq!(r.story_song().as_deref(), Some("s1"));

    // Closed and opened again at once: the queue's still owed.
    r.e.story.close();
    r.e.story.open(&songs(&["s1"]), None);
    until("again", || r.story_plays()).await;
    assert!(!r.e.queue.shown().playing);
    r.e.story.close();
    until("the queue's back", || r.e.queue.shown().playing).await;
    assert!(r.story_song().is_none() && !*r.e.story.on().borrow());
    assert_eq!(r.e.queue.shown().queue.entries(), queue.entries());
    // Nothing's been said of the story's songs.
    let told = r.server.asked();
    let of_story =
        |a: &&crate::testing::Asked| a.what() != "stream" && a.field("id").is_some_and(|i| i.starts_with('s'));
    assert_eq!(told.iter().find(of_story).map(|a| a.what().to_owned()), None);
}

#[tokio::test]
async fn a_paused_queue_stays_paused_and_one_closed_out_of_sight_too() {
    let r = rig().await;
    r.e.story.open(&songs(&["s1"]), None);
    until("the story plays", || r.story_plays()).await;
    r.e.story.close();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!r.e.queue.shown().playing);

    r.plays_the_queue().await;
    r.e.story.open(&songs(&["s1"]), None);
    until("the story plays", || r.story_plays()).await;
    r.e.story.hold(true);
    until("it waits", || !r.story_plays()).await;
    assert!(*r.e.story.on().borrow());
    r.e.story.hold(false);
    until("it goes on", || r.story_plays()).await;
    r.e.story.hold(true);
    r.e.story.close();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!r.e.queue.shown().playing);
    r.e.story.hold(false);
}

#[tokio::test]
async fn the_queue_started_by_somebody_else_stops_it() {
    let r = rig().await;
    r.plays_the_queue().await;
    r.e.story.open(&songs(&["s1"]), None);
    until("the story plays", || r.story_plays()).await;
    r.e.queue.play();
    until("it's stopped", || !r.story_plays() && !*r.e.story.on().borrow()).await;
    r.e.story.close();
    a_moment().await;
    assert!(r.e.queue.shown().playing);
    // Paused then, it isn't started again.
    r.e.queue.pause();
    until("paused", || !r.e.queue.shown().playing).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!r.e.queue.shown().playing);
}

#[tokio::test]
async fn only_what_can_play_and_the_button() {
    let r = rig().await;
    r.plays_the_queue().await;
    let mut locked = songs(&["s1"]);
    locked[0].locked = true;
    r.e.story.open(&locked, None);
    a_moment().await;
    assert!(r.e.queue.shown().playing && !*r.e.story.on().borrow());
    r.e.story.toggle();
    assert!(!*r.e.story.on().borrow());

    r.e.story.open(&songs(&["bad1", "s2"]), None);
    until("the next one plays", || r.story_song().as_deref() == Some("s2") && r.story_plays()).await;
    r.e.story.toggle();
    until("off", || !r.story_plays()).await;
    r.e.story.toggle();
    until("on again", || r.story_plays()).await;
    assert_eq!(r.story_song().as_deref(), Some("s2"));

    r.e.story.open(&songs(&["bad1", "bad2", "bad3", "bad4", "s5"]), None);
    until("given up", || !*r.e.story.on().borrow()).await;
    r.e.story.close();
}
