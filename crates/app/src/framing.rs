//! Choosing a picture and framing it as a square: a person's own here, and playlists' (job B4). Drag to move it, scroll or
//! pinch to zoom, or Fill and Fit; from the keyboard, arrows, plus and minus. Android's `PictureCrop.kt`.

use std::{cell::Cell, io::Cursor, rc::Rc};

use adw::{prelude::*, subclass::prelude::*};
use gtk::{cairo, gdk, gio, glib, graphene, gsk};
use image::{
    DynamicImage, ExtendedColorType, ImageDecoder, ImageReader, codecs::jpeg::JpegEncoder, metadata::Orientation,
};
use seidr_core::picture_frame::PictureFrame;
use seidr_i18n::tr;

use crate::theme::{self, Argb, Mode, Wash, art_gradient, rgba};

/// The side of a picture as it's uploaded.
const SIDE: i32 = 1200;

/// A picture, and the colours for any gap round it.
#[derive(Clone)]
pub struct Picked {
    texture: gdk::Texture,
    /// Top to bottom, as album pages draw their background.
    colours: [Argb; 3],
}

impl Picked {
    /// Off the main thread: it reads every pixel.
    fn new(texture: gdk::Texture) -> Result<Self, glib::Error> {
        let look = theme::look_at(&texture)?.look(Mode::DARK);
        let wash = if let Wash::Page(wash) = look.wash { wash } else { look.scheme.background };
        Ok(Self { texture, colours: art_gradient(wash, look.scheme.background) })
    }

    pub async fn from_cover(file: glib::Bytes) -> Option<Self> {
        gio::spawn_blocking(move || Self::new(decode(&file)?)).await.ok()?.ok()
    }

    /// None if it isn't a picture.
    pub async fn from_file(file: &gio::File) -> Option<Self> {
        Self::from_cover(file.load_bytes_future().await.ok()?.0).await
    }
}

/// The right way up, and no bigger than there's use for, so a huge photo isn't held whole.
fn decode(file: &glib::Bytes) -> Result<gdk::Texture, glib::Error> {
    let read = match read(file) {
        Some(read) => read,
        // The kinds that only the system knows, like a phone's HEIC.
        None => return gdk::Texture::from_bytes(file),
    };
    let (w, h, side) = (read.width(), read.height(), SIDE.unsigned_abs());
    let mut by = 0;
    while w.min(h) >> (by + 1) >= side {
        by += 1;
    }
    let read = if by > 0 { read.thumbnail_exact(w >> by, h >> by) } else { read }.into_rgba8();
    let (width, height, row) = (read.width() as i32, read.height() as i32, read.width() as usize * 4);
    let pixels = glib::Bytes::from_owned(read.into_raw());
    Ok(gdk::MemoryTexture::new(width, height, gdk::MemoryFormat::R8g8b8a8, &pixels, row).upcast())
}

/// Not with gdk-pixbuf: it reads and saves through helper programs, which only start where there's a Flatpak portal.
fn read(file: &[u8]) -> Option<DynamicImage> {
    let mut decoder = ImageReader::new(Cursor::new(file)).with_guessed_format().ok()?.into_decoder().ok()?;
    let turned = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut read = DynamicImage::from_decoder(decoder).ok()?;
    read.apply_orientation(turned);
    Some(read)
}

/// `picked` placed as `frame`, as a JPEG.
pub async fn render(picked: Picked, frame: PictureFrame) -> Result<Vec<u8>, String> {
    let work = move || draw(&picked, frame).map_err(|e| e.to_string());
    gio::spawn_blocking(work).await.unwrap_or_else(|_| Err("drawing it panicked".into()))
}

fn draw(picked: &Picked, frame: PictureFrame) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut download = gdk::TextureDownloader::new(&picked.texture);
    // Cairo's, on a little-endian computer.
    download.set_format(gdk::MemoryFormat::B8g8r8a8Premultiplied);
    let (pixels, row) = download.download_bytes();
    let (width, height) = (picked.texture.width(), picked.texture.height());
    let stride = i32::try_from(row)?;
    let from = cairo::ImageSurface::create_for_data(pixels.to_vec(), cairo::Format::ARgb32, width, height, stride)?;

    let mut out = cairo::ImageSurface::create(cairo::Format::Rgb24, SIDE, SIDE)?;
    {
        let to = cairo::Context::new(&out)?;
        let (side, f) = (f64::from(SIDE), frame.resized(SIDE.into()));
        // Always, gap or not: a see-through picture has gaps of its own, and the edge of any other may be half a pixel in.
        let ground = cairo::LinearGradient::new(0.0, 0.0, 0.0, side);
        for (at, colour) in [0.0, 0.5, 1.0].into_iter().zip(picked.colours) {
            let [_, r, g, b] = colour.channels().map(|v| f64::from(v) / 255.0);
            ground.add_color_stop_rgb(at, r, g, b);
        }
        to.set_source(&ground)?;
        to.paint()?;
        to.translate(side / 2.0 + f.x, side / 2.0 + f.y);
        to.scale(f.scale, f.scale);
        to.set_source_surface(&from, -f64::from(width) / 2.0, -f64::from(height) / 2.0)?;
        to.source().set_filter(cairo::Filter::Good);
        to.paint()?;
    }
    out.flush();
    let row = usize::try_from(out.stride())?;
    let data = out.data()?;
    let side = usize::try_from(SIDE)?;
    let rgb: Vec<u8> =
        data.chunks(row).flat_map(|r| r[..side * 4].chunks(4)).flat_map(|p| [p[2], p[1], p[0]]).collect();
    let mut jpeg = Vec::new();
    let side = SIDE.unsigned_abs();
    JpegEncoder::new_with_quality(&mut jpeg, 90).encode(&rgb, side, side, ExtendedColorType::Rgb8)?;
    Ok(jpeg)
}

type Said = Box<dyn Fn(PictureFrame)>;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Framing {
        pub picked: std::cell::RefCell<Option<Picked>>,
        pub frame: Cell<Option<PictureFrame>>,
        /// Where it's gliding from, and how far it's got.
        pub from: Cell<Option<PictureFrame>>,
        pub glide: std::cell::RefCell<Option<adw::TimedAnimation>>,
        pub round: Cell<bool>,
        pub said: std::cell::RefCell<Vec<Said>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Framing {
        const NAME: &'static str = "SeidrFraming";
        type Type = super::Framing;
        type ParentType = gtk::Widget;

        fn class_init(class: &mut Self::Class) {
            class.set_css_name("framing");
            class.set_accessible_role(gtk::AccessibleRole::Img);
        }
    }

    impl ObjectImpl for Framing {}

    impl WidgetImpl for Framing {
        fn measure(&self, _: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            (160, 380, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);
            let side = f64::from(width.min(height));
            if let Some(f) = self.frame.get().filter(|f| f.side != side && side > 0.0) {
                self.from.take();
                self.frame.set(Some(f.resized(side)));
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let (picked, Some(f)) = (self.picked.borrow(), self.obj().shown()) else { return };
            let Some(picked) = &*picked else { return };
            let side = f.side as f32;
            let whole = graphene::Rect::new(0.0, 0.0, side, side);
            let left = (self.obj().width() as f32 - side) / 2.0;
            snapshot.translate(&graphene::Point::new(left, (self.obj().height() as f32 - side) / 2.0));
            snapshot.push_clip(&whole);
            let [top, middle, foot] = picked.colours;
            snapshot.append_linear_gradient(
                &whole,
                &graphene::Point::new(0.0, 0.0),
                &graphene::Point::new(0.0, side),
                &[(0.0, top), (0.5, middle), (1.0, foot)].map(|(at, c)| gsk::ColorStop::new(at, rgba(c, 1.0))),
            );
            let (w, h) = (f.width * f.scale, f.height * f.scale);
            let place = |at: f64, size: f64| (f.side / 2.0 + at - size / 2.0) as f32;
            let place = graphene::Rect::new(place(f.x, w), place(f.y, h), w as f32, h as f32);
            snapshot.append_scaled_texture(&picked.texture, gsk::ScalingFilter::Trilinear, &place);
            if self.round.get() {
                let path = gsk::PathBuilder::new();
                path.add_rect(&whole);
                path.add_circle(&graphene::Point::new(side / 2.0, side / 2.0), side / 2.0);
                snapshot.append_fill(&path.to_path(), gsk::FillRule::EvenOdd, &gdk::RGBA::new(0.0, 0.0, 0.0, 0.6));
            }
            snapshot.pop();
        }
    }
}

glib::wrapper! {
    pub struct Framing(ObjectSubclass<imp::Framing>)
        @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Framing {
    fn new(picked: Picked, round: bool, title: &str) -> Self {
        let this: Self = glib::Object::builder()
            .property("focusable", true)
            .property("hexpand", true)
            .property("vexpand", true)
            .build();
        this.update_property(&[gtk::accessible::Property::Label(title)]);
        let size = |side: i32| u32::try_from(side).unwrap_or(1);
        let imp = this.imp();
        imp.frame.set(Some(PictureFrame::new(size(picked.texture.width()), size(picked.texture.height()), 380.0)));
        imp.picked.replace(Some(picked));
        imp.round.set(round);
        let target = adw::CallbackAnimationTarget::new(glib::clone!(
            #[weak]
            this,
            move |_| this.queue_draw()
        ));
        let glide = adw::TimedAnimation::new(&this, 0.0, 1.0, 250, target);
        glide.set_easing(adw::Easing::EaseOutCubic);
        imp.glide.replace(Some(glide));
        this.listen();
        this
    }

    fn shown(&self) -> Option<PictureFrame> {
        let (to, from) = (self.imp().frame.get()?, self.imp().from.get());
        let t = self.imp().glide.borrow().as_ref().map_or(1.0, |g| g.value());
        Some(from.map_or(to, |from| from.towards(to, t)))
    }

    /// Moves at once, as a drag does.
    fn put(&self, frame: PictureFrame) {
        self.imp().from.take();
        self.imp().frame.set(Some(frame));
        self.say(frame);
    }

    fn go_to(&self, frame: PictureFrame) {
        let imp = self.imp();
        imp.from.set(self.shown());
        imp.frame.set(Some(frame));
        if let Some(glide) = &*imp.glide.borrow() {
            glide.reset();
            glide.play();
        }
        self.say(frame);
    }

    fn say(&self, frame: PictureFrame) {
        self.queue_draw();
        self.imp().said.borrow().iter().for_each(|f| f(frame));
    }

    fn connect_framed(&self, f: impl Fn(PictureFrame) + 'static) {
        self.imp().said.borrow_mut().push(Box::new(f));
    }

    fn settle(&self) {
        if let Some(f) = self.imp().frame.get().filter(|f| f.snapped() != *f) {
            self.go_to(f.snapped());
        }
    }

    /// `at` and `by` are in the widget's own units.
    fn shift(&self, by: (f64, f64), zoom: f64, at: Option<(f64, f64)>) {
        if let Some(f) = self.imp().frame.get() {
            let centre = (f64::from(self.width()) / 2.0, f64::from(self.height()) / 2.0);
            self.put(f.moved(by, zoom, at.map_or((0.0, 0.0), |at| (at.0 - centre.0, at.1 - centre.1))));
        }
    }

    fn listen(&self) {
        let drag = gtk::GestureDrag::new();
        let last = Rc::new(Cell::new((0.0, 0.0)));
        drag.connect_drag_begin(glib::clone!(
            #[weak(rename_to = this)]
            self,
            #[strong]
            last,
            move |_, _, _| {
                last.set((0.0, 0.0));
                this.grab_focus();
            }
        ));
        drag.connect_drag_update(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |_, x, y| {
                let was = last.replace((x, y));
                this.shift((x - was.0, y - was.1), 1.0, None);
            }
        ));
        drag.connect_drag_end(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |_, _, _| this.settle()
        ));
        let pinch = gtk::GestureZoom::new();
        let before = Cell::new(1.0);
        pinch.connect_begin(glib::clone!(
            #[strong]
            before,
            move |_, _| before.set(1.0)
        ));
        pinch.connect_scale_changed(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |pinch, scale| {
                let was = before.replace(scale);
                this.shift((0.0, 0.0), scale / was, pinch.bounding_box_center());
            }
        ));
        pinch.connect_end(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |_, _| this.settle()
        ));
        let pointer = gtk::EventControllerMotion::new();
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        wheel.connect_scroll(glib::clone!(
            #[weak(rename_to = this)]
            self,
            #[weak]
            pointer,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |wheel, _, dy| {
                // A notch of a wheel, or as many points of a touchpad.
                let notches = if wheel.unit() == gdk::ScrollUnit::Surface { dy / 40.0 } else { dy };
                let at = pointer.contains_pointer().then(|| wheel.current_event()).flatten().and_then(|e| e.position());
                let at = at.and_then(|(x, y)| {
                    let (root, native) = (this.root()?, this.native()?.surface_transform());
                    let at = graphene::Point::new((x - native.0) as f32, (y - native.1) as f32);
                    root.compute_point(&this, &at).map(|p| (p.x().into(), p.y().into()))
                });
                this.shift((0.0, 0.0), 1.1f64.powf(-notches), at);
                glib::Propagation::Stop
            }
        ));
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = this)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, _| {
                let (by, zoom) = match key {
                    gdk::Key::Left | gdk::Key::KP_Left => ((-10.0, 0.0), 1.0),
                    gdk::Key::Right | gdk::Key::KP_Right => ((10.0, 0.0), 1.0),
                    gdk::Key::Up | gdk::Key::KP_Up => ((0.0, -10.0), 1.0),
                    gdk::Key::Down | gdk::Key::KP_Down => ((0.0, 10.0), 1.0),
                    gdk::Key::plus | gdk::Key::equal | gdk::Key::KP_Add => ((0.0, 0.0), 1.1),
                    gdk::Key::minus | gdk::Key::KP_Subtract => ((0.0, 0.0), 1.0 / 1.1),
                    _ => return glib::Propagation::Proceed,
                };
                this.shift(by, zoom, None);
                glib::Propagation::Stop
            }
        ));
        self.add_controller(drag);
        self.add_controller(pinch);
        self.add_controller(pointer);
        self.add_controller(wheel);
        self.add_controller(keys);
    }
}

/// Asks how `picked` should sit. `round`: it'll be shown as a circle, so the corners are dimmed.
pub fn ask(
    over: &impl IsA<gtk::Widget>,
    picked: Picked,
    title: &str,
    round: bool,
    save: impl Fn(PictureFrame) + 'static,
) {
    let framing = Framing::new(picked, round, title);
    let header = adw::HeaderBar::builder().show_start_title_buttons(false).show_end_title_buttons(false).build();
    let cancel = gtk::Button::builder().label(tr!(playlist_cancel)).can_shrink(true).build();
    let keep =
        gtk::Button::builder().label(tr!(playlist_save)).can_shrink(true).css_classes(["suggested-action"]).build();
    header.pack_start(&cancel);
    header.pack_end(&keep);

    let ways = adw::WrapBox::builder().child_spacing(12).line_spacing(12).align(0.5).build();
    let way = |label: &str, to: fn(PictureFrame) -> PictureFrame, is: fn(&PictureFrame) -> bool| {
        let button = gtk::ToggleButton::builder().label(label).active(framing.shown().is_some_and(|f| is(&f))).build();
        button.connect_clicked(glib::clone!(
            #[weak]
            framing,
            move |_| {
                if let Some(f) = framing.imp().frame.get() {
                    framing.go_to(to(f));
                }
            }
        ));
        let weak = button.downgrade();
        framing.connect_framed(move |f| {
            if let Some(button) = weak.upgrade() {
                button.set_active(is(&f));
            }
        });
        crate::widgets::let_wrap(button.upcast_ref());
        ways.append(&button);
    };
    way(tr!(playlist_picture_fill), PictureFrame::fill, PictureFrame::is_fill);
    way(tr!(playlist_picture_fit), PictureFrame::fit, PictureFrame::is_fit);

    let all = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .margin_top(6)
        .margin_bottom(18)
        .margin_start(18)
        .margin_end(18)
        .build();
    all.append(&framing);
    all.append(&ways);
    let keys =
        gtk::Label::builder().label(tr!(edit_picture_keys)).wrap(true).css_classes(["caption", "dimmed"]).build();
    keys.set_justify(gtk::Justification::Center);
    all.append(&keys);
    let view = adw::ToolbarView::builder().content(&all).build();
    view.add_top_bar(&header);
    let dialog = adw::Dialog::builder()
        .title(title)
        .content_width(416)
        .child(&view)
        .focus_widget(&framing)
        .default_widget(&keep)
        .build();
    cancel.connect_clicked(glib::clone!(
        #[weak]
        dialog,
        move |_| _ = dialog.close()
    ));
    keep.connect_clicked(glib::clone!(
        #[weak]
        dialog,
        #[weak]
        framing,
        move |_| {
            if let Some(f) = framing.imp().frame.get() {
                dialog.close();
                save(f);
            }
        }
    ));
    dialog.present(Some(over));
}

/// Asks for a picture's file. None if there's none to be had, and then `say` has said so if that wasn't their choice.
pub async fn choose(over: &impl IsA<gtk::Widget>, title: &str, say: impl Fn(&str)) -> Option<Picked> {
    let pictures = gtk::FileFilter::new();
    pictures.add_mime_type("image/*");
    pictures.set_name(Some(tr!(edit_pictures)));
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&pictures);
    let files = gtk::FileDialog::builder().title(title).modal(true).filters(&filters).build();
    let window = over.root().and_downcast::<gtk::Window>();
    let picked = match files.open_future(window.as_ref()).await {
        Ok(file) => Picked::from_file(&file).await,
        Err(e) if e.matches(gtk::DialogError::Dismissed) || e.matches(gtk::DialogError::Cancelled) => return None,
        Err(e) => {
            glib::g_warning!("seidr", "can't choose a file: {e}");
            None
        }
    };
    if picked.is_none() {
        say(tr!(playlist_picture_unreadable));
    }
    picked
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Red on the left, blue on the right, as a JPEG that says it was taken with the camera on its side.
    fn photo(width: i32, height: i32, turned: Option<u8>) -> Vec<u8> {
        let row = |x: i32| if x < width / 2 { [255, 0, 0] } else { [0, 0, 255] };
        let rows: Vec<u8> = (0..height).flat_map(|_| (0..width).flat_map(row)).collect();
        let mut file = Vec::new();
        let (w, h) = (width as u32, height as u32);
        JpegEncoder::new(&mut file).encode(&rows, w, h, ExtendedColorType::Rgb8).expect("saves");
        if let Some(way) = turned {
            let mut exif = b"\xff\xe1\x00\x22Exif\0\0MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0".to_vec();
            exif.extend([way, 0, 0, 0, 0, 0, 0]);
            file.splice(2..2, exif);
        }
        file
    }

    fn colour(jpeg: &[u8], x: u32, y: u32) -> [u8; 3] {
        let p = read(jpeg).expect("reads").into_rgb8();
        assert_eq!(p.dimensions(), (1200, 1200));
        p.get_pixel(x, y).0
    }

    // SMT-114, SMT-115, SMT-119, SMT-120
    #[test]
    fn a_photo_is_turned_shrunk_and_placed() {
        assert!(read(b"no picture").is_none() && read(b"").is_none() && read(&photo(9, 9, None)[..60]).is_none());
        let sized = |file: Vec<u8>| decode(&glib::Bytes::from_owned(file)).expect("reads");
        let p = sized(photo(5000, 2600, None));
        assert_eq!((p.width(), p.height()), (2500, 1300), "its short side is still 1200 or more");
        let texture = sized(photo(1600, 800, Some(6)));
        assert_eq!((texture.width(), texture.height()), (800, 1600), "as it was taken");
        let red = |c: [u8; 3]| c[0] > 200 && c[2] < 60;
        let blue = |c: [u8; 3]| c[2] > 200 && c[0] < 60;
        let grey = |c: [u8; 3]| c.iter().all(|c| c.abs_diff(0x80) < 8);

        let p = Picked { texture, colours: [Argb::WHITE, Argb(0xff80_8080), Argb::BLACK] };
        let side = f64::from(SIDE);
        // Whole, with its left turned to the top: 600 across, in the middle.
        let fit = draw(&p, PictureFrame::new(800, 1600, side).fit()).expect("draws");
        assert!(red(colour(&fit, 600, 100)) && blue(colour(&fit, 600, 1100)));
        assert!(grey(colour(&fit, 100, 600)) && grey(colour(&fit, 1100, 600)));
        assert!(colour(&fit, 100, 5)[0] > 245 && colour(&fit, 1100, 1195)[0] < 10);
        let fill = draw(&p, PictureFrame::new(800, 1600, side)).expect("draws");
        assert!(red(colour(&fill, 5, 5)) && blue(colour(&fill, 1195, 1195)));
    }
}
