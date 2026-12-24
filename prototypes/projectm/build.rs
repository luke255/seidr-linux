fn main() {
    // Both builds have the same soname; LD_LIBRARY_PATH picks one at run time.
    let d = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    println!("cargo:rustc-link-search=native={d}/build/prefix-gl/lib");
    println!("cargo:rustc-link-lib=dylib=projectM-4");
    println!("cargo:rustc-link-lib=dylib=EGL");
    // For the interposing experiment: libprojectM's own glBindFramebuffer calls resolve to ours.
    println!("cargo:rustc-link-arg-bins=-Wl,--export-dynamic-symbol=glBindFramebuffer");
}
