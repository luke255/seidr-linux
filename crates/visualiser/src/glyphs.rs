//! The logos over the preset: Seiðr's ð, made of the preset's own light, or luke255's three circles of red, green and blue.
//! How they move is `core::vis::logo`'s.
#![allow(unsafe_code)] // OpenGL is C.

use glow::HasContext;
use seidr_core::vis::logo::{Beat, HALF, LogoMotion, REACH};

use crate::Logo;

/// Half its height, as a share of the frame's.
const SIZE: f32 = 0.24;
/// How much it brightens the preset beneath: 1 doubles it.
const LIFT: f32 = 1.1;
/// Its own gold, always, and on top on a beat.
const GLOW: f32 = 0.1;
const BEAT_GLOW: f32 = 0.35;
const FADE_S: f32 = 0.6;
/// The icon's, #FFC93C.
const GOLD: [f32; 3] = [1.0, 0.788, 0.235];

const VERTEX: &str = "#version 330 core
layout(location = 0) in vec2 pos;
uniform vec4 rect; // the middle's x and y, half the width and height, in clip space
out vec2 uv;
void main() {
    uv = vec2(pos.x, -pos.y) * 0.5 + 0.5;
    gl_Position = vec4(pos * rect.zw + rect.xy, 0.0, 1.0);
}";

const ETH: &str = "#version 330 core
in vec2 uv;
uniform sampler2D logo;
uniform vec3 colour;
uniform float opacity;
out vec4 frag;
void main() {
    frag = vec4(colour * texture(logo, uv).r, 0.0) * opacity;
}";

/// Circles of light, which add up where they overlap, shaded towards the edges by one gradient over all three, then their
/// outlines.
const CIRCLES: &str = "#version 330 core
in vec2 uv;
uniform float reach;
uniform vec4 circles[3]; // red, green, blue: x, y, radius, light
uniform float shade;     // how much of the gradient
uniform float pixel;     // one pixel, in the logo's units
uniform float opacity;
out vec4 frag;
const float COVER = 0.85; // how much of the preset it hides
void main() {
    vec2 p = (uv * 2.0 - 1.0) * reach;
    vec3 light = vec3(0.0);
    float sum = 0.0, count = 0.0, shape = 0.0, line = 0.0;
    for (int i = 0; i < 3; i++) {
        float d = distance(p, circles[i].xy) - circles[i].z;
        float inside = clamp(0.5 - d / pixel, 0.0, 1.0);
        light[i] = inside;
        sum += inside * circles[i].w;
        count += inside;
        shape = max(shape, inside);
        line = max(line, clamp(0.5 - (abs(d) - 5.0) / pixel, 0.0, 1.0));
    }
    // Overlaps keep their true colour (white stays white) at the average of their circles' brightness.
    light *= sum / max(count, 0.001);
    // From clear, through a little white, to dark.
    float t = min(length(p / vec2(381.7, 361.6)), 1.0);
    float a = 0.404 * t * shade;
    light = light * (1.0 - a) + (1.0 - t) * a * shape;
    frag = vec4(light * (1.0 - line), max(shape, line) * COVER) * opacity;
}";

/// Whatever it's made of goes with the context it was made in.
pub struct Glyphs {
    eth: glow::Program,
    circles: glow::Program,
    vao: glow::VertexArray,
    texture: glow::Texture,
    motion: LogoMotion,
    beat: Beat,
    want: Logo,
    /// How much of it shows, from 0 to 1.
    shown: f32,
    /// Between the two: 1 is luke255's.
    swapped: f32,
    drifted: f64,
}

// SAFETY for all below: the context they're made with is current on this thread, and every slice outlives its call.
impl Glyphs {
    pub fn new(gl: &glow::Context) -> Result<Glyphs, String> {
        let png = image::load_from_memory(include_bytes!("eth.png")).map_err(|e| e.to_string())?.into_rgba8();
        let (width, height) = (png.width() as i32, png.height() as i32);
        let cover: Vec<u8> = png.pixels().map(|p| p.0[3]).collect();
        let quad: Vec<u8> = [-1f32, -1., 1., -1., -1., 1., 1., 1.].iter().flat_map(|v| v.to_ne_bytes()).collect();
        // SAFETY: see above.
        unsafe {
            let (eth, circles) = (link(gl, ETH)?, link(gl, CIRCLES)?);
            let vao = gl.create_vertex_array()?;
            gl.bind_vertex_array(Some(vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(gl.create_buffer()?));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, &quad, glow::STATIC_DRAW);
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 0, 0);
            gl.bind_vertex_array(None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            let texture = gl.create_texture()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            let pixels = glow::PixelUnpackData::Slice(Some(&cover));
            let (kind, inside) = (glow::RED, glow::R8 as i32);
            gl.tex_image_2d(glow::TEXTURE_2D, 0, inside, width, height, 0, kind, glow::UNSIGNED_BYTE, pixels);
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
            gl.generate_mipmap(glow::TEXTURE_2D);
            for (what, how) in [
                (glow::TEXTURE_MIN_FILTER, glow::LINEAR_MIPMAP_LINEAR),
                (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
                (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
                (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
            ] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, what, how as i32);
            }
            gl.bind_texture(glow::TEXTURE_2D, None);
            let (motion, beat) = Default::default();
            Ok(Glyphs {
                eth,
                circles,
                vao,
                texture,
                motion,
                beat,
                want: Logo::None,
                shown: 0.0,
                swapped: 0.0,
                drifted: 0.0,
            })
        }
    }

    pub fn want(&mut self, logo: Logo) {
        self.want = logo;
    }

    /// On by `dt` seconds, in which these were heard, and over the frame if there's any of it to see.
    pub fn draw(&mut self, gl: &glow::Context, dt: f32, (width, height): (u32, u32), pcm: &[f32], rate: u32) {
        let by = dt / FADE_S;
        self.shown = (self.shown + if self.want == Logo::None { -by } else { by }).clamp(0.0, 1.0);
        // Faded across if it changes in sight, else simply the other one.
        self.swapped = match self.want {
            Logo::None => self.swapped,
            Logo::Circles if self.shown <= by => 1.0,
            Logo::Eth if self.shown <= by => 0.0,
            Logo::Circles => (self.swapped + by).min(1.0),
            Logo::Eth => (self.swapped - by).max(0.0),
        };
        let beat = self.beat.step(pcm, rate, dt);
        self.motion.step(pcm, rate, dt);
        if self.shown <= 0.0 {
            return;
        }
        self.drifted += f64::from(dt);
        let aspect = height as f32 / width as f32;
        // SAFETY: see above.
        unsafe {
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, None);
            gl.viewport(0, 0, width as i32, height as i32);
            for what in [glow::DEPTH_TEST, glow::CULL_FACE, glow::SCISSOR_TEST] {
                gl.disable(what);
            }
            gl.enable(glow::BLEND);
            gl.bind_vertex_array(Some(self.vao));
            if self.swapped < 1.0 {
                self.draw_eth(gl, aspect, beat);
            }
            if self.swapped > 0.0 {
                self.draw_circles(gl, aspect, height);
            }
            gl.bind_vertex_array(None);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.use_program(None);
            gl.disable(glow::BLEND);
        }
    }

    fn draw_eth(&self, gl: &glow::Context, aspect: f32, beat: f32) {
        // About the middle, and swelling on the bass.
        let size = SIZE * (1.0 + 0.18 * beat) * (0.85 + 0.15 * self.shown);
        let x = 0.05 * (self.drifted * 0.31).sin() as f32;
        let y = 0.04 * (self.drifted * 0.47 + 1.0).sin() as f32;
        // SAFETY: see above.
        unsafe {
            let at = |name| gl.get_uniform_location(self.eth, name);
            gl.use_program(Some(self.eth));
            gl.active_texture(glow::TEXTURE0);
            gl.bind_sampler(0, None);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.texture));
            gl.uniform_1_i32(at("logo").as_ref(), 0);
            gl.uniform_4_f32(at("rect").as_ref(), x, y, size * aspect, size);
            gl.uniform_1_f32(at("opacity").as_ref(), self.shown * (1.0 - self.swapped));
            // What's there times one and a bit of gold, then a little gold of its own.
            for (beneath, by) in [(glow::DST_COLOR, LIFT), (glow::ONE, GLOW + BEAT_GLOW * beat)] {
                gl.blend_func(beneath, glow::ONE);
                let [r, g, b] = GOLD.map(|v| v * by);
                gl.uniform_3_f32(at("colour").as_ref(), r, g, b);
                gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            }
        }
    }

    fn draw_circles(&self, gl: &glow::Context, aspect: f32, height: u32) {
        let unit = SIZE * (0.85 + 0.15 * self.shown) / HALF;
        let half = unit * REACH;
        let circles: Vec<f32> = self.motion.circles.iter().flat_map(|c| [c.x, c.y, c.radius, c.light]).collect();
        // SAFETY: see above.
        unsafe {
            let at = |name| gl.get_uniform_location(self.circles, name);
            gl.use_program(Some(self.circles));
            gl.uniform_4_f32(at("rect").as_ref(), 0.0, 0.0, half * aspect, half);
            gl.uniform_1_f32(at("reach").as_ref(), REACH);
            gl.uniform_4_f32_slice(at("circles").as_ref(), &circles);
            gl.uniform_1_f32(at("shade").as_ref(), self.motion.shade);
            gl.uniform_1_f32(at("pixel").as_ref(), 2.0 / (height as f32 * unit));
            gl.uniform_1_f32(at("opacity").as_ref(), self.shown * self.swapped);
            // Over the preset rather than lifted from it, or its colours would be the preset's.
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
        }
    }
}

fn link(gl: &glow::Context, fragment: &str) -> Result<glow::Program, String> {
    // SAFETY: see above.
    unsafe {
        let program = gl.create_program()?;
        for (kind, source) in [(glow::VERTEX_SHADER, VERTEX), (glow::FRAGMENT_SHADER, fragment)] {
            let shader = gl.create_shader(kind)?;
            gl.shader_source(shader, source);
            gl.compile_shader(shader);
            if !gl.get_shader_compile_status(shader) {
                return Err(gl.get_shader_info_log(shader));
            }
            gl.attach_shader(program, shader);
            gl.delete_shader(shader);
        }
        gl.link_program(program);
        if gl.get_program_link_status(program) { Ok(program) } else { Err(gl.get_program_info_log(program)) }
    }
}
