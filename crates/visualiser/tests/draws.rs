//! The whole of it, off screen: a made-up pack, projectM, the logos and the tuner. It asks for no particular picture, as
//! presets differ by driver, but there has to be one.

use std::sync::{Arc, Once};
use std::time::{Duration, Instant};

use seidr_engine::testing::FakeKeys;
use seidr_engine::vis::pack::made_up;
use seidr_engine::{Dirs, Engine, Setup as Start};
use seidr_visualiser::{Frame, Logo, Picture, Renderer, Setup, version};

struct Desk {
    engine: Engine,
    shown: Renderer,
    at: i64,
    _dir: tempfile::TempDir,
}

/// Two that load, one all red and one all blue, and one that can't.
fn preset(name: &str) -> Vec<u8> {
    let colour = match name {
        "red.milk" => "wave_r=1\nob_r=1\nob_g=0\nob_b=0\n",
        "blue.milk" => "wave_b=1\nob_r=0\nob_g=0\nob_b=1\n",
        _ => return b"[preset00]\nper_frame_1=((((\n".to_vec(),
    };
    let frame = "ob_size=0.5\nob_a=1\nfDecay=0.9\nper_frame_1=ob_a=1;\n";
    // Not UTF-8, as some aren't.
    [b"[preset00]\n// \xe9\n".as_slice(), colour.as_bytes(), frame.as_bytes()].concat()
}

/// All of it, as where a decimal has a comma, which GTK sets for the whole app: a preset's 0.5 is still a half (VIS-045).
#[allow(unsafe_code)] // Its own process's settings, before anything here reads them.
fn in_german() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let dir = tempfile::tempdir().expect("a folder").keep();
        let mut make = std::process::Command::new("localedef");
        make.args(["-i", "de_DE", "-f", "UTF-8"]).arg(dir.join("de"));
        assert!(make.status().expect("the SDK has localedef").success());
        // SAFETY: every test waits here before it starts anything.
        let point = unsafe {
            std::env::set_var("LOCPATH", &dir);
            assert!(!libc::setlocale(libc::LC_ALL, c"de".as_ptr()).is_null(), "there's no German");
            *(*libc::localeconv()).decimal_point
        };
        std::fs::remove_dir_all(dir).expect("read already");
        assert_eq!(point as u8, b',');
    });
}

impl Desk {
    async fn new(preview: Option<&str>) -> Desk {
        in_german();
        let dir = tempfile::tempdir().expect("a folder");
        let dirs = Dirs { data: dir.path().join("data"), cache: dir.path().join("cache") };
        let all = ["red.milk", "bad.milk", "blue.milk"].map(|name| (name, preset(name)));
        let presets = made_up(&dirs.data, &all.each_ref().map(|(name, bytes)| (*name, bytes.as_slice())));
        let start = Start { presets, ..Start::new(dirs, "1", FakeKeys::open()) };
        let engine = Engine::start(start).expect("starts");
        let setup = Setup {
            share: None,
            vis: engine.vis.clone(),
            hear: Box::new(|to| {
                to.extend((0..1600).map(|i| (i as f32 * 0.02).sin()));
                (48_000, Duration::ZERO)
            }),
            preview: preview.map(str::to_owned),
            wake: Arc::new(|| ()),
        };
        let shown = Renderer::start(setup);
        shown.set_size(320, 180);
        shown.set_screen(60.0);
        Desk { engine, shown, at: 0, _dir: dir }
    }

    /// The next frame there is.
    fn frame(&mut self) -> Frame {
        let until = Instant::now() + Duration::from_secs(20);
        while Instant::now() < until {
            self.at += 16_667;
            self.shown.refreshed(self.at);
            std::thread::sleep(Duration::from_millis(4));
            assert!(!self.shown.told().failed, "it can't draw here");
            if let Some(frame) = self.shown.frame() {
                return frame;
            }
        }
        panic!("no frame");
    }

    /// A tenth of the way in, which is the border's, once a few more have been drawn.
    fn edge(&mut self) -> [u8; 4] {
        self.pixel(10)
    }

    fn middle(&mut self) -> [u8; 4] {
        self.pixel(2)
    }

    fn pixel(&mut self, part: u32) -> [u8; 4] {
        let last = (0..20).map(|_| self.frame()).last().expect("frames");
        let Picture::Pixels(pixels) = last.picture else { panic!("nothing's shared") };
        assert_eq!(pixels.len(), (last.width * last.height * 4) as usize);
        let at = ((last.height / part * last.width + last.width / part) * 4) as usize;
        pixels[at..at + 4].try_into().expect("four")
    }

    fn on(&self) -> String {
        self.shown.told().preset.expect("one's on")
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn it_draws_passes_over_what_wont_load_and_keeps_what_its_told() {
    assert_eq!(version(), "4.1.8");
    let mut desk = Desk::new(None).await;
    let shade = |[r, _, b, a]: [u8; 4]| {
        assert_eq!(a, 255);
        if r > b { "red.milk" } else { "blue.milk" }
    };
    let now = desk.edge();
    let first = desk.on();
    assert_eq!(shade(now), first, "{now:?}");
    desk.shown.next();
    let now = desk.edge();
    let second = desk.on();
    assert_ne!(first, second);
    assert_eq!(shade(now), second, "{now:?}");
    desk.shown.previous();
    desk.middle();
    assert_eq!(desk.on(), first);
    // The logo's in the middle, over it.
    let plain = desk.middle();
    desk.shown.set_logo(Logo::Circles);
    (0..60).for_each(|_| _ = desk.frame());
    let over = desk.middle();
    assert_ne!(plain, over);
    desk.shown.set_logo(Logo::Eth);
    (0..60).for_each(|_| _ = desk.frame());
    assert!(desk.shown.told().stats.contains("fps"), "{:?}", desk.shown.told());
    // Hidden, it's never back.
    desk.shown.hide();
    desk.middle();
    assert_eq!(desk.on(), second);
    assert!(desk.engine.vis.now().hidden.contains(&first));
    desk.shown.stop();
    let until = Instant::now() + Duration::from_secs(5);
    while !desk.shown.is_over() {
        assert!(Instant::now() < until, "it stops");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_preview_keeps_to_its_one() {
    let mut desk = Desk::new(Some("blue.milk")).await;
    desk.engine.vis.hide("blue.milk");
    desk.middle();
    desk.shown.next();
    desk.middle();
    assert_eq!(desk.on(), "blue.milk");
}
