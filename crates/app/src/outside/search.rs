//! Playlists and albums in the desktop's own search: type a name in Activities, press Enter and it plays.

use std::cell::RefCell;
use std::collections::HashMap;

use adw::prelude::*;
use gtk::{gio, glib};
use seidr_core::by_name::{Listed, matches};
use seidr_core::stock::Stock;
use seidr_engine::Engine;
use seidr_i18n::tr;

use super::by_name::{begin, let_in, stock};
use crate::backend;

const XML: &str = r#"<node><interface name="org.gnome.Shell.SearchProvider2">
<method name="GetInitialResultSet"><arg type="as" direction="in"/><arg type="as" direction="out"/></method>
<method name="GetSubsearchResultSet"><arg type="as" direction="in"/><arg type="as" direction="in"/><arg type="as" direction="out"/></method>
<method name="GetResultMetas"><arg type="as" direction="in"/><arg type="aa{sv}" direction="out"/></method>
<method name="ActivateResult"><arg type="s" direction="in"/><arg type="as" direction="in"/><arg type="u" direction="in"/></method>
<method name="LaunchSearch"><arg type="as" direction="in"/><arg type="u" direction="in"/></method>
</interface></node>"#;
/// Of each kind. The desktop shows five or so in all.
const MOST: usize = 5;

#[derive(Clone)]
struct Found {
    name: String,
    about: String,
    cover: Option<String>,
}

thread_local! {
    /// What was found lately, for when the desktop asks what to show of it.
    static FOUND: RefCell<HashMap<String, Found>> = RefCell::default();
}

/// Where `data/search-provider.ini.in` says it is. It has to be there before the application has its name.
pub fn export(app: &adw::Application, connection: &gio::DBusConnection, path: &str) -> Result<(), glib::Error> {
    let node = gio::DBusNodeInfo::for_xml(XML)?;
    let interface = node.lookup_interface("org.gnome.Shell.SearchProvider2").expect("it's in there");
    let app = app.downgrade();
    let call = move |_, _: Option<&str>, _: &str, _: Option<&str>, method: &str, args: glib::Variant, back| {
        let Some(app) = app.upgrade() else { return };
        let method = method.to_owned();
        glib::spawn_future_local(async move {
            // Started only for this, it mustn't quit half-way.
            let _here = app.hold();
            answer(&app, &method, &args, back).await;
        });
    };
    connection.register_object(&format!("{path}/SearchProvider"), &interface).method_call(call).build()?;
    Ok(())
}

async fn answer(app: &adw::Application, method: &str, args: &glib::Variant, back: gio::DBusMethodInvocation) {
    let words = |n: usize| args.child_value(n).get::<Vec<String>>().unwrap_or_default();
    let engine = backend::engine().ok();
    match method {
        "GetInitialResultSet" | "GetSubsearchResultSet" => {
            let words = words(args.n_children() - 1);
            let found = match &engine {
                Some(engine) if let_in(engine).await => find(engine, &words).await,
                _ => vec![],
            };
            back.return_value(Some(&(found,).to_variant()));
        }
        "GetResultMetas" => {
            let mut metas = vec![];
            for id in words(0) {
                let Some(found) = FOUND.with_borrow(|f| f.get(&id).cloned()) else { continue };
                let meta = glib::VariantDict::new(None);
                meta.insert("id", &id);
                meta.insert("name", &found.name);
                meta.insert("description", &found.about);
                if let Some(icon) = icon(engine.as_deref(), found.cover).await {
                    meta.insert_value("icon", &icon);
                }
                metas.push(meta.end());
            }
            let metas = glib::Variant::array_from_iter_with_type(glib::VariantTy::VARDICT, metas);
            back.return_value(Some(&glib::Variant::tuple_from_iter([metas])));
        }
        "ActivateResult" => {
            back.return_value(None);
            app.activate();
            if let (Some(engine), Some(id)) = (engine, args.child_value(0).get::<String>())
                && let_in(&engine).await
            {
                start(&engine, &id).await;
            }
        }
        _ => {
            back.return_value(None);
            app.activate();
            if let Some(window) = app.active_window() {
                WidgetExt::activate_action(&window, "win.search", None).ok();
            }
        }
    }
}

async fn icon(engine: Option<&Engine>, cover: Option<String>) -> Option<glib::Variant> {
    let (engine, cover) = (engine?, cover?);
    let (files, who) = (engine.cover_files.clone(), engine.in_use().borrow().now().cloned()?);
    let file = engine.spawn(async move { files.get(&who, &cover).await }).await?;
    gio::FileIcon::new(&gio::File::for_path(file)).serialize()
}

/// Playlists, built-in ones, then albums.
async fn find(engine: &Engine, words: &[String]) -> Vec<String> {
    let mut found = vec![];
    let playlists = engine.library.playlists().borrow().clone().unwrap_or_default();
    // Choosing one plays it, which a folder that only keeps its playlists together doesn't.
    let folders = engine.library.folders().borrow().clone();
    let wrapped = engine.library.wrapped().borrow().clone();
    let all = playlists.iter().chain(wrapped.iter().map(|w| &w.playlist));
    for p in all.filter(|p| matches(&p.name, words) && !folders.is_plain(&p.id)).take(MOST) {
        let about = tr!(library_playlist).to_owned();
        found.push((format!("pl:{}", p.id), Found { name: p.name.clone(), about, cover: p.cover_art.clone() }));
    }
    for (which, title) in stock(engine).into_iter().filter(|(_, title)| matches(title, words)) {
        let about = tr!(library_playlist).to_owned();
        found.push((format!("st:{}", which.key()), Found { name: title.into(), about, cover: None }));
    }
    let (library, words) = (engine.library.clone(), words.join(" "));
    let albums = engine.spawn(async move { library.find_soon(&words).await }).await.album;
    for a in albums.into_iter().take(MOST) {
        let artist = a.artist.unwrap_or_default();
        let about = tr!(search_kind_album_by, artist).to_string();
        found.push((format!("al:{}", a.id), Found { name: a.name, about, cover: a.cover_art }));
    }
    let ids = found.iter().map(|(id, _)| id.clone()).collect();
    FOUND.set(found.into_iter().collect());
    ids
}

async fn start(engine: &Engine, id: &str) {
    let Some((kind, id)) = id.split_once(':') else { return };
    let (library, stock, id) = (engine.library.clone(), stock(engine), id.to_owned());
    let listed = match kind {
        "pl" => Some(Listed::Playlist(id.clone())),
        "st" => Stock::of(&id).map(Listed::Stock),
        _ => None,
    };
    let it = engine.spawn(async move {
        match listed {
            Some(listed) => library.listed_songs(&listed, &stock).await,
            None => library.album_songs(&id).await,
        }
    });
    if let Some(it) = it.await {
        begin(engine, it);
    }
}
