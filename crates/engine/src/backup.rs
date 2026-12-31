//! Settings in a file, and back again, for whoever's in use. Not in it: logins, PINs, certificates, what the visualiser learned
//! about this computer, and what a permission goes with. Not for kids or the guest.

use seidr_core::connect::json::Value;
use seidr_core::server::AccountId;
use seidr_core::stock::Stock;
use seidr_core::synced::backup::{Backup, Here};

use crate::Engine;
use crate::clock::now_ms;

/// Their colour, if it's one for this computer only.
const THEME_HERE: &str = "theme_here";

fn on(v: bool) -> Value<'static> {
    Value::bool(v)
}

fn chosen(v: Option<bool>) -> Value<'static> {
    v.map_or(Value::NULL, on)
}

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
        let vis = self.vis.now();
        let all = |of: &std::collections::BTreeSet<String>| Value::List(of.iter().map(Value::text).collect());
        let levels = self.evenly.now();
        let mut here: Here = [
            (THEME_HERE, self.synced.colour_here(&id).map_or(Value::NULL, Value::text)),
            ("wifi_only", on(self.downloads.only_unmetered())),
            ("save_mobile_data", on(self.sound.quality.save())),
            ("replay_gain", chosen(levels.chosen.then_some(levels.on))),
            ("pause_for_others", on(self.sound.pauses_for_others())),
            ("one_queue", on(self.own.is_on())),
            ("anyone_plays", on(self.connect.anyone_plays())),
            ("ask_who", chosen(self.accounts.asks_choice())),
            ("reporting", on(self.reports.now().on)),
            ("vis_info", on(vis.info)),
            ("vis_stats", on(vis.stats)),
            ("vis_quality_first", on(vis.quality_first)),
            ("vis_loved", all(&vis.loved)),
            ("vis_hidden", all(&vis.hidden)),
        ]
        .map(|(name, v)| (name.to_owned(), v))
        .into();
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
        let set = |name: &str, f: &dyn Fn(bool)| _ = b.on(name).map(f);
        set("wifi_only", &|on| self.downloads.set_only_unmetered(on));
        set("save_mobile_data", &|on| self.sound.quality.set_save(on));
        set("replay_gain", &|on| self.evenly.choose(on));
        set("pause_for_others", &|on| self.sound.set_pause_for_others(on));
        set("one_queue", &|on| {
            if on != self.own.is_on() {
                self.own.set_on(on);
            }
        });
        set("anyone_plays", &|on| self.connect.let_anyone_play(on));
        set("ask_who", &|on| self.accounts.set_asks_who(on));
        set("reporting", &|on| self.reports.set_on(on));
        set("vis_info", &|on| self.vis.set_info(on));
        set("vis_stats", &|on| self.vis.set_stats(on));
        set("vis_quality_first", &|on| self.vis.set_quality_first(on));
        self.vis.choose(b.texts("vis_loved"), b.texts("vis_hidden"));
        true
    }
}
