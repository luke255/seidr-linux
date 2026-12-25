//! When to stop because of what the sound comes out of, or because another app has started.

use std::collections::BTreeMap;

use crate::listening::{BLUETOOTH, HEADPHONES};

/// What the system said a moment apart belongs together: a stream's moved before its old output is gone, or after.
const TOGETHER: i64 = 2000;
/// A shorter sound is a notification that didn't say so.
const BRIEF: i64 = 1000;

/// Somewhere sound can come out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Output {
    pub name: String,
    /// The socket in use, if it has any: headphones and speakers can share one output.
    pub port: Option<String>,
    /// Sockets with nothing in them.
    pub empty: Vec<String>,
    /// What the system says it is: `headphone`, `speaker`…
    pub form: String,
    pub bluetooth: bool,
}

impl Output {
    /// What the others are told it is, if it isn't this computer's own speaker. Never its name.
    pub fn kind(&self) -> Option<&'static str> {
        let port = self.port.as_deref().unwrap_or_default().to_lowercase();
        let on_ears = |s: &str| s.contains("headphone") || s.contains("headset");
        if on_ears(&port) || on_ears(&self.form.to_lowercase()) {
            return Some(HEADPHONES);
        }
        self.bluetooth.then_some(BLUETOOTH)
    }
}

/// An app's sound.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stream {
    pub id: u32,
    pub output: String,
    pub ours: bool,
    /// Playing, rather than paused.
    pub playing: bool,
    /// A notification's, or the system's own.
    pub passing: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sounds {
    pub outputs: Vec<Output>,
    pub streams: Vec<Stream>,
}

impl Sounds {
    /// Where our sound goes, once it's somewhere.
    pub fn ours(&self) -> Option<&Output> {
        let ours = self.streams.iter().find(|s| s.ours && !s.output.is_empty())?;
        self.outputs.iter().find(|o| o.name == ours.output)
    }
}

/// Notices that what our sound came out of has gone: headphones pulled out, a headset switched off. An output that's
/// still there when the sound leaves it was changed on purpose.
#[derive(Debug, Default)]
pub struct Unplugged {
    on: Option<(String, Option<String>)>,
    left: Option<(String, Option<String>, i64)>,
}

impl Unplugged {
    /// `now` in ms. True once for each time it goes.
    pub fn look(&mut self, now: i64, all: &Sounds) -> bool {
        let find = |name: &str| all.outputs.iter().find(|o| o.name == name);
        // A stream that's just begun, or is on its way from one output to another, isn't on any.
        let ours = all.streams.iter().find(|s| s.ours && !s.output.is_empty());
        let on = ours.map(|s| (s.output.clone(), find(&s.output).and_then(|o| o.port.clone())));
        if let Some((output, port)) = self.on.take()
            && on.as_ref() != Some(&(output.clone(), port.clone()))
        {
            self.left = Some((output, port, now));
        }
        self.on = on;
        self.left.take_if(|l| now - l.2 > TOGETHER);
        let gone = |(output, port, _): &mut (String, Option<String>, i64)| match find(output) {
            None => true,
            Some(o) => o.port != *port && port.as_ref().is_some_and(|p| o.empty.contains(p)),
        };
        self.left.take_if(gone).is_some()
    }
}

/// Notices another app starting to play. What was already playing when it first looked doesn't count.
#[derive(Debug, Default)]
pub struct Others {
    /// Since when each has been playing. None: it's been dealt with.
    playing: BTreeMap<u32, Option<i64>>,
    begun: bool,
}

impl Others {
    /// `now` in ms. True once for each that starts.
    pub fn look(&mut self, now: i64, all: &Sounds) -> bool {
        let since = self.begun.then_some(now);
        self.begun = true;
        let was = std::mem::take(&mut self.playing);
        let others = all.streams.iter().filter(|s| s.playing && !s.ours && !s.passing);
        self.playing = others.map(|s| (s.id, was.get(&s.id).copied().unwrap_or(since))).collect();
        let mut started = false;
        for since in self.playing.values_mut() {
            if since.is_some_and(|s| now - s >= BRIEF) {
                (*since, started) = (None, true);
            }
        }
        started
    }

    /// Look again soon, whether or not anything's heard from the system.
    pub fn waiting(&self) -> bool {
        self.playing.values().any(Option::is_some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(name: &str, port: Option<&str>, empty: &[&str]) -> Output {
        Output {
            name: name.into(),
            port: port.map(Into::into),
            empty: empty.iter().map(|e| (*e).into()).collect(),
            ..Output::default()
        }
    }

    fn on(outputs: &[Output], ours: &str) -> Sounds {
        let ours = Stream { id: 1, output: ours.into(), ours: true, playing: true, passing: false };
        Sounds { outputs: outputs.to_vec(), streams: vec![ours] }
    }

    // SHR-021, SET-143.
    #[test]
    fn whats_told_of_an_output_is_its_kind() {
        let kind =
            |port, form: &str, bluetooth| Output { form: form.into(), bluetooth, ..output("x", port, &[]) }.kind();
        assert_eq!(kind(Some("analog-output-speaker"), "internal", false), None);
        assert_eq!(kind(Some("analog-output-headphones"), "internal", false), Some("headphones"));
        assert_eq!(kind(None, "headset", false), Some("headphones"));
        assert_eq!(kind(Some("headphone-output"), "", true), Some("headphones"));
        assert_eq!(kind(Some("speaker-output"), "portable", true), Some("bluetooth"));
        assert_eq!(kind(Some("hdmi-output-0"), "", false), None);
    }

    #[test]
    fn a_headset_that_goes_stops_the_music() {
        let (laptop, headset) = (output("laptop", None, &[]), output("headset", None, &[]));
        let both = [laptop.clone(), headset];
        // Gone before its sound has moved, or after.
        let mut u = Unplugged::default();
        assert!(!u.look(0, &on(&both, "headset")));
        assert!(u.look(10, &on(&both[..1], "laptop")));
        assert!(!u.look(20, &on(&both[..1], "laptop")), "once");
        let mut u = Unplugged::default();
        assert!(!u.look(0, &on(&both, "headset")));
        assert!(!u.look(10, &on(&both, "laptop")));
        assert!(u.look(300, &on(&both[..1], "laptop")));
        // Our stream was between two outputs.
        let mut u = Unplugged::default();
        assert!(!u.look(0, &on(&both, "headset")));
        assert!(u.look(10, &Sounds { outputs: vec![laptop], streams: vec![] }));
    }

    #[test]
    fn headphones_pulled_out_of_the_same_output_stop_it_too() {
        let mut u = Unplugged::default();
        assert!(!u.look(0, &on(&[output("card", Some("headphones"), &[])], "card")));
        assert!(u.look(10, &on(&[output("card", Some("speaker"), &["headphones"])], "card")));
        // The socket's said to be empty a moment after the sound's gone to the speaker.
        assert!(!u.look(5000, &on(&[output("card", Some("headphones"), &[])], "card")));
        assert!(!u.look(5010, &on(&[output("card", Some("speaker"), &[])], "card")));
        assert!(u.look(5050, &on(&[output("card", Some("speaker"), &["headphones"])], "card")));
    }

    #[test]
    fn a_change_made_on_purpose_carries_on() {
        let both = [output("laptop", None, &[]), output("headset", None, &[])];
        let mut u = Unplugged::default();
        assert!(!u.look(0, &on(&both, "headset")));
        assert!(!u.look(10, &on(&both, "laptop")));
        assert!(!u.look(5000, &on(&both[..1], "laptop")), "it went later, with nothing playing on it");
        // Speakers chosen with the headphones still in, and headphones put in.
        let mut u = Unplugged::default();
        assert!(!u.look(0, &on(&[output("card", Some("headphones"), &[])], "card")));
        assert!(!u.look(10, &on(&[output("card", Some("speaker"), &[])], "card")));
        assert!(!u.look(5000, &on(&[output("card", Some("headphones"), &[])], "card")));
    }

    #[test]
    fn another_app_counts_once_it_has_played_a_moment() {
        let s = |id, playing, passing| Stream { id, playing, passing, ..Stream::default() };
        let all = |streams: &[Stream]| Sounds { streams: streams.to_vec(), ..Sounds::default() };
        let mut o = Others::default();
        assert!(!o.look(0, &all(&[s(1, true, false)])));
        assert!(!o.look(9000, &all(&[s(1, true, false)])), "it was there already");
        assert!(!o.look(9100, &all(&[s(1, true, false), s(2, true, false), s(3, true, true)])));
        assert!(o.waiting());
        assert!(!o.look(9500, &all(&[s(1, true, false), s(2, false, false)])), "too short to matter");
        assert!(!o.look(9600, &all(&[s(2, true, false)])));
        assert!(o.look(10_600, &all(&[s(2, true, false)])));
        assert!(!o.look(12_000, &all(&[s(2, true, false)])) && !o.waiting(), "once");
        // Paused and played again.
        assert!(!o.look(12_100, &all(&[s(2, false, false)])));
        assert!(!o.look(12_200, &all(&[s(2, true, false)])));
        assert!(o.look(13_300, &all(&[s(2, true, false)])));
    }

    #[test]
    fn a_stream_thats_nowhere_yet_hasnt_been_unplugged() {
        let speakers = Output { name: "speakers".into(), ..Output::default() };
        let at = |name: &str| Sounds {
            outputs: vec![speakers.clone()],
            streams: vec![Stream { ours: true, output: name.into(), ..Stream::default() }],
        };
        let mut u = Unplugged::default();
        assert!(![at(""), at("speakers"), at(""), at("speakers")].iter().any(|s| u.look(0, s)));
        // By way of nowhere, it's still been unplugged.
        let mut u = Unplugged::default();
        assert!(!u.look(
            0,
            &Sounds { outputs: vec![Output { name: "headset".into(), ..Output::default() }], ..at("headset") }
        ));
        assert!(u.look(10, &at("")) && !u.look(20, &at("speakers")));
    }
}
