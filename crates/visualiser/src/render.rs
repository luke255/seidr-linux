//! The thread that draws: projectM, then a logo if there's one, then the frame copied into a texture that GTK can show.
#![allow(unsafe_code)] // OpenGL is C.

use std::io;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use glow::HasContext;
use seidr_core::vis::autotune::{Autotune, Change};
use seidr_core::vis::pace::{Pace, target};
use seidr_core::vis::run::{LAST_RESORT_FPS, Run};
use seidr_engine::vis::pack::Reader;

use crate::egl::Context;
use crate::glyphs::Glyphs;
use crate::projectm::ProjectM;
use crate::{Cmd, Desk, Frame, Lease, Picture, Setup, lock};

/// Seconds that each is on for.
const EACH: f64 = 30.0;
const BLEND: f64 = 3.0;
/// GTK keeps one, another's on its way to it, and it may be a frame behind with either.
const TEXTURES: usize = 6;
/// Of the pack's 9,791, 67 don't load.
const TRIES: usize = 20;
/// With no refresh for this long, it was out of sight.
const AWAY: Duration = Duration::from_millis(400);
/// For GTK to let go of the last frames, once it's over.
const PATIENCE: Duration = Duration::from_secs(3);
const SAID_EVERY: Duration = Duration::from_millis(250);

pub(crate) fn run(setup: Setup, desk: &Desk) {
    let wake = setup.wake.clone();
    if let Err(why) = Stage::new(setup, desk).and_then(Stage::go) {
        log::warn!("the visualiser can't draw: {why}");
        lock(&desk.told).failed = true;
        wake();
    }
}

struct Target {
    texture: glow::Texture,
    buffer: glow::Framebuffer,
    size: (u32, u32),
    free: bool,
}

/// In the order they go: everything that's in the context before the context.
struct Stage<'a> {
    desk: &'a Desk,
    setup: Setup,
    pm: ProjectM,
    glyphs: Glyphs,
    targets: Vec<Target>,
    back: mpsc::Sender<usize>,
    returned: mpsc::Receiver<usize>,
    gl: glow::Context,
    egl: Context,
    pack: Reader,
    run: Run,
    tune: Autotune,
    pace: Pace,
    /// It goes by this clock.
    began: Instant,
    hz: f32,
    /// What it's shown at, and what's drawn.
    window: (u32, u32),
    size: (u32, u32),
    /// The one that's on, once one's loaded.
    on: Option<String>,
    ahead: Duration,
}

// SAFETY for all below: the context's current on this thread until the stage is gone, and what's bound was made in it.
impl<'a> Stage<'a> {
    fn new(setup: Setup, desk: &'a Desk) -> Result<Stage<'a>, String> {
        let egl = Context::new(setup.share)?;
        let gl = egl.gl();
        // SAFETY: see above.
        let card = unsafe {
            [glow::VENDOR, glow::RENDERER, glow::VERSION].map(|what| gl.get_parameter_string(what)).join(" | ")
        };
        log::info!("the visualiser draws with {card}");
        let vis = &setup.vis;
        vis.drawn_with(&card);
        let pack = vis.pack.open().map_err(|e| e.to_string())?;
        let run = match &setup.preview {
            Some(preset) => Run::preview(preset),
            None => Run::new(vis.pack.presets(), &vis.now().all_hidden(), Box::new(random)),
        };
        let quality_first = vis.now().quality_first;
        let hz = f32::from_bits(desk.hz.load(Relaxed));
        let tune = Autotune::new(vis.usual(quality_first), target(vis.target(), hz), quality_first);
        let pm = ProjectM::new(&pack.textures).ok_or("projectM won't start")?;
        let glyphs = Glyphs::new(&gl)?;
        let (back, returned) = mpsc::channel();
        let pace = Pace::new(tune.pace());
        Ok(Stage {
            desk,
            setup,
            pm,
            glyphs,
            targets: vec![],
            back,
            returned,
            gl,
            egl,
            pack,
            run,
            tune,
            pace,
            began: Instant::now(),
            hz,
            window: (0, 0),
            size: (0, 0),
            on: None,
            ahead: Duration::ZERO,
        })
    }

    fn go(mut self) -> Result<(), String> {
        self.configure();
        let (mut seen, mut last) = (0, Instant::now());
        let mut said = Instant::now();
        let mut heard = vec![];
        let desk = self.desk;
        loop {
            // The first refresh at which the next one's due, or somebody wants something.
            let waited = Instant::now();
            let (cmds, size) = {
                let mut bell = lock(&desk.bell);
                loop {
                    if bell.stop {
                        drop(bell);
                        return self.end();
                    }
                    if bell.count != seen && bell.size.0 > 0 {
                        seen = bell.count;
                        if self.pace.due(bell.refresh) {
                            break;
                        }
                    }
                    bell = desk.rings.wait(bell).unwrap_or_else(std::sync::PoisonError::into_inner);
                }
                (std::mem::take(&mut bell.cmds), bell.size)
            };
            if waited.elapsed() > AWAY {
                self.tune.resumed(self.clock());
            }
            self.window = size;
            self.screen();
            self.fit()?;
            if self.run.current().is_none() {
                // Cut to it: before the first there's only projectM's own logo to blend from.
                self.next(true);
            }
            cmds.into_iter().for_each(|cmd| self.obey(cmd));

            let start = Instant::now();
            let dt = (start - last).as_secs_f32().min(0.1);
            last = start;
            heard.clear();
            let (rate, ahead) = (self.setup.hear)(&mut heard);
            self.ahead = ahead;
            self.pm.hear(&heard);
            let wanted = self.pm.draw();
            self.glyphs.draw(&self.gl, dt, self.size, &heard, rate);
            self.hand_over()?;
            // Before the next one's loaded: that isn't the graphics card's.
            let took = start.elapsed().as_secs_f32();
            if let Some(cut) = wanted {
                self.next(cut);
            }
            self.react(took)?;
            if said.elapsed() >= SAID_EVERY {
                said = Instant::now();
                self.say_stats();
            }
        }
    }

    fn clock(&self) -> u64 {
        self.began.elapsed().as_nanos() as u64
    }

    /// Another screen may refresh at another rate.
    fn screen(&mut self) {
        let hz = f32::from_bits(self.desk.hz.load(Relaxed));
        if (hz - self.hz).abs() < 0.5 {
            return;
        }
        self.hz = hz;
        let aim = target(self.setup.vis.target(), hz);
        if (aim - self.tune.target()).abs() >= 0.5 {
            log::info!("the screen's at {hz:.0} Hz: {aim:.0} frames a second");
            self.tune.retarget(aim, self.clock());
            self.configure();
        }
    }

    fn obey(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Next => self.next(true),
            Cmd::Previous => {
                let hidden = self.setup.vis.now().all_hidden();
                if !self.run.is_preview()
                    && let Some(preset) = self.run.previous(&hidden)
                {
                    self.load(&preset, true);
                }
            }
            Cmd::Hide => {
                if let Some(preset) = self.run.current().map(str::to_owned) {
                    self.setup.vis.hide(&preset);
                    self.run.hid();
                    self.next(true);
                }
            }
            Cmd::Logo(logo) => self.glyphs.want(logo),
        }
    }

    /// On to the next that loads.
    fn next(&mut self, cut: bool) {
        for _ in 0..TRIES {
            let now = self.setup.vis.now();
            let Some(preset) = self.run.next(&now.loved, &now.all_hidden()) else { return };
            if self.load(&preset, cut) || self.run.is_preview() {
                return;
            }
        }
    }

    fn load(&mut self, preset: &str, cut: bool) -> bool {
        self.remember();
        let begun = Instant::now();
        let read = self.pack.read(preset);
        let blend = self.tune.now().blends && !cut && self.on.is_some();
        let loaded = read.map_err(|e: io::Error| e.to_string()).and_then(|bytes| self.pm.load(&bytes, blend));
        if let Err(why) = &loaded {
            log::info!("{preset} won't load: {why}");
            self.run.failed();
        } else {
            let how = if blend { "blended in" } else { "cut to" };
            log::info!("{how} {preset}, read in {} ms", begun.elapsed().as_millis());
            self.on = Some(preset.to_owned());
        }
        let known = self.setup.vis.level_of(preset, self.tune.is_quality_first());
        if self.tune.preset_changed(self.clock(), known) {
            self.configure();
        }
        if loaded.is_ok() {
            lock(&self.desk.told).preset = Some(preset.to_owned());
            self.wake();
        }
        loaded.is_ok()
    }

    /// Where the one that's on ended up, and where this computer usually is, for next time.
    fn remember(&self) {
        let (vis, quality_first) = (&self.setup.vis, self.tune.is_quality_first());
        if let Some(preset) = &self.on {
            vis.set_level_of(preset, quality_first, self.tune.level());
        }
        if !self.run.is_preview() {
            vis.set_usual(quality_first, self.tune.usual());
        }
    }

    /// What the tuner's settled on, for projectM.
    fn configure(&mut self) {
        let level = self.tune.now();
        // A preview keeps to its one.
        let each = if self.run.is_preview() { 1e6 } else { EACH };
        self.pm.set_timing(each, if level.blends { BLEND } else { 0.0 }, !self.run.is_preview());
        self.pm.set_mesh(level.mesh, level.mesh_high());
        self.pace.set(self.tune.pace());
    }

    /// Draws at as much of the window's size as the tuner allows.
    fn fit(&mut self) -> Result<(), String> {
        let scale = self.tune.now().scale;
        let of = |v: u32| ((v as f32 * scale).round() as u32).max(16);
        let size = (of(self.window.0), of(self.window.1));
        if size != self.size {
            self.egl.resize(size.0, size.1)?;
            self.pm.set_size(size.0, size.1);
            self.size = size;
        }
        Ok(())
    }

    fn react(&mut self, took: f32) -> Result<(), String> {
        let now = self.clock();
        let mut change = self.tune.frame(now);
        if change == Change::None {
            change = self.tune.cost(now, took);
        }
        match change {
            Change::None => return Ok(()),
            Change::Level => {
                let (level, at) = (self.tune.now(), self.tune.level());
                log::info!("{:.1} a second: level {at}, {level:?}, at {}", self.tune.basis(), self.tune.pace());
            }
            // A preview shows its one whatever it costs.
            Change::TooHeavy if self.run.is_preview() => return Ok(()),
            Change::TooHeavy => self.too_heavy(now),
        }
        self.configure();
        self.fit()
    }

    fn too_heavy(&mut self, now: u64) {
        let Some(preset) = self.run.current().map(str::to_owned) else { return };
        log::info!("too heavy even at its plainest, so hidden here: {preset}");
        self.setup.vis.too_heavy(&preset);
        // Quality first judged it at half the rate already, so going down to that wouldn't save any.
        let settle = self.run.too_heavy() && !self.tune.is_quality_first() && self.tune.target() > LAST_RESORT_FPS;
        if settle {
            log::info!("most are too heavy: {LAST_RESORT_FPS} a second from now on");
            self.setup.vis.fall_back(LAST_RESORT_FPS);
            self.run.forget_verdicts();
            self.tune.retarget(LAST_RESORT_FPS, now);
        }
        self.next(false);
    }

    /// Copies what's drawn to where GTK can have it, the right way up and with nothing showing through.
    fn hand_over(&mut self) -> Result<(), String> {
        while let Ok(at) = self.returned.try_recv() {
            self.targets[at].free = true;
        }
        if self.on.is_none() {
            return Ok(());
        }
        let (width, height) = self.size;
        let picture = if self.setup.share.is_some() {
            let Some(at) = self.free_target()? else { return Ok(()) };
            self.copy_to(at)?;
            self.targets[at].free = false;
            Picture::Texture(self.targets[at].texture.0.get(), Lease { at, back: self.back.clone() })
        } else {
            Picture::Pixels(self.read())
        };
        *lock(&self.desk.frame) = Some(Frame { width, height, picture });
        self.wake();
        Ok(())
    }

    fn wake(&self) {
        if !self.desk.woken.swap(true, Relaxed) {
            (self.setup.wake)();
        }
    }

    /// None: GTK has them all.
    fn free_target(&mut self) -> Result<Option<usize>, String> {
        let fits = |t: &Target| t.free && t.size == self.size;
        if let Some(at) = self.targets.iter().position(fits) {
            return Ok(Some(at));
        }
        if let Some(at) = self.targets.iter().position(|t| t.free) {
            let new = self.target()?;
            let old = std::mem::replace(&mut self.targets[at], new);
            self.drop_target(&old);
            return Ok(Some(at));
        }
        if self.targets.len() == TEXTURES {
            return Ok(None);
        }
        let new = self.target()?;
        self.targets.push(new);
        Ok(Some(self.targets.len() - 1))
    }

    fn target(&self) -> Result<Target, String> {
        let gl = &self.gl;
        let (width, height) = (self.size.0 as i32, self.size.1 as i32);
        // SAFETY: see above.
        unsafe {
            let texture = gl.create_texture()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            let nothing = glow::PixelUnpackData::Slice(None);
            let inside = glow::RGBA8 as i32;
            gl.tex_image_2d(glow::TEXTURE_2D, 0, inside, width, height, 0, glow::RGBA, glow::UNSIGNED_BYTE, nothing);
            for what in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, what, glow::LINEAR as i32);
            }
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAX_LEVEL, 0);
            gl.bind_texture(glow::TEXTURE_2D, None);
            let buffer = gl.create_framebuffer()?;
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(buffer));
            let colour = glow::COLOR_ATTACHMENT0;
            gl.framebuffer_texture_2d(glow::DRAW_FRAMEBUFFER, colour, glow::TEXTURE_2D, Some(texture), 0);
            let there = gl.check_framebuffer_status(glow::DRAW_FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, None);
            let target = Target { texture, buffer, size: self.size, free: true };
            if there { Ok(target) } else { Err(format!("no texture of {width}×{height}")) }
        }
    }

    fn drop_target(&self, target: &Target) {
        // SAFETY: see above, and GTK's given it back.
        unsafe {
            self.gl.delete_framebuffer(target.buffer);
            self.gl.delete_texture(target.texture);
        }
    }

    fn copy_to(&self, at: usize) -> Result<(), String> {
        let gl = &self.gl;
        let (width, height) = (self.size.0 as i32, self.size.1 as i32);
        // SAFETY: see above.
        unsafe {
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, None);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(self.targets[at].buffer));
            gl.disable(glow::SCISSOR_TEST);
            // GTK's start at the top.
            let colour = glow::COLOR_BUFFER_BIT;
            gl.blit_framebuffer(0, 0, width, height, 0, height, width, 0, colour, glow::NEAREST);
            gl.color_mask(false, false, false, true);
            gl.clear_color(0.0, 0.0, 0.0, 1.0);
            gl.clear(colour);
            gl.color_mask(true, true, true, true);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, None);
            // GTK would have to wait for it, and the tuner wants to know how long it took.
            let done = gl.fence_sync(glow::SYNC_GPU_COMMANDS_COMPLETE, 0)?;
            gl.client_wait_sync(done, glow::SYNC_FLUSH_COMMANDS_BIT, 2_000_000_000);
            gl.delete_sync(done);
        }
        Ok(())
    }

    fn read(&self) -> Vec<u8> {
        let line = self.size.0 as usize * 4;
        let mut pixels = vec![0; line * self.size.1 as usize];
        // SAFETY: see above. There's room for four bytes a pixel, which is always a whole number of fours.
        unsafe {
            self.gl.bind_framebuffer(glow::READ_FRAMEBUFFER, None);
            let to = glow::PixelPackData::Slice(Some(&mut pixels));
            let (width, height) = (self.size.0 as i32, self.size.1 as i32);
            self.gl.read_pixels(0, 0, width, height, glow::RGBA, glow::UNSIGNED_BYTE, to);
        }
        let mut upright: Vec<u8> = pixels.chunks_exact(line).rev().flatten().copied().collect();
        upright.iter_mut().skip(3).step_by(4).for_each(|alpha| *alpha = 255);
        upright
    }

    fn say_stats(&self) {
        let (level, tune) = (self.tune.now(), &self.tune);
        let stats = format!(
            "{:.0}/{:.0} fps · {}×{} · mesh {}×{} · blend {} · level {} · audio −{} ms",
            tune.fps(),
            tune.pace(),
            self.size.0,
            self.size.1,
            level.mesh,
            level.mesh_high(),
            if level.blends { "on" } else { "off" },
            tune.level(),
            self.ahead.as_millis(),
        );
        lock(&self.desk.told).stats = stats;
        self.wake();
    }

    fn end(mut self) -> Result<(), String> {
        self.remember();
        lock(&self.desk.frame).take();
        // A texture that goes while GTK still has it would leave it with nothing to draw.
        let until = Instant::now() + PATIENCE;
        while self.targets.iter().any(|t| !t.free) {
            let Ok(at) = self.returned.recv_timeout(until.saturating_duration_since(Instant::now())) else { break };
            self.targets[at].free = true;
        }
        let kept = self.targets.iter().filter(|t| !t.free).count();
        if kept > 0 {
            log::info!("{kept} of the visualiser's frames weren't given back");
        }
        for target in self.targets.iter().filter(|t| t.free) {
            self.drop_target(target);
        }
        Ok(())
    }
}

#[cfg(feature = "demo")]
fn random() -> f64 {
    0.4
}

/// From 0 up to 1. `RandomState` is seeded by the system, and each is another.
#[cfg(not(feature = "demo"))]
fn random() -> f64 {
    use std::hash::{BuildHasher, Hasher, RandomState};
    (RandomState::new().build_hasher().finish() >> 11) as f64 / (1u64 << 53) as f64
}
