use adw::prelude::*;
use seidr_core::links;
use seidr_i18n::tr;

use crate::{config, preferences::log, state::Kind, whats_new, window::Window};

/// Over whatever's open: Settings, say.
pub fn present(window: &Window) {
    dialog(window.state().kind().is_some_and(Kind::is_limited)).present(Some(window));
}

/// `limited`: a kid's looking, or the guest, and isn't asked to say hello.
fn dialog(limited: bool) -> adw::AboutDialog {
    let dialog = adw::AboutDialog::builder()
        .application_name(config::NAME)
        .application_icon(config::APP_ID)
        .version(config::VERSION)
        .developer_name("Luke Bradshaw")
        .developers(["Claude, Anthropic https://claude.com/claude-code", "Luke Bradshaw https://bradshaw.eu/"])
        .comments(format!("{}\n\n{}", tr!(metainfo_about), tr!(metainfo_credits)))
        .copyright("© 2026 Luke Bradshaw")
        .website(links::WEBSITE)
        .issue_url(links::ISSUES)
        .license_type(gtk::License::Gpl30Only)
        .release_notes(whats_new::about_markup())
        .release_notes_version(config::VERSION)
        .debug_info(log::heading())
        .debug_info_filename("seidr.txt")
        .build();
    if !limited {
        dialog.add_link(tr!(settings_say_hello), links::SAY_HELLO);
    }
    // A name and its address, as AdwAboutDialog reads them.
    let by = |project, author, url| format!("{} {url}", tr!(about_project_by, project, author));
    let learned_from = [
        by("Feishin", "jeffvli", "https://github.com/jeffvli/feishin"),
        by("pychromecast", "Paulus Schoutsen", "https://github.com/home-assistant-libs/pychromecast"),
    ];
    dialog.add_acknowledgement_section(Some(tr!(about_learned_from)), &learned_from.each_ref().map(String::as_str));
    dialog
}
