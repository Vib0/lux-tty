//! `~/.ssh/known_hosts`, shared with OpenSSH.
//!
//! Stricter than russh's own reader: it knows revoked keys, hashed names, wildcards and
//! negation, and a key of a type not on record for a known host counts as changed.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};
use tty_lang::tf;

use data_encoding::BASE64;
use ring::hmac;
use russh::keys::PublicKey;
use russh::keys::ssh_key::Algorithm;

#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Known,
    New,
    Changed { line: usize },
    Revoked,
}

#[derive(Debug, PartialEq, Eq)]
struct Record {
    line: usize,
    revoked: bool,
    key: PublicKey,
}

/// What the file has on record for one host.
#[derive(Debug, Default)]
pub struct Records(Vec<Record>);

/// The name OpenSSH keeps a host under.
fn record_name(host: &str, port: u16) -> String {
    let host = host.to_ascii_lowercase();
    if port == 22 {
        host
    } else {
        format!("[{host}]:{port}")
    }
}

impl Records {
    /// A file that can't be read is an error, not an empty one: it might hold a changed key.
    pub fn read(path: &Path, host: &str, port: u16) -> io::Result<Records> {
        match fs::read(path) {
            Ok(bytes) => Ok(Records::parse(&String::from_utf8_lossy(&bytes), host, port)),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(Records::default()),
            Err(e) => Err(e),
        }
    }

    fn parse(text: &str, host: &str, port: u16) -> Records {
        let name = record_name(host, port);
        let mut records = Vec::new();
        for (i, line) in text.lines().enumerate() {
            let mut words = line.split_whitespace().peekable();
            let marker = words.next_if(|w| w.starts_with('@'));
            let (Some(names), Some(kind), Some(key)) = (words.next(), words.next(), words.next())
            else {
                continue;
            };
            // Certificates are never asked for, so a record of an authority says nothing here.
            if names.starts_with('#') || marker == Some("@cert-authority") {
                continue;
            }
            let Ok(key) = PublicKey::from_openssh(&format!("{kind} {key}")) else {
                continue;
            };
            if names_match(names, &name) {
                records.push(Record {
                    line: i + 1,
                    revoked: marker == Some("@revoked"),
                    key,
                });
            }
        }
        Records(records)
    }

    pub fn check(&self, key: &PublicKey) -> Verdict {
        let mut same = self
            .0
            .iter()
            .filter(|r| r.key.key_data() == key.key_data())
            .peekable();
        if same.peek().is_some() {
            return if same.any(|r| r.revoked) {
                Verdict::Revoked
            } else {
                Verdict::Known
            };
        }
        match self.0.iter().find(|r| !r.revoked) {
            Some(record) => Verdict::Changed { line: record.line },
            None => Verdict::New,
        }
    }

    /// Whether a key of this type is on record, so the server should be asked for that one.
    pub fn has(&self, algorithm: &Algorithm) -> bool {
        let same_type = |a: &Algorithm| match (a, algorithm) {
            (Algorithm::Rsa { .. }, Algorithm::Rsa { .. }) => true,
            (a, b) => a == b,
        };
        self.0
            .iter()
            .any(|r| !r.revoked && same_type(&r.key.algorithm()))
    }
}

fn names_match(names: &str, host: &str) -> bool {
    if let Some(hashed) = names.strip_prefix("|1|") {
        return hashed_match(hashed, host).unwrap_or(false);
    }
    let mut found = false;
    for name in names.split(',') {
        let name = name.to_ascii_lowercase();
        match name.strip_prefix('!') {
            Some(not) if wildcard(not.as_bytes(), host.as_bytes()) => return false,
            None if wildcard(name.as_bytes(), host.as_bytes()) => found = true,
            _ => {}
        }
    }
    found
}

/// `salt|HMAC-SHA1(salt, host)`, both in base64. SHA-1 only hides the name here.
fn hashed_match(hashed: &str, host: &str) -> Option<bool> {
    let (salt, hash) = hashed.split_once('|')?;
    let salt = BASE64.decode(salt.as_bytes()).ok()?;
    let hash = BASE64.decode(hash.as_bytes()).ok()?;
    let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &salt);
    Some(hmac::verify(&key, host.as_bytes(), &hash).is_ok())
}

/// `*` for any run of characters, `?` for one.
fn wildcard(pattern: &[u8], text: &[u8]) -> bool {
    let (mut p, mut t) = (0, 0);
    let mut star = None;
    while t < text.len() {
        match pattern.get(p) {
            Some(b'*') => {
                star = Some((p, t));
                p += 1;
            }
            Some(&c) if c == b'?' || c == text[t] => {
                p += 1;
                t += 1;
            }
            _ => match &mut star {
                Some((at, from)) => {
                    *from += 1;
                    (p, t) = (*at + 1, *from);
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|&c| c == b'*')
}

/// Keeps other windows and processes of Lux from changing the file until it is dropped. The file
/// itself can't be locked, as [`forget`] puts a new one in its place.
///
/// Where locks don't work, such as on some network drives, or one is held for too long, it goes on
/// without: a host that is asked about again is better than one that can't be used.
fn lock(path: &Path) -> Option<File> {
    const PATIENCE: Duration = Duration::from_secs(1);
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(beside(path, ".lock"))
        .ok()?;
    let start = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Some(file),
            Err(TryLockError::WouldBlock) if start.elapsed() < PATIENCE => {
                sleep(Duration::from_millis(10));
            }
            Err(_) => return None,
        }
    }
}

fn beside(path: &Path, end: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(end);
    name.into()
}

/// Adds a host's key to the file.
pub fn learn(path: &Path, host: &str, port: u16, key: &PublicKey) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        create_private_dir(dir)?;
    }
    let _lock = lock(path);
    let old = match fs::read(path) {
        Ok(old) => old,
        Err(e) if e.kind() == ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e),
    };
    let start = if old.is_empty() || old.ends_with(b"\n") {
        ""
    } else {
        "\n"
    };
    let key = PublicKey::from(key.key_data().clone())
        .to_openssh()
        .map_err(io::Error::other)?;
    let line = format!("{start}{} {key}\n", record_name(host, port));
    OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)?
        .write_all(line.as_bytes())
}

/// Takes a server's keys off the record, after they were changed on purpose. The file as it was
/// stays beside it as `known_hosts.old`, as with `ssh-keygen -R`.
///
/// Revoked keys stay. A line that is for several servers by a pattern is not touched, and is an
/// error, as the others would lose their key too.
pub fn forget(path: &Path, host: &str, port: u16) -> io::Result<()> {
    let _lock = lock(path);
    let old = fs::read(path)?;
    let text = String::from_utf8_lossy(&old);
    let found = Records::parse(&text, host, port).0;
    let gone: Vec<usize> = found
        .iter()
        .filter(|r| !r.revoked)
        .map(|r| r.line)
        .collect();
    let mut kept = Vec::with_capacity(old.len());
    // Split as bytes, so that lines in other letters stay as they are.
    for (i, line) in old.split_inclusive(|b| *b == b'\n').enumerate() {
        if !gone.contains(&(i + 1)) {
            kept.extend_from_slice(line);
        } else if line.iter().any(|b| matches!(b, b'*' | b'?' | b'!')) {
            let words = tf!("line {i} covers several servers. Edit manually", i = i + 1);
            return Err(io::Error::other(words));
        }
    }
    fs::copy(path, beside(path, ".old"))?;
    let new = beside(path, ".new");
    // A copy has the rights of the file, which its successor should keep.
    fs::copy(path, &new)?;
    let mut file = OpenOptions::new().write(true).truncate(true).open(&new)?;
    file.write_all(&kept)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&new, path)
}

fn create_private_dir(dir: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ";
    const B: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIA6rWI3G1sz07DnfFlrouTcysQlj2P+jpNSOEWD9OJ3X";
    const HASHED: &str = "|1|O33ESRMWPVkMYIwJ1Uw+n877jTo=|nuuC5vEqXlEZ/8BXQR7m619W6Ak=";

    fn key(text: &str) -> PublicKey {
        PublicKey::from_openssh(text).unwrap()
    }

    fn check(file: &str, host: &str, port: u16, k: &str) -> Verdict {
        Records::parse(file, host, port).check(&key(k))
    }

    #[test]
    fn tells_known_new_and_changed_apart() {
        let file = format!("# note\n\nweb,10.0.0.1 {A} me@pc\n[web]:2222\t{B}\n");
        assert_eq!(check(&file, "web", 22, A), Verdict::Known);
        assert_eq!(check(&file, "WEB", 22, A), Verdict::Known);
        assert_eq!(
            check(&file, "10.0.0.1", 22, B),
            Verdict::Changed { line: 3 }
        );
        assert_eq!(check(&file, "web", 2222, B), Verdict::Known);
        assert_eq!(check(&file, "other", 22, A), Verdict::New);
    }

    #[test]
    fn a_hashed_name_still_catches_a_changed_key() {
        let file = format!("{HASHED} {A}\n");
        assert_eq!(check(&file, "example.com", 22, A), Verdict::Known);
        assert_eq!(
            check(&file, "example.com", 22, B),
            Verdict::Changed { line: 1 }
        );
        assert_eq!(check(&file, "example.org", 22, B), Verdict::New);
    }

    #[test]
    fn wildcards_negation_and_revoked_keys() {
        let file = format!("*.corp,!db.corp {A}\n@revoked * {B}\n");
        assert_eq!(check(&file, "web.corp", 22, A), Verdict::Known);
        assert_eq!(check(&file, "db.corp", 22, A), Verdict::New);
        assert_eq!(check(&file, "web.corp", 22, B), Verdict::Revoked);
        assert!(wildcard(b"a*b?d", b"axxbcd") && !wildcard(b"a*b?d", b"axxbd"));
    }

    #[test]
    fn learned_hosts_are_known_and_lines_stay_whole() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ssh/known_hosts");
        learn(&path, "one", 22, &key(A)).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        fs::write(&path, text.trim_end()).unwrap();
        learn(&path, "two", 2200, &key(B)).unwrap();
        let verdict = |host, port, k| Records::read(&path, host, port).unwrap().check(&key(k));
        assert_eq!(verdict("one", 22, A), Verdict::Known);
        assert_eq!(verdict("two", 2200, B), Verdict::Known);
        assert_eq!(verdict("two", 22, B), Verdict::New);
    }

    #[test]
    fn keys_saved_while_others_are_forgotten_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = &dir.path().join("known_hosts");
        learn(path, "first", 22, &key(A)).unwrap();
        std::thread::scope(|threads| {
            for one in 0..4 {
                threads.spawn(move || {
                    for at in 0..25 {
                        learn(path, &format!("kept-{one}-{at}"), 22, &key(A)).unwrap();
                        let gone = format!("gone-{one}-{at}");
                        learn(path, &gone, 22, &key(B)).unwrap();
                        forget(path, &gone, 22).unwrap();
                    }
                });
            }
        });
        let left = fs::read_to_string(path).unwrap();
        assert_eq!(left.lines().count(), 101);
        assert!(!left.contains("gone"));
    }

    #[test]
    fn a_changed_server_is_forgotten_and_nobody_else() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("known_hosts");
        let file = format!(
            "# mine\nweb,192.0.2.1 {A}\nweb.other {A}\n@revoked web {B}\n[web]:2222 {A}\n*.lab {A}\n"
        );
        fs::write(&path, &file).unwrap();
        forget(&path, "Web", 22).unwrap();
        let left = fs::read_to_string(&path).unwrap();
        assert_eq!(left, file.replace(&format!("web,192.0.2.1 {A}\n"), ""));
        assert_eq!(
            fs::read_to_string(dir.path().join("known_hosts.old")).unwrap(),
            file
        );
        let error = forget(&path, "x.lab", 22).unwrap_err().to_string();
        assert!(error.contains("line 5"), "{error}");
        assert_eq!(fs::read_to_string(&path).unwrap(), left);
    }
}
