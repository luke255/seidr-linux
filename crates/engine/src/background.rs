//! Asking the desktop to let Seiðr carry on with its window closed. Only a Flatpak has to.

use std::path::Path;

use ashpd::desktop::background::{Background, BackgroundProxy, SetStatusOptions};

pub fn is_sandboxed() -> bool {
    Path::new("/.flatpak-info").exists()
}

/// Whether it may. The desktop asks the user at most once and remembers what they said, so this can be asked each time.
/// Where there's nobody to ask, nobody minds.
///
/// `at_login`: start by itself when they log in, with no window (`seidr --background`). Asking without it undoes that.
pub async fn ask(reason: &str, at_login: bool) -> bool {
    if !is_sandboxed() {
        return true;
    }
    let asked = async {
        let ask = Background::request().reason(reason).auto_start(at_login);
        ask.command(["seidr", "--background"]).send().await?.response()
    };
    match asked.await {
        Ok(answer) => answer.run_in_background(),
        Err(ashpd::Error::Response(_)) => false,
        Err(e) => {
            log::warn!("can't ask to run in the background: {e}");
            true
        }
    }
}

/// What it says beside Seiðr in the desktop's list of apps in the background.
pub async fn say(status: &str) {
    if !is_sandboxed() {
        return;
    }
    // The portal takes 96 characters.
    let status: String = status.chars().take(96).collect();
    let said =
        async { BackgroundProxy::new().await?.set_status(SetStatusOptions::default().set_message(&status)).await };
    if let Err(e) = said.await {
        log::info!("the background status wasn't set: {e}");
    }
}
