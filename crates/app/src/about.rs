use seidr_i18n::tr;

use crate::{config, whats_new};

pub fn dialog() -> adw::AboutDialog {
    let dialog = adw::AboutDialog::builder()
        .application_name(config::NAME)
        .application_icon(config::APP_ID)
        .version(config::VERSION)
        .developer_name("Luke Bradshaw")
        .developers(["Claude, Anthropic https://claude.com/claude-code", "Luke Bradshaw https://bradshaw.eu/"])
        .comments(format!("{}\n\n{}", tr!(metainfo_about), tr!(metainfo_credits)))
        .copyright("© 2026 Luke Bradshaw")
        .license_type(gtk::License::Gpl30Only)
        .release_notes(whats_new::about_markup())
        .release_notes_version(config::VERSION)
        .build();
    // A name and its address, as AdwAboutDialog reads them.
    let by = |project, author, url| format!("{} {url}", tr!(about_project_by, project, author));
    let learned_from = [
        by("Feishin", "jeffvli", "https://github.com/jeffvli/feishin"),
        by("pychromecast", "Paulus Schoutsen", "https://github.com/home-assistant-libs/pychromecast"),
    ];
    dialog.add_acknowledgement_section(Some(tr!(about_learned_from)), &learned_from.each_ref().map(String::as_str));
    dialog
}
