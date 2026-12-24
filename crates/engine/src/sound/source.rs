//! A [`Stream`] as a GStreamer source. It pushes, as an HTTP source does: pulling would have every file's end asked for
//! before its beginning is played.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, LazyLock, Mutex};

use gst::glib;
use gst_base::subclass::prelude::*;

use super::stream::{Read, Shape, Stream};
use crate::lock;

const PIECE: usize = 32 * 1024;

#[derive(Default)]
pub struct Imp {
    stream: Mutex<Option<(Arc<Stream>, Shape)>>,
    at: AtomicU64,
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
    type ParentType = gst_base::PushSrc;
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

    fn do_seek(&self, segment: &mut gst::Segment) -> bool {
        let Some(bytes) = segment.downcast_ref::<gst::format::Bytes>() else { return false };
        self.at.store(bytes.start().map_or(0, |b| *b), SeqCst);
        true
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
}

impl PushSrcImpl for Imp {
    fn create(
        &self,
        _buffer: Option<&mut gst::BufferRef>,
    ) -> Result<gst_base::subclass::base_src::CreateSuccess, gst::FlowError> {
        let Some((stream, _)) = self.stream() else { return Err(gst::FlowError::Error) };
        let at = self.at.load(SeqCst);
        match stream.read(at, PIECE, &self.stop) {
            Read::Data(bytes) => {
                let end = at + bytes.len() as u64;
                self.at.store(end, SeqCst);
                let mut buffer = gst::Buffer::from_mut_slice(bytes);
                if let Some(b) = buffer.get_mut() {
                    b.set_offset(at);
                    b.set_offset_end(end);
                }
                Ok(gst_base::subclass::base_src::CreateSuccess::NewBuffer(buffer))
            }
            Read::End => Err(gst::FlowError::Eos),
            Read::Stopped => Err(gst::FlowError::Flushing),
            Read::Failed(trouble) => {
                gst::element_imp_error!(self, gst::ResourceError::Read, ["{}", trouble.what]);
                Err(gst::FlowError::Error)
            }
        }
    }
}

glib::wrapper! {
    pub struct StreamSrc(ObjectSubclass<Imp>) @extends gst_base::PushSrc, gst_base::BaseSrc, gst::Element, gst::Object;
}

impl StreamSrc {
    pub fn new(stream: Arc<Stream>, shape: Shape) -> StreamSrc {
        let src: StreamSrc = glib::Object::new();
        *lock(&src.imp().stream) = Some((stream, shape));
        src.set_format(gst::Format::Bytes);
        src
    }
}

use gst_base::prelude::BaseSrcExt;
