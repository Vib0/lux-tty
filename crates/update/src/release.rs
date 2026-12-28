//! What a release says about itself, and whether the owner signed it.

use std::fs::File;
use std::io::Read;
use std::path::Path;
use tty_lang::t;

use data_encoding::HEXLOWER;
use ed25519_dalek::{Signature, VerifyingKey};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::Error;

/// The three files of a release for one kind of computer.
#[derive(Debug, PartialEq)]
pub struct Files {
    pub program: &'static str,
    pub manifest: &'static str,
    pub signature: &'static str,
    /// The line that is signed in front of the manifest. It differs for each kind, so that what is
    /// signed for one is refused by the others.
    pub line: &'static str,
}

pub const WINDOWS: Files = Files {
    program: "Lux.exe",
    manifest: "update.toml",
    signature: "update.sig",
    line: "lux update 1",
};

pub const MAC_APPLE_SILICON: Files = Files {
    program: "Lux-mac-apple-silicon.dmg",
    manifest: "Lux-mac-apple-silicon.toml",
    signature: "Lux-mac-apple-silicon.sig",
    line: "lux update 1 Lux-mac-apple-silicon",
};

pub const MAC_INTEL: Files = Files {
    program: "Lux-mac-intel.dmg",
    manifest: "Lux-mac-intel.toml",
    signature: "Lux-mac-intel.sig",
    line: "lux update 1 Lux-mac-intel",
};

impl Files {
    /// Those for the computer this program was built for. On Linux there are none.
    pub fn here() -> Option<&'static Files> {
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("windows", _) => Some(&WINDOWS),
            ("macos", "aarch64") => Some(&MAC_APPLE_SILICON),
            ("macos", "x86_64") => Some(&MAC_INTEL),
            _ => None,
        }
    }
}

/// No program is larger, so a wrong size can't fill the disk.
const LARGEST: u64 = 512 << 20;

/// `update.toml` on Windows, the part of a release that is signed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub version: Version,
    pub size: u64,
    pub sha256: String,
}

impl Manifest {
    pub fn to_text(&self) -> String {
        toml::to_string(self).expect("three plain values")
    }

    pub fn parse(bytes: &[u8]) -> Result<Manifest, Error> {
        str::from_utf8(bytes)
            .ok()
            .and_then(|text| toml::from_str::<Manifest>(text).ok())
            .filter(|m| m.size <= LARGEST)
            .ok_or_else(|| Error::Answer(t("a release that can't be read").into()))
    }
}

/// A newer version, signed by the owner.
#[derive(Clone, Debug)]
pub struct Update {
    pub version: Version,
    pub size: u64,
    pub sha256: String,
    /// GitHub's number of the program's file.
    pub asset: u64,
}

/// What is signed: the manifest, and what it is for. A signature made for something else with the
/// same key never fits.
pub fn message(files: &Files, manifest: &[u8]) -> Vec<u8> {
    [files.line.as_bytes(), b"\n", manifest].concat()
}

/// Reads a manifest, but only one that one of `keys` signed.
pub fn verify(
    keys: &[[u8; 32]],
    files: &Files,
    manifest: &[u8],
    signature: &[u8],
) -> Result<Manifest, Error> {
    let signature = HEXLOWER
        .decode(signature.trim_ascii())
        .ok()
        .and_then(|bytes| Signature::from_slice(&bytes).ok())
        .ok_or(Error::NotGenuine)?;
    let message = message(files, manifest);
    let genuine = keys.iter().any(|key| {
        VerifyingKey::from_bytes(key).is_ok_and(|k| k.verify_strict(&message, &signature).is_ok())
    });
    if !genuine {
        return Err(Error::NotGenuine);
    }
    Manifest::parse(manifest)
}

/// The size of a file and its SHA-256.
pub fn digest(path: &Path) -> std::io::Result<(u64, String)> {
    let mut file = File::open(path)?;
    let (mut hash, mut size) = (Sha256::new(), 0);
    let mut part = vec![0; 1 << 16];
    loop {
        match file.read(&mut part)? {
            0 => return Ok((size, HEXLOWER.encode(&hash.finalize()))),
            n => {
                hash.update(&part[..n]);
                size += n as u64;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::{Signer, SigningKey};

    use super::*;

    const TEXT: &[u8] = b"version = \"1.2.3\"\nsize = 5\nsha256 = \"ab\"\n";

    fn signed(key: &SigningKey, bytes: &[u8]) -> String {
        HEXLOWER.encode(&key.sign(bytes).to_bytes())
    }

    #[test]
    fn only_what_the_owner_signed_counts() {
        let key = SigningKey::from_bytes(&[7; 32]);
        let other = SigningKey::from_bytes(&[8; 32]);
        let keys = [key.verifying_key().to_bytes()];
        let good = signed(&key, &message(&WINDOWS, TEXT));
        let read = verify(&keys, &WINDOWS, TEXT, format!("{good}\n").as_bytes()).unwrap();
        assert_eq!(read.version, Version::new(1, 2, 3));

        let refused = |keys: &[[u8; 32]], text: &[u8], signature: &str| {
            let result = verify(keys, &WINDOWS, text, signature.as_bytes());
            assert!(matches!(result, Err(Error::NotGenuine)), "{result:?}");
        };
        refused(&keys, TEXT, &signed(&other, &message(&WINDOWS, TEXT)));
        refused(&keys, &TEXT.to_ascii_uppercase(), &good);
        // The right key, but not for an update.
        refused(&keys, TEXT, &signed(&key, TEXT));
        refused(&keys, TEXT, "");
        refused(&keys, TEXT, &good[2..]);
        refused(&[], TEXT, &good);
    }

    #[test]
    fn a_signature_counts_for_one_kind_of_computer() {
        let key = SigningKey::from_bytes(&[7; 32]);
        let keys = [key.verifying_key().to_bytes()];
        let kinds = [&WINDOWS, &MAC_APPLE_SILICON, &MAC_INTEL];
        for made_for in kinds {
            let signature = signed(&key, &message(made_for, TEXT));
            for here in kinds {
                let result = verify(&keys, here, TEXT, signature.as_bytes());
                assert_eq!(result.is_ok(), made_for == here);
            }
        }
    }
}
