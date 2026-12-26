//! libprojectM 4's C API: as much of it as is used.
#![allow(unsafe_code)] // projectM is a C++ library with a C face.

use std::cell::Cell;
use std::ffi::{CStr, CString, c_char, c_void};
use std::path::Path;

#[repr(C)]
struct Opaque {
    _private: [u8; 0],
}

type Handle = *mut Opaque;
type OnRequest = unsafe extern "C" fn(bool, *mut c_void);
type OnFailure = unsafe extern "C" fn(*const c_char, *const c_char, *mut c_void);

unsafe extern "C" {
    fn projectm_create() -> Handle;
    fn projectm_destroy(it: Handle);
    fn projectm_get_version_string() -> *mut c_char;
    fn projectm_free_string(text: *const c_char);
    fn projectm_set_texture_search_paths(it: Handle, paths: *const *const c_char, count: usize);
    fn projectm_set_window_size(it: Handle, width: usize, height: usize);
    fn projectm_set_fps(it: Handle, fps: i32);
    fn projectm_set_aspect_correction(it: Handle, on: bool);
    fn projectm_set_preset_duration(it: Handle, seconds: f64);
    fn projectm_set_soft_cut_duration(it: Handle, seconds: f64);
    fn projectm_set_hard_cut_enabled(it: Handle, on: bool);
    fn projectm_set_mesh_size(it: Handle, width: usize, height: usize);
    fn projectm_load_preset_data(it: Handle, data: *const c_char, smooth: bool);
    fn projectm_pcm_add_float(it: Handle, samples: *const f32, frames: u32, channels: i32);
    fn projectm_opengl_render_frame(it: Handle);
    fn projectm_set_preset_switch_requested_event_callback(it: Handle, f: Option<OnRequest>, to: *mut c_void);
    fn projectm_set_preset_switch_failed_event_callback(it: Handle, f: Option<OnFailure>, to: *mut c_void);
}

/// Which it is: "4.1.8".
pub fn version() -> String {
    // SAFETY: it gives a C string that's ours until it's freed, once.
    unsafe {
        let text = projectm_get_version_string();
        if text.is_null() {
            return String::new();
        }
        let version = CStr::from_ptr(text).to_string_lossy().into_owned();
        projectm_free_string(text);
        version
    }
}

#[derive(Default)]
struct Events {
    /// It's time for another, and whether to cut to it: a big beat.
    wanted: Cell<Option<bool>>,
    failed: Cell<Option<String>>,
}

unsafe extern "C" fn requested(cut: bool, to: *mut c_void) {
    // SAFETY: `to` is the box that the handle's owner keeps for as long as the handle.
    unsafe { &*to.cast::<Events>() }.wanted.set(Some(cut));
}

unsafe extern "C" fn failed(_file: *const c_char, why: *const c_char, to: *mut c_void) {
    // SAFETY: as above, and `why` is a C string or null.
    unsafe {
        let why = if why.is_null() { String::new() } else { CStr::from_ptr(why).to_string_lossy().into_owned() };
        (*to.cast::<Events>()).failed.set(Some(why));
    }
}

/// It reads a preset's numbers as this thread's language writes them, and GTK sets the user's for the whole app: with a
/// decimal comma "0.96" would be 0, and the picture black. So its thread has C's, for as long as it lives.
fn plain_numbers() {
    // SAFETY: a new locale, never freed, as the thread goes by it to its end. If there's no memory for one, all stays.
    unsafe {
        let plain = libc::newlocale(libc::LC_NUMERIC_MASK, c"C".as_ptr(), std::ptr::null_mut());
        if !plain.is_null() {
            libc::uselocale(plain);
        }
    }
}

/// Made, used and dropped on one thread, while its OpenGL context is current: the pointer keeps it from being sent.
pub struct ProjectM {
    it: Handle,
    events: Box<Events>,
}

// SAFETY for all below: `it` is live until it's dropped, on the thread whose context is current.
impl ProjectM {
    pub fn new(textures: &Path) -> Option<ProjectM> {
        let textures = CString::new(textures.as_os_str().as_encoded_bytes()).ok()?;
        let events = Box::<Events>::default();
        let to = std::ptr::from_ref(&*events).cast_mut().cast();
        plain_numbers();
        // SAFETY: the path's copied, and `events` lives as long as the handle and doesn't move.
        unsafe {
            let it = projectm_create();
            if it.is_null() {
                return None;
            }
            projectm_set_texture_search_paths(it, [textures.as_ptr()].as_ptr(), 1);
            projectm_set_fps(it, 60);
            projectm_set_aspect_correction(it, true);
            projectm_set_preset_switch_requested_event_callback(it, Some(requested), to);
            projectm_set_preset_switch_failed_event_callback(it, Some(failed), to);
            Some(ProjectM { it, events })
        }
    }

    pub fn set_size(&self, width: u32, height: u32) {
        // SAFETY: see above.
        unsafe { projectm_set_window_size(self.it, width as usize, height as usize) }
    }

    pub fn set_mesh(&self, width: u32, height: u32) {
        // SAFETY: see above.
        unsafe { projectm_set_mesh_size(self.it, width as usize, height as usize) }
    }

    /// It asks for another after `each` seconds, or with `cuts` on a big beat from 20 s in, and blends over `blend`.
    pub fn set_timing(&self, each: f64, blend: f64, cuts: bool) {
        // SAFETY: see above.
        unsafe {
            projectm_set_preset_duration(self.it, each);
            projectm_set_hard_cut_enabled(self.it, cuts);
            projectm_set_soft_cut_duration(self.it, blend);
        }
    }

    /// Whether it could. Not every preset's UTF-8, so it's bytes.
    pub fn load(&self, preset: &[u8], blend: bool) -> Result<(), String> {
        // A NUL would end it early.
        let text: Vec<u8> = preset.iter().copied().filter(|b| *b != 0).collect();
        let text = CString::new(text).map_err(|e| e.to_string())?;
        self.events.failed.take();
        // SAFETY: see above. The text's copied.
        unsafe { projectm_load_preset_data(self.it, text.as_ptr(), blend) };
        self.events.wanted.take();
        self.events.failed.take().map_or(Ok(()), Err)
    }

    /// What was heard, in stereo.
    pub fn hear(&self, samples: &[f32]) {
        // SAFETY: see above. The samples are copied, and there are two for each frame.
        unsafe { projectm_pcm_add_float(self.it, samples.as_ptr(), (samples.len() / 2) as u32, 2) }
    }

    /// Draws to the context's own surface. Whether it's time for another, and if so, whether to cut to it.
    pub fn draw(&self) -> Option<bool> {
        // SAFETY: see above.
        unsafe { projectm_opengl_render_frame(self.it) };
        // One that fails as it's first drawn is done with too.
        let failed = self.events.failed.take().map(|why| log::info!("the preset failed: {why}"));
        self.events.wanted.take().or(failed.map(|()| false))
    }
}

impl Drop for ProjectM {
    fn drop(&mut self) {
        // SAFETY: see above, and nobody has it after this.
        unsafe { projectm_destroy(self.it) }
    }
}
