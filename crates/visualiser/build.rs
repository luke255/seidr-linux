//! Finds projectM: where tools/projectm.sh built it, or beside the app in a Flatpak (build-aux/projectm-module.yml).

fn main() {
    println!("cargo:rerun-if-env-changed=SEIDR_PROJECTM");
    if let Ok(at) = std::env::var("SEIDR_PROJECTM") {
        println!("cargo:rustc-link-search=native={at}/lib");
        println!("cargo:rustc-link-arg=-Wl,-rpath,{at}/lib");
        // For what's linked with this: crates/app/build.rs.
        println!("cargo:lib={at}/lib");
    } else {
        // The linker isn't told of a Flatpak's own place, though what it links is looked for there.
        println!("cargo:rustc-link-search=native=/app/lib");
    }
    println!("cargo:rustc-link-lib=dylib=projectM-4");
    println!("cargo:rustc-link-lib=dylib=EGL");
}
