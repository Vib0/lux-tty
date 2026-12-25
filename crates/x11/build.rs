//! Puts the X server into the program: the file that `LUX_X11` names, which `x11/build.sh` makes.
//! Without it, Lux works but can't show graphical programs.

use std::path::PathBuf;
use std::{env, fs};

fn main() {
    println!("cargo:rerun-if-env-changed=LUX_X11");
    let to = PathBuf::from(env::var_os("OUT_DIR").expect("set by Cargo")).join("x11.tar.gz");
    match env::var_os("LUX_X11").filter(|path| !path.is_empty()) {
        Some(from) => {
            println!("cargo:rerun-if-changed={}", PathBuf::from(&from).display());
            fs::copy(from, to).expect("LUX_X11 names a file");
        }
        None => fs::write(to, []).expect("a place to build in"),
    }
}
