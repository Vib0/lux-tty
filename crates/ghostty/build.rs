//! Links libghostty-vt: `GHOSTTY_VT_DIR` when set, else the library vendored for the target.

use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-env-changed=GHOSTTY_VT_DIR");
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap();
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap();
    let dir = env::var_os("GHOSTTY_VT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
            root.join("../../vendor/ghostty-vt")
                .join(format!("{arch}-{os}"))
        });
    if !dir.join("libghostty-vt.a").exists() {
        panic!(
            "no libghostty-vt.a in {}. Build libghostty-vt 1.x for this target and point \
             GHOSTTY_VT_DIR at the folder that holds it (see README.md).",
            dir.display()
        );
    }
    println!(
        "cargo:rerun-if-changed={}",
        dir.join("libghostty-vt.a").display()
    );
    println!("cargo:rustc-link-search=native={}", dir.display());
    println!("cargo:rustc-link-lib=static=ghostty-vt");
    if os == "windows" {
        println!("cargo:rustc-link-lib=ntdll");
    }
}
