//! Updates from the releases of a public GitHub repository.
//!
//! A release only counts if it is signed with the owner's key, so a file that was changed on its way
//! is not installed. `SECURITY.md` says who has the key, and what that means.
//!
//! Every call here blocks, so make them away from the window.

mod github;
mod install;
mod installed;
mod keep;
#[cfg(target_os = "macos")]
mod mac;
mod release;

use std::fmt;
use std::path::PathBuf;
use tty_lang::{t, tf};

pub use github::{Github, Source};
pub use install::{install, installed, start, tidy};
pub use installed::note_version;
pub use keep::{protect, unprotect};
pub use release::{
    Files, MAC_APPLE_SILICON, MAC_INTEL, Manifest, Update, WINDOWS, digest, message,
};
pub use semver::Version;

#[derive(Debug)]
pub enum Error {
    /// Too many questions came from this address.
    Busy,
    /// The repository or the release is not there.
    Gone,
    /// GitHub could not be reached.
    Network(String),
    /// GitHub answered something else than expected.
    Answer(String),
    /// Not signed with the owner's key, or changed since.
    NotGenuine,
    Stopped,
    /// The folder of the program can't be written to.
    Folder(PathBuf),
    /// A Mac runs the program from the disk image, or from the read-only copy it makes of a
    /// download that was never moved.
    Unmoved,
    /// macOS keeps apps from changing others, and took this for it.
    Blocked,
    /// The new version is genuine, but does not run here. Nothing was changed.
    Unfit(String),
    /// The new program could not take its place, and the old one could not go back.
    Stranded {
        old: PathBuf,
        program: PathBuf,
    },
    Io(std::io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Busy => f.write_str(t("GitHub wants a break. Try again in an hour")),
            Error::Gone => f.write_str(t("GitHub does not have the updates any more")),
            Error::Network(e) => f.write_str(&tf!("GitHub can't be reached. {e}", e)),
            Error::Answer(e) => f.write_str(&tf!("GitHub gave an unexpected answer: {e}", e)),
            Error::NotGenuine => f.write_str(t("Invalid update signature. Not installed")),
            Error::Stopped => f.write_str(t("Stopped")),
            Error::Folder(path) => f.write_str(&tf!("Program folder is read-only. Move it out of {path}", path = path.display())),
            Error::Unmoved => f.write_str(t("Move Lux to Applications and reopen it to update")),
            Error::Blocked => f.write_str(
                t("Blocked by macOS. Allow Lux in System Settings, Privacy & Security, App Management"),
            ),
            Error::Unfit(e) => f.write_str(&tf!("The new version does not run here. Not installed. {e}", e)),
            Error::Stranded { old, program } => f.write_str(&tf!("Update failed and the program was not restored. Update again before closing Lux, \
                 or rename {old} to {file_name}", old = old.display(), file_name = program.file_name().unwrap_or_default().display())),
            Error::Io(e) => f.write_str(&tf!("The update could not be saved. {e}", e)),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Error {
        Error::Io(e)
    }
}
