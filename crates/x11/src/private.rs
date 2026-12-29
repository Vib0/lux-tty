//! An X server for one connection, on a desktop whose own display can't keep programs apart.
//!
//! It is the system's Xwayland. xwayland-satellite, which is part of Lux, stands between it and the
//! desktop, so that every program gets windows like any other. Lux starts itself again for that:
//! a process of its own, which ends with the connection and also when Lux crashes. Everything the
//! two make is in one folder that only the user can open.

use std::ffi::OsString;
use std::fs::{self, File, Permissions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;
use std::{env, process, thread};

use rustix::io::{FdFlags, fcntl_setfd};
use rustix::process::{Pid, Signal, getpgrp, kill_process_group};

use crate::Cookie;
use crate::place::{Place, clean};

/// What Lux starts itself with to become the X server. The folder follows.
pub const ARGUMENT: &str = "--x11-server";

const PROGRAM: &str = "Xwayland";
const PATIENCE: Duration = Duration::from_secs(20);

/// Without what a server's programs have no use for, or could reach this computer with: shared
/// memory of the user's other programs, the graphics driver, and made-up or recorded keys.
const OPTIONS: &[&str] = &[
    "-shm",
    "-nolisten",
    "tcp",
    "-extension",
    "MIT-SHM",
    "-extension",
    "GLX",
    "-extension",
    "XTEST",
    "-extension",
    "RECORD",
];

/// Where the windows go.
#[derive(Clone)]
pub struct Desktop {
    socket: PathBuf,
    /// The user's folder for what lasts until they sign out.
    runtime: PathBuf,
}

impl Desktop {
    pub fn from_env() -> Option<Desktop> {
        let set = |name| env::var_os(name).filter(|value| !value.is_empty());
        let runtime = PathBuf::from(set("XDG_RUNTIME_DIR")?);
        Some(Desktop {
            // A whole path stays as it is.
            socket: runtime.join(set("WAYLAND_DISPLAY")?),
            runtime,
        })
    }
}

/// An X server, until it is dropped.
pub struct Running {
    pub socket: PathBuf,
    pub cookie: Cookie,
    child: Child,
    /// Goes after the server has ended.
    _place: Place,
}

impl Running {
    /// Returns when it is ready.
    pub fn start(desktop: &Desktop) -> io::Result<Running> {
        let paths = env::var_os("PATH").unwrap_or_default();
        if !env::split_paths(&paths).any(|path| path.join(PROGRAM).is_file()) {
            return Err(io::Error::other(format!("{PROGRAM} is not installed")));
        }
        let mut random = [0; 24];
        getrandom::fill(&mut random).map_err(io::Error::other)?;
        let (cookie, name) = random.split_first_chunk().expect("it is longer");
        let name: String = name.iter().map(|b| format!("{b:02x}")).collect();
        let place = Place::new(None, &desktop.runtime.join("lux-x11"), &name)?;
        fs::set_permissions(&place.root, Permissions::from_mode(0o700))?;
        let mut auth = File::options();
        let auth = auth.write(true).create_new(true).mode(0o600);
        auth.open(place.root.join("auth"))?
            .write_all(&crate::authority(cookie))?;

        // Also the right program after an update has replaced the file.
        let child = Command::new("/proc/self/exe")
            .arg(ARGUMENT)
            .arg(&place.root)
            .env("WAYLAND_DISPLAY", &desktop.socket)
            .env_remove("WAYLAND_SOCKET")
            // For the sockets that it makes itself.
            .env("XDG_RUNTIME_DIR", &place.root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .process_group(0)
            .spawn()?;
        // From here on, dropping it cleans up.
        let mut running = Running {
            socket: place.root.join("socket"),
            cookie: *cookie,
            child,
            _place: place,
        };
        let said = running.child.stdout.take().expect("piped");
        let (tell, told) = mpsc::channel();
        thread::spawn(move || {
            let mut line = String::new();
            let read = BufReader::new(said).read_line(&mut line);
            tell.send(read.is_ok_and(|size| size > 0))
        });
        match told.recv_timeout(PATIENCE) {
            Ok(true) => Ok(running),
            _ => Err(io::Error::other(format!("{PROGRAM} did not start"))),
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        // Xwayland is in the same group. The number can't be another's before `wait`.
        let _ = kill_process_group(Pid::from_child(&self.child), Signal::KILL);
        let _ = self.child.wait();
    }
}

/// The other process. Ends with the first one, whose end closes the pipe.
pub fn run() {
    let root = PathBuf::from(env::args_os().nth(2).unwrap_or_default());
    thread::spawn({
        let root = root.clone();
        move || {
            let _ = io::stdin().read(&mut [0]);
            // Lux itself does this unless it crashed. Then its lock may go a moment after its pipe.
            thread::sleep(Duration::from_millis(100));
            root.parent().map(clean);
            let _ = kill_process_group(getpgrp(), Signal::KILL);
        }
    });
    // Nothing that it starts can get more rights than it has.
    let _ = rustix::thread::set_no_new_privs(true);
    match Satellite::new(&root) {
        Ok(satellite) => drop(xwayland_satellite::main(satellite)),
        Err(e) => eprintln!("{PROGRAM}: {e}"),
    }
    process::exit(1);
}

struct Satellite {
    listener: Option<OwnedFd>,
    options: Vec<String>,
}

impl Satellite {
    fn new(root: &Path) -> io::Result<Satellite> {
        let listener = OwnedFd::from(UnixListener::bind(root.join("socket"))?);
        // Xwayland gets it by its number.
        fcntl_setfd(&listener, FdFlags::empty())?;
        let auth = OsString::from(root.join("auth")).into_string();
        let auth = auth.map_err(|_| io::Error::other("a folder with an odd name"))?;
        let mut options = vec!["-auth".to_owned(), auth];
        options.extend(OPTIONS.iter().map(|option| option.to_string()));
        Ok(Satellite {
            listener: Some(listener),
            options,
        })
    }
}

impl xwayland_satellite::RunData for Satellite {
    fn display(&self) -> Option<&str> {
        None
    }

    /// The only one there is: with it, Xwayland makes none in `/tmp` and takes no number.
    fn listenfds(&mut self) -> Vec<OwnedFd> {
        self.listener.take().into_iter().collect()
    }

    fn flags(&self) -> &[String] {
        &self.options
    }

    fn xwayland_ready(&self, _: String, _: u32) {
        println!("ready");
    }
}
