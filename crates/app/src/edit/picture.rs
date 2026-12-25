//! A playlist's own picture: chosen from a file, dropped or pasted, placed in its square, and sent.

use std::io::Cursor;

use adw::prelude::*;
use gtk::{gdk, gdk_pixbuf as pixbuf, gio, glib};
use image::{
    DynamicImage, ExtendedColorType, ImageDecoder, ImageReader, RgbaImage, codecs::jpeg::JpegEncoder,
    metadata::Orientation,
};
use seidr_core::picture_frame::PictureFrame;
use seidr_i18n::tr;

use super::{
    frame::{Framer, SIDE},
    why,
};
use crate::{
    backend,
    theme::{self, Argb, ArtLook, Theme},
    window::Window,
};

/// A picture as it's worked with: turned the way it was taken, and no bigger than it need be.
struct Picture {
    width: i32,
    height: i32,
    /// Four bytes to a pixel.
    rgba: glib::Bytes,
    colours: ArtLook,
}

/// Slow: not for the main thread. None if it isn't a picture.
fn read(file: &[u8]) -> Option<Picture> {
    let read = decode(file).or_else(|| gtk_decode(file))?;
    let (w, h) = (read.width(), read.height());
    let mut by = 0;
    while w.min(h) >> (by + 1) >= SIDE as u32 {
        by += 1;
    }
    let read = if by > 0 { read.thumbnail_exact(w >> by, h >> by) } else { read }.into_rgba8();
    let (width, height) = (read.width() as i32, read.height() as i32);
    let rgba = glib::Bytes::from_owned(read.into_raw());
    let colours = theme::read_now(&texture(width, height, &rgba)).ok()?;
    Some(Picture { width, height, rgba, colours })
}

fn decode(file: &[u8]) -> Option<DynamicImage> {
    let mut decoder = ImageReader::new(Cursor::new(file)).with_guessed_format().ok()?.into_decoder().ok()?;
    let turned = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut read = DynamicImage::from_decoder(decoder).ok()?;
    read.apply_orientation(turned);
    Some(read)
}

/// The kinds that only the system knows, like a phone's HEIC.
fn gtk_decode(file: &[u8]) -> Option<DynamicImage> {
    let read = gdk::Texture::from_bytes(&glib::Bytes::from(file)).ok()?;
    let mut as_rgba = gdk::TextureDownloader::new(&read);
    as_rgba.set_format(gdk::MemoryFormat::R8g8b8a8);
    let (bytes, stride) = as_rgba.download_bytes();
    let row = read.width() as usize * 4;
    let rows = bytes.chunks(stride).take(read.height() as usize).flat_map(|r| &r[..row]).copied().collect();
    RgbaImage::from_raw(read.width() as u32, read.height() as u32, rows).map(Into::into)
}

fn texture(width: i32, height: i32, rgba: &glib::Bytes) -> gdk::Texture {
    gdk::MemoryTexture::new(width, height, gdk::MemoryFormat::R8g8b8a8, rgba, width as usize * 4).upcast()
}

/// What's sent: the picture where `frame` has it, over `behind`. Slow too.
fn draw(picture: &Picture, frame: PictureFrame, [top, middle, foot]: [Argb; 3]) -> Result<Vec<u8>, String> {
    let side = SIDE as i32;
    let mut rows = Vec::with_capacity((side * side * 3) as usize);
    for y in 0..side {
        let t = y as f32 / (side - 1) as f32 * 2.0;
        let c = if t < 1.0 { middle.lerp(top, 1.0 - t) } else { foot.lerp(middle, 2.0 - t) };
        let [_, r, g, b] = c.channels();
        rows.extend([r, g, b].repeat(side as usize));
    }
    let rgb = pixbuf::Colorspace::Rgb;
    let out = pixbuf::Pixbuf::from_mut_slice(rows, rgb, false, 8, side, side, side * 3);
    let (width, height) = (picture.width, picture.height);
    let from = pixbuf::Pixbuf::from_bytes(&picture.rgba, rgb, true, 8, width, height, width * 4);
    let along = |size: i32, middle: f64| {
        let size = f64::from(size) * frame.scale;
        let start = SIDE / 2.0 + middle - size / 2.0;
        let (first, last) = (start.round().clamp(0.0, SIDE), (start + size).round().clamp(0.0, SIDE));
        (start, first as i32, (last - first) as i32)
    };
    let ((x, left, across), (y, upper, down)) = (along(width, frame.x), along(height, frame.y));
    if across > 0 && down > 0 {
        let smooth = pixbuf::InterpType::Bilinear;
        from.composite(&out, left, upper, across, down, x, y, frame.scale, frame.scale, smooth, 255);
    }
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, 90)
        .encode(&out.read_pixel_bytes(), SIDE as u32, SIDE as u32, ExtendedColorType::Rgb8)
        .map_err(|e| e.to_string())?;
    Ok(jpeg)
}

/// Asks for a file.
pub fn pick(window: &Window, playlist: &str) {
    let pictures = gtk::FileFilter::new();
    pictures.set_name(Some(tr!(edit_pictures)));
    pictures.add_mime_type("image/*");
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&pictures);
    let dialog = gtk::FileDialog::builder().title(tr!(playlist_picture_change)).modal(true).filters(&filters).build();
    let (weak, id) = (window.downgrade(), playlist.to_owned());
    glib::spawn_future_local(async move {
        let picked = dialog.open_future(weak.upgrade().as_ref()).await;
        if let (Ok(file), Some(window)) = (picked, weak.upgrade()) {
            from_file(&window, &id, &file);
        }
    });
}

pub fn from_file(window: &Window, playlist: &str, file: &gio::File) {
    let file = file.clone();
    open(window, playlist, async move { file.load_contents_future().await.ok().map(|(bytes, _)| bytes.to_vec()) });
}

/// Pastes. Nothing happens if there's no picture to paste.
pub fn from_clipboard(window: &Window, playlist: &str) {
    let clipboard = window.clipboard();
    let has = clipboard.formats();
    if has.contains_type(gdk::FileList::static_type()) {
        let (weak, id) = (window.downgrade(), playlist.to_owned());
        glib::spawn_future_local(async move {
            let files = clipboard.read_value_future(gdk::FileList::static_type(), glib::Priority::DEFAULT).await;
            let file =
                files.ok().and_then(|v| v.get::<gdk::FileList>().ok()).and_then(|l| l.files().into_iter().next());
            if let (Some(file), Some(window)) = (file, weak.upgrade()) {
                from_file(&window, &id, &file);
            }
        });
    } else if has.contains_type(gdk::Texture::static_type()) {
        open(window, playlist, async move {
            let pasted = clipboard.read_texture_future().await.ok().flatten()?;
            gio::spawn_blocking(move || pasted.save_to_png_bytes().to_vec()).await.ok()
        });
    }
}

fn open(window: &Window, playlist: &str, file: impl Future<Output = Option<Vec<u8>>> + 'static) {
    let (weak, id) = (window.downgrade(), playlist.to_owned());
    glib::spawn_future_local(async move {
        let picture = match file.await {
            Some(bytes) => gio::spawn_blocking(move || read(&bytes)).await.ok().flatten(),
            None => None,
        };
        let Some(window) = weak.upgrade() else { return };
        match picture {
            Some(picture) => place(&window, id, picture),
            None => window.toasts().say(tr!(playlist_picture_unreadable)),
        }
    });
}

/// The dialog where it's put in its square. It stays if it can't be sent, so it isn't all to do again.
fn place(window: &Window, playlist: String, picture: Picture) {
    let look = picture.colours.look(Theme::mode());
    let behind = theme::art_gradient(look.top(), look.scheme.background);
    let shown = texture(picture.width, picture.height, &picture.rgba);
    let framer = Framer::new(&shown, behind, false);
    framer.update_property(&[gtk::accessible::Property::Label(tr!(playlist_picture_change))]);

    let chip = |label: &str| gtk::ToggleButton::builder().label(label).css_classes(["filter"]).build();
    let (fill, fit) = (chip(tr!(playlist_picture_fill)), chip(tr!(playlist_picture_fit)));
    for (chip, to) in [(&fill, PictureFrame::fill as fn(PictureFrame) -> PictureFrame), (&fit, PictureFrame::fit)] {
        chip.connect_clicked(glib::clone!(
            #[weak]
            framer,
            move |chip| {
                // It's on once the picture's there, and pressing it again doesn't change that.
                chip.set_active(true);
                framer.glide(to(framer.frame()));
            }
        ));
    }
    framer.connect_moved(glib::clone!(
        #[weak]
        fill,
        #[weak]
        fit,
        move |frame| {
            fill.set_active(frame.is_fill());
            fit.set_active(frame.is_fit());
        }
    ));
    let chips = gtk::Box::builder().spacing(6).halign(gtk::Align::Center).build();
    chips.append(&fill);
    chips.append(&fit);
    let hint = |class: &str| {
        gtk::Label::builder().wrap(true).justify(gtk::Justification::Center).css_classes(["caption", class]).build()
    };
    let (keys, failed) = (hint("dimmed"), hint("error"));
    keys.set_label(tr!(edit_picture_keys));
    failed.set_visible(false);
    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_start(18)
        .margin_end(18)
        .margin_top(6)
        .margin_bottom(18)
        .build();
    body.append(&framer);
    body.append(&chips);
    body.append(&keys);
    body.append(&failed);

    let cancel = gtk::Button::builder().label(tr!(playlist_cancel)).can_shrink(true).build();
    let save =
        gtk::Button::builder().label(tr!(playlist_save)).can_shrink(true).css_classes(["suggested-action"]).build();
    let header = adw::HeaderBar::builder().show_start_title_buttons(false).show_end_title_buttons(false).build();
    header.pack_start(&cancel);
    header.pack_end(&save);
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .child(&body)
        .build();
    let whole = adw::ToolbarView::builder().content(&scroller).build();
    whole.add_top_bar(&header);
    let dialog = adw::Dialog::builder()
        .title(tr!(playlist_picture_change))
        .content_width(420)
        .child(&whole)
        .default_widget(&save)
        .focus_widget(&framer)
        .build();
    cancel.connect_clicked(glib::clone!(
        #[weak]
        dialog,
        move |_| {
            dialog.close();
        }
    ));
    let picture = std::sync::Arc::new(picture);
    let window_ = window.downgrade();
    save.connect_clicked(glib::clone!(
        #[weak]
        dialog,
        #[weak]
        framer,
        #[weak]
        failed,
        move |save| {
            let Ok(engine) = backend::engine() else { return };
            let (picture, frame, id) = (picture.clone(), framer.frame().snapped(), playlist.clone());
            save.set_sensitive(false);
            framer.set_sensitive(false);
            let (save, window) = (save.clone(), window_.clone());
            glib::spawn_future_local(async move {
                let drawn = gio::spawn_blocking(move || draw(&picture, frame, behind)).await;
                let said = match drawn {
                    Ok(Ok(jpeg)) => {
                        let library = engine.library.clone();
                        let sent = engine.spawn(async move { library.set_picture(&id, Some(&jpeg)).await }).await;
                        sent.map_err(|e| why(&e))
                    }
                    Ok(Err(e)) => Err(e),
                    Err(_) => Err(tr!(playlist_picture_unreadable).into()),
                };
                match said {
                    Ok(()) => {
                        dialog.force_close();
                        if let Some(window) = window.upgrade() {
                            window.toasts().say(tr!(playlist_picture_changed));
                        }
                    }
                    Err(error) => {
                        failed.set_label(&tr!(common_edit_failed, error));
                        failed.set_visible(true);
                        failed.announce(&failed.label(), gtk::AccessibleAnnouncementPriority::High);
                        save.set_sensitive(true);
                        framer.set_sensitive(true);
                    }
                }
            });
        }
    ));
    dialog.present(Some(window));
}

pub fn remove(window: &Window, playlist: &str) {
    let Ok(engine) = backend::engine() else { return };
    let (library, id) = (engine.library.clone(), playlist.to_owned());
    let done = engine.spawn(async move { library.set_picture(&id, None).await });
    let window = window.downgrade();
    glib::spawn_future_local(async move {
        let done = done.await;
        let Some(window) = window.upgrade() else { return };
        window.toasts().say(&match done {
            Ok(()) => tr!(playlist_picture_removed).to_owned(),
            Err(e) => tr!(common_edit_failed, error = why(&e)),
        });
    });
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

    fn colour(jpeg: &[u8], x: usize, y: usize) -> [u8; 3] {
        let p = read(jpeg).expect("reads");
        assert_eq!((p.width, p.height), (1200, 1200));
        let at = (y * 1200 + x) * 4;
        p.rgba[at..at + 3].try_into().expect("three")
    }

    // SMT-114, SMT-115, SMT-119, SMT-120
    #[test]
    fn a_photo_is_turned_shrunk_and_placed() {
        assert!(read(b"no picture").is_none() && read(b"").is_none() && read(&photo(9, 9, None)[..60]).is_none());
        let p = read(&photo(5000, 2600, None)).expect("reads");
        assert_eq!((p.width, p.height), (2500, 1300), "its short side is still 1200 or more");
        let p = read(&photo(1600, 800, Some(6))).expect("reads");
        assert_eq!((p.width, p.height), (800, 1600), "as it was taken");
        let red = |c: [u8; 3]| c[0] > 200 && c[2] < 60;
        let blue = |c: [u8; 3]| c[2] > 200 && c[0] < 60;
        let grey = |c: [u8; 3]| c.iter().all(|c| c.abs_diff(0x80) < 8);

        let behind = [Argb::WHITE, Argb(0xff80_8080), Argb::BLACK];
        // Whole, with its left turned to the top: 600 across, in the middle.
        let fit = draw(&p, PictureFrame::new(800, 1600, SIDE).fit(), behind).expect("draws");
        assert!(red(colour(&fit, 600, 100)) && blue(colour(&fit, 600, 1100)));
        assert!(grey(colour(&fit, 100, 600)) && grey(colour(&fit, 1100, 600)));
        assert!(colour(&fit, 100, 5)[0] > 245 && colour(&fit, 1100, 1195)[0] < 10);
        let fill = draw(&p, PictureFrame::new(800, 1600, SIDE), behind).expect("draws");
        assert!(red(colour(&fill, 5, 5)) && blue(colour(&fill, 1195, 1195)));
    }
}
