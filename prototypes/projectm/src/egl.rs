//! Just enough EGL, by hand, and the glBindFramebuffer interposer.
use std::cell::Cell;
use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::OnceLock;
pub type P = *mut c_void;
#[link(name = "EGL")]
unsafe extern "C" {
    pub fn eglGetProcAddress(n: *const c_char) -> P;
    pub fn eglGetCurrentDisplay() -> P;
    pub fn eglGetCurrentContext() -> P;
    fn eglQueryAPI() -> u32;
    fn eglBindAPI(a: u32) -> u32;
    fn eglGetPlatformDisplay(p: u32, n: P, a: *const isize) -> P;
    fn eglInitialize(d: P, a: *mut i32, b: *mut i32) -> u32;
    fn eglChooseConfig(d: P, a: *const i32, c: *mut P, n: i32, m: *mut i32) -> u32;
    fn eglCreateContext(d: P, c: P, s: P, a: *const i32) -> P;
    fn eglDestroyContext(d: P, c: P) -> u32;
    fn eglCreatePbufferSurface(d: P, c: P, a: *const i32) -> P;
    fn eglDestroySurface(d: P, s: P) -> u32;
    fn eglMakeCurrent(d: P, a: P, b: P, c: P) -> u32;
    fn eglGetError() -> i32;
    fn eglQueryString(d: P, n: i32) -> *const c_char;
    fn eglCreateImage(d: P, c: P, target: u32, buf: P, a: *const isize) -> P;
    fn eglDestroyImage(d: P, i: P) -> u32;
}
pub const GL_API: u32 = 0x30A2; pub const ES_API: u32 = 0x30A0;
pub fn current_api() -> u32 { unsafe { eglQueryAPI() } }
pub fn proc(n: &str) -> P { let c = CString::new(n).unwrap(); unsafe { eglGetProcAddress(c.as_ptr()) } }
pub fn glow() -> glow::Context { unsafe { glow::Context::from_loader_function(|s| proc(s) as *const _) } }

/// A context of our own, with a pbuffer standing in for the "screen" libprojectM insists on drawing to.
pub struct Ctx { pub dpy: P, cfg: P, pub ctx: P, surf: P, pub size: (u32, u32) }
impl Ctx {
    /// `share`: a context of the same display whose textures we make; null for none.
    pub fn new(dpy: P, share: P, api: u32, low: bool, pbuffer: bool) -> Result<Self, String> { unsafe {
        eglBindAPI(api);
        let rt = if api == GL_API { 0x8 } else { 0x40 };
        let a = [0x3033, if pbuffer { 1 } else { 0 }, 0x3040, rt, 0x3024, 8, 0x3023, 8, 0x3022, 8, 0x3021, 8, 0x3025, 0, 0x3026, 0, 0x3038];
        let (mut cfg, mut n) = (std::ptr::null_mut(), 0);
        if eglChooseConfig(dpy, a.as_ptr(), &mut cfg, 1, &mut n) == 0 || n == 0 { return Err(format!("no config, 0x{:x}", eglGetError())) }
        let mut a = if api == GL_API { vec![0x3098, 3, 0x30FB, 3, 0x30FD, 1] } else { vec![0x3098, 3] };
        if std::env::var_os("PM_GLDEBUG").is_some() { a.extend([0x31B0, 1]); }
        if low { a.extend([0x3100, 0x3103]); } // EGL_IMG_context_priority: low
        a.push(0x3038);
        let ctx = eglCreateContext(dpy, cfg, share, a.as_ptr());
        if ctx.is_null() { return Err(format!("eglCreateContext 0x{:x}", eglGetError())) }
        let mut s = Self { dpy, cfg, ctx, surf: std::ptr::null_mut(), size: (0, 0) };
        if pbuffer { s.resize(16, 16)?; } else { s.current()?; }
        Ok(s)
    } }
    pub fn current(&self) -> Result<(), String> { unsafe { if eglMakeCurrent(self.dpy, self.surf, self.surf, self.ctx) == 0 { Err(format!("eglMakeCurrent 0x{:x}", eglGetError())) } else { Ok(()) } } }
    pub fn resize(&mut self, w: u32, h: u32) -> Result<(), String> { unsafe {
        if self.size == (w, h) { return Ok(()) }
        let new = eglCreatePbufferSurface(self.dpy, self.cfg, [0x3057, w as i32, 0x3056, h as i32, 0x3038].as_ptr());
        if new.is_null() { return Err(format!("pbuffer {w}x{h} 0x{:x}", eglGetError())) }
        let old = std::mem::replace(&mut self.surf, new); self.current()?;
        if !old.is_null() { eglDestroySurface(self.dpy, old); }
        self.size = (w, h); Ok(())
    } }
}
impl Drop for Ctx { fn drop(&mut self) { unsafe { let n = std::ptr::null_mut(); eglMakeCurrent(self.dpy, n, n, n); if !self.surf.is_null() { eglDestroySurface(self.dpy, self.surf); } eglDestroyContext(self.dpy, self.ctx); } } }

/// Headless display with no window system, for the sweep and for the all-separate dmabuf path.
pub fn surfaceless() -> P { unsafe {
    let d = eglGetPlatformDisplay(0x31DD, std::ptr::null_mut(), std::ptr::null());
    let (mut a, mut b) = (0, 0);
    assert!(eglInitialize(d, &mut a, &mut b) != 0, "eglInitialize 0x{:x}", eglGetError()); d
} }
pub fn string(d: P, n: i32) -> String { unsafe { let p = eglQueryString(d, n); if p.is_null() { "".into() } else { CStr::from_ptr(p).to_string_lossy().into_owned() } } }

pub struct Dmabuf { pub fourcc: u32, pub modifier: u64, pub planes: Vec<(i32, i32, i32)> }
/// EGL_MESA_image_dma_buf_export.
pub fn export(d: P, ctx: P, tex: u32) -> Result<Dmabuf, String> { unsafe {
    let img = eglCreateImage(d, ctx, 0x30B1, tex as usize as P, [0x3038].as_ptr());
    if img.is_null() { return Err(format!("eglCreateImage 0x{:x}", eglGetError())) }
    let q: unsafe extern "C" fn(P, P, *mut i32, *mut i32, *mut u64) -> u32 = std::mem::transmute(proc("eglExportDMABUFImageQueryMESA"));
    let e: unsafe extern "C" fn(P, P, *mut i32, *mut i32, *mut i32) -> u32 = std::mem::transmute(proc("eglExportDMABUFImageMESA"));
    let (mut f, mut n, mut m) = (0, 0, 0u64);
    if q(d, img, &mut f, &mut n, &mut m) == 0 { return Err("export query".into()) }
    let (mut fd, mut st, mut of) = ([-1; 4], [0; 4], [0; 4]);
    if e(d, img, fd.as_mut_ptr(), st.as_mut_ptr(), of.as_mut_ptr()) == 0 { return Err("export".into()) }
    eglDestroyImage(d, img);
    Ok(Dmabuf { fourcc: f as u32, modifier: m, planes: (0..n as usize).map(|i| (fd[i], st[i], of[i])).collect() })
} }

thread_local! { pub static TARGET: Cell<u32> = const { Cell::new(0) }; }
/// Found before libGL's by libprojectM (and only by what links GL directly; GTK goes through libepoxy).
/// Frame buffer 0 becomes whichever this thread chose; with none chosen nothing changes.
#[unsafe(no_mangle)]
pub extern "C" fn glBindFramebuffer(target: u32, fb: u32) {
    static REAL: OnceLock<usize> = OnceLock::new();
    let f = *REAL.get_or_init(|| proc("glBindFramebuffer") as usize);
    let f: extern "C" fn(u32, u32) = unsafe { std::mem::transmute(f) };
    f(target, if fb == 0 { TARGET.get() } else { fb })
}
