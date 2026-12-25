//! A [`Stream`] as a GStreamer source. It pushes, as an HTTP source does: pulling would have every file's end asked for
//! before its beginning is played. Only Ogg (Opus, Vorbis) is pulled. Pushed to, `oggdemux` goes to the end by itself to
//! see how long it is, and keeps a packet from there: the song then has the end's timestamps, and seeks go nowhere.

use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, LazyLock, Mutex};

use gst::glib;
use gst_base::subclass::prelude::*;

use super::stream::{Read, Shape, Stream};
use crate::lock;

const PIECE: u32 = 32 * 1024;

#[derive(Default)]
pub struct Imp {
    stream: Mutex<Option<(Arc<Stream>, Shape)>>,
    pulled: AtomicBool,
    stop: AtomicBool,
}

impl Imp {
    fn stream(&self) -> Option<(Arc<Stream>, Shape)> {
        lock(&self.stream).clone()
    }
}

#[glib::object_subclass]
impl ObjectSubclass for Imp {
    const NAME: &'static str = "SeidrStreamSrc";
    type Type = StreamSrc;
    type ParentType = gst_base::BaseSrc;
}

impl ObjectImpl for Imp {}
impl GstObjectImpl for Imp {}

impl ElementImpl for Imp {
    fn metadata() -> Option<&'static gst::subclass::ElementMetadata> {
        static M: LazyLock<gst::subclass::ElementMetadata> = LazyLock::new(|| {
            gst::subclass::ElementMetadata::new("Seidr stream", "Source/Network", "A song from the server", "Seidr")
        });
        Some(&*M)
    }

    fn pad_templates() -> &'static [gst::PadTemplate] {
        static T: LazyLock<Vec<gst::PadTemplate>> = LazyLock::new(|| {
            let any = gst::Caps::new_any();
            gst::PadTemplate::new("src", gst::PadDirection::Src, gst::PadPresence::Always, &any).into_iter().collect()
        });
        T.as_ref()
    }
}

impl BaseSrcImpl for Imp {
    fn is_seekable(&self) -> bool {
        self.stream().is_some_and(|(_, shape)| shape == Shape::Anywhere)
    }

    fn size(&self) -> Option<u64> {
        self.stream()?.0.size()
    }

    fn do_seek(&self, _: &mut gst::Segment) -> bool {
        // `create` is told where.
        true
    }

    fn query(&self, query: &mut gst::QueryRef) -> bool {
        if let gst::QueryViewMut::Scheduling(q) = query.view_mut()
            && !self.pulled.load(SeqCst)
        {
            q.set(gst::SchedulingFlags::SEEKABLE, 1, -1, 0);
            q.add_scheduling_modes([gst::PadMode::Push]);
            return true;
        }
        BaseSrcImplExt::parent_query(self, query)
    }

    fn unlock(&self) -> Result<(), gst::ErrorMessage> {
        self.stop.store(true, SeqCst);
        if let Some((stream, _)) = self.stream() {
            stream.nudge();
        }
        Ok(())
    }

    fn unlock_stop(&self) -> Result<(), gst::ErrorMessage> {
        self.stop.store(false, SeqCst);
        Ok(())
    }

    fn create(
        &self,
        offset: u64,
        buffer: Option<&mut gst::BufferRef>,
        length: u32,
    ) -> Result<gst_base::subclass::base_src::CreateSuccess, gst::FlowError> {
        let Some((stream, _)) = self.stream() else { return Err(gst::FlowError::Error) };
        let mut got = vec![];
        loop {
            let at = offset + got.len() as u64;
            match stream.read(at, length as usize - got.len(), &self.stop) {
                Read::Data(bytes) if got.is_empty() => got = bytes,
                Read::Data(bytes) => got.extend(bytes),
                Read::End if got.is_empty() => return Err(gst::FlowError::Eos),
                Read::End => break,
                Read::Stopped => return Err(gst::FlowError::Flushing),
                Read::Failed(trouble) => {
                    gst::element_imp_error!(self, gst::ResourceError::Read, ["{}", trouble.what]);
                    return Err(gst::FlowError::Error);
                }
            }
            // Whoever pulls takes less than it asked for as the end. Pushing, whatever there is goes on at once.
            if !self.pulled.load(SeqCst) || got.len() >= length as usize {
                break;
            }
        }
        // One that's given has room for what was asked, and is to be filled.
        if let Some(b) = buffer {
            b.copy_from_slice(0, &got).map_err(|_| gst::FlowError::Error)?;
            b.set_size(got.len());
            return Ok(gst_base::subclass::base_src::CreateSuccess::FilledBuffer);
        }
        let end = offset + got.len() as u64;
        let mut buffer = gst::Buffer::from_mut_slice(got);
        if let Some(b) = buffer.get_mut() {
            b.set_offset(offset);
            b.set_offset_end(end);
        }
        Ok(gst_base::subclass::base_src::CreateSuccess::NewBuffer(buffer))
    }
}

glib::wrapper! {
    pub struct StreamSrc(ObjectSubclass<Imp>) @extends gst_base::BaseSrc, gst::Element, gst::Object;
}

impl StreamSrc {
    /// Waits for the beginning of it, to see what it is.
    pub fn new(stream: Arc<Stream>, shape: Shape) -> StreamSrc {
        let src: StreamSrc = glib::Object::new();
        let first = stream.read(0, 4, &AtomicBool::new(false));
        let ogg = matches!(first, Read::Data(b) if b == b"OggS");
        src.imp().pulled.store(ogg && shape == Shape::Anywhere && stream.size().is_some(), SeqCst);
        *lock(&src.imp().stream) = Some((stream, shape));
        src.set_format(gst::Format::Bytes);
        src.set_blocksize(PIECE);
        src
    }
}

use gst_base::prelude::BaseSrcExt;
