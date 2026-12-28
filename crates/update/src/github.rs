//! The releases of a public GitHub repository.

use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tty_lang::{t, tf};

use semver::Version;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use ureq::http::Response;
use ureq::tls::{RootCerts, TlsConfig};
use ureq::{Agent, Body};

use crate::install::{folder, fresh};
use crate::release::{Files, verify};
use crate::{Error, Update};

/// More than any answer but a program.
const LARGEST_ANSWER: u64 = 4 << 20;
const LARGEST_MANIFEST: u64 = 16 << 10;
/// Where updates come from, and who may sign them.
#[derive(Clone, Debug)]
pub struct Source {
    pub api: String,
    /// `owner/name`.
    pub repository: String,
    pub keys: Vec<[u8; 32]>,
    pub files: &'static Files,
}

impl Source {
    pub fn github(repository: &str, keys: &[[u8; 32]], files: &'static Files) -> Source {
        Source {
            api: "https://api.github.com".into(),
            repository: repository.into(),
            keys: keys.into(),
            files,
        }
    }
}

#[derive(Deserialize)]
struct Release {
    #[serde(default)]
    draft: bool,
    tag_name: String,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    id: u64,
    name: String,
}

impl Release {
    fn version(&self) -> Option<Version> {
        let tag = &self.tag_name;
        Version::parse(tag.strip_prefix('v').unwrap_or(tag)).ok()
    }

    fn asset(&self, name: &str) -> Option<u64> {
        self.assets.iter().find(|a| a.name == name).map(|a| a.id)
    }
}

pub struct Github {
    source: Source,
    agent: Agent,
}

impl Github {
    pub fn new(source: Source) -> Github {
        // The other choice, aws-lc-rs, needs a C toolchain with CMake and NASM to build. What this
        // one lacks, key exchange against future quantum computers, matters little here: all
        // that is sent is public, and the program is signed.
        #[expect(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        let tls = TlsConfig::builder()
            .root_certs(RootCerts::PlatformVerifier)
            .unversioned_rustls_crypto_provider(Arc::new(provider))
            .build();
        let config = Agent::config_builder()
            // Only a stand-in in a test is not https.
            .https_only(source.api.starts_with("https:"))
            .http_status_as_error(false)
            .tls_config(tls)
            .user_agent("lux-updater")
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .timeout_per_read(Some(Duration::from_secs(30)))
            .build();
        Github {
            source,
            agent: config.new_agent(),
        }
    }

    /// The newest version after `current` that the owner signed, if there is one. A release without
    /// the files for this computer doesn't count: those for Intel Macs can come later.
    pub fn newer(&self, current: &Version) -> Result<Option<Update>, Error> {
        let path = format!("/repos/{}/releases?per_page=30", self.source.repository);
        let releases: Vec<Release> = json(self.get(&path, "application/vnd.github+json")?)?;
        let wanted = self.source.files;
        let wanted = [wanted.program, wanted.manifest, wanted.signature];
        let newest = releases
            .iter()
            .filter(|r| !r.draft)
            .filter_map(|r| {
                let files = wanted.map(|name| r.asset(name));
                let [Some(program), Some(manifest), Some(signature)] = files else {
                    return None;
                };
                Some((r.version()?, program, manifest, signature))
            })
            .filter(|(version, ..)| version > current)
            .max_by(|a, b| a.0.cmp(&b.0));
        let Some((version, asset, manifest, signature)) = newest else {
            return Ok(None);
        };
        let manifest = bytes(self.asset(manifest)?, LARGEST_MANIFEST)?;
        let signature = bytes(self.asset(signature)?, LARGEST_MANIFEST)?;
        let signed = verify(&self.source.keys, self.source.files, &manifest, &signature)?;
        // The release's name is not signed. An old version under a new name stops here.
        if signed.version != version {
            return Err(Error::NotGenuine);
        }
        Ok(Some(Update {
            version,
            size: signed.size,
            sha256: signed.sha256,
            asset,
        }))
    }

    /// Fetches an update to a file beside `program`. `go_on` hears how much is there, and ends
    /// it with `false`. Only [`crate::install`] says whether it is genuine.
    pub fn download(
        &self,
        update: &Update,
        program: &Path,
        mut go_on: impl FnMut(u64) -> bool,
    ) -> Result<PathBuf, Error> {
        let path = fresh(program);
        // Before the download, so a folder that can't be written to is known at once.
        let mut file = File::create(&path).map_err(|e| folder(program, e))?;
        let mut fetch = || {
            let mut from = self.asset(update.asset)?.into_body().into_reader();
            let (mut part, mut size) = (vec![0; 1 << 16], 0);
            loop {
                let n = from.read(&mut part).map_err(|e| broken(&e))?;
                if n == 0 {
                    break;
                }
                size += n as u64;
                if size > update.size {
                    return Err(Error::NotGenuine);
                }
                if !go_on(size) {
                    return Err(Error::Stopped);
                }
                file.write_all(&part[..n])?;
            }
            match size == update.size {
                true => Ok(file.sync_all()?),
                false => Err(Error::Network(t("The download broke off").into())),
            }
        };
        let fetched = fetch();
        drop(file);
        if fetched.is_err() {
            let _ = std::fs::remove_file(&path);
        }
        fetched.map(|()| path)
    }

    fn asset(&self, id: u64) -> Result<Response<Body>, Error> {
        let path = format!("/repos/{}/releases/assets/{id}", self.source.repository);
        self.get(&path, "application/octet-stream")
    }

    fn get(&self, path: &str, accept: &str) -> Result<Response<Body>, Error> {
        let url = format!("{}{path}", self.source.api);
        let request = self.agent.get(&url).header("Accept", accept);
        let request = request.header("X-GitHub-Api-Version", "2022-11-28");
        let answer = request.call().map_err(network)?;
        match answer.status().as_u16() {
            200 => Ok(answer),
            // GitHub answers 60 questions an hour from one address on the internet.
            403 | 429 => Err(Error::Busy),
            404 => Err(Error::Gone),
            code => Err(Error::Answer(tf!("status {code}", code))),
        }
    }
}

fn network(e: ureq::Error) -> Error {
    match e {
        ureq::Error::Io(e) => broken(&e),
        ureq::Error::HostNotFound => Error::Network(t("Host name not found").into()),
        ureq::Error::Timeout(_) => Error::Network(t("No answer in time").into()),
        // Such as a certificate that this computer doesn't trust.
        e => Error::Network(e.to_string()),
    }
}

/// In words, as the system's own message has a number in it.
fn broken(e: &std::io::Error) -> Error {
    let words = match e.kind() {
        ErrorKind::ConnectionRefused => t("Connection refused"),
        ErrorKind::ConnectionReset
        | ErrorKind::ConnectionAborted
        | ErrorKind::BrokenPipe
        | ErrorKind::UnexpectedEof => t("Connection lost"),
        ErrorKind::NetworkUnreachable | ErrorKind::NetworkDown | ErrorKind::HostUnreachable => {
            t("No network")
        }
        ErrorKind::TimedOut => t("No answer in time"),
        _ => return Error::Network(e.to_string()),
    };
    Error::Network(words.into())
}

fn bytes(answer: Response<Body>, most: u64) -> Result<Vec<u8>, Error> {
    let mut body = answer.into_body();
    let read = body.with_config().limit(most).read_to_vec();
    read.map_err(network)
}

fn json<T: DeserializeOwned>(answer: Response<Body>) -> Result<T, Error> {
    let bytes = bytes(answer, LARGEST_ANSWER)?;
    serde_json::from_slice(&bytes).map_err(|_| Error::Answer(t("not what was asked for").into()))
}
