//! A null PipeWire sink, recorded from its monitor into the same `Capture` the pretend card makes.
//! Needs PULSE_SERVER (and PIPEWIRE_REMOTE for pipewiresink) to point at private-pipewire.sh's sockets.
use crate::capsink::{Capture, Shared};
use std::{io::Read, process::{Child, Command, Stdio}, time::{Duration, Instant}};

pub struct Card { pub name: String, id: String, rec: Child, pub cap: Shared }
fn pactl(a: &[&str]) -> String { let o = Command::new("pactl").args(a).output().unwrap(); String::from_utf8_lossy(&o.stdout).trim().into() }
pub fn private() -> bool { std::env::var("PULSE_SERVER").is_ok_and(|s| s.contains("pw-audio")) }
impl Card {
    pub fn new(name: &str) -> Card { Card::with(name, Shared::default()) }
    pub fn with(name: &str, cap: Shared) -> Card {
        assert!(private(), "only ever on the private server");
        let id = pactl(&["load-module", "module-null-sink", &format!("sink_name={name}"), "rate=48000", "channels=2", "format=float32le"]);
        std::thread::sleep(Duration::from_millis(300));
        let mut rec = Command::new("parec").args(["-d", &format!("{name}.monitor"), "--format=float32le", "--rate=48000", "--channels=2", "--raw", "--latency-msec=10"]).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        let (mut o, c) = (rec.stdout.take().unwrap(), cap.clone());
        { let mut c: std::sync::MutexGuard<Capture> = c.lock().unwrap(); let f = c.frames(); c.opens.push((f, 48000)); }
        std::thread::spawn(move || {
            let mut b = vec![0u8; 8 * 4096];
            let mut have = 0;
            while let Ok(n) = o.read(&mut b[have..]) {
                if n == 0 { break }
                have += n;
                let whole = have / 8 * 8;
                let mut c = c.lock().unwrap();
                let f = c.frames();
                // Heard when its first frame was played: as long ago as this piece lasts
                c.chunks.push((f, Instant::now() - Duration::from_secs_f64(whole as f64 / 8.0 / 48000.0)));
                c.data.extend(b[..whole].as_chunks::<4>().0.iter().map(|b| f32::from_ne_bytes(*b)));
                b.copy_within(whole..have, 0); have -= whole;
            }
        });
        std::thread::sleep(Duration::from_millis(300));
        Card { name: name.into(), id, rec, cap }
    }
    pub fn unplug(&mut self) { if !self.id.is_empty() { pactl(&["unload-module", &self.id]); self.id.clear(); } let _ = self.rec.kill(); let _ = self.rec.wait(); }
}
impl Drop for Card { fn drop(&mut self) { self.unplug(); } }
