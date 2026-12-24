//! The render thread: its own EGL context, projectM, deadlines, and finished frames handed to GTK.
use crate::{egl, pm};
use glow::HasContext;
use gtk::gdk;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant};

pub enum Cmd { Load(Vec<u8>, bool), Size(u32, u32), Scale(f32), Mesh(u32), Timing(f64, f64, bool), HardCut(f64, f32), Fps(f64), Auto(Vec<String>), Stop }
#[derive(Clone)]
pub struct Opt { pub share: usize, pub dpy: usize, pub api: u32, pub dmabuf: bool, pub interpose: bool, pub pass_sync: bool, pub low: bool, pub vsync: bool, pub keep_alpha: bool, pub textures: String }
/// A finished frame. `sync` only when not waited for.
pub struct Frame { pub kind: Kind, pub w: u32, pub h: u32, pub lease: Lease, pub t: Instant }
pub enum Kind { Gl { id: u32, sync: usize }, Dma(egl::Dmabuf) }
/// Given back when GTK drops the texture (or the frame was never shown).
pub struct Lease { i: usize, back: mpsc::Sender<usize> }
impl Drop for Lease { fn drop(&mut self) { let _ = self.back.send(self.i); } }
#[derive(Default)]
struct Bell { cmds: VecDeque<Cmd>, vsync: i64, seq: u64 }
#[derive(Default)]
pub struct Stats { pub cost_ms: Vec<f64>, pub start: Vec<Instant>, pub load_ms: Vec<f64>, pub events: Vec<String>, pub starved: u32 }
#[derive(Clone)]
pub struct Handle { bell: Arc<(Mutex<Bell>, Condvar)>, pub latest: Arc<Mutex<Option<Frame>>>, pub stats: Arc<Mutex<Stats>> }
impl Handle {
    pub fn send(&self, c: Cmd) { self.bell.0.lock().unwrap().cmds.push_back(c); self.bell.1.notify_one(); }
    pub fn vsync(&self, us: i64) { let mut b = self.bell.0.lock().unwrap(); b.vsync = us; b.seq += 1; self.bell.1.notify_one(); }
}
struct Tex { id: u32, fbo: u32, size: (u32, u32), free: bool }

pub fn spawn(o: Opt, ready: impl Fn() + Send + 'static) -> (Handle, std::thread::JoinHandle<()>) {
    let h = Handle { bell: Default::default(), latest: Default::default(), stats: Default::default() };
    let hh = h.clone();
    (h, std::thread::Builder::new().name("visualiser".into()).spawn(move || run(o, hh, ready)).unwrap())
}
fn nz(i: u32) -> Option<std::num::NonZeroU32> { std::num::NonZeroU32::new(i) }
unsafe fn make_tex(gl: &glow::Context, w: u32, h: u32) -> Tex { unsafe {
    let id = gl.create_texture().unwrap(); gl.bind_texture(glow::TEXTURE_2D, Some(id));
    gl.tex_storage_2d(glow::TEXTURE_2D, 1, glow::RGBA8, w as i32, h as i32);
    let f = gl.create_framebuffer().unwrap(); gl.bind_framebuffer(glow::FRAMEBUFFER, Some(f));
    gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(id), 0);
    assert_eq!(gl.check_framebuffer_status(glow::FRAMEBUFFER), glow::FRAMEBUFFER_COMPLETE);
    gl.bind_texture(glow::TEXTURE_2D, None);
    Tex { id: id.0.get(), fbo: f.0.get(), size: (w, h), free: true }
} }
unsafe fn drop_tex(gl: &glow::Context, t: &Tex) { unsafe { gl.delete_framebuffer(glow::NativeFramebuffer(nz(t.fbo).unwrap())); gl.delete_texture(glow::NativeTexture(nz(t.id).unwrap())); } }

fn run(o: Opt, h: Handle, ready: impl Fn()) {
    let dpy = if o.dmabuf { egl::surfaceless() } else { o.dpy as egl::P };
    let share = if o.dmabuf { 0 } else { o.share } as egl::P;
    let mut c = egl::Ctx::new(dpy, share, o.api, o.low, !o.interpose).expect("context");
    let gl = egl::glow();
    unsafe { println!("render thread: {} | {}", gl.get_parameter_string(glow::RENDERER), gl.get_parameter_string(glow::VERSION)); }
    let (mut win, mut scale, mut size) = ((640u32, 360u32), 1f32, (0u32, 0u32));
    let mut screen: Option<Tex> = None; // stands in for frame buffer 0 when interposing
    let mut fit = |c: &mut egl::Ctx, win: (u32, u32), scale: f32, size: &mut (u32, u32)| {
        let s = (((win.0 as f32 * scale) as u32).max(16), ((win.1 as f32 * scale) as u32).max(16));
        if s == *size { return }
        if o.interpose { unsafe { if let Some(t) = screen.take() { drop_tex(&gl, &t); } let t = make_tex(&gl, s.0, s.1); egl::TARGET.set(t.fbo); screen = Some(t); } }
        else { c.resize(s.0, s.1).expect("resize") }
        *size = s;
    };
    fit(&mut c, win, scale, &mut size);
    let p = pm::ProjectM::new(&o.textures).expect("projectM");
    p.size(size.0, size.1); p.mesh(64, 48); p.timing(1e6, 3.0, false);
    let (back, returned) = mpsc::channel::<usize>();
    let mut pool: Vec<Tex> = vec![];
    let mut syn = pm::Synth::new();
    let mut auto: VecDeque<String> = VecDeque::new();
    let (mut step, mut next) = (Duration::from_nanos(16_666_667), Instant::now());
    let (mut next_us, mut seen) = (0i64, 0u64);
    let mut last_pcm = Instant::now();
    let (brake, mut over) = (std::env::var_os("PM_BRAKE").is_some(), 0);
    'l: loop {
        // Wait for the deadline (or the first vsync at it), then take what was asked meanwhile.
        let mut cmds = VecDeque::new();
        {
            let (m, cv) = &*h.bell; let mut b = m.lock().unwrap();
            loop {
                if b.cmds.iter().any(|c| matches!(c, Cmd::Stop)) { break }
                if o.vsync {
                    let us = step.as_micros() as i64;
                    if b.seq != seen { seen = b.seq;
                        // Android's rule: 1.7 ms of grace, and never catch up after a stall.
                        if b.vsync >= next_us - 1700 { next_us = if b.vsync - next_us > us { b.vsync + us } else { next_us + us }; break }
                    }
                    b = cv.wait(b).unwrap();
                } else {
                    let now = Instant::now();
                    if now >= next { next = if now - next > step { now + step } else { next + step }; break }
                    b = cv.wait_timeout(b, next - now).unwrap().0;
                }
            }
            std::mem::swap(&mut cmds, &mut b.cmds);
        }
        let start = Instant::now();
        for x in cmds { match x {
            Cmd::Load(d, smooth) => { let t = Instant::now(); p.load(&d, smooth); h.stats.lock().unwrap().load_ms.push(t.elapsed().as_secs_f64() * 1e3); }
            Cmd::Size(w, hh) => win = (w, hh),
            Cmd::Scale(s) => scale = s,
            Cmd::Mesh(m) => p.mesh(m, m * 3 / 4),
            Cmd::Timing(a, b, c) => p.timing(a, b, c),
            Cmd::HardCut(a, s) => p.hard_cut(a, s),
            Cmd::Fps(f) => step = Duration::from_secs_f64(1.0 / f),
            Cmd::Auto(l) => auto = l.into(),
            Cmd::Stop => break 'l,
        } }
        let old = size; fit(&mut c, win, scale, &mut size);
        if size != old { p.size(size.0, size.1); }
        let n = ((start - last_pcm).as_secs_f64().min(0.09) * 44100.0) as usize; last_pcm = start;
        p.pcm(&syn.fill(n));
        p.render();
        let ev = p.events();
        if ev.switch || ev.failed.is_some() {
            h.stats.lock().unwrap().events.push(format!("{ev:?}"));
            if let Some(f) = auto.pop_front() { let d = std::fs::read(&f).unwrap(); p.load(&d, !ev.hard); auto.push_back(f); }
        }
        // Copy out, turned the right way up (GDK's textures start at the top), and opaque.
        while let Ok(i) = returned.try_recv() { pool[i].free = true; }
        let slot = pool.iter().position(|t| t.free && t.size == size)
            .or_else(|| { let i = pool.iter().position(|t| t.free)?; unsafe { drop_tex(&gl, &pool[i]); pool[i] = make_tex(&gl, size.0, size.1); } Some(i) })
            .or_else(|| (pool.len() < 6).then(|| { pool.push(unsafe { make_tex(&gl, size.0, size.1) }); pool.len() - 1 }));
        let Some(i) = slot else { h.stats.lock().unwrap().starved += 1; continue };
        unsafe {
            let (w, hh) = (size.0 as i32, size.1 as i32);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, nz(egl::TARGET.get()).map(glow::NativeFramebuffer));
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, nz(pool[i].fbo).map(glow::NativeFramebuffer));
            gl.disable(glow::SCISSOR_TEST);
            gl.blit_framebuffer(0, 0, w, hh, 0, hh, w, 0, glow::COLOR_BUFFER_BIT, glow::NEAREST);
            if !o.keep_alpha { gl.color_mask(false, false, false, true); gl.clear_color(0., 0., 0., 1.); gl.clear(glow::COLOR_BUFFER_BIT); gl.color_mask(true, true, true, true); }
            let f = gl.fence_sync(glow::SYNC_GPU_COMMANDS_COMPLETE, 0).unwrap();
            let mut sync = 0;
            if o.pass_sync { gl.flush(); sync = f.0 as usize; } else { gl.client_wait_sync(f, glow::SYNC_FLUSH_COMMANDS_BIT, 2_000_000_000); gl.delete_sync(f); }
            let e = gl.get_error(); if e != 0 { h.stats.lock().unwrap().events.push(format!("GL 0x{e:x}")); }
            let kind = if o.dmabuf { Kind::Dma(egl::export(c.dpy, c.ctx, pool[i].id).expect("export")) } else { Kind::Gl { id: pool[i].id, sync } };
            pool[i].free = false;
            *h.latest.lock().unwrap() = Some(Frame { kind, w: size.0, h: size.1, lease: Lease { i, back: back.clone() }, t: start });
        }
        // The brake: two frames running over budget halve the size at once.
        if brake { if start.elapsed() > Duration::from_millis(25) { over += 1 } else { over = 0 } if over >= 2 && scale > 0.2 { scale *= 0.5; over = 0; h.stats.lock().unwrap().events.push(format!("brake to {scale}")); } }
        { let mut s = h.stats.lock().unwrap(); s.cost_ms.push(start.elapsed().as_secs_f64() * 1e3); s.start.push(start); }
        ready();
    }
    drop(p);
    // Textures GTK still holds must outlive us: wait for them a while, then go with the context.
    h.latest.lock().unwrap().take();
    let end = Instant::now() + Duration::from_millis(500);
    while pool.iter().any(|t| !t.free) && Instant::now() < end { if let Ok(i) = returned.recv_timeout(Duration::from_millis(50)) { pool[i].free = true; } }
    println!("stopped; textures still out: {}", pool.iter().filter(|t| !t.free).count());
}

/// On the main thread.
pub fn texture(f: Frame, ctx: &gdk::GLContext, dpy: &gdk::Display) -> Option<gdk::Texture> { unsafe {
    let lease = f.lease;
    match f.kind {
        Kind::Gl { id, sync } => Some(gdk::GLTextureBuilder::new().set_context(Some(ctx)).set_id(id).set_width(f.w as i32).set_height(f.h as i32)
            .set_format(gdk::MemoryFormat::R8g8b8a8Premultiplied).set_sync((sync != 0).then_some(sync as *const _)).build_with_release_func(move || drop(lease))),
        Kind::Dma(d) => {
            let mut b = gdk::DmabufTextureBuilder::new().set_display(dpy).set_width(f.w).set_height(f.h).set_fourcc(d.fourcc).set_modifier(d.modifier).set_premultiplied(true).set_n_planes(d.planes.len() as u32);
            for (i, (fd, st, of)) in d.planes.iter().enumerate() { b = b.set_fd(i as u32, *fd).set_stride(i as u32, *st as u32).set_offset(i as u32, *of as u32); }
            let fds: Vec<i32> = d.planes.iter().map(|p| p.0).collect();
            match b.build_with_release_func(move || { for f in fds { libc::close(f); } drop(lease) }) { Ok(t) => Some(t), Err(e) => { println!("dmabuf: {e}"); None } }
        }
    }
} }
