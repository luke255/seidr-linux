//! Every preset in a list, off screen, as fast as it goes: load time, frame time, GL errors, is there a picture.
use crate::{egl, pm};
use glow::HasContext;
use std::io::Write;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::Instant;
static BAD: AtomicU32 = AtomicU32::new(0);
pub fn png(path: &str, w: u32, h: u32, rgba: &[u8], flip: bool) {
    let mut e = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(path).unwrap()), w, h);
    e.set_color(png::ColorType::Rgb); e.set_depth(png::BitDepth::Eight);
    let mut o = Vec::new();
    for y in 0..h { let y = if flip { h - 1 - y } else { y }; for x in 0..w { let i = ((y * w + x) * 4) as usize; o.extend_from_slice(&rgba[i..i + 3]); } }
    e.write_header().unwrap().write_image_data(&o).unwrap();
}
/// args: list-file, textures, out-dir, w, h, frames
pub fn run(a: &[String]) {
    let (w, h, frames): (u32, u32, u32) = (a[3].parse().unwrap(), a[4].parse().unwrap(), a[5].parse().unwrap());
    let api = if std::env::var("PM_API").as_deref() == Ok("gles") { egl::ES_API } else { egl::GL_API };
    let d = egl::surfaceless();
    let mut c = egl::Ctx::new(d, std::ptr::null_mut(), api, false, true).unwrap();
    c.resize(w, h).unwrap();
    let mut gl = egl::glow();
    unsafe {
        eprintln!("{} | {} | projectM {}", gl.get_parameter_string(glow::RENDERER), gl.get_parameter_string(glow::VERSION), pm::ProjectM::version());
        if std::env::var_os("PM_GLDEBUG").is_some() {
            gl.enable(glow::DEBUG_OUTPUT); gl.enable(glow::DEBUG_OUTPUT_SYNCHRONOUS);
            gl.debug_message_callback(|_s, ty, _id, sev, msg| if ty == glow::DEBUG_TYPE_ERROR { if BAD.fetch_add(1, Relaxed) < 40 { eprintln!("GL {sev:x}: {msg}"); } });
        }
    }
    let p = pm::ProjectM::new(&a[1]).expect("create");
    p.size(w, h); p.mesh(64, 48 * h / w * 64 / 48); p.timing(1e6, 0.0, false);
    let mut syn = pm::Synth::new();
    let list = std::fs::read_to_string(&a[0]).unwrap();
    let mut out = std::fs::File::create(format!("{}/sweep.tsv", a[2])).unwrap();
    writeln!(out, "n\tload_ms\tcpu_ms\tframe_ms\tmax_ms\tglerr\tdbgerr\tmean\tspread\tmoved\tfailed\tname").unwrap();
    let mut px = vec![0u8; (w * h * 4) as usize]; let mut prev = px.clone();
    for (n, path) in list.lines().enumerate() {
        eprintln!("> {n} {path}"); // the last line says who crashed
        let data = std::fs::read(path).unwrap();
        BAD.store(0, Relaxed);
        let t = Instant::now(); p.load(&data, false); unsafe { gl.finish() }; let load = t.elapsed().as_secs_f64() * 1e3;
        let failed = p.events().failed;
        let (mut cpu, mut max, mut errs) = (0f64, 0f64, vec![]); let t0 = Instant::now();
        for f in 0..frames {
            p.pcm(&syn.fill(735));
            let t = Instant::now(); p.render(); cpu += t.elapsed().as_secs_f64() * 1e3; unsafe { gl.finish() };
            if f > 0 { max = max.max(t.elapsed().as_secs_f64() * 1e3); }
            loop { let e = unsafe { gl.get_error() }; if e == 0 { break } if !errs.contains(&e) { errs.push(e) } }
            if f + 1 == frames || f + 10 == frames { unsafe { gl.bind_framebuffer(glow::READ_FRAMEBUFFER, None); std::mem::swap(&mut px, &mut prev);
                gl.read_pixels(0, 0, w as i32, h as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut px))); } }
        }
        let ms = t0.elapsed().as_secs_f64() * 1e3 / frames as f64;
        let lum: Vec<f64> = px.chunks(4).step_by(7).map(|p| (p[0] as f64 + p[1] as f64 + p[2] as f64) / 3.0).collect();
        let mean = lum.iter().sum::<f64>() / lum.len() as f64;
        let sd = (lum.iter().map(|l| (l - mean).powi(2)).sum::<f64>() / lum.len() as f64).sqrt();
        let moved = px.iter().zip(&prev).step_by(5).map(|(a, b)| a.abs_diff(*b) as f64).sum::<f64>() / (px.len() / 5) as f64;
        writeln!(out, "{n}\t{load:.1}\t{:.2}\t{ms:.2}\t{max:.1}\t{errs:x?}\t{}\t{mean:.1}\t{sd:.1}\t{moved:.2}\t{failed:?}\t{path}", cpu / frames as f64, BAD.load(Relaxed)).unwrap();
        png(&format!("{}/{n:03}.png", a[2]), w, h, &px, true);
    }
    eprintln!("done");
}
