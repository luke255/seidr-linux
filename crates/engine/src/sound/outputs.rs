//! Watches the system's sound server, for headphones that go and other apps that start. The rules are in
//! `seidr_core::sound::outputs`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Weak};
use std::time::Duration;

use libpulse_binding::callbacks::ListResult;
use libpulse_binding::context::subscribe::InterestMaskSet;
use libpulse_binding::context::{Context, FlagSet, State};
use libpulse_binding::def::PortAvailable;
use libpulse_binding::mainloop::standard::Mainloop;
use libpulse_binding::operation;
use libpulse_binding::time::MicroSeconds;
use seidr_core::sound::outputs::{Others, Output, Sounds, Stream, Unplugged};

use tokio::sync::watch;

use super::mixer::Cmd;

/// The property that marks our own stream.
pub(super) const TAG: &str = "seidr.stream";
const AGAIN: Duration = Duration::from_secs(5);

/// What the others are told of where the sound goes ([`Output::kind`]). As it was, while there's no sound.
pub(super) type Kind = Option<&'static str>;

/// Goes on for as long as this lives.
pub(super) struct Watch {
    _alive: Arc<()>,
}

impl Watch {
    pub fn start(tag: &str, orders: Sender<Cmd>, others: Arc<AtomicBool>, kind: watch::Sender<Kind>) -> Option<Watch> {
        let alive = Arc::new(());
        let (tag, here) = (tag.to_owned(), Arc::downgrade(&alive));
        let run = move || {
            let mut unplugged = Unplugged::default();
            while here.strong_count() > 0 {
                if follow(&tag, &here, &orders, &others, &kind, &mut unplugged).is_none() {
                    log::debug!("the sound server can't be watched just now");
                }
                std::thread::sleep(AGAIN);
            }
        };
        let thread = std::thread::Builder::new().name("seidr-outputs".into()).spawn(run);
        thread.map(|_| Watch { _alive: alive }).inspect_err(|e| log::warn!("outputs can't be watched: {e}")).ok()
    }
}

/// Until the server goes, or nobody's interested. None if it's not there.
fn follow(
    tag: &str,
    alive: &Weak<()>,
    orders: &Sender<Cmd>,
    for_others: &AtomicBool,
    kind: &watch::Sender<Kind>,
    unplugged: &mut Unplugged,
) -> Option<()> {
    let mut main = Mainloop::new()?;
    let mut context = Context::new(&main, "Seiðr outputs")?;
    context.connect(None, FlagSet::NOAUTOSPAWN, None).ok()?;
    while !matches!(context.get_state(), State::Ready) {
        turn(&mut main, Duration::from_secs(5))?;
        if matches!(context.get_state(), State::Failed | State::Terminated) {
            return None;
        }
    }
    let changed = Rc::new(Cell::new(true));
    let told = changed.clone();
    context.set_subscribe_callback(Some(Box::new(move |_, _, _| told.set(true))));
    context.subscribe(InterestMaskSet::SINK | InterestMaskSet::SINK_INPUT, |_| {});
    let mut others = Others::default();
    while alive.strong_count() > 0 && matches!(context.get_state(), State::Ready) {
        if changed.replace(false) || others.waiting() {
            let sounds = look(&mut main, &context, tag)?;
            let now = crate::clock::boottime().as_millis() as i64;
            if let Some(ours) = sounds.ours() {
                let is = ours.kind();
                kind.send_if_modified(|k| std::mem::replace(k, is) != is);
            }
            if unplugged.look(now, &sounds) {
                let _ = orders.send(Cmd::Unplugged);
            }
            // Kept up with while it's off as well, so that what's playing when it's switched on doesn't count.
            if others.look(now, &sounds) && for_others.load(SeqCst) {
                let _ = orders.send(Cmd::OtherApp);
            }
        }
        turn(&mut main, if others.waiting() { Duration::from_millis(250) } else { Duration::from_secs(60) })?;
    }
    context.disconnect();
    Some(())
}

/// Waits until something's happened, or for so long.
fn turn(main: &mut Mainloop, most: Duration) -> Option<()> {
    main.prepare(Some(MicroSeconds(most.as_micros() as u64))).ok()?;
    main.poll().ok()?;
    main.dispatch().ok()?;
    Some(())
}

fn look(main: &mut Mainloop, context: &Context, tag: &str) -> Option<Sounds> {
    let all = Rc::new(RefCell::new((vec![], vec![])));
    let ask = context.introspect();
    let put = all.clone();
    let outputs = ask.get_sink_info_list(move |r| {
        let ListResult::Item(s) = r else { return };
        let name = |n: &Option<std::borrow::Cow<'_, str>>| n.as_deref().unwrap_or_default().to_owned();
        let empty = s.ports.iter().filter(|p| p.available == PortAvailable::No).map(|p| name(&p.name)).collect();
        let port = s.active_port.as_ref().map(|p| name(&p.name));
        let form = s.proplist.get_str("device.form_factor").unwrap_or_default();
        let bluetooth = s.proplist.get_str("device.bus").as_deref() == Some("bluetooth");
        put.borrow_mut().0.push((s.index, Output { name: name(&s.name), port, empty, form, bluetooth }));
    });
    let (put, tag) = (all.clone(), tag.to_owned());
    let streams = ask.get_sink_input_info_list(move |r| {
        let ListResult::Item(s) = r else { return };
        let role = s.proplist.get_str("media.role").unwrap_or_default().to_lowercase();
        let stream = Stream {
            id: s.index,
            output: String::new(),
            ours: s.proplist.get_str(TAG).as_ref() == Some(&tag),
            playing: !s.corked,
            // One with no client is the system's, joining one output to another.
            passing: s.client.is_none() || matches!(role.as_str(), "event" | "notification" | "a11y" | "test"),
        };
        put.borrow_mut().1.push((s.sink, stream));
    });
    let going = |s: operation::State| s == operation::State::Running;
    while going(outputs.get_state()) || going(streams.get_state()) {
        turn(main, Duration::from_secs(5))?;
        if !matches!(context.get_state(), State::Ready) {
            return None;
        }
    }
    let (outputs, streams) = &mut *all.borrow_mut();
    for (at, stream) in streams.iter_mut() {
        stream.output = outputs.iter().find(|(i, _)| i == at).map(|(_, o)| o.name.clone()).unwrap_or_default();
    }
    Some(Sounds {
        outputs: outputs.drain(..).map(|o| o.1).collect(),
        streams: streams.drain(..).map(|s| s.1).collect(),
    })
}
