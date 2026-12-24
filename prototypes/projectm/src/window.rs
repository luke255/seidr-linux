//! window MODE "t cmd|args; t cmd|args; ..."   MODE: area | area-hook | gl | gl-hook | dma
use crate::{egl, pm, render::{self, Cmd}};
use gtk::{gdk, glib, prelude::*};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Ui { ticks: Vec<Instant>, paint: Vec<f64>, shown: Vec<Instant>, present: Vec<i64>, began: Option<Instant>, late: Vec<f64> }
fn pc(mut v: Vec<f64>) -> String { if v.is_empty() { return "-".into() } v.sort_by(f64::total_cmp); let q = |p: f64| v[((v.len() - 1) as f64 * p) as usize]; format!("med {:.1} p99 {:.1} max {:.1}", q(0.5), q(0.99), v[v.len() - 1]) }
fn gaps(v: &[Instant]) -> Vec<f64> { v.windows(2).map(|w| (w[1] - w[0]).as_secs_f64() * 1e3).collect() }
fn env(n: &str) -> bool { std::env::var_os(n).is_some() }
thread_local! { static UI: RefCell<Option<(Rc<RefCell<Ui>>, gdk::GLContext, gdk::Display)>> = const { RefCell::new(None) }; }

pub fn run(a: &[String]) {
    gtk::init().unwrap();
    let mode = a[0].clone(); let tex = std::env::var("PM_TEX").unwrap();
    let mut script: Vec<(f64, Vec<String>)> = a[1].split(';').filter(|s| !s.trim().is_empty()).map(|s| { let mut w = s.trim().splitn(2, ' '); (w.next().unwrap().parse().unwrap(), w.next().unwrap().split('|').map(str::to_owned).collect()) }).collect();
    script.reverse();
    let win = gtk::Window::builder().title("pmproto").default_width(1000).default_height(600).build();
    let dpy = gtk::prelude::WidgetExt::display(&win);
    let ui = Rc::new(RefCell::new(Ui::default()));
    let over = gtk::Overlay::new();
    let css = gtk::CssProvider::new(); css.load_from_string(".vis{color:white;font-size:34px;font-weight:bold;text-shadow:0 2px 6px rgba(0,0,0,.8);}");
    gtk::style_context_add_provider_for_display(&dpy, &css, 600);
    let text = gtk::Box::new(gtk::Orientation::Vertical, 8); text.add_css_class("vis"); text.set_valign(gtk::Align::End); text.set_margin_start(30); text.set_margin_bottom(30);
    let title = gtk::Label::new(Some("A Song Title")); title.set_xalign(0.);
    let clock = gtk::Label::new(None); clock.set_xalign(0.);
    let bar = gtk::ProgressBar::new(); text.append(&title); text.append(&clock); text.append(&bar);
    if !env("PM_NOTEXT") { over.add_overlay(&text); }
    win.set_child(Some(&over));

    let mut handle = None; let mut area_pm: Option<Rc<RefCell<Option<pm::ProjectM>>>> = None; let mut area_w = None; let mut thread = None;
    let area_cost = Rc::new(RefCell::new(Vec::<f64>::new()));
    if mode.starts_with("area") {
        let ar = gtk::GLArea::new(); ar.set_auto_render(false);
        ar.set_allowed_apis(if env("PM_ES") { gdk::GLAPI::GLES } else { gdk::GLAPI::GL });
        let slot: Rc<RefCell<Option<pm::ProjectM>>> = Default::default();
        let hook = mode == "area-hook"; let (s, u, tex) = (slot.clone(), ui.clone(), tex.clone()); let syn = RefCell::new(pm::Synth::new());
        let glc = std::cell::OnceCell::new(); let told = Cell::new(0); let cost = area_cost.clone();
        ar.connect_render(move |ar, _| {
            use glow::HasContext;
            let gl = glc.get_or_init(egl::glow); let t = Instant::now();
            let sc = ar.scale_factor(); let (w, h) = (ar.width() * sc, ar.height() * sc);
            unsafe {
                let mine = gl.get_parameter_i32(glow::FRAMEBUFFER_BINDING) as u32;
                egl::TARGET.set(if hook { mine } else { 0 });
                let mut s = s.borrow_mut();
                let p = s.get_or_insert_with(|| { println!("area: {} fb {mine}", gl.get_parameter_string(glow::VERSION)); let p = pm::ProjectM::new(&tex).expect("projectM"); p.timing(1e6, 3., false); p.mesh(64, 48); p });
                p.size(w as u32, h as u32); p.pcm(&syn.borrow_mut().fill(735)); p.render(); p.events();
                egl::TARGET.set(0);
                gl.bind_framebuffer(glow::FRAMEBUFFER, std::num::NonZeroU32::new(mine).map(glow::NativeFramebuffer));
                let e = gl.get_error(); if e != 0 && told.get() < 3 { told.set(told.get() + 1); println!("GL error 0x{e:x} drawing to frame buffer 0"); }
            }
            u.borrow_mut().shown.push(t); cost.borrow_mut().push(t.elapsed().as_secs_f64() * 1e3);
            glib::Propagation::Stop
        });
        over.set_child(Some(&ar)); area_pm = Some(slot); area_w = Some(ar);
    } else {
        let ctx = dpy.create_gl_context().unwrap(); ctx.set_allowed_apis(if env("PM_ES") { gdk::GLAPI::GLES } else { gdk::GLAPI::GL | gdk::GLAPI::GLES });
        ctx.realize().unwrap(); ctx.make_current();
        println!("gdk context: {:?} {:?}", ctx.api(), ctx.version());
        let (d, c) = unsafe { (egl::eglGetCurrentDisplay() as usize, egl::eglGetCurrentContext() as usize) };
        println!("gdk api {:x}; egl {} | {}", egl::current_api(), egl::string(d as _, 0x3053), egl::string(d as _, 0x3054));
        gdk::GLContext::clear_current();
        let o = render::Opt { share: c, dpy: d, api: if env("PM_ES") { egl::ES_API } else { egl::GL_API }, dmabuf: mode.starts_with("dma"), interpose: mode.ends_with("hook"), pass_sync: env("PM_PASS"), low: env("PM_LOW"), vsync: !env("PM_FREE"), keep_alpha: env("PM_ALPHA"), textures: tex.clone() };
        let pic = gtk::Picture::new(); pic.set_content_fit(gtk::ContentFit::Fill); pic.set_can_shrink(true); pic.set_hexpand(true); pic.set_vexpand(true);
        if env("PM_OFFLOAD") { let g = gtk::GraphicsOffload::new(Some(&pic)); g.set_black_background(true); over.set_child(Some(&g)); } else { over.set_child(Some(&pic)); }
        UI.set(Some((ui.clone(), ctx.clone(), dpy.clone())));
        let (tx, rx, hold) = (Arc::new(AtomicBool::new(false)), glib::SendWeakRef::from(pic.downgrade()), Arc::new(Mutex::new(None::<render::Handle>)));
        let h2 = hold.clone();
        let (h, j) = render::spawn(o, move || {
            if tx.swap(true, Ordering::AcqRel) { return } // one wake-up at a time
            let (tx, rx, h2) = (tx.clone(), rx.clone(), h2.clone());
            glib::MainContext::default().invoke_with_priority(glib::Priority::HIGH, move || {
                tx.store(false, Ordering::Release);
                let Some(pic) = rx.upgrade() else { return };
                let Some(f) = h2.lock().unwrap().as_ref().and_then(|h| h.latest.lock().unwrap().take()) else { return };
                UI.with_borrow(|u| { let (ui, ctx, dpy) = u.as_ref().unwrap(); let t = f.t;
                    if let Some(t2) = render::texture(f, ctx, dpy) { pic.set_paintable(Some(&t2)); }
                    let mut u = ui.borrow_mut(); u.shown.push(Instant::now()); u.late.push(t.elapsed().as_secs_f64() * 1e3); });
            });
        });
        *hold.lock().unwrap() = Some(h.clone());
        // The picture's size in device pixels, checked each tick (cheap); also covers a scale change.
        let (h2, last) = (h.clone(), Cell::new((0, 0)));
        pic.add_tick_callback(move |p, fc| {
            let s = p.native().and_then(|n| n.surface()).map_or(1.0, |s| s.scale()); let z = ((p.width() as f64 * s).round() as u32, (p.height() as f64 * s).round() as u32);
            if z != last.get() && z.0 > 0 && z.1 > 0 { last.set(z); h2.send(Cmd::Size(z.0, z.1)); }
            h2.vsync(fc.frame_time()); glib::ControlFlow::Continue
        });
        handle = Some(h); thread = Some(j);
    }
    // The window's own life: a clock and a bar that move every frame, and how evenly they do.
    let t0 = Instant::now(); let next = Cell::new(0i64);
    { let (u, ar) = (ui.clone(), area_w.clone()); let still = env("PM_STILL"); over.add_tick_callback(move |_, fc| {
        { let mut u = u.borrow_mut(); u.ticks.push(Instant::now());
          let c = fc.frame_counter(); if let Some(t) = fc.timings(c - 3) { if t.is_complete() { u.present.push(t.presentation_time()); } } }
        let s = t0.elapsed().as_secs_f64(); if !still { clock.set_text(&format!("{s:.2}")); bar.set_fraction(s.fract()); }
        if let Some(ar) = &ar { let n = fc.frame_time(); if n >= next.get() - 1700 { next.set(if n - next.get() > 16667 { n + 16667 } else { next.get() + 16667 }); ar.queue_render(); } }
        glib::ControlFlow::Continue }); }
    win.present();
    { let fc = win.frame_clock().unwrap(); let u = ui.clone(); fc.connect_before_paint(move |_| u.borrow_mut().began = Some(Instant::now())); let u = ui.clone(); fc.connect_after_paint(move |_| { let mut u = u.borrow_mut(); if let Some(b) = u.began.take() { u.paint.push(b.elapsed().as_secs_f64() * 1e3); } }); }
    println!("renderer {}", win.renderer().unwrap().type_().name());

    let main = glib::MainLoop::new(None, false); let ml = main.clone(); let (mode2, w2) = (mode.clone(), win.clone()); let (ph, pu) = (handle.clone(), ui.clone());
    let shot = gtk::WidgetPaintable::new(win.child().as_ref());
    let seg = Cell::new(Instant::now()); let apm = area_pm.clone(); let cpu0 = Cell::new(cpu());
    glib::timeout_add_local(Duration::from_millis(10), move || {
        while script.last().is_some_and(|s| s.0 <= t0.elapsed().as_secs_f64()) {
            let c = script.pop().unwrap().1; let send = |c: Cmd| if let Some(h) = &ph { h.send(c) };
            let f = |i: usize| c[i].parse::<f64>().unwrap();
            match c[0].as_str() {
                "load" => { let d = std::fs::read(&c[2]).unwrap(); if let Some(p) = &apm { if let (Some(ar), Some(p)) = (&area_w, p.borrow().as_ref()) { ar.make_current(); p.load(&d, c[1] == "soft"); } } send(Cmd::Load(d, c[1] == "soft")) }
                "bad" => send(Cmd::Load(b"not a preset \xff\xfe\n\n[preset00]\nper_frame_1=((((\n".to_vec(), true)),
                "mesh" => { if let Some(p) = &apm { p.borrow().as_ref().unwrap().mesh(f(1) as u32, f(1) as u32 * 3 / 4) } send(Cmd::Mesh(f(1) as u32)) }
                "scale" => send(Cmd::Scale(f(1) as f32)), "fps" => send(Cmd::Fps(f(1))),
                "timing" => send(Cmd::Timing(f(1), f(2), c[3] == "1")), "cut" => send(Cmd::HardCut(f(1), f(2) as f32)),
                "auto" => send(Cmd::Auto(std::fs::read_to_string(&c[1]).unwrap().lines().map(str::to_owned).collect())),
                "full" => w2.fullscreen(), "unfull" => w2.unfullscreen(), "size" => w2.set_default_size(f(1) as i32, f(2) as i32), "hide" => text.set_visible(false), "show" => text.set_visible(true),
                "shot" => { let p = &shot; let s = gtk::Snapshot::new(); p.snapshot(&s, w2.width() as f64, w2.height() as f64); if let Some(n) = s.to_node() { w2.renderer().unwrap().render_texture(n, None).save_to_png(&c[1]).unwrap(); } else { println!("nothing to picture"); } }
                "reset" | "mark" => {
                    let mut u = pu.borrow_mut(); let cp = cpu();
                    if c[0] == "mark" {
                        let secs = seg.get().elapsed().as_secs_f64(); let pres: Vec<f64> = u.present.windows(2).map(|w| (w[1] - w[0]) as f64 / 1e3).filter(|x| *x > 0.).collect();
                        println!("[{mode2}] {} ({secs:.1}s) cpu {:.0}%\n   ui ticks {:.0}/s, gap {}; paint {}\n   presented gap {}", c[1], (cp - cpu0.get()) / secs * 100., u.ticks.len() as f64 / secs, pc(gaps(&u.ticks)), pc(u.paint.clone()), pc(pres));
                        println!("   vis shown {:.1}/s, gap {}; thread start to main {}", u.shown.len() as f64 / secs, pc(gaps(&u.shown)), pc(u.late.clone()));
                        if let Some(h) = &ph { let s = h.stats.lock().unwrap(); println!("   vis thread {:.1}/s, cost {}, start gap {}, loads {:.0?}, starved {}, events {:?}", s.start.len() as f64 / secs, pc(s.cost_ms.clone()), pc(gaps(&s.start)), s.load_ms, s.starved, s.events); }
                        else { println!("   render call cost {}", pc(area_cost.borrow().clone())); }
                    }
                    *u = Ui::default(); area_cost.borrow_mut().clear(); if let Some(h) = &ph { *h.stats.lock().unwrap() = Default::default(); } seg.set(Instant::now()); cpu0.set(cpu());
                }
                "quit" => ml.quit(), x => panic!("{x}"),
            }
        }
        glib::ControlFlow::Continue
    });
    main.run();
    if let Some(h) = handle {
        over.set_child(None::<&gtk::Widget>); win.set_visible(false); h.send(Cmd::Stop);
        let e = Instant::now(); let j = thread.unwrap();
        while !j.is_finished() { glib::MainContext::default().iteration(false); std::thread::sleep(Duration::from_millis(2)); }
        j.join().unwrap(); println!("joined in {:?}", e.elapsed());
    }
}
fn cpu() -> f64 { unsafe { let mut r: libc::rusage = std::mem::zeroed(); libc::getrusage(libc::RUSAGE_SELF, &mut r); (r.ru_utime.tv_sec + r.ru_stime.tv_sec) as f64 + (r.ru_utime.tv_usec + r.ru_stime.tv_usec) as f64 / 1e6 } }
