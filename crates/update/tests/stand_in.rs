//! Everything against a stand-in for GitHub: finding, fetching, installing.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use data_encoding::HEXLOWER;
use ed25519_dalek::{Signer, SigningKey};
use tty_update::{
    Error, Files, Github, MAC_APPLE_SILICON, MAC_INTEL, Manifest, Source, Version, WINDOWS, digest,
    install, message,
};

const PROGRAM_BYTES: &[u8] = b"the new program";

struct Release {
    tag: &'static str,
    draft: bool,
    manifest: String,
    signature: String,
    program: Vec<u8>,
    /// What its files are called.
    files: &'static Files,
}

#[derive(Default)]
struct State {
    /// What every question gets, if not an answer.
    refuses: Option<&'static str>,
    /// Announces more than it sends.
    breaks_off: bool,
    releases: Vec<Release>,
    /// The headers that reached the address files come from.
    files_saw: Vec<HashMap<String, String>>,
}

struct Fake {
    state: Arc<Mutex<State>>,
    source: Source,
}

fn owner() -> SigningKey {
    SigningKey::from_bytes(&[7; 32])
}

fn version(text: &str) -> Version {
    Version::parse(text).unwrap()
}

fn release(tag: &'static str, signed: &str, key: &SigningKey) -> Release {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("program");
    std::fs::write(&path, PROGRAM_BYTES).unwrap();
    let (size, sha256) = digest(&path).unwrap();
    let version = version(signed);
    let manifest = Manifest {
        version,
        size,
        sha256,
    }
    .to_text();
    let signature = key.sign(&message(&WINDOWS, manifest.as_bytes()));
    Release {
        tag,
        draft: false,
        manifest,
        signature: HEXLOWER.encode(&signature.to_bytes()),
        program: PROGRAM_BYTES.into(),
        files: &WINDOWS,
    }
}

impl Fake {
    fn new() -> Fake {
        let state = Arc::new(Mutex::new(State::default()));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let shared = state.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let state = shared.clone();
                std::thread::spawn(move || serve(&stream, port, &state));
            }
        });
        let keys = [owner().verifying_key().to_bytes()];
        let mut source = Source::github("me/app", &keys, &WINDOWS);
        source.api = format!("http://127.0.0.1:{port}");
        Fake { state, source }
    }

    fn github(&self) -> Github {
        Github::new(self.source.clone())
    }

    fn with(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.state.lock().unwrap());
    }
}

fn reply(mut to: &TcpStream, status: &str, more: &str, body: &[u8], claimed: usize) {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {claimed}\r\nConnection: close\r\n{more}\r\n"
    );
    let _ = to
        .write_all(head.as_bytes())
        .and_then(|()| to.write_all(body));
}

fn serve(stream: &TcpStream, port: u16, state: &Mutex<State>) {
    let mut from = BufReader::new(stream);
    let mut first = String::new();
    from.read_line(&mut first).unwrap();
    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        from.read_line(&mut line).unwrap();
        let Some((name, value)) = line.split_once(':') else {
            break;
        };
        headers.insert(name.to_lowercase(), value.trim().to_owned());
    }
    let path = first.split(' ').nth(1).unwrap_or_default();
    let mut s = state.lock().unwrap();
    let say = |status: &str, text: &str| reply(stream, status, "", text.as_bytes(), text.len());

    if let Some(at) = path.strip_prefix("/file/") {
        s.files_saw.push(headers);
        let bytes = &s.releases[at.parse::<usize>().unwrap()].program;
        let claimed = bytes.len() + if s.breaks_off { 9 } else { 0 };
        return reply(stream, "200 OK", "", bytes, claimed);
    }
    // Nothing about who asks, or from which version.
    assert!(!headers.contains_key("authorization") && !headers.contains_key("cookie"));
    assert_eq!(headers["user-agent"], "lux-updater");
    if let Some(status) = s.refuses {
        return say(status, "{}");
    }
    if let Some(id) = path.strip_prefix("/repos/me/app/releases/assets/") {
        assert_eq!(headers["accept"], "application/octet-stream");
        let id: usize = id.parse().unwrap();
        let release = &s.releases[id / 10];
        // The program comes from another host, as GitHub's does.
        let elsewhere = format!("Location: http://localhost:{port}/file/{}\r\n", id / 10);
        return match id % 10 {
            0 => reply(stream, "302 Found", &elsewhere, b"", 0),
            1 => say("200 OK", &release.manifest),
            _ => say("200 OK", &release.signature),
        };
    }
    assert!(path.starts_with("/repos/me/app/releases?"), "{path}");
    let list = s.releases.iter().enumerate().map(|(at, r)| {
        let f = r.files;
        let names = [f.program, f.manifest, f.signature].into_iter().enumerate();
        let assets = names.map(|(n, name)| format!(r#"{{"id":{},"name":"{name}"}}"#, at * 10 + n));
        let assets = assets.collect::<Vec<_>>().join(",");
        format!(
            r#"{{"tag_name":"{}","draft":{},"assets":[{assets}]}}"#,
            r.tag, r.draft
        )
    });
    say(
        "200 OK",
        &format!("[{}]", list.collect::<Vec<_>>().join(",")),
    );
}

// `src/mac.rs` tests what a Mac does with its disk image.
#[cfg(not(target_os = "macos"))]
#[test]
fn from_looking_to_the_new_program() {
    let fake = Fake::new();
    let draft = release("v0.2.0", "0.2.0", &owner());
    fake.with(|s| {
        s.releases = vec![
            release("v0.1.0-alpha.9", "0.1.0-alpha.9", &owner()),
            release("v0.1.0-alpha.12", "0.1.0-alpha.12", &owner()),
            release("v0.1.0-alpha.11", "0.1.0-alpha.11", &owner()),
            Release {
                draft: true,
                ..draft
            },
            release("notes", "9.0.0", &owner()),
        ];
    });
    let github = fake.github();
    // Twelve is newer than nine, though not by its letters.
    let update = github.newer(&version("0.1.0-alpha.9")).unwrap().unwrap();
    assert_eq!(update.version, version("0.1.0-alpha.12"));
    assert!(github.newer(&version("0.1.0-alpha.12")).unwrap().is_none());
    assert!(github.newer(&version("0.1.0")).unwrap().is_none());

    // The finished version comes after all of its alphas.
    fake.with(|s| s.releases.push(release("v0.1.0", "0.1.0", &owner())));
    let finished = github.newer(&version("0.1.0-alpha.16")).unwrap().unwrap();
    assert_eq!(finished.version, version("0.1.0"));
    fake.with(|s| s.releases.truncate(5));

    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("Lux.exe");
    std::fs::write(&program, "the old program").unwrap();
    let mut heard = 0;
    let hear = |size| {
        heard = size;
        true
    };
    let new = github.download(&update, &program, hear).unwrap();
    assert_eq!(heard, update.size);
    install(&update, &new, &program).unwrap();
    assert_eq!(std::fs::read(&program).unwrap(), PROGRAM_BYTES);
    fake.with(|s| assert_eq!(s.files_saw.len(), 1));
}

#[test]
fn a_release_the_owner_did_not_sign_is_refused() {
    let refused = |release: Release| {
        let fake = Fake::new();
        fake.with(|s| s.releases = vec![release]);
        let result = fake.github().newer(&version("0.1.0"));
        assert!(matches!(result, Err(Error::NotGenuine)), "{result:?}");
    };
    refused(release(
        "v0.2.0",
        "0.2.0",
        &SigningKey::from_bytes(&[8; 32]),
    ));
    // An old, genuine version that claims to be a new one.
    refused(release("v0.2.0", "0.0.9", &owner()));
    let good = release("v0.3.0", "0.2.0", &owner());
    let manifest = good.manifest.replace("0.2.0", "0.3.0");
    refused(Release { manifest, ..good });
}

/// The files for Macs come later than those for Windows, or never if that build fails.
#[test]
fn a_release_without_files_for_this_computer_is_not_there_yet() {
    let mut fake = Fake::new();
    fake.source.files = &MAC_APPLE_SILICON;
    let other_mac = release("v0.4.0", "0.4.0", &owner());
    let other_mac = Release {
        files: &MAC_INTEL,
        ..other_mac
    };
    fake.with(|s| s.releases = vec![release("v0.3.0", "0.3.0", &owner()), other_mac]);
    assert!(fake.github().newer(&version("0.1.0")).unwrap().is_none());

    // The program for Windows, given out as the one for Macs.
    fake.with(|s| s.releases[0].files = &MAC_APPLE_SILICON);
    let result = fake.github().newer(&version("0.1.0"));
    assert!(matches!(result, Err(Error::NotGenuine)), "{result:?}");
}

#[test]
fn a_download_that_is_wrong_leaves_nothing_behind() {
    let fake = Fake::new();
    fake.with(|s| s.releases = vec![release("v0.2.0", "0.2.0", &owner())]);
    let github = fake.github();
    let update = github.newer(&version("0.1.0")).unwrap().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let program = folder.path().join("Lux.exe");
    std::fs::write(&program, "old").unwrap();

    let result = github.download(&update, &program, |_| false);
    assert!(matches!(result, Err(Error::Stopped)));
    fake.with(|s| s.breaks_off = true);
    let result = github.download(&update, &program, |_| true);
    assert!(matches!(result, Err(Error::Network(_))), "{result:?}");
    fake.with(|s| {
        s.breaks_off = false;
        s.releases[0].program = b"far more than was signed".into();
    });
    let result = github.download(&update, &program, |_| true);
    assert!(matches!(result, Err(Error::NotGenuine)));
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);

    // The right size, other bytes: found before it is put in place.
    fake.with(|s| s.releases[0].program = b"the bad program".into());
    let new = github.download(&update, &program, |_| true).unwrap();
    let result = install(&update, &new, &program);
    assert!(matches!(result, Err(Error::NotGenuine)));
    assert_eq!(std::fs::read(&program).unwrap(), b"old");
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
}

#[test]
fn what_goes_wrong_is_told_apart() {
    let fake = Fake::new();
    let refused = |status| {
        fake.with(|s| s.refuses = Some(status));
        fake.github().newer(&version("0.1.0")).unwrap_err()
    };
    assert!(matches!(refused("404 Not Found"), Error::Gone));
    assert!(matches!(refused("403 Forbidden"), Error::Busy));
    assert!(matches!(refused("429 Too Many Requests"), Error::Busy));
    assert!(matches!(refused("500 Oh No"), Error::Answer(_)));
    let mut away = fake.source.clone();
    away.api = "http://127.0.0.1:1".into();
    let result = Github::new(away).newer(&version("0.1.0"));
    let Err(refused) = result else { panic!() };
    assert_eq!(
        refused.to_string(),
        "GitHub can't be reached. Connection refused"
    );
}
