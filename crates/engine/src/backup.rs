//! Settings in a file, and back again, for whoever's in use. Not in it: logins, PINs, certificates, what the visualiser learned
//! about this computer, and what a permission goes with. Not for kids or the guest.

use seidr_core::connect::json::Value;
use seidr_core::server::AccountId;
use seidr_core::stock::Stock;
use seidr_core::synced::backup::{Backup, Here};

use crate::Engine;
use crate::clock::now_ms;

/// Their colour, if it's one for this computer only.
pub const THEME_HERE: &str = "theme_here";

fn on(v: bool) -> Value<'static> {
    Value::bool(v)
}

fn chosen(v: Option<bool>) -> Value<'static> {
    v.map_or(Value::NULL, on)
}

/// One of this computer's own settings in the file: what's in it for it (none: it isn't said), and putting that back. One entry
/// for both, so neither can be forgotten.
pub struct HereSetting {
    pub name: &'static str,
    pub get: fn(&Engine) -> Option<Value<'static>>,
    pub put: fn(&Engine, &Backup, &str),
}

fn put_on(b: &Backup, name: &str, set: impl FnOnce(bool)) {
    if let Some(on) = b.on(name) {
        set(on);
    }
}

/// None is a choice like the others: Seiðr decides.
fn put_choice(b: &Backup, name: &str, set: impl FnOnce(Option<bool>)) {
    if b.unset(name) {
        set(None);
    } else if let Some(on) = b.on(name) {
        set(Some(on));
    }
}

fn all(of: &std::collections::BTreeSet<String>) -> Value<'static> {
    Value::List(of.iter().map(Value::text).collect())
}

macro_rules! here {
    ($($name:literal: $get:expr, $put:expr;)*) => { &[$(HereSetting { name: $name, get: $get, put: $put }),*] };
}

/// Every one the engine keeps. The app has a few more (`preferences/backup.rs`), where a test sees that none is missing.
pub const HERE: &[HereSetting] = here! {
    "wifi_only": |e| Some(on(e.downloads.only_unmetered())), |e, b, n| put_on(b, n, |v| e.downloads.set_only_unmetered(v));
    "save_mobile_data": |e| Some(on(e.sound.quality.save())), |e, b, n| put_on(b, n, |v| e.sound.quality.set_save(v));
    "replay_gain": |e| Some(chosen(Some(e.evenly.now()).filter(|l| l.chosen).map(|l| l.on))),
        |e, b, n| put_choice(b, n, |v| e.evenly.choose(v));
    "pause_for_others": |e| Some(on(e.sound.pauses_for_others())), |e, b, n| put_on(b, n, |v| e.sound.set_pause_for_others(v));
    "one_queue": |e| Some(on(e.own.is_on())), |e, b, n| put_on(b, n, |v| if v != e.own.is_on() { e.own.set_on(v) });
    "anyone_plays": |e| Some(on(e.connect.anyone_plays())), |e, b, n| put_on(b, n, |v| e.connect.let_anyone_play(v));
    "connect_port": |e| Some(Value::number(e.connect.fixed_port().unwrap_or(0).into())),
        |e, b, n| if let Some(port) = b.number(n).and_then(|p| u16::try_from(p).ok()).map(|p| Some(p).filter(|p| *p > 0))
            && port != e.connect.fixed_port() { e.connect.fix_port(port) };
    // Nobody's been asked yet: there's nothing to say.
    "near": |e| e.sharing.lets_near().borrow().map(on),
        |e, b, n| put_on(b, n, |v| if *e.sharing.lets_near().borrow() != Some(v) { e.sharing.let_near(v) });
    "ask_who": |e| Some(chosen(e.accounts.asks_choice())), |e, b, n| put_choice(b, n, |v| e.accounts.set_asks_who(v));
    "reporting": |e| Some(on(e.reports.now().on)), |e, b, n| put_on(b, n, |v| e.reports.set_on(v));
    "vis_info": |e| Some(on(e.vis.now().info)), |e, b, n| put_on(b, n, |v| e.vis.set_info(v));
    "vis_stats": |e| Some(on(e.vis.now().stats)), |e, b, n| put_on(b, n, |v| e.vis.set_stats(v));
    "vis_quality_first": |e| Some(on(e.vis.now().quality_first)), |e, b, n| put_on(b, n, |v| e.vis.set_quality_first(v));
    "vis_loved": |e| Some(all(&e.vis.now().loved)), |e, b, n| if let Some(them) = b.texts(n) { e.vis.choose(Some(them), None) };
    "vis_hidden": |e| Some(all(&e.vis.now().hidden)), |e, b, n| if let Some(them) = b.texts(n) { e.vis.choose(None, Some(them)) };
};

impl Engine {
    fn me(&self) -> Option<AccountId> {
        let id = self.accounts.watch().borrow().in_use.clone()?;
        let who = self.accounts.who(&id)?;
        (!who.login.is_limited()).then_some(id)
    }

    /// `more`: this computer's settings that only the app knows.
    pub async fn back_up(&self, more: Here) -> Option<String> {
        let id = self.me()?;
        let set = self.synced.to_keep(&id).await?;
        let mut here: Here = HERE.iter().filter_map(|s| Some((s.name.to_owned(), (s.get)(self)?))).collect();
        // It goes with the person's others.
        here.insert(THEME_HERE.to_owned(), self.synced.colour_here(&id).map_or(Value::NULL, Value::text));
        here.extend(more);
        Some(Backup { at: now_ms(), set, here }.write())
    }

    /// They have what's in it now, on all their devices, and this computer has its own back but for what only the app knows.
    pub async fn restore(&self, b: &Backup) -> bool {
        let Some(id) = self.me() else { return false };
        let listed = self.listing.now().map(|l| {
            let built = Stock::ALL.into_iter().flat_map(|s| [s.source_id().to_owned(), s.key().to_owned()]);
            l.playlists.iter().map(|p| p.id.clone()).chain(built).collect()
        });
        if !self.synced.restore(&id, b.changes(listed.as_ref()), b.here.get(THEME_HERE)).await {
            return false;
        }
        for s in HERE {
            (s.put)(self, b, s.name);
        }
        true
    }
}
