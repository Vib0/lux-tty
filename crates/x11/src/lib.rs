//! The X server that comes with Lux, which shows the graphical programs of a server.
//!
//! X.Org's own, built by `x11/build.sh`. A [`Server`] is for one connection: programs that share an
//! X server can watch each other's windows and keys, so those of two hosts never do. It starts with
//! the first program and ends when it is dropped. `SECURITY.md` says what it is kept from.

mod bundle;
#[cfg_attr(not(windows), allow(dead_code))]
mod place;
mod socket;
#[cfg(windows)]
mod start;

use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::net::TcpStream;

pub type Cookie = [u8; 16];

/// Whether this program was built with an X server, on a system that can run it.
pub fn is_here() -> bool {
    cfg!(windows) && !bundle::BYTES.is_empty()
}

pub struct Server {
    /// The folder it is unpacked to.
    home: PathBuf,
    /// Stands before the title of every window.
    host: String,
    running: tokio::sync::Mutex<Option<Running>>,
}

impl Server {
    /// Starts nothing yet. Every window's title begins with the name of the `host`.
    pub fn new(home: PathBuf, host: &str) -> Arc<Server> {
        Arc::new(Server {
            home,
            host: host.chars().filter(|c| !c.is_control()).collect(),
            running: Default::default(),
        })
    }

    /// Connects to it. Starts it if it is not running.
    pub async fn open(self: Arc<Self>) -> io::Result<(TcpStream, Cookie)> {
        let mut running = self.running.lock().await;
        if running.as_mut().is_none_or(|r| !r.is_alive()) {
            *running = None;
            let server = self.clone();
            let start = move || Running::start(&server.home, &server.host);
            let started = tokio::task::spawn_blocking(start);
            *running = Some(started.await.map_err(io::Error::other)??);
        }
        let running = running.as_ref().expect("started just now");
        Ok((socket::connect(&running.socket).await?, running.cookie))
    }
}

/// An X server, until it is dropped.
struct Running {
    socket: PathBuf,
    cookie: Cookie,
    #[cfg(windows)]
    process: start::Process,
    /// Goes after the server has ended. The file with the cookie is in it.
    _place: place::Place,
}

#[cfg(windows)]
impl Drop for Running {
    fn drop(&mut self) {
        self.process.end();
    }
}

#[cfg(windows)]
impl Running {
    fn is_alive(&mut self) -> bool {
        self.process.is_alive()
    }

    fn start(home: &Path, host: &str) -> io::Result<Running> {
        let files = bundle::unpack(bundle::BYTES, home)?;
        let mut random = [0; 24];
        getrandom::fill(&mut random).map_err(io::Error::other)?;
        let (cookie, name) = random.split_first_chunk().expect("it is longer");
        let name: String = name.iter().map(|b| format!("{b:02x}")).collect();
        let place = place::Place::new(&files, home, &name)?;
        let tmp = place.root.join("tmp");
        start::let_low_write(&tmp)?;
        std::fs::write(tmp.join("auth"), authority(cookie))?;
        let (process, number) = start::Process::start(&place.root, host).map_err(|e| {
            complaint(&tmp.join("log")).map_or(e, |why| {
                io::Error::other(tty_lang::tf!("The X server did not start. {why}", why))
            })
        })?;
        Ok(Running {
            socket: tmp.join(".X11-unix").join(format!("X{number}")),
            cookie: *cookie,
            process,
            _place: place,
        })
    }
}

#[cfg(not(windows))]
impl Running {
    fn is_alive(&mut self) -> bool {
        false
    }

    fn start(_: &Path, _: &str) -> io::Result<Running> {
        Err(io::Error::other(tty_lang::t(
            "Graphical programs show on Windows only, for now",
        )))
    }
}

/// What a server that gave up said last.
#[cfg_attr(not(windows), allow(dead_code))]
fn complaint(log: &Path) -> Option<String> {
    // The server writes it, so it could be anything.
    let mut text = String::new();
    let mut file = std::fs::File::open(log).ok()?.take(1 << 20);
    file.read_to_string(&mut text).ok()?;
    let lines = text.lines().rev().filter_map(|l| l.split_once("(EE)"));
    lines
        .map(|(_, said)| said.replace("(EE)", "").trim().to_owned())
        .find(|said| !said.is_empty() && !said.starts_with("Server terminated"))
}

/// An `.Xauthority` file with one entry, for every address.
#[cfg_attr(not(windows), allow(dead_code))]
fn authority(cookie: &Cookie) -> Vec<u8> {
    let mut out = vec![0xff, 0xff];
    for part in [&b""[..], b"", b"MIT-MAGIC-COOKIE-1", cookie] {
        out.extend_from_slice(&(part.len() as u16).to_be_bytes());
        out.extend_from_slice(part);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_that_gave_up_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("log");
        assert_eq!(complaint(&log), None);
        let text = "Welcome\n[ 7.8] (EE) \nFatal server error:\n[ 7.8] (EE) No sockets(EE) \n\
                    [ 7.8] (EE) Server terminated with error (1). Closing log file.\n";
        std::fs::write(&log, text).unwrap();
        assert_eq!(complaint(&log).unwrap(), "No sockets");
    }
}
