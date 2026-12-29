//! Shows a server's programs between the other windows of the desktop.
//!
//! The desktop's own display is asked for a password whose programs it does not trust, through its
//! SECURITY extension. The extension does not keep such programs away from each other, so only those
//! of one connection show at a time. A display without it, as Wayland desktops have, is never used:
//! there the connection gets an X server of its own, or nothing opens.

use std::fs::{self, File};
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Weak};

use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream, duplex};
use tokio::net::UnixStream;
use tokio::runtime::Handle;
use tokio::sync::Mutex;
use tokio::time::{Duration, sleep, timeout};

use crate::Cookie;
use crate::address::Address;
use crate::private::{Desktop, Running};
use crate::sieve::Sieve;
use crate::talk::{Talk, Untrusted, setup, u16_at};

const SECURITY: &str = "SECURITY";
/// How long a program may take to introduce itself.
const PATIENCE: Duration = Duration::from_secs(15);

/// The display for the programs of one connection.
pub struct Server {
    /// Where the file is that keeps other connections out, also those of another Lux.
    home: PathBuf,
    address: Option<Address>,
    desktop: Option<Desktop>,
    session: Mutex<Weak<Session>>,
    /// An X server of its own stays until the connection ends.
    kept: Mutex<Option<Arc<Session>>>,
}

impl Server {
    /// Connects to nothing yet. Titles stay as they are, so the host's name is not needed.
    pub fn new(home: PathBuf, _host: &str) -> Arc<Server> {
        Server::on(Address::from_env(), Desktop::from_env(), home)
    }

    /// The same for the display that `display` names, with the passwords in the file `authority`.
    pub fn at(display: &str, authority: PathBuf, home: PathBuf) -> Arc<Server> {
        Server::on(Address::new(display, Some(authority)), None, home)
    }

    fn on(address: Option<Address>, desktop: Option<Desktop>, home: PathBuf) -> Arc<Server> {
        Arc::new(Server {
            home,
            address,
            desktop,
            session: Mutex::default(),
            kept: Mutex::default(),
        })
    }

    /// Opens a way for one more program, and returns the password it has to show there.
    pub async fn open(self: Arc<Self>) -> io::Result<(DuplexStream, Cookie)> {
        let mut current = self.session.lock().await;
        let session = match current.upgrade() {
            Some(session) if session.check().await.is_ok() => session,
            _ => self.start().await?,
        };
        *current = Arc::downgrade(&session);
        let display = UnixStream::connect(&session.socket).await?;
        let cookie = session.cookie;
        let (near, far) = duplex(1 << 16);
        tokio::spawn(async move {
            // Either side going away is how a program ends, and nothing to report.
            let _ = session.carry(far, display).await;
        });
        Ok((near, cookie))
    }

    /// The desktop's own display if it can keep programs apart, else an X server for this connection.
    async fn start(&self) -> io::Result<Arc<Session>> {
        if let Some(address) = &self.address {
            // One that does not even answer is no better.
            let display = Talk::open(&address.socket(), address.cookie().as_ref()).await;
            let found = match display {
                Ok(mut display) => {
                    let security = display.extension(SECURITY).await?;
                    security.map(|security| (display, security))
                }
                Err(_) if self.desktop.is_some() => None,
                Err(e) => return Err(e),
            };
            if let Some((display, security)) = found {
                let claim = self.claim(address).await?;
                let end = End {
                    display,
                    security,
                    claim,
                };
                return Ok(Arc::new(Session::shared(address, end).await?));
            }
        }
        let Some(desktop) = self.desktop.clone() else {
            return Err(io::Error::other(match self.address {
                Some(_) => {
                    tty_lang::t("The display can't isolate programs (no SECURITY extension)")
                }
                None => tty_lang::t("There is no local display"),
            }));
        };
        let mut kept = self.kept.lock().await;
        // One that no longer answers goes first.
        *kept = None;
        let start = tokio::task::spawn_blocking(move || Running::start(&desktop));
        let session = Session::own(start.await.map_err(io::Error::other)??).await?;
        Ok(kept.insert(Arc::new(session)).clone())
    }

    /// Keeps the programs of other connections out for as long as the file is open.
    async fn claim(&self, address: &Address) -> io::Result<File> {
        fs::create_dir_all(&self.home)?;
        let file = self.home.join(format!("display-{}.lock", address.number));
        let file = File::options().create(true).append(true).open(file)?;
        // The last program may have ended just now.
        for _ in 0..20 {
            match file.try_lock() {
                Ok(()) => return Ok(file),
                Err(fs::TryLockError::WouldBlock) => sleep(Duration::from_millis(50)).await,
                Err(fs::TryLockError::Error(e)) => return Err(e),
            }
        }
        Err(io::Error::other(tty_lang::t(
            "Programs of another connection are open",
        )))
    }
}

/// From the first program of a connection to the last one.
struct Session {
    socket: PathBuf,
    cookie: Cookie,
    /// Uses the password for as long as there are programs, so that it never expires under them. A
    /// display that lets in everyone of this user would take an expired one, and trust who shows it.
    keeper: Mutex<Talk>,
    sieve: Sieve,
    /// On the desktop's own display.
    end: Option<(End, Untrusted)>,
    /// On one of its own, which ends with this.
    _running: Option<Running>,
}

/// What is needed to end it.
struct End {
    /// Trusted, as every program of the desktop.
    display: Talk,
    security: u8,
    claim: File,
}

impl Session {
    async fn shared(address: &Address, mut end: End) -> io::Result<Session> {
        let socket = address.socket();
        let sieve = Sieve::new(&mut end.display, true).await?;
        let password = end.display.untrusted(end.security).await?;
        let mut keeper = Talk::open(&socket, Some(&password.cookie)).await?;
        // Only trusted programs see the extension.
        if keeper.extension(SECURITY).await?.is_some() {
            return Err(io::Error::other(tty_lang::t(
                "The display does not isolate programs",
            )));
        }
        Ok(Session {
            socket,
            cookie: password.cookie,
            keeper: Mutex::new(keeper),
            sieve,
            end: Some((end, password)),
            _running: None,
        })
    }

    async fn own(running: Running) -> io::Result<Session> {
        let mut keeper = Talk::open(&running.socket, Some(&running.cookie)).await?;
        Ok(Session {
            socket: running.socket.clone(),
            cookie: running.cookie,
            sieve: Sieve::new(&mut keeper, false).await?,
            keeper: Mutex::new(keeper),
            end: None,
            _running: Some(running),
        })
    }

    /// Whether the password still counts. The display ends the keeper together with it.
    async fn check(&self) -> io::Result<()> {
        self.keeper.lock().await.ping().await
    }

    async fn carry(&self, mut program: DuplexStream, mut display: UnixStream) -> io::Result<()> {
        let greet = async {
            let mut hello = vec![0; 12];
            program.read_exact(&mut hello).await?;
            let size = |at| usize::from(u16_at(&hello, at)).next_multiple_of(4);
            hello.resize(12 + size(6) + size(8), 0);
            program.read_exact(&mut hello[12..]).await?;
            display.write_all(&hello).await?;
            setup(&mut display).await
        };
        let welcome = timeout(PATIENCE, greet).await??;
        if welcome[0] != 1 {
            return program.write_all(&welcome).await;
        }
        // The password counted after the program came in with it, so the display does not trust it.
        self.check().await?;
        let member = self.sieve.admit(&welcome)?;
        program.write_all(&welcome).await?;
        let (asks, hears) = tokio::io::split(program);
        let (says, takes) = display.split();
        tokio::select! {
            done = member.requests(asks, takes) => done,
            done = member.answers(says, hears) => done,
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let Some((mut end, password)) = self.end.take() else {
            return;
        };
        // Without a runtime Lux is closing, and the password expires by itself.
        if let Ok(runtime) = Handle::try_current() {
            runtime.spawn(async move {
                // Ends what the display still has of these programs, before others may come.
                let _ = end.display.revoke(end.security, &password).await;
                drop(end.claim);
            });
        }
    }
}
