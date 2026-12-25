//! Reading a cover's colours, off the main thread.

use std::cell::RefCell;
use std::collections::VecDeque;

use gtk::{gdk, gio, glib, prelude::*};
use seidr_core::palette::{ArtColours, Format, Look, Mode, SAMPLE_WIDTH, extract, sample};

/// What was read from a picture. It holds for light and dark alike.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ArtLook(Of);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Of {
    Cover(Option<ArtColours>),
    /// A year's Wrapped!, which has colours of its own.
    Year(i32),
}

impl ArtLook {
    /// For black-and-white art, and where there's no picture but the page never has the app's theme.
    pub const GREY: Self = Self(Of::Cover(None));

    pub fn look(&self, mode: Mode) -> Look {
        match &self.0 {
            Of::Cover(colours) => Look::art(colours.as_ref(), mode),
            // As dark in the light, and as easy to read as it gets.
            Of::Year(year) => Look::wrapped(&seidr_core::wrapped::year::look(*year), mode.high_contrast),
        }
    }

    pub fn wrapped(year: i32) -> Self {
        Self(Of::Year(year))
    }

    pub fn colours(&self) -> Option<&ArtColours> {
        match &self.0 {
            Of::Cover(colours) => colours.as_ref(),
            Of::Year(_) => None,
        }
    }
}

/// The last 200 covers, newest last.
const KEPT: usize = 200;
thread_local!(static READ: RefCell<VecDeque<(String, ArtLook)>> = const { RefCell::new(VecDeque::new()) });

/// The colours of a cover read lately, by whatever id its page uses.
pub fn cached(id: &str) -> Option<ArtLook> {
    READ.with_borrow_mut(|read| {
        let entry = read.iter().position(|(k, _)| k == id).and_then(|i| read.remove(i))?;
        let look = entry.1;
        read.push_back(entry);
        Some(look)
    })
}

fn keep(id: String, look: ArtLook) {
    READ.with_borrow_mut(|read| {
        read.retain(|(k, _)| *k != id);
        read.push_back((id, look));
        if read.len() > KEPT {
            read.pop_front();
        }
    });
}

/// The size to ask for a cover in, to read it: what the rules were tuned at.
pub const READ_AT: u32 = 900;

/// From the cover's file, as the server sent it, at [`READ_AT`]. A failure isn't
/// remembered, so try again when the server's back.
pub async fn read_cover(id: &str, file: glib::Bytes) -> Result<ArtLook, glib::Error> {
    if let Some(look) = cached(id) {
        return Ok(look);
    }
    let format = Format::of(&file);
    let look = off_thread(move || look_of(&gdk::Texture::from_bytes(&file)?, format)).await?;
    keep(id.to_owned(), look);
    Ok(look)
}

/// From a picture that's already loaded. `format` is what it was loaded from.
pub async fn read_texture(id: &str, texture: gdk::Texture, format: Format) -> Result<ArtLook, glib::Error> {
    if let Some(look) = cached(id) {
        return Ok(look);
    }
    let look = off_thread(move || look_of(&texture, format)).await?;
    keep(id.to_owned(), look);
    Ok(look)
}

async fn off_thread(
    work: impl FnOnce() -> Result<ArtLook, glib::Error> + Send + 'static,
) -> Result<ArtLook, glib::Error> {
    gio::spawn_blocking(work)
        .await
        .unwrap_or_else(|_| Err(glib::Error::new(gio::IOErrorEnum::Failed, "reading a cover's colours panicked")))
}

/// The colours of a picture that's nobody's cover. Slow: not on the main thread.
pub fn look_at(texture: &gdk::Texture) -> Result<ArtLook, glib::Error> {
    look_of(texture, Format::Other)
}

pub(super) fn look_of(texture: &gdk::Texture, format: Format) -> Result<ArtLook, glib::Error> {
    let mut download = gdk::TextureDownloader::new(texture);
    download.set_format(gdk::MemoryFormat::R8g8b8a8);
    let (rgba, stride) = download.download_bytes();
    let (width, height) = (texture.width() as usize, texture.height() as usize);
    let packed: Vec<u8> = rgba.chunks(stride).take(height).flat_map(|row| &row[..width * 4]).copied().collect();
    let s = sample(&packed, width, height, format)
        .ok_or_else(|| glib::Error::new(gdk::TextureError::CorruptImage, "an empty picture"))?;
    Ok(ArtLook(Of::Cover(extract(&s.small, Some(&s.fine), SAMPLE_WIDTH))))
}
