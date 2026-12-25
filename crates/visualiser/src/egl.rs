//! Just enough EGL: an OpenGL context of our own, sharing textures with GTK's, and a buffer in memory to stand in for the
//! window that projectM insists on drawing to.
#![allow(unsafe_code)] // EGL is a C library.

use std::ffi::{CString, c_char, c_void};
use std::ptr::{null, null_mut};

type Ptr = *mut c_void;

#[link(name = "EGL")]
unsafe extern "C" {
    fn eglGetProcAddress(name: *const c_char) -> Ptr;
    fn eglGetCurrentDisplay() -> Ptr;
    fn eglGetCurrentContext() -> Ptr;
    fn eglBindAPI(api: u32) -> u32;
    fn eglGetPlatformDisplay(platform: u32, native: Ptr, attribs: *const isize) -> Ptr;
    fn eglInitialize(display: Ptr, major: *mut i32, minor: *mut i32) -> u32;
    fn eglChooseConfig(display: Ptr, attribs: *const i32, configs: *mut Ptr, size: i32, found: *mut i32) -> u32;
    fn eglCreateContext(display: Ptr, config: Ptr, share: Ptr, attribs: *const i32) -> Ptr;
    fn eglDestroyContext(display: Ptr, context: Ptr) -> u32;
    fn eglCreatePbufferSurface(display: Ptr, config: Ptr, attribs: *const i32) -> Ptr;
    fn eglDestroySurface(display: Ptr, surface: Ptr) -> u32;
    fn eglMakeCurrent(display: Ptr, draw: Ptr, read: Ptr, context: Ptr) -> u32;
    fn eglReleaseThread() -> u32;
    fn eglGetError() -> i32;
}

const NONE: i32 = 0x3038;
const OPENGL_API: u32 = 0x30A2;
const SURFACELESS: u32 = 0x31DD;
const CONFIG: [i32; 17] = [
    0x3033, 0x1, // a pbuffer
    0x3040, 0x8, // OpenGL
    0x3024, 8, 0x3023, 8, 0x3022, 8, 0x3021, 8, // red, green, blue, alpha
    0x3025, 0, 0x3026, 0, // no depth, no stencil
    NONE,
];
/// OpenGL 3.3 core: the least projectM needs.
const CONTEXT: [i32; 7] = [0x3098, 3, 0x30FB, 3, 0x30FD, 1, NONE];

/// Somebody else's display and context, to share textures with. They must outlive what's made with them, which
/// `Renderer::is_over` tells.
#[derive(Clone, Copy)]
pub struct Share {
    display: usize,
    context: usize,
}

impl Share {
    /// Whichever is current on this thread, if it's EGL's.
    pub fn current() -> Option<Share> {
        // SAFETY: both only read what's current, and may be asked at any time.
        let (display, context) = unsafe { (eglGetCurrentDisplay(), eglGetCurrentContext()) };
        (!display.is_null() && !context.is_null())
            .then_some(Share { display: display as usize, context: context as usize })
    }
}

/// Current on the thread that made it, for as long as it's kept.
pub struct Context {
    display: Ptr,
    config: Ptr,
    context: Ptr,
    surface: Ptr,
    size: (u32, u32),
}

fn failed(what: &str) -> String {
    // SAFETY: it only reads this thread's last error.
    format!("{what}: EGL 0x{:x}", unsafe { eglGetError() })
}

impl Context {
    pub fn new(share: Option<Share>) -> Result<Context, String> {
        // SAFETY: every list ends with NONE, and every pointer handed over is to something here. A shared display and
        // context are whoever's asking's to keep alive.
        unsafe {
            let (display, shared) = match share {
                Some(Share { display, context }) => (display as Ptr, context as Ptr),
                None => {
                    let display = eglGetPlatformDisplay(SURFACELESS, null_mut(), null());
                    if display.is_null() || eglInitialize(display, null_mut(), null_mut()) == 0 {
                        return Err(failed("no display"));
                    }
                    (display, null_mut())
                }
            };
            if eglBindAPI(OPENGL_API) == 0 {
                return Err(failed("no desktop OpenGL"));
            }
            let (mut config, mut found) = (null_mut(), 0);
            if eglChooseConfig(display, CONFIG.as_ptr(), &mut config, 1, &mut found) == 0 || found == 0 {
                return Err(failed("no config"));
            }
            let context = eglCreateContext(display, config, shared, CONTEXT.as_ptr());
            if context.is_null() {
                return Err(failed("no context"));
            }
            let mut all = Context { display, config, context, surface: null_mut(), size: (0, 0) };
            all.resize(16, 16)?;
            Ok(all)
        }
    }

    /// OpenGL's functions, for this thread.
    pub fn gl(&self) -> glow::Context {
        let find = |name: &str| {
            let Ok(name) = CString::new(name) else { return null() };
            // SAFETY: the name's a C string, and an unknown one gives null.
            unsafe { eglGetProcAddress(name.as_ptr()).cast_const() }
        };
        // SAFETY: a context is current here, and these are its functions.
        unsafe { glow::Context::from_loader_function(find) }
    }

    /// What's drawn to is this big from now on, and blank.
    pub fn resize(&mut self, width: u32, height: u32) -> Result<(), String> {
        if self.size == (width, height) {
            return Ok(());
        }
        let size = [0x3057, width as i32, 0x3056, height as i32, NONE];
        // SAFETY: the display, config and context are this one's own. The old surface goes once the new one's current.
        unsafe {
            let new = eglCreatePbufferSurface(self.display, self.config, size.as_ptr());
            if new.is_null() {
                return Err(failed("no buffer"));
            }
            if eglMakeCurrent(self.display, new, new, self.context) == 0 {
                let why = failed("not current");
                eglDestroySurface(self.display, new);
                return Err(why);
            }
            let old = std::mem::replace(&mut self.surface, new);
            if !old.is_null() {
                eglDestroySurface(self.display, old);
            }
        }
        self.size = (width, height);
        Ok(())
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        // SAFETY: they're this one's own, and nothing else on this thread is current. The display is GTK's, or shared by the
        // whole program, so it stays.
        unsafe {
            eglMakeCurrent(self.display, null_mut(), null_mut(), null_mut());
            if !self.surface.is_null() {
                eglDestroySurface(self.display, self.surface);
            }
            eglDestroyContext(self.display, self.context);
            eglReleaseThread();
        }
    }
}
