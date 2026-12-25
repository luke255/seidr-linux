//! Reports with the engine whole, against the kids' server.

use seidr_core::queue::Context;
use seidr_core::server::Login;

use super::*;
use crate::Engine;
use crate::kids::tests::{Rig, choose, from_server, id, queued, quit};
use crate::testing::until;

fn named(r: &Rig, name: &str) -> Vec<String> {
    lock(&r.world).lists.values().filter(|l| l.name == name).map(|l| l.songs.concat()).collect()
}

async fn on(e: &Engine) {
    e.reports.set_on(true);
    until("all three", || Report::ALL.iter().all(|k| e.reports.now().can(*k))).await;
}

// SMT-093 to SMT-108, SET-134
#[tokio::test]
async fn a_bad_song_is_reported_kept_out_and_comes_back_fixed() {
    let r = Rig::new().await;
    lock(&r.world).list("art", "bad: art ", "bob", "");
    let e = r.ann().await;
    assert!(e.queue.start(&from_server("abc"), None, &Context::default(), Some(false)));
    e.queue.pause();
    assert_eq!(e.reports.toggle(Report::Song, "a").await, Said::Failed(Error::ReadOnly), "it's off");
    on(&e).await;
    assert_eq!(
        (named(&r, "Bad: Songs"), named(&r, "Bad: Lyrics").len(), named(&r, "Bad: Art").len()),
        (vec![String::new()], 1, 0)
    );

    assert_eq!(e.reports.toggle(Report::Song, "a").await, Said::Reported);
    assert_eq!((named(&r, "Bad: Songs"), queued(&e).as_str()), (vec!["a".into()], "bc"));
    assert_eq!(e.reports.toggle(Report::Art, "b").await, Said::Reported);
    let now = e.reports.now();
    assert!(now.has(Report::Song, "a") && now.has(Report::Art, "b") && !now.has(Report::Lyrics, "b"));
    assert_eq!(queued(&e), "bc", "only a bad song's kept out");
    assert_eq!(e.reports.toggle(Report::Art, "b").await, Said::TakenBack);
    assert_eq!(named(&r, "bad: art "), [""]);

    // Whoever works through them has put it right.
    let bad =
        lock(&r.world).lists.iter().find(|(_, l)| l.name == "Bad: Songs").map(|(id, _)| id.clone()).expect("made");
    lock(&r.world).lists.get_mut(&bad).expect("there").songs.clear();
    e.bus.edited(&bad);
    until("back in its place", || queued(&e) == "abc").await;

    // Off, nothing's kept out, and it isn't another one's either way.
    assert_eq!(e.reports.toggle(Report::Song, "b").await, Said::Reported);
    assert_eq!(queued(&e), "ac");
    e.reports.set_on(false);
    assert_eq!(queued(&e), "abc");
    e.reports.set_on(true);
    assert_eq!(queued(&e), "ac");
    e.accounts.sign_in(Login::new(r.server.url(), "bob", "right"), false).await.expect("in");
    assert!(!e.reports.now().on);
    assert!(e.queue.start(&from_server("ab"), None, &Context::default(), Some(false)));
    e.queue.pause();
    assert_eq!(queued(&e), "ab");
    choose(&e, "ann").await;
    until("hers", || queued(&e) == "ac").await;
    assert_eq!(lock(&r.world).lists.values().filter(|l| l.name.to_lowercase().starts_with("bad:")).count(), 3);
}

// SMT-101, SMT-104
#[tokio::test]
async fn out_of_reach_a_report_counts_and_waits() {
    let r = Rig::new().await;
    let e = r.ann().await;
    on(&e).await;
    assert!(e.queue.start(&from_server("abc"), None, &Context::default(), Some(false)));
    e.queue.pause();
    assert_eq!(e.reports.toggle(Report::Song, "a").await, Said::Reported);
    lock(&r.world).broken = vec!["all"];
    assert_eq!(e.reports.toggle(Report::Song, "b").await, Said::Waits);
    assert_eq!(e.reports.toggle(Report::Song, "a").await, Said::Waits);
    assert_eq!(queued(&e), "ac");
    quit(e).await;
    let e = r.start();
    until("as they were left", || queued(&e) == "ac").await;
    let b = HashSet::from(["b".into()]);
    until("and the report", || e.reports.now().songs.get(&Report::Song) == Some(&b)).await;
    lock(&r.world).broken = vec![];
    e.downloads.sync_now();
    until("sent", || named(&r, "Bad: Songs") == ["b"]).await;
    until("still", || queued(&e) == "ac").await;
}

// SMT-095, SMT-096
#[tokio::test]
async fn one_short_listing_makes_nothing() {
    let r = Rig::new().await;
    let e = r.ann().await;
    lock(&r.world).broken = vec!["getPlaylists"];
    e.reports.set_on(true);
    e.reports.refresh().await;
    assert_eq!(lock(&r.world).made, 0);
    lock(&r.world).broken = vec![];
    e.reports.refresh().await;
    e.reports.refresh().await;
    assert_eq!(lock(&r.world).made, 3);
    // One that's gone can't be reported to, till it's made again.
    lock(&r.world).lists.retain(|_, l| l.name != "Bad: Art");
    e.library.refresh_playlists().await.expect("listed");
    until("gone", || !e.reports.now().can(Report::Art)).await;
    assert_eq!(e.reports.toggle(Report::Art, "a").await, Said::NoList);
}

// ACC-087: nothing of it for a kid.
#[tokio::test]
async fn a_kid_reports_nothing() {
    let r = Rig::new().await;
    let e = crate::kids::tests::kit(&r).await;
    e.prefs.set(Store::Portable, &own_by_id(ON, &id("kit")), Some("true"));
    e.reports.set_on(true);
    e.reports.refresh().await;
    assert!(!e.reports.now().on);
    assert_eq!(lock(&r.world).made, 0);
}
