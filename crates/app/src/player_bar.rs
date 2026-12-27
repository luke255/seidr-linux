//! The bar along the bottom: what's playing, with the controls. Pressing it anywhere else opens Now Playing. It shows only
//! while there's a queue. Buttons run the window's actions (`win.play-pause`, `win.next`, `win.previous`,
//! `win.seek(seconds)`), which whoever plays the music adds: without them the buttons are off.

use adw::prelude::*;
use gtk::{glib, pango};
use seidr_core::format::duration;
use seidr_i18n::tr;

use crate::{state::Playing, widgets::cover::Cover, window::Window};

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

        // The controls stay in the middle of the window, however long the song's name is.
        let controls = adw::Clamp::builder().maximum_size(560).child(&middle).build();
        let bar = gtk::CenterBox::builder()
            .start_widget(&open)
            .center_widget(&controls)
            .end_widget(&end)
            .shrink_center_last(true)
            .css_classes(["player-bar"])
            .build();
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
                bar.set_center_widget(None::<&gtk::Widget>);
                bar.set_end_widget(None::<&gtk::Widget>);
                if narrow {
                    bar.set_end_widget(Some(&controls));
                    bar.add_css_class("narrow");
                } else {
                    bar.set_center_widget(Some(&controls));
                    bar.set_end_widget(Some(&end));
                    bar.remove_css_class("narrow");
                }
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
