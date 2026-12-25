//! Settles which app this is (`APP_ID`, `DEVEL`) and packs its GResources.

use std::{env, fs, process::Command};

fn main() {
    // data/app-id is the one place the id is written; anything not built with SEIDR_PROFILE=release is the
    // development app. crates/xtask reads both the same way.
    println!("cargo:rerun-if-changed=../../data/app-id");
    println!("cargo:rerun-if-env-changed=SEIDR_PROFILE");
    let id = fs::read_to_string("../../data/app-id").expect("data/app-id");
    let devel = env::var("SEIDR_PROFILE").as_deref() != Ok("release");
    // The one for pictures has its own files and settings.
    let which = match env::var_os("CARGO_FEATURE_DEMO") {
        Some(_) => ".Demo",
        None if devel => ".Devel",
        None => "",
    };
    println!("cargo:rustc-env=APP_ID={}{which}", id.trim());
    println!("cargo:rustc-check-cfg=cfg(devel)");
    if devel {
        println!("cargo:rustc-cfg=devel");
    }
    // Where projectM is, unless it's in the system's own place, as in a Flatpak (crates/visualiser/build.rs).
    if let Ok(at) = env::var("DEP_PROJECTM_4_LIB") {
        println!("cargo:rustc-link-arg=-Wl,-rpath,{at}");
    }
    println!("cargo:rustc-env=BUILD={}", commit().unwrap_or_default());
    glib_build_tools::compile_resources(&["resources"], "resources/seidr.gresource.xml", "seidr.gresource");
}

/// Which commit it's built from, where there's a repository. A Flatpak has its own to go by.
fn commit() -> Option<String> {
    let git = |args: &[&str]| {
        let out = Command::new("git").args(args).output().ok().filter(|o| o.status.success())?;
        Some(String::from_utf8(out.stdout).ok()?.trim().to_owned())
    };
    println!("cargo:rerun-if-changed={}", git(&["rev-parse", "--git-path", "logs/HEAD"])?);
    git(&["rev-parse", "--short=12", "HEAD"])
}
