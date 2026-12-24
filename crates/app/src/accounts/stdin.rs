//! A development build signs in from JSON on standard input, for tests: `seidr --account < file`. It goes the way the
//! login form does, and a password never shows in the list of processes. Release builds don't have it.

use std::io::Read;

use gtk::glib;
use seidr_core::server::Login;
use seidr_engine::accounts::NotIn;
use serde::Deserialize;

use crate::backend;

pub const OPTION: &str = "--account";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Asked {
    cmd: String,
    url: String,
    username: String,
    password: String,
    kid_of: Option<String>,
    #[serde(default)]
    guest: bool,
}

/// Once the engine's there. Says `account: OK`, or `account: FAILED` and why.
pub fn read() {
    let mut json = String::new();
    let asked = std::io::stdin().take(64 * 1024).read_to_string(&mut json).map_err(|e| e.to_string());
    let asked = asked.and_then(|_| serde_json::from_str::<Asked>(&json).map_err(|e| e.to_string()));
    drop(json);
    glib::spawn_future_local(async move {
        let done = match asked {
            Ok(asked) => go(asked).await,
            Err(e) => Err(e),
        };
        match done {
            Ok(()) => println!("account: OK"),
            Err(e) => println!("account: FAILED {e}"),
        }
    });
}

async fn go(asked: Asked) -> Result<(), String> {
    let engine = backend::engine().map_err(|e| e.to_string())?;
    let mut login = Login::new(asked.url, asked.username, asked.password);
    match asked.cmd.as_str() {
        "signin" => {}
        // Refused by the engine until kids' rules are there (job B6).
        "add-kid" => (login.kid_of, login.guest) = (asked.kid_of, asked.guest),
        other => return Err(format!("no such cmd: {other}")),
    }
    engine.accounts.sign_in(login, false).await.map_err(|e| match e {
        NotIn::Failed { error, .. } => error.to_string(),
        NotIn::Exposed => "plain http over the internet".into(),
        NotIn::Left => "something else was chosen".into(),
    })
}
