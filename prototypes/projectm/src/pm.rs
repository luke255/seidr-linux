//! libprojectM-4's C API: what milkdrop_jni.cpp uses, no more.
use std::ffi::{CStr, CString, c_char, c_void};
use std::cell::UnsafeCell;

#[repr(C)] pub struct Opaque { _p: [u8; 0] }
type H = *mut Opaque;
unsafe extern "C" {
    fn projectm_create() -> H;
    fn projectm_destroy(h: H);
    fn projectm_get_version_string() -> *mut c_char;
    fn projectm_free_string(s: *const c_char);
    fn projectm_set_texture_search_paths(h: H, p: *const *const c_char, n: usize);
    fn projectm_set_window_size(h: H, w: usize, hh: usize);
    fn projectm_set_fps(h: H, fps: i32);
    fn projectm_set_aspect_correction(h: H, on: bool);
    fn projectm_set_preset_duration(h: H, s: f64);
    fn projectm_set_soft_cut_duration(h: H, s: f64);
    fn projectm_set_hard_cut_duration(h: H, s: f64);
    fn projectm_set_hard_cut_enabled(h: H, on: bool);
    fn projectm_set_hard_cut_sensitivity(h: H, s: f32);
    fn projectm_set_mesh_size(h: H, w: usize, hh: usize);
    fn projectm_load_preset_data(h: H, data: *const c_char, smooth: bool);
    fn projectm_pcm_add_float(h: H, s: *const f32, n: u32, ch: i32);
    fn projectm_opengl_render_frame(h: H);
    fn projectm_set_preset_switch_requested_event_callback(h: H, f: Option<unsafe extern "C" fn(bool, *mut c_void)>, u: *mut c_void);
    fn projectm_set_preset_switch_failed_event_callback(h: H, f: Option<unsafe extern "C" fn(*const c_char, *const c_char, *mut c_void)>, u: *mut c_void);
}

#[derive(Default, Clone, Debug)]
pub struct Events { pub switch: bool, pub hard: bool, pub failed: Option<String> }

/// Not Send: made, used and dropped on the thread whose GL context is current.
pub struct ProjectM { h: H, ev: Box<UnsafeCell<Events>> }

unsafe extern "C" fn requested(hard: bool, u: *mut c_void) { unsafe { let e = &mut *(u as *mut Events); e.switch = true; e.hard |= hard; } }
unsafe extern "C" fn failed(_f: *const c_char, m: *const c_char, u: *mut c_void) {
    unsafe { let s = if m.is_null() { String::new() } else { CStr::from_ptr(m).to_string_lossy().into_owned() }; (*(u as *mut Events)).failed = Some(s); }
}

impl ProjectM {
    pub fn new(textures: &str) -> Option<Self> {
        unsafe {
            let h = projectm_create();
            if h.is_null() { return None }
            let ev = Box::new(UnsafeCell::new(Events::default()));
            let c = CString::new(textures).unwrap();
            projectm_set_texture_search_paths(h, [c.as_ptr()].as_ptr(), 1);
            projectm_set_fps(h, 60);
            projectm_set_aspect_correction(h, true);
            projectm_set_preset_switch_requested_event_callback(h, Some(requested), ev.get() as _);
            projectm_set_preset_switch_failed_event_callback(h, Some(failed), ev.get() as _);
            Some(Self { h, ev })
        }
    }
    pub fn version() -> String { unsafe { let p = projectm_get_version_string(); let s = CStr::from_ptr(p).to_string_lossy().into_owned(); projectm_free_string(p); s } }
    pub fn size(&self, w: u32, h: u32) { unsafe { projectm_set_window_size(self.h, w as _, h as _) } }
    pub fn mesh(&self, w: u32, h: u32) { unsafe { projectm_set_mesh_size(self.h, w as _, h as _) } }
    pub fn timing(&self, preset_s: f64, blend_s: f64, hard_cuts: bool) { unsafe {
        projectm_set_preset_duration(self.h, preset_s); projectm_set_soft_cut_duration(self.h, blend_s); projectm_set_hard_cut_enabled(self.h, hard_cuts);
    } }
    pub fn hard_cut(&self, after_s: f64, sens: f32) { unsafe { projectm_set_hard_cut_duration(self.h, after_s); projectm_set_hard_cut_sensitivity(self.h, sens) } }
    /// Presets aren't all UTF-8, so bytes. A NUL would end it early.
    pub fn load(&self, data: &[u8], smooth: bool) { let d: Vec<u8> = data.iter().copied().filter(|b| *b != 0).collect(); let c = CString::new(d).unwrap(); unsafe { projectm_load_preset_data(self.h, c.as_ptr(), smooth) } }
    pub fn pcm(&self, stereo: &[f32]) { unsafe { projectm_pcm_add_float(self.h, stereo.as_ptr(), (stereo.len() / 2) as u32, 2) } }
    pub fn render(&self) { unsafe { projectm_opengl_render_frame(self.h) } }
    pub fn events(&self) -> Events { unsafe { std::mem::take(&mut *self.ev.get()) } }
}
impl Drop for ProjectM { fn drop(&mut self) { unsafe { projectm_destroy(self.h) } } }

/// Made-up music: a beat at 120 bpm, a bass note and some treble.
pub struct Synth { t: u64 }
impl Synth {
    pub fn new() -> Self { Self { t: 0 } }
    pub fn fill(&mut self, frames: usize) -> Vec<f32> {
        let mut v = Vec::with_capacity(frames * 2);
        for _ in 0..frames {
            let s = self.t as f32 / 44100.0; self.t += 1;
            let b = (s * 2.0).fract();
            let kick = (-b * 9.0).exp() * (s * 55.0 * 6.2832).sin();
            let hat = (-(s * 8.0).fract() * 20.0).exp() * ((self.t.wrapping_mul(1103515245) >> 8 & 0xffff) as f32 / 32768.0 - 1.0) * 0.25;
            let tone = 0.2 * (s * 440.0 * 6.2832).sin() + 0.15 * (s * 1320.0 * 6.2832).sin() * (s * 0.7).sin();
            v.push(kick * 0.7 + hat + tone); v.push(kick * 0.7 - hat + tone * 0.6);
        }
        v
    }
}
