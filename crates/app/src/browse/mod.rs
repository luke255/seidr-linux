//! The pages of what's on the server: Home, Library, Search, and an album's, artist's and playlist's.

pub mod a_to_z;
mod album;
mod artist;
mod collection;
pub mod featured;
mod full_art;
mod home;
mod library;
pub mod line;
mod news;
mod orders;
pub mod pictures;
pub mod play;
mod playlist;
mod search;
pub mod songs;
mod sonic;
mod star;
mod wrapped_folder;

use std::cell::RefCell;

use gtk::glib;
use seidr_engine::watch;

pub use album::album;
pub use artist::artist;
pub use home::home;
pub use library::library;
pub use orders::usual_order_row;
pub use playlist::{playlist, stock};
pub use search::search;
pub use wrapped_folder::wrapped_folder;

/// Something under way on this thread, for as long as it's kept.
pub struct Held(glib::JoinHandle<()>);

impl Held {
    /// Until it ends by itself.
    pub fn for_good(self) {
        std::mem::forget(self);
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub fn go(work: impl Future<Output = ()> + 'static) -> Held {
    Held(glib::spawn_future_local(work))
}

/// Tells `f` what there is now, and each time that changes.
pub fn follow<T: Clone + 'static>(mut news: watch::Receiver<T>, f: impl Fn(T) + 'static) -> Held {
    go(async move {
        loop {
            let now = news.borrow_and_update().clone();
            f(now);
            if news.changed().await.is_err() {
                return;
            }
        }
    })
}

/// What a page keeps going for as long as it's there, and its load, of which there's one: a newer one takes its place.
#[derive(Default)]
pub struct Going {
    load: RefCell<Option<Held>>,
    all: RefCell<Vec<Held>>,
}

impl Going {
    pub fn keep(&self, held: Held) {
        self.all.borrow_mut().push(held);
    }

    pub fn load(&self, work: impl Future<Output = ()> + 'static) {
        self.load.replace(Some(go(work)));
    }
}
