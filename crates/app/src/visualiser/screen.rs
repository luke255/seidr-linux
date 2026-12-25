//! The picture itself: starts the thread that draws, tells it when the screen refreshes, and puts its frames up.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gtk::{gdk, glib, prelude::*};
use seidr_engine::{Engine, vis::Ears};
use seidr_visualiser::{Frame, Logo, Picture, Renderer, Setup, Share, Told};

/// How often to look at which screen it's on.
const LOOK: i64 = 1_000_000;

/// GTK's OpenGL, and the thread that shares it: it must be there until the thread's over.
struct Drawing {
    renderer: Renderer,
    /// None: it couldn't be shared, so frames come as pixels.
    gl: Option<gdk::GLContext>,
}

pub struct Screen {
    pub widget: gtk::Picture,
    engine: Rc<Engine>,
    preview: Option<String>,
    drawing: RefCell<Option<Drawing>>,
    size: Cell<(u32, u32)>,
    looked: Cell<i64>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Screen {
    /// `wake` is called on the thread that draws when there's something to `take`.
    pub fn new(engine: &Rc<Engine>, preview: Option<String>, wake: impl Fn() + Send + Sync + 'static) -> Screen {
        let widget = gtk::Picture::builder().content_fit(gtk::ContentFit::Fill).hexpand(true).vexpand(true).build();
        widget.set_can_shrink(true);
        widget.set_accessible_role(gtk::AccessibleRole::Presentation);
        Screen {
            widget,
            engine: engine.clone(),
            preview,
            drawing: RefCell::default(),
            size: Cell::default(),
            looked: Cell::new(i64::MIN / 2),
            wake: Arc::new(wake),
        }
    }

    /// At each refresh of the screen, for as long as it's in sight.
    pub fn refreshed(&self, clock: &gdk::FrameClock) {
        let Some(surface) = self.widget.native().and_then(|n| n.surface()) else { return };
        let px = |v: i32| (f64::from(v) * surface.scale()).round() as u32;
        let size = (px(self.widget.width()), px(self.widget.height()));
        if size.0 == 0 || size.1 == 0 {
            return;
        }
        let now = clock.frame_time();
        let mut drawing = self.drawing.borrow_mut();
        let new = drawing.is_none();
        let Drawing { renderer, .. } = drawing.get_or_insert_with(|| self.start());
        if new || size != self.size.replace(size) {
            renderer.set_size(size.0, size.1);
        }
        if now - self.looked.get() > LOOK {
            self.looked.set(now);
            let monitor = surface.display().monitor_at_surface(&surface);
            renderer.set_screen(monitor.map_or(0.0, |m| m.refresh_rate() as f32 / 1000.0));
        }
        renderer.refreshed(now);
    }

    fn start(&self) -> Drawing {
        let gl = shared(&self.widget.display());
        let share = gl.as_ref().and_then(|gl| {
            gl.make_current();
            let share = Share::current();
            gdk::GLContext::clear_current();
            share
        });
        let mut ears = Ears::new(self.engine.sound.clone());
        let setup = Setup {
            share,
            vis: self.engine.vis.clone(),
            hear: Box::new(move |to| ears.hear(to)),
            preview: self.preview.clone(),
            wake: self.wake.clone(),
        };
        Drawing { renderer: Renderer::start(setup), gl: gl.filter(|_| share.is_some()) }
    }

    pub fn tell(&self, f: impl FnOnce(&Renderer)) {
        if let Some(drawing) = &*self.drawing.borrow() {
            f(&drawing.renderer);
        }
    }

    pub fn set_logo(&self, logo: Logo) {
        self.tell(|r| r.set_logo(logo));
    }

    /// Puts up the newest frame, and gives what there is to say.
    pub fn take(&self) -> Option<Told> {
        let drawing = self.drawing.borrow();
        let drawing = drawing.as_ref()?;
        if let Some(frame) = drawing.renderer.frame() {
            self.widget.set_paintable(Some(&texture(frame, drawing.gl.as_ref())));
        }
        Some(drawing.renderer.told())
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.widget.set_paintable(gdk::Paintable::NONE);
        if let Some(drawing) = self.drawing.take() {
            drawing.renderer.stop();
            LEAVING.with_borrow_mut(|leaving| leaving.push(drawing));
            glib::timeout_add_local(Duration::from_millis(100), || match leave() {
                true => glib::ControlFlow::Break,
                false => glib::ControlFlow::Continue,
            });
        }
    }
}

thread_local!(static LEAVING: RefCell<Vec<Drawing>> = const { RefCell::new(vec![]) });

/// Whether they've all gone.
fn leave() -> bool {
    LEAVING.with_borrow_mut(|leaving| {
        leaving.retain(|drawing| !drawing.renderer.is_over());
        leaving.is_empty()
    })
}

/// As the app closes: a thread still in the graphics driver as the program ends can crash it.
pub fn finish() {
    let until = Instant::now() + Duration::from_secs(1);
    while !leave() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// projectM wants desktop OpenGL, and drivers differ on whether that can share with the other kind.
fn shared(display: &gdk::Display) -> Option<gdk::GLContext> {
    for apis in [gdk::GLAPI::GL, gdk::GLAPI::GL | gdk::GLAPI::GLES] {
        let made = display.create_gl_context().and_then(|gl| {
            gl.set_allowed_apis(apis);
            gl.realize().map(|()| gl)
        });
        match made {
            Ok(gl) => return Some(gl),
            Err(e) => glib::g_message!("seidr", "no OpenGL to share with the visualiser: {e}"),
        }
    }
    None
}

#[allow(unsafe_code)] // GTK can't know that the texture is one.
fn texture(frame: Frame, gl: Option<&gdk::GLContext>) -> gdk::Texture {
    let (width, height) = (frame.width as i32, frame.height as i32);
    match frame.picture {
        Picture::Texture(id, lease) => {
            let texture = gdk::GLTextureBuilder::new()
                .set_context(gl)
                .set_id(id)
                .set_width(width)
                .set_height(height)
                .set_format(gdk::MemoryFormat::R8g8b8a8Premultiplied);
            // SAFETY: it's a finished texture of this size in a context that shares with `gl`, and nobody draws on it, or
            // deletes it, until the lease is dropped.
            unsafe { texture.build_with_release_func(move || drop(lease)) }
        }
        Picture::Pixels(pixels) => {
            let (format, line) = (gdk::MemoryFormat::R8g8b8a8Premultiplied, frame.width as usize * 4);
            gdk::MemoryTexture::new(width, height, format, &glib::Bytes::from_owned(pixels), line).upcast()
        }
    }
}
