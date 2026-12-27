//! The bar along the bottom: what's playing, with the controls. Pressing it anywhere else opens Now Playing. It shows only
//! while there's a queue. Buttons run the window's actions (`win.play-pause`, `win.next`, `win.previous`,
//! `win.seek(seconds)`), which whoever plays the music adds: without them the buttons are off.

use adw::{prelude::*, subclass::prelude::*};
use gtk::{glib, graphene, gsk, pango};
use seidr_core::format::duration;
use seidr_i18n::tr;

use crate::{state::Playing, widgets::cover::Cover, window::Window};

/// Between the parts.
const GAP: i32 = 12;
/// How much wider than its least the seek bar is, given room.
const STRETCH: i32 = 407;

/// How wide the controls are in the middle of `width`, when they need `least` and the wider side `side`. The sides give way
/// first, down to that; then the seek bar.
fn controls(width: i32, least: i32, side: i32) -> i32 {
    (least + STRETCH).min(width - 2 * (side + GAP)).max(least)
}

mod imp {
    use super::*;

    /// The song, the controls and the extras. The controls are in the middle however long the song's name is; with no
    /// extras (a narrow window) they're at the end, and the song has the rest.
    #[derive(Default)]
    pub struct Middle;

    #[glib::object_subclass]
    impl ObjectSubclass for Middle {
        const NAME: &'static str = "SeidrPlayerBarLayout";
        type Type = super::Middle;
        type ParentType = gtk::LayoutManager;
    }

    impl ObjectImpl for Middle {}

    fn parts(bar: &gtk::Widget) -> Option<[gtk::Widget; 3]> {
        let song = bar.first_child()?;
        let controls = song.next_sibling()?;
        let end = controls.next_sibling()?;
        Some([song, controls, end])
    }

    fn across(part: &gtk::Widget) -> (i32, i32) {
        let (min, nat, ..) = part.measure(gtk::Orientation::Horizontal, -1);
        (min, nat)
    }

    impl LayoutManagerImpl for Middle {
        fn request_mode(&self, _: &gtk::Widget) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::ConstantSize
        }

        fn measure(&self, bar: &gtk::Widget, orientation: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            let Some(parts) = parts(bar) else { return (0, 0, -1, -1) };
            if orientation == gtk::Orientation::Vertical {
                let tall = parts.iter().map(|part| part.measure(orientation, -1));
                let (min, nat) = tall.fold((0, 0), |(min, nat), (m, n, ..)| (min.max(m), nat.max(n)));
                return (min, nat, -1, -1);
            }
            let [song, controls, end] = [across(&parts[0]), across(&parts[1]), across(&parts[2])];
            let (min, nat) = if parts[2].get_visible() {
                (2 * (song.0.max(end.0) + GAP) + controls.0, 2 * (song.1.max(end.1) + GAP) + controls.0 + STRETCH)
            } else {
                (song.0 + controls.0, song.1 + controls.1)
            };
            (min, nat, -1, -1)
        }

        fn allocate(&self, bar: &gtk::Widget, width: i32, height: i32, _: i32) {
            let Some(parts) = parts(bar) else { return };
            let [song, controls, end] = [across(&parts[0]), across(&parts[1]), across(&parts[2])];
            let rtl = bar.direction() == gtk::TextDirection::Rtl;
            let put = |part: &gtk::Widget, x: i32, wide: i32| {
                let x = if rtl { width - x - wide } else { x };
                let to = gsk::Transform::new().translate(&graphene::Point::new(x as f32, 0.0));
                part.allocate(wide, height, -1, Some(to));
            };
            if parts[2].get_visible() {
                let middle = super::controls(width, controls.0, song.0.max(end.0));
                let x = (width - middle) / 2;
                let side = x - GAP;
                put(&parts[0], 0, song.1.min(side).max(song.0));
                put(&parts[1], x, middle);
                let wide = end.1.min(side).max(end.0);
                put(&parts[2], width - wide, wide);
            } else {
                put(&parts[0], 0, (width - controls.1).max(song.0));
                put(&parts[1], width - controls.1, controls.1);
            }
        }
    }
}

glib::wrapper! {
    pub struct Middle(ObjectSubclass<imp::Middle>) @extends gtk::LayoutManager;
}

impl Default for Middle {
    fn default() -> Self {
        glib::Object::new()
    }
}

pub struct PlayerBar {
    revealer: gtk::Revealer,
    /// Extra controls at the end: Love, the queue, Play on, the volume. Hidden on a narrow window.
    end: gtk::Box,
}

fn button(icon: &str, tooltip: &str, action: &str) -> gtk::Button {
    gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(tooltip)
        .action_name(action)
        .valign(gtk::Align::Center)
        .css_classes(["circular", "flat"])
        .build()
}

impl PlayerBar {
    pub fn new(window: &Window) -> Self {
        let playing = window.state().playing();

        // What's playing, which opens Now Playing: one button, for the keyboard and screen readers.
        let cover = Cover::new(48);
        let label = |classes: &[&str]| {
            gtk::Label::builder().xalign(0.0).ellipsize(pango::EllipsizeMode::End).css_classes(classes.to_vec()).build()
        };
        let (title, artist) = (label(&["heading"]), label(&["caption", "dimmed"]));
        let words = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .valign(gtk::Align::Center)
            .spacing(2)
            .hexpand(true)
            .build();
        words.append(&title);
        words.append(&artist);
        let song = gtk::Box::builder().spacing(12).build();
        song.append(&cover);
        song.append(&words);
        let open = gtk::Button::builder()
            .child(&song)
            .action_name("win.now-playing")
            .css_classes(["flat", "now-playing"])
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        open.set_tooltip_text(Some(tr!(nav_now_playing)));
        for (from, to) in [("title", &title), ("artist", &artist)] {
            playing.bind_property(from, to, "label").sync_create().build();
        }
        playing.bind_property("cover", &cover, "paintable").sync_create().build();
        let say = glib::clone!(
            #[weak]
            open,
            move |p: &Playing| {
                let text = format!("{}: {}, {}", tr!(nav_now_playing), p.title(), p.artist());
                open.update_property(&[gtk::accessible::Property::Label(&text)]);
            }
        );
        say(&playing);
        playing.connect_title_notify(say.clone());
        playing.connect_artist_notify(say);

        let previous = button("media-skip-backward-symbolic", tr!(player_previous), "win.previous");
        let play = button("media-playback-start-symbolic", tr!(player_play), "win.play-pause");
        let next = button("media-skip-forward-symbolic", tr!(player_next), "win.next");
        // Lit while music plays, plain while it's paused.
        let lit = glib::clone!(
            #[weak]
            play,
            move |p: &Playing| {
                let on = p.playing();
                play.set_icon_name(if on { "media-playback-pause-symbolic" } else { "media-playback-start-symbolic" });
                play.set_tooltip_text(Some(if on { tr!(player_pause) } else { tr!(player_play) }));
                play.set_css_classes(&["circular", "play", if on { "suggested-action" } else { "paused" }]);
            }
        );
        lit(&playing);
        playing.connect_playing_notify(lit);
        let buttons = gtk::Box::builder().spacing(6).halign(gtk::Align::Center).build();
        for b in [&previous, &play, &next] {
            buttons.append(b);
        }

        let scale = gtk::Scale::builder().hexpand(true).draw_value(false).css_classes(["seek"]).build();
        scale.update_property(&[gtk::accessible::Property::Label(tr!(nav_now_playing))]);
        let (passed, left) = (gtk::Label::new(None), gtk::Label::new(None));
        for l in [&passed, &left] {
            l.add_css_class("numeric");
            l.add_css_class("caption");
            l.add_css_class("dimmed");
            l.set_width_chars(5);
        }
        let tick = glib::clone!(
            #[weak]
            scale,
            #[weak]
            passed,
            #[weak]
            left,
            move |p: &Playing| {
                scale.set_range(0.0, p.duration().max(1.0));
                scale.set_value(p.position());
                passed.set_label(&duration(p.position() as i64));
                left.set_label(&duration(p.duration() as i64));
                scale.update_property(&[gtk::accessible::Property::ValueText(&format!(
                    "{} / {}",
                    duration(p.position() as i64),
                    duration(p.duration() as i64)
                ))]);
            }
        );
        tick(&playing);
        playing.connect_position_notify(tick.clone());
        playing.connect_duration_notify(tick);
        scale.connect_change_value(|scale, _, to| {
            scale.activate_action("win.seek", Some(&to.to_variant())).ok();
            glib::Propagation::Proceed
        });
        let progress = gtk::Box::builder().spacing(6).build();
        progress.append(&passed);
        progress.append(&scale);
        progress.append(&left);

        let middle = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .valign(gtk::Align::Center)
            // The seek bar's handle passes under Play without touching it.
            .spacing(10)
            .css_classes(["middle"])
            .build();
        middle.append(&buttons);
        middle.append(&progress);
        let end = gtk::Box::builder().spacing(6).halign(gtk::Align::End).valign(gtk::Align::Center).build();

        let bar = gtk::Box::builder().layout_manager(&Middle::default()).css_classes(["player-bar"]).build();
        bar.append(&open);
        bar.append(&middle);
        bar.append(&end);
        // Pressing the bar itself does as well as pressing the song.
        let click = gtk::GestureClick::new();
        click.connect_released(|click, _, x, y| {
            let Some(bar) = click.widget() else { return };
            if bar.contains(x, y) {
                bar.activate_action("win.now-playing", None).ok();
            }
        });
        bar.add_controller(click);

        let thin = gtk::ProgressBar::builder()
            .css_classes(["thin"])
            .accessible_role(gtk::AccessibleRole::Presentation)
            .build();
        let slip = glib::clone!(
            #[weak]
            thin,
            move |p: &Playing| thin.set_fraction((p.position() / p.duration().max(1.0)).clamp(0.0, 1.0))
        );
        slip(&playing);
        playing.connect_position_notify(slip);
        let whole = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        whole.append(&thin);
        whole.append(&bar);

        // Narrow: the song, Play and Next, over a thin line for how far it's got.
        let arrange = glib::clone!(
            #[weak]
            bar,
            #[weak]
            thin,
            #[strong]
            end,
            move |window: &Window| {
                let narrow = window.narrow();
                progress.set_visible(!narrow);
                previous.set_visible(!narrow);
                thin.set_visible(narrow);
                end.set_visible(!narrow);
                if narrow { bar.add_css_class("narrow") } else { bar.remove_css_class("narrow") }
            }
        );
        arrange(window);
        window.connect_narrow_notify(arrange);

        let revealer =
            gtk::Revealer::builder().transition_type(gtk::RevealerTransitionType::SlideUp).child(&whole).build();
        playing.bind_property("queued", &revealer, "reveal-child").sync_create().build();
        Self { revealer, end }
    }

    pub fn widget(&self) -> &gtk::Revealer {
        &self.revealer
    }

    pub fn end(&self) -> &gtk::Box {
        &self.end
    }
}

#[cfg(test)]
mod tests {
    use super::controls;

    #[test]
    fn the_sides_give_way_before_the_seek_bar() {
        // All of it with room, whatever's beside it.
        assert_eq!(controls(1256, 153, 114), 560);
        assert_eq!(controls(812, 153, 114), 560);
        // Then the sides have only what they need, and it shares what's left.
        assert_eq!(controls(700, 153, 114), 448);
        // Never less than it needs.
        assert_eq!(controls(300, 153, 114), 153);
    }
}
