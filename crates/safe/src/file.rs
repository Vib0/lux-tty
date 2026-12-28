//! The file: a header in the clear, then the sealed block.
//!
//! ```text
//! magic    8  "BERTHSAF", or "TTYSETUP" for a setup to take along
//! version  1  1
//! memory   4  Argon2id cost, little endian: KiB
//! passes   4
//! lanes    4
//! salt    16
//! nonce   24  new for every save
//! sealed  ..  XChaCha20-Poly1305, with all of the above as associated data
//! ```

use std::fs;
use std::io::{Read, Write};
use std::path::Path;
use tty_lang::{t, tf};

use argon2::{Algorithm, Argon2, Block, Params, Version};
use chacha20poly1305::aead::{AeadInOut, KeyInit};
use chacha20poly1305::{Tag, XChaCha20Poly1305, XNonce};
use zeroize::Zeroizing;

use crate::guard::Key;
use crate::{Account, AccountId, Error, Place};

/// What a file begins with. It is sealed in like the rest of the header, so one kind of file can't
/// be passed off as the other.
pub type Magic = &'static [u8; 8];
pub const SAFE: Magic = b"BERTHSAF";
pub const SETUP: Magic = b"TTYSETUP";
const VERSION: u8 = 1;
const SALT: usize = 16;
const NONCE: usize = 24;
const TAG: usize = 16;
/// Up to and without the nonce.
const FIXED: usize = 8 + 1 + 12 + SALT;
const HEADER: usize = FIXED + NONCE;

/// Four times the memory RFC 9106 recommends where 2 GiB is too much.
const COST: Cost = Cost {
    memory: 256 * 1024,
    passes: 3,
    lanes: 4,
};
/// Sealed text is filled up to a multiple of this, so the file's size says little.
const BLOCK: usize = 4096;
const LARGEST: u64 = 64 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cost {
    memory: u32,
    passes: u32,
    lanes: u32,
}

impl Cost {
    /// Refuses less than the app ever writes, and more than a computer can do.
    fn is_sane(self) -> bool {
        (COST.memory..=4 << 20).contains(&self.memory)
            && (COST.passes..=100).contains(&self.passes)
            && (1..=64).contains(&self.lanes)
    }
}

pub fn random<const N: usize>() -> Result<[u8; N], Error> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|e| Error::System(e.to_string()))?;
    Ok(bytes)
}

pub struct Header {
    magic: Magic,
    cost: Cost,
    salt: [u8; SALT],
}

impl Header {
    pub fn new(magic: Magic) -> Result<Header, Error> {
        Ok(Header {
            magic,
            cost: COST,
            salt: random()?,
        })
    }

    pub fn read(magic: Magic, bytes: &[u8]) -> Result<Header, Error> {
        if bytes.len() < HEADER + TAG || !bytes.starts_with(magic) {
            return Err(Error::NotASafe);
        }
        if bytes[8] != VERSION {
            return Err(Error::TooNew);
        }
        let number = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().expect("4 bytes"));
        let cost = Cost {
            memory: number(9),
            passes: number(13),
            lanes: number(17),
        };
        if !cost.is_sane() {
            return Err(Error::NotASafe);
        }
        let salt = bytes[21..FIXED].try_into().expect("16 bytes");
        Ok(Header { magic, cost, salt })
    }

    fn write(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(self.magic);
        out.push(VERSION);
        for number in [self.cost.memory, self.cost.passes, self.cost.lanes] {
            out.extend_from_slice(&number.to_le_bytes());
        }
        out.extend_from_slice(&self.salt);
    }

    pub fn key(&self, master: &str) -> Result<Key, Error> {
        let mut key = Key::empty();
        derive(self.cost, master.as_bytes(), &self.salt, key.bytes_mut())?;
        Ok(key)
    }
}

fn derive(cost: Cost, master: &[u8], salt: &[u8], out: &mut [u8]) -> Result<(), Error> {
    let failed = |e: argon2::Error| Error::System(tf!("The key could not be made: {e}", e));
    let params = Params::new(cost.memory, cost.passes, cost.lanes, Some(out.len()));
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params.map_err(failed)?);
    // The working memory leads to the key as well, and the library would leave it as it is.
    let mut memory = Zeroizing::new(Vec::new());
    let count = argon.params().block_count();
    if memory.try_reserve_exact(count).is_err() {
        return Err(Error::System(
            t("Not enough memory to open the safe").into(),
        ));
    }
    memory.resize(count, Block::default());
    argon
        .hash_password_into_with_memory(master, salt, out, memory.as_mut_slice())
        .map_err(failed)
}

pub struct Record {
    pub account: Account,
    pub password: Zeroizing<String>,
}

pub fn seal(header: &Header, key: &Key, records: &[Record]) -> Result<Vec<u8>, Error> {
    seal_bytes(header, key, encode("", records)?)
}

/// `about` goes in front of the records.
pub fn seal_setup(
    header: &Header,
    key: &Key,
    about: &str,
    records: &[Record],
) -> Result<Vec<u8>, Error> {
    seal_bytes(header, key, encode(about, records)?)
}

fn seal_bytes(header: &Header, key: &Key, mut text: Zeroizing<Vec<u8>>) -> Result<Vec<u8>, Error> {
    let mut out = Vec::with_capacity(HEADER + text.len() + TAG);
    header.write(&mut out);
    // 192 random bits never repeat in practice, however often a safe is saved.
    let nonce: [u8; NONCE] = random()?;
    out.extend_from_slice(&nonce);
    let cipher = XChaCha20Poly1305::new(key.bytes().into());
    let tag = cipher
        .encrypt_inout_detached(&XNonce::from(nonce), &out, text.as_mut_slice().into())
        .map_err(|_| Error::TooLong)?;
    out.extend_from_slice(&text);
    out.extend_from_slice(&tag);
    Ok(out)
}

pub fn unseal(bytes: &[u8], key: &Key) -> Result<Vec<Record>, Error> {
    decode(&unseal_bytes(bytes, key)?).ok_or(Error::NotASafe)
}

pub fn unseal_setup(bytes: &[u8], key: &Key) -> Result<(Zeroizing<String>, Vec<Record>), Error> {
    let text = unseal_bytes(bytes, key)?;
    let mut left = text.as_slice();
    let about = string(&mut left).map(|about| Zeroizing::new(about.to_owned()));
    about.zip(decode(left)).ok_or(Error::NotASafe)
}

fn unseal_bytes(bytes: &[u8], key: &Key) -> Result<Zeroizing<Vec<u8>>, Error> {
    if bytes.len() < HEADER + TAG {
        return Err(Error::NotASafe);
    }
    let (header, rest) = bytes.split_at(HEADER);
    let (sealed, tag) = rest.split_at(rest.len() - TAG);
    let nonce: [u8; NONCE] = header[FIXED..].try_into().expect("24 bytes");
    let tag: [u8; TAG] = tag.try_into().expect("16 bytes");
    let mut text = Zeroizing::new(sealed.to_vec());
    XChaCha20Poly1305::new(key.bytes().into())
        .decrypt_inout_detached(
            &XNonce::from(nonce),
            header,
            text.as_mut_slice().into(),
            &Tag::from(tag),
        )
        .map_err(|_| Error::Sealed)?;
    Ok(text)
}

/// Numbers are little endian, and text has its length in front. A format this plain never leaves
/// half a password in a buffer that grew. `about` comes first, if there is any.
fn encode(about: &str, records: &[Record]) -> Result<Zeroizing<Vec<u8>>, Error> {
    let text = |s: &str| 4 + s.len();
    let size = |r: &Record| {
        let places = r.account.places.iter().map(|p| 10 + text(&p.address));
        let words = text(&r.account.name) + text(&r.account.user) + text(&r.password);
        8 + words + 4 + places.sum::<usize>()
    };
    let front = if about.is_empty() { 0 } else { text(about) };
    let size = (front + 4 + records.iter().map(size).sum::<usize>()).next_multiple_of(BLOCK);
    if size as u64 > LARGEST / 2 {
        return Err(Error::TooLong);
    }
    let mut out = Zeroizing::new(Vec::with_capacity(size));
    let count = |n: usize| (n as u32).to_le_bytes();
    let put = |out: &mut Vec<u8>, s: &str| {
        out.extend_from_slice(&count(s.len()));
        out.extend_from_slice(s.as_bytes());
    };
    if !about.is_empty() {
        put(&mut out, about);
    }
    out.extend_from_slice(&count(records.len()));
    for Record { account, password } in records {
        out.extend_from_slice(&account.id.0.to_le_bytes());
        put(&mut out, &account.name);
        put(&mut out, &account.user);
        put(&mut out, password);
        out.extend_from_slice(&count(account.places.len()));
        for place in &account.places {
            out.extend_from_slice(&place.host.to_le_bytes());
            out.extend_from_slice(&place.port.to_le_bytes());
            put(&mut out, &place.address);
        }
    }
    debug_assert!(out.len() <= size);
    out.resize(size, 0);
    Ok(out)
}

fn decode(bytes: &[u8]) -> Option<Vec<Record>> {
    let mut left = bytes;
    let mut records = Vec::new();
    for _ in 0..number(&mut left)? {
        let id = AccountId(u64::from_le_bytes(take(&mut left)?));
        let name = string(&mut left)?.to_owned();
        let user = string(&mut left)?.to_owned();
        let password = Zeroizing::new(string(&mut left)?.to_owned());
        let mut places = Vec::new();
        for _ in 0..number(&mut left)? {
            places.push(Place {
                host: u64::from_le_bytes(take(&mut left)?),
                port: u16::from_le_bytes(take(&mut left)?),
                address: string(&mut left)?.to_owned(),
            });
        }
        records.push(Record {
            account: Account {
                id,
                name,
                user,
                places,
            },
            password,
        });
    }
    Some(records)
}

fn take<const N: usize>(left: &mut &[u8]) -> Option<[u8; N]> {
    let (first, rest) = left.split_first_chunk()?;
    *left = rest;
    Some(*first)
}

fn number(left: &mut &[u8]) -> Option<usize> {
    Some(u32::from_le_bytes(take(left)?) as usize)
}

fn string<'a>(left: &mut &'a [u8]) -> Option<&'a str> {
    let size = number(left)?;
    let (text, rest) = left.split_at_checked(size)?;
    *left = rest;
    std::str::from_utf8(text).ok()
}

pub fn read(path: &Path) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(LARGEST + 1)
        .read_to_end(&mut bytes)?;
    match bytes.len() as u64 > LARGEST {
        true => Err(Error::NotASafe),
        false => Ok(bytes),
    }
}

/// Writes beside the file, reads it back, and only then puts it in place.
pub fn write(path: &Path, bytes: &[u8], new: bool) -> Result<(), Error> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temp = path.with_extension("new");
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&temp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    if read(&temp)? != bytes {
        return Err(Error::System(t("Safe write failed").into()));
    }
    if new && path.try_exists().unwrap_or(true) {
        return Err(Error::Exists);
    }
    fs::rename(&temp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// From the reference implementation's own tests (`phc-winner-argon2`, `src/test.c`).
    #[test]
    fn the_key_is_what_the_reference_argon2_makes() {
        let cost = Cost {
            memory: 65536,
            passes: 2,
            lanes: 1,
        };
        let mut out = [0; 32];
        derive(cost, b"password", b"somesalt", &mut out).unwrap();
        let hex: String = out.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "09316115d5cf24ed5a15a31a3ba326e5cf32edc24702987c02b6566f61913cf7"
        );
    }

    #[test]
    fn a_header_that_asks_for_less_is_refused() {
        let mut bytes = Vec::new();
        Header::new(SAFE).unwrap().write(&mut bytes);
        bytes.resize(HEADER + TAG, 0);
        assert!(Header::read(SAFE, &bytes).is_ok());
        for (at, weak) in [(9, 8u32), (13, 1), (17, 0), (9, u32::MAX)] {
            let mut changed = bytes.clone();
            changed[at..at + 4].copy_from_slice(&weak.to_le_bytes());
            assert!(matches!(Header::read(SAFE, &changed), Err(Error::NotASafe)));
        }
    }

    #[test]
    fn odd_contents_are_refused_and_not_a_crash() {
        assert!(decode(&[]).is_none());
        assert!(decode(&[255; 40]).is_none());
        assert!(decode(&[1, 0, 0, 0, 9, 9]).is_none());
    }
}
