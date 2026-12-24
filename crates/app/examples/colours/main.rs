//! Colours to look at, and to time. Not part of the app.
//!
//!     cargo run --example colours -- themes                 every choice, as a small page
//!     cargo run --example colours -- covers FOLDER [FIRST]  15 covers' pages, from the FIRST (covers.py makes some)
//!     cargo run --example colours -- live FOLDER            the picker, the app's theme and one page that fades
//!     cargo run --example colours -- fade FOLDER [30 [30]]  times ten fades of a page of 30 rows beside one that stays
//!     cargo run --example colours -- read FOLDER            what's read from each cover and how long it took, then the lowest contrasts

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use adw::prelude::*;
use gtk::{gdk, gio, glib};

#[path = "../../src/theme/mod.rs"]
mod theme;
use theme::{ArtLook, Choice, ColourPicker, Ground, Mode, Theme, Tint, TintedPage, read_cover};

fn main() -> glib::ExitCode {
    seidr_i18n::init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let app = adw::Application::builder()
        .application_id("eu.bradshaw.Seidr.Colours")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_activate(move |app| {
        let arg = |i: usize| args.get(i).cloned().unwrap_or_default();
        theme::install(&gdk::Display::default().expect("a display"));
        Theme::get().set_key(&std::env::var("THEME").unwrap_or_else(|_| "system".into()));
        let content = match arg(0).as_str() {
            "themes" => themes(),
            "covers" => covers(&arg(1), arg(2).parse().unwrap_or(0)),
            "live" => live(&arg(1)),
            "fade" => fade(app, &arg(1), arg(2).parse().unwrap_or(30), arg(3).parse().unwrap_or(30)),
            "read" => return read(app, &arg(1)),
            _ => return eprintln!("themes, covers, live, fade or read: see the top of this file"),
        };
        adw::ApplicationWindow::builder()
            .application(app)
            .title("Colours")
            .default_width(1000)
            .default_height(700)
            .content(&content)
            .build()
            .present();
    });
    app.run_with_args::<&str>(&[])
}

fn files(folder: &str) -> Vec<PathBuf> {
    let mut all: Vec<_> = std::fs::read_dir(folder)
        .expect("the folder of covers")
        .flatten()
        .map(|f| f.path())
        .filter(|p| p.is_file())
        .collect();
    all.sort();
    all
}

async fn look_of(path: &std::path::Path) -> ArtLook {
    let bytes = glib::Bytes::from_owned(std::fs::read(path).expect("a cover"));
    read_cover(&path.to_string_lossy(), bytes).await.expect("a picture")
}

fn label(text: &str, classes: &[&str]) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .css_classes(classes.to_vec())
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build()
}

/// Something of everything a page has.
fn sample(title: &str, cover: Option<&gdk::Texture>) -> gtk::Box {
    let page = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .margin_top(14)
        .margin_bottom(14)
        .margin_start(14)
        .margin_end(14)
        .build();
    let top = gtk::Box::builder().spacing(12).build();
    if let Some(cover) = cover {
        let picture = gtk::Picture::builder().paintable(cover).width_request(92).height_request(92).build();
        let frame = adw::Clamp::builder().maximum_size(92).child(&picture).build();
        top.append(&frame);
    }
    let names =
        gtk::Box::builder().orientation(gtk::Orientation::Vertical).valign(gtk::Align::Center).hexpand(true).build();
    names.append(&label(title, &["title-3"]));
    names.append(&label("Someone Quiet", &["accent"]));
    names.append(&label("2019 · 11 songs · 43 min", &["dimmed", "caption"]));
    top.append(&names);
    page.append(&top);

    let buttons = gtk::Box::builder().spacing(8).build();
    let play = gtk::Button::builder().label("Play").css_classes(["suggested-action", "pill"]).build();
    let shuffle = gtk::Button::builder()
        .icon_name("media-playlist-shuffle-symbolic")
        .css_classes(["circular"])
        .valign(gtk::Align::Center)
        .build();
    let on = gtk::ToggleButton::builder()
        .icon_name("starred-symbolic")
        .css_classes(["circular", "flat", "accent"])
        .valign(gtk::Align::Center)
        .build();
    let switch = gtk::Switch::builder().active(true).valign(gtk::Align::Center).build();
    let off = gtk::Switch::builder().valign(gtk::Align::Center).build();
    for w in
        [play.upcast_ref::<gtk::Widget>(), shuffle.upcast_ref(), on.upcast_ref(), switch.upcast_ref(), off.upcast_ref()]
    {
        buttons.append(w);
    }
    page.append(&buttons);
    let seek = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 100.0, 1.0);
    seek.set_value(38.0);
    page.append(&seek);
    let list = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
    for (song, by) in [("The First Song", "Someone Quiet"), ("Another, Longer Song", "Someone Quiet, A Friend")] {
        list.append(&adw::ActionRow::builder().title(song).subtitle(by).build());
    }
    page.append(&list);
    page.append(&label("Dim words at the foot of the page", &["dimmed"]));
    page.append(&label("And a link in the accent colour", &["accent"]));
    page
}

fn grid(pages: impl Iterator<Item = gtk::Widget>, columns: i32) -> gtk::Widget {
    let grid =
        gtk::Grid::builder().column_homogeneous(true).row_homogeneous(true).column_spacing(3).row_spacing(3).build();
    for (i, page) in (0..).zip(pages) {
        grid.attach(&page, i % columns, i / columns, 1, 1);
    }
    grid.upcast()
}

fn themes() -> gtk::Widget {
    // The app has one theme at a time, so each of these is coloured by hand as a page under that theme would be.
    let pages = Choice::ALL.into_iter().map(|c| {
        let look = Theme::get().of(c.key());
        let tint = Tint::new(&look);
        let page = TintedPage::new(&sample(c.key(), None));
        page.preview(look);
        tint.add(&page);
        tint.set(Some(1.0));
        std::mem::forget(tint);
        page.upcast()
    });
    grid(pages, 6)
}

fn covers(folder: &str, first: usize) -> gtk::Widget {
    let pages = files(folder).into_iter().skip(first).take(15).map(|path| {
        let texture = gdk::Texture::from_filename(&path).expect("a picture");
        let page = TintedPage::new(&sample(&path.file_stem().unwrap_or_default().to_string_lossy(), Some(&texture)));
        glib::spawn_future_local(glib::clone!(
            #[weak]
            page,
            async move { page.snap(Some(look_of(&path).await)) }
        ));
        page.upcast()
    });
    grid(pages, 5)
}

fn live(folder: &str) -> gtk::Widget {
    let left = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    left.append(&ColourPicker::default());
    left.append(&sample("The app's own", None));
    let home = TintedPage::new(&left);
    home.set_ground(Ground::Pane);

    let page = TintedPage::new(&sample("One page", None));
    let bar = gtk::CenterBox::builder().css_classes(["toolbar"]).build();
    page.follow(&bar);
    let paths = files(folder);
    let next = Rc::new(Cell::new(0));
    for (text, step) in [("Next cover", Some(1)), ("No cover", None)] {
        let button = gtk::Button::with_label(text);
        let (paths, next) = (paths.clone(), next.clone());
        button.connect_clicked(glib::clone!(
            #[weak]
            page,
            move |_| {
                let Some(step) = step else { return page.show(None) };
                let path = paths[next.replace(next.get() + step) % paths.len()].clone();
                glib::spawn_future_local(async move { page.show(Some(look_of(&path).await)) });
            }
        ));
        if step.is_some() { bar.set_start_widget(Some(&button)) } else { bar.set_end_widget(Some(&button)) }
    }
    let right = gtk::Box::new(gtk::Orientation::Vertical, 0);
    right.append(&page);
    right.append(&bar);
    let both = gtk::Box::builder().homogeneous(true).build();
    both.append(&home);
    both.append(&right);
    both.upcast()
}

/// GTK draws only the rows in sight but styles them all. A list view, which the app's long lists are, keeps about 30.
fn long_page(title: &str, count: i32) -> TintedPage {
    let rows = gtk::ListBox::builder().css_classes(["boxed-list"]).build();
    for i in 0..count {
        let row = adw::ActionRow::builder().title(format!("Song {i}")).subtitle("Someone Quiet").build();
        row.add_suffix(&gtk::Button::builder().icon_name("view-more-symbolic").css_classes(["flat"]).build());
        rows.append(&row);
    }
    let all = gtk::Box::new(gtk::Orientation::Vertical, 0);
    all.append(&sample(title, None));
    all.append(&rows);
    TintedPage::new(&gtk::ScrolledWindow::builder().child(&all).build())
}

fn fade(app: &adw::Application, folder: &str, fades: i32, stays: i32) -> gtk::Widget {
    let (still, page) = (long_page("Stays as it is", stays), long_page("Fades", fades));
    let both = gtk::Box::builder().homogeneous(true).build();
    both.append(&still);
    both.append(&page);
    let paths = files(folder);
    glib::spawn_future_local(glib::clone!(
        #[weak]
        app,
        #[weak]
        page,
        async move {
            glib::timeout_future_seconds(2).await;
            let frames: Rc<RefCell<Vec<(f64, f64)>>> = Rc::default();
            let clock = page.frame_clock().expect("a window on screen");
            let (began, last) = (Rc::new(Cell::new(Instant::now())), Rc::new(Cell::new(0i64)));
            clock.connect_before_paint(glib::clone!(
                #[strong]
                began,
                move |_| began.set(Instant::now())
            ));
            clock.connect_after_paint(glib::clone!(
                #[strong]
                frames,
                move |clock| {
                    let now = clock.frame_time();
                    let gap = (now - last.replace(now)) as f64 / 1000.0;
                    frames.borrow_mut().push((began.get().elapsed().as_secs_f64() * 1000.0, gap));
                }
            ));
            let mut looks = Vec::new();
            for path in paths.iter().take(10) {
                looks.push(look_of(path).await);
            }
            for (what, quiet) in [("one after another", 1500), ("skipping every 150 ms", 150)] {
                page.snap(None);
                glib::timeout_future_seconds(1).await;
                frames.borrow_mut().clear();
                let start = Instant::now();
                let mut asking = Vec::new();
                for look in &looks {
                    let t = Instant::now();
                    page.show(Some(*look));
                    asking.push(t.elapsed().as_secs_f64() * 1000.0);
                    glib::timeout_future(std::time::Duration::from_millis(quiet)).await;
                }
                report(what, &frames.borrow(), &asking, start.elapsed().as_secs_f64());
            }
            app.quit();
        }
    ));
    both.upcast()
}

fn report(what: &str, frames: &[(f64, f64)], asking: &[f64], seconds: f64) {
    let mut work: Vec<f64> = frames.iter().skip(1).map(|f| f.0).collect();
    work.sort_by(f64::total_cmp);
    let at = |p: f64| work[((work.len() - 1) as f64 * p) as usize];
    let late = frames.iter().skip(1).filter(|f| (25.0..200.0).contains(&f.1)).count();
    println!(
        "{what}: {} frames in {seconds:.1} s; work per frame median {:.1} ms, 95% {:.1}, 99% {:.1}, worst {:.1}; {late} came late; starting a fade {:.1} ms at most",
        work.len(),
        at(0.5),
        at(0.95),
        at(0.99),
        at(1.0),
        asking.iter().fold(0.0, |a: f64, b| a.max(*b))
    );
}

fn read(app: &adw::Application, folder: &str) {
    let (hold, folder) = (app.hold(), folder.to_owned());
    glib::spawn_future_local(async move {
        let mut lowest = Mode::ALL.map(|m| (m, [21.0f64; 5]));
        for path in files(&folder) {
            let began = Instant::now();
            let look = look_of(&path).await;
            let ms = began.elapsed().as_secs_f64() * 1000.0;
            let (dark, light) = (look.look(Mode::DARK), look.look(Mode::LIGHT));
            println!(
                "{} {ms:.0}ms {:?} dark {:?} {:?} text {:?} light {:?} {:?}",
                path.file_stem().unwrap_or_default().to_string_lossy(),
                look.colours(),
                dark.top(),
                dark.scheme.primary,
                dark.accent_text,
                light.top(),
                light.scheme.primary
            );
            for (mode, worst) in &mut lowest {
                let l = look.look(*mode);
                let s = &l.scheme;
                let mut is = |i: usize, c: f64| worst[i] = worst[i].min(c);
                for g in l.grounds() {
                    is(0, s.on_surface.contrast(g));
                    is(1, s.on_surface.over(l.dim, g).contrast(g));
                    is(2, l.accent_text.contrast(g));
                }
                is(3, s.primary.contrast(l.top()).min(s.primary.contrast(s.background)));
                is(4, s.on_primary.contrast(s.primary));
            }
        }
        for (mode, w) in lowest {
            println!(
                "{mode:?}: text {:.2}, dim {:.2}, accented {:.2}, button {:.2}, on button {:.2}",
                w[0], w[1], w[2], w[3], w[4]
            );
        }
        drop(hold);
    });
}
