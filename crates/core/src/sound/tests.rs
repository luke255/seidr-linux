//! `StreamQualityTest`, `LoudnessTest` and `KidGateTest`'s sources, ported; `vectors/media/loudness.json`; and Linux's own.

use serde_json::Value;

use super::fade::{self, Fade};
use super::loudness::*;
use super::next::{self, Repeat};
use super::quality::{Choice, choose, kbps};
use super::source::{Refused, Source, source};

fn db(v: f32) -> f32 {
    10f32.powf(v / 20.0)
}

fn near(a: f32, b: f32) {
    assert!((a - b).abs() < 1e-5, "{a} {b}");
}

#[test]
fn bitrate_suits_the_connection() {
    for (speed, want) in [(0, 128), (1_500_000, 128), (2_000_000, 192), (10_000_000, 320)] {
        assert_eq!(kbps(speed), want);
    }
}

#[test]
fn even_out_volume_follows_the_library_until_chosen() {
    assert!(!should_even_out(None) && !should_even_out(Some(0.03)));
    assert!(should_even_out(Some(0.8)) && should_even_out(Some(1.0)));
}

#[test]
fn picks_the_level_for_the_mode() {
    near(volume(Some(-6.0), Some(-9.0), false), db(-6.0));
    near(volume(Some(-6.0), Some(-9.0), true), db(-9.0));
}

#[test]
fn falls_back_to_the_other_level_then_the_untagged_one() {
    near(volume(Some(-6.0), None, true), db(-6.0));
    near(volume(None, Some(-9.0), false), db(-9.0));
    near(volume(None, None, false), db(UNTAGGED_DB));
}

#[test]
fn never_turns_up() {
    assert_eq!(volume(Some(3.5), Some(2.0), false), 1.0);
}

#[test]
fn album_mode_needs_a_neighbour_from_the_same_album() {
    assert!(album_mode(Some("a"), Some("a"), Some("b")) && album_mode(Some("a"), None, Some("a")));
    assert!(!album_mode(Some("a"), Some("b"), Some("c")) && !album_mode(None, None, None));
}

#[test]
fn vectors() {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../vectors/media/loudness.json");
    let all: Value = serde_json::from_str(&std::fs::read_to_string(file).expect("vectors")).expect("JSON");
    let bits = |v: &Value| v["f32"].as_str().map(|h| u32::from_str_radix(h, 16).expect("hex"));
    let float = |v: &Value| bits(v).map(f32::from_bits);
    let mut seen = 0;
    for c in all["cases"].as_array().expect("cases") {
        let (i, out) = (&c["in"], &c["out"]);
        match c["fn"].as_str().expect("fn") {
            "volume" => {
                let is = volume(float(&c["track"]), float(&c["album"]), c["albumMode"] == true);
                assert_eq!(Some(is.to_bits()), bits(out), "{c}");
            }
            "albumMode" => assert_eq!(album_mode(i[0].as_str(), i[1].as_str(), i[2].as_str()), out == true, "{c}"),
            "shouldEvenOut" => assert_eq!(should_even_out(float(i)), out == true, "{c}"),
            "pickKbps" => assert_eq!(u64::from(kbps(i.as_u64().expect("speed"))), *out, "{c}"),
            "volumes" => {
                let want = out["f32"].as_str().expect("hex");
                let is: String = (0..=300)
                    .map(|n| format!("{:08x}", volume(Some(n as f32 / -10.0), None, false).to_bits()))
                    .collect();
                assert_eq!(is, want.replace([' ', '\n'], ""));
            }
            other => panic!("nothing here for {other}"),
        }
        seen += 1;
    }
    assert!(seen > 30, "{seen}");
}

#[test]
fn measures_daily_or_soon_after_a_scan() {
    let (now, minute) = (1_900_000_000_000, 60_000);
    assert!(due(now, None, false));
    assert!(!due(now, Some(now - 23 * 60 * minute), false) && due(now, Some(now - 24 * 60 * minute), false));
    assert!(!due(now, Some(now - 9 * minute), true) && due(now, Some(now - 10 * minute), true));
    assert!(due(now, Some(now + 60 * minute), false), "the clock was wrong last time");
}

#[test]
fn converts_only_when_asked_metered_and_able() {
    assert_eq!(choose(true, true, Some(true), Some(1_000_000)), Choice::Mp3(128));
    assert_eq!(choose(true, true, Some(true), None), Choice::Mp3(320));
    assert_eq!(choose(true, true, None, None), Choice::Ask);
    for (save, metered, can) in [(false, true, Some(true)), (true, false, Some(true)), (true, true, Some(false))] {
        assert_eq!(choose(save, metered, can, None), Choice::Original);
    }
    assert_eq!(choose(true, false, None, None), Choice::Original, "nothing to ask yet");
}

#[test]
fn an_unapproved_song_is_refused_downloaded_or_not() {
    for (file, online) in [(Some("t.flac"), true), (Some("t.flac"), false), (None, true), (None, false)] {
        assert_eq!(source(false, file, online), Err(Refused::NotApproved));
    }
}

#[test]
fn an_approved_song_plays_local_first() {
    assert_eq!(source(true, Some("ok.flac"), true), Ok(Source::File("ok.flac")));
    assert_eq!(source(true, Some("ok.flac"), false), Ok(Source::File("ok.flac")));
    assert_eq!(source::<&str>(true, None, true), Ok(Source::Stream));
    assert_eq!(source::<&str>(true, None, false), Err(Refused::Offline));
}

#[test]
fn what_follows() {
    use Repeat::*;
    assert_eq!([Off, All, One].map(|r| next::follows(3, 0, r)), [Some(1), Some(1), Some(0)]);
    assert_eq!([Off, All, One].map(|r| next::follows(3, 2, r)), [None, Some(0), Some(2)]);
    // Next goes on from repeat one, and round only with repeat all.
    assert_eq!([Off, All, One].map(|r| next::skip(3, 1, r)), [Some(2); 3]);
    assert_eq!([Off, All, One].map(|r| next::skip(3, 2, r)), [None, Some(0), None]);
    assert_eq!([Off, All, One].map(|r| next::skip(0, 0, r)), [None; 3]);
}

#[test]
fn out_of_reach_only_a_downloaded_song_will_do() {
    let has = |i: usize| i == 1 || i == 4;
    let go = |at, repeat, online| next::instead(6, at, repeat, online, has);
    assert_eq!(go(1, Repeat::Off, false), Some(4));
    assert_eq!(go(4, Repeat::Off, false), None, "not past the end");
    assert_eq!(go(4, Repeat::One, false), None);
    assert_eq!(go(4, Repeat::All, false), Some(1));
    assert_eq!(next::instead(6, 1, Repeat::All, false, |i| i == 1), None, "not the one that failed");
    assert_eq!(go(1, Repeat::Off, true), Some(2));
}

#[test]
fn a_fade_takes_its_time_and_never_jumps() {
    let rate = 48000;
    let mut f = Fade::default();
    f.rise(fade::PLAY);
    let up: Vec<f32> = (0..12_050).map(|_| f.next(rate)).collect();
    let top = up.iter().position(|v| *v == 1.0).expect("gets there");
    assert!((11_990..=12_010).contains(&top), "{top}");
    assert!((up[top / 2] - 0.25).abs() < 0.001);
    // Turned round on the way, it goes on from where it is.
    f.go(0.0, fade::PAUSE);
    let down: Vec<f32> = (0..6000).map(|_| f.next(rate)).collect();
    f.go(1.0, fade::PLAY);
    let back: Vec<f32> = (0..6100).map(|_| f.next(rate)).collect();
    let all: Vec<f32> = [up, down, back].concat();
    assert!(all.windows(2).all(|w| (w[1] - w[0]).abs() < 0.0002));
    assert_eq!(all.last(), Some(&1.0));
    f.go(0.0, 0.001);
    (0..100).for_each(|_| _ = f.next(rate));
    assert!(f.silent());
}
