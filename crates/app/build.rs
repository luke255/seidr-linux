//! Settles which app this is (`APP_ID`, `DEVEL`) and packs its GResources.

use std::{env, fs};

fn main() {
    // data/app-id is the one place the id is written; anything not built with SEIDR_PROFILE=release is the
    // development app. crates/xtask reads both the same way.
    println!("cargo:rerun-if-changed=../../data/app-id");
    println!("cargo:rerun-if-env-changed=SEIDR_PROFILE");
    let id = fs::read_to_string("../../data/app-id").expect("data/app-id");
    let devel = env::var("SEIDR_PROFILE").as_deref() != Ok("release");
    println!("cargo:rustc-env=APP_ID={}{}", id.trim(), if devel { ".Devel" } else { "" });
    println!("cargo:rustc-check-cfg=cfg(devel)");
    if devel {
        println!("cargo:rustc-cfg=devel");
    }
    glib_build_tools::compile_resources(&["resources"], "resources/seidr.gresource.xml", "seidr.gresource");
}
