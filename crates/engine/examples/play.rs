//! Plays music from the throwaway Navidrome with no window, to try the player against a server that misbehaves
//! (docs/TESTING.md). It says what happens, and how much of a processor it took.
//!
//! `play http://10.77.0.1:PORT "songs Dimma|Källan" "wait 5" "seek 60" next pause play "save on" "wait 10"`

use std::time::{Duration, Instant};

use seidr_core::server::{AccountId, Login};
use seidr_engine::session::Who;
use seidr_engine::sound::{How, Item, Line, Player, Repeat};
use seidr_engine::testing::FakeKeys;
use seidr_engine::{Dirs, Engine, Setup};

/// Seconds of processor time so far, all threads.
fn used() -> f64 {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let ticks: f64 = stat.split(' ').skip(13).take(2).filter_map(|t| t.parse::<f64>().ok()).sum();
    ticks / 100.0
}

/// What the engine logs, among the rest.
struct Said;

impl log::Log for Said {
    fn enabled(&self, m: &log::Metadata<'_>) -> bool {
        m.target().starts_with("seidr")
    }

    fn log(&self, r: &log::Record<'_>) {
        if self.enabled(r.metadata()) {
            println!("         [{}] {}", r.target(), r.args());
        }
    }

    fn flush(&self) {}
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    log::set_logger(&Said).map_err(|e| e.to_string())?;
    log::set_max_level(log::LevelFilter::Debug);
    let mut args = std::env::args().skip(1);
    let url = args.next().ok_or("which server?")?;
    let home = std::env::temp_dir().join(format!("seidr-play-{}", std::process::id()));
    let dirs = Dirs { data: home.join("data"), cache: home.join("cache") };
    let engine =
        Engine::start(Setup { app_id: "eu.bradshaw.Seidr.Play".into(), ..Setup::new(dirs, "play", FakeKeys::open()) })?;
    engine.sit(Who::account(AccountId::new("main", "alice"), Login::new(url, "alice", "seidr")));
    let client = engine.client()?;
    let sound = engine.sound.clone();
    let runtime = tokio::runtime::Runtime::new()?;
    let began = Instant::now();
    let mut news = sound.news();
    std::thread::spawn(move || {
        while let Ok(n) = news.blocking_recv() {
            println!("{:7.2}  {n:?}", began.elapsed().as_secs_f64());
        }
    });
    for order in args {
        let (word, rest) = order.split_once(' ').unwrap_or((&order, ""));
        println!("{:7.2}> {order}", began.elapsed().as_secs_f64());
        match word {
            "songs" => {
                let mut items = vec![];
                for title in rest.split('|') {
                    let found = runtime.block_on(client.strict.search(title, (0, 0, 20)))?.into_inner();
                    let song = found.song.into_iter().find(|s| s.title == title).ok_or("no such song")?;
                    println!("         {title} is {}", song.id);
                    items.push(Item { key: title.into(), song: song.id, ..Item::default() });
                }
                let line = Line { items: items.into(), repeat: Repeat::Off, client: Some(client.clone()) };
                sound.load(line, 0, 0.0, true);
            }
            "wait" => {
                let (cpu, from) = (used(), Instant::now());
                std::thread::sleep(Duration::from_secs_f64(rest.parse()?));
                let share = (used() - cpu) / from.elapsed().as_secs_f64() * 100.0;
                let spot = sound.spot().map(|s| format!("{} at {:.2}", s.key, s.at)).unwrap_or_default();
                let online = engine.status.online();
                println!("         {spot}, {share:.1}% of a processor, online: {online}, {:?}", *sound.now().borrow());
            }
            "seek" => sound.seek(rest.parse()?),
            "next" => sound.next(),
            "play" => sound.play(How::Fade),
            "pause" => sound.pause(How::Fade),
            "save" => sound.quality.set_save(rest == "on"),
            "others" => sound.set_pause_for_others(rest == "on"),
            "metered" => engine.set_network(true, rest == "on"),
            _ => return Err(format!("{order}?").into()),
        }
    }
    Ok(())
}
