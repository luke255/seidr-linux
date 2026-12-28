//! A Wrapped!'s cover, drawn and moving, wherever its playlist is listed. It goes where any picture does: its "id" is
//! [`id`], which `browse::pictures` turns into a [`YearCover`], and the `Cover` widget keeps it moving.

use std::cell::{Cell, OnceCell};
use std::pin::Pin;

use gtk::{gdk, glib, graphene, prelude::*, subclass::prelude::*};

use seidr_core::wrapped::{FOLDER, year::NONE};

use super::{paint, text::Type};

const NAME: &str = "wrapped-year:";

/// What stands for the server's picture of the user's own Wrapped!s, as they're drawn here, and of the folder they're in.
/// None: any other playlist.
pub fn id(playlist: &str) -> Option<String> {
    let year = if playlist == FOLDER { Some(NONE) } else { super::year_of(playlist) };
    year.map(|year| format!("{NAME}{year}"))
}

pub fn year(id: &str) -> Option<i32> {
    id.strip_prefix(NAME)?.parse().ok()
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct YearCover {
        pub painter: OnceCell<paint::Cover>,
        pub seconds: Cell<f32>,
        /// Straight on the page, fading out this far beyond the square.
        pub spill: Cell<Option<f32>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for YearCover {
        const NAME: &'static str = "SeidrYearCover";
        type Type = super::YearCover;
        type Interfaces = (gdk::Paintable,);
    }

    impl ObjectImpl for YearCover {}

    impl PaintableImpl for YearCover {
        fn intrinsic_aspect_ratio(&self) -> f64 {
            1.0
        }

        fn snapshot(&self, snapshot: &gdk::Snapshot, width: f64, height: f64) {
            let (Some(painter), Some(out)) = (self.painter.get(), snapshot.downcast_ref::<gtk::Snapshot>()) else {
                return;
            };
            let (side, spill) = (width.min(height) as f32, self.spill.get());
            // As one picture: dozens of small shapes would each be sent to the graphics card by themselves.
            let own = gtk::Snapshot::new();
            painter.draw(&own, side, self.seconds.get(), spill);
            let Some(node) = own.to_node() else { return };
            let beyond = spill.map_or(0.0, |s| (s + 10.0) * side / 600.0);
            let area = graphene::Rect::new(-beyond, 0.0, side + 2.0 * beyond, side);
            node.draw(&out.append_cairo(&area));
        }
    }
}

glib::wrapper! {
    pub struct YearCover(ObjectSubclass<imp::YearCover>)
        @implements gdk::Paintable;
}

impl YearCover {
    pub fn new(year: i32) -> Self {
        let cover: Self = glib::Object::new();
        cover.imp().painter.set(paint::Cover::new(year, &Type::new(1.0))).ok();
        cover
    }

    pub fn advance(&self, seconds: f32) {
        self.imp().seconds.set(self.imp().seconds.get() + seconds);
    }

    pub fn set_spill(&self, spill: Option<f32>) {
        self.imp().spill.set(spill);
    }
}

/// For other apps: how big, and how good a JPEG.
const STILL: i32 = 1000;
const QUALITY: u8 = 92;

/// The cover standing still, for the engine to give the server. Drawn on GTK's thread, with or without a window.
pub fn still(year: i32) -> Pin<Box<dyn Future<Output = Option<Vec<u8>>> + Send>> {
    let drawn = glib::MainContext::default().spawn_from_within(move || async move {
        let snapshot = gtk::Snapshot::new();
        paint::Cover::new(year, &Type::new(1.0)).draw(&snapshot, STILL as f32, 0.0, None);
        let texture = paint::render(&snapshot.to_node()?, STILL, STILL, 1)?;
        let mut download = gdk::TextureDownloader::new(&texture);
        download.set_format(gdk::MemoryFormat::R8g8b8);
        let (bytes, stride) = download.download_bytes();
        let line = STILL as usize * 3;
        Some(bytes.chunks(stride).take(STILL as usize).flat_map(|row| &row[..line]).copied().collect::<Vec<u8>>())
    });
    Box::pin(async move {
        let (pixels, side) = (drawn.await.ok()??, STILL as u32);
        let mut jpeg = vec![];
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, QUALITY);
        encoder.encode(&pixels, side, side, image::ExtendedColorType::Rgb8).ok()?;
        Some(jpeg)
    })
}
