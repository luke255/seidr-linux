//! The language as a program finds it at start: this test runs itself again with other environments.

use seidr_i18n::{compare_names, init, tr};
use std::process::Command;

const VARS: [&str; 5] = ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG", "LOCPATH"];

#[test]
#[ignore = "run by the tests below"]
fn say() {
    // The text first, from another thread, with nothing set up: no order of starting can give English by mistake.
    let title = std::thread::spawn(|| tr!(settings_title)).join().expect("a thread");
    println!("said: {} | {title} | {:?}", init(), compare_names("Åsa", "Zara"));
}

fn started_with(vars: &[(&str, &str)]) -> String {
    let mut child = Command::new(std::env::current_exe().expect("this program"));
    child.args(["--ignored", "--exact", "say", "--nocapture"]);
    for var in VARS {
        child.env_remove(var);
    }
    let out = child.envs(vars.iter().copied()).output().expect("running it");
    let text = String::from_utf8(out.stdout).expect("UTF-8");
    let said = text.lines().find_map(|l| l.split_once("said: ")).unwrap_or_else(|| panic!("{vars:?}: {text}"));
    said.1.to_owned()
}

#[test]
fn a_program_starts_in_the_readers_language() {
    for (vars, expected) in [
        (&[("LANG", "en_GB.UTF-8"), ("LANGUAGE", "fr")][..], "fr | Paramètres | Less"),
        (&[("LANG", "es_MX.UTF-8")], "es_419 | Configuración | Less"),
        (&[("LANG", "es_ES.UTF-8")], "es | Ajustes | Less"),
        (&[("LANG", "zh_HK.UTF-8")], "zh_TW | 設定 | Less"),
        (&[("LANG", "sv_SE.UTF-8")], "sv | Inställningar | Greater"),
        // A C library with no locales at all makes no difference.
        (&[("LANG", "de_DE.UTF-8"), ("LOCPATH", "/nonexistent")], "de | Einstellungen | Less"),
    ] {
        assert_eq!(started_with(vars), expected, "{vars:?}");
    }
}

#[test]
fn with_no_locale_it_still_works() {
    for vars in [&[][..], &[("LANG", "C")], &[("LC_ALL", "POSIX")], &[("LANG", "nonsense")]] {
        assert_eq!(started_with(vars), "en | Settings | Less", "{vars:?}");
    }
}
