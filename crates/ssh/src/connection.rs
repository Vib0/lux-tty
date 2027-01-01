use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;
use tty_lang::{later, t, tf};

use russh::client::{self, DisconnectReason, Handle, Msg, Session};
use russh::keys::ssh_key::Algorithm;
use russh::keys::{HashAlg, PublicKey, PublicKeyOrCertificate};
use russh::{Channel, ChannelMsg, ChannelOpenFailure, ChannelStream, Disconnect, Preferred, Pty};
use russh::{cipher, kex, mac};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;
use tty_core::Host;
use tty_session::{End, FromProgram, OUTPUT_QUEUE, Size, ToProgram, Wire, WireInput};
use zeroize::Zeroizing;

use crate::auth::{Login, Outcome, printable, secrets};
use crate::files::Files;
use crate::forward::{Remote, Remotes};
use crate::known_hosts::{Records, Verdict, learn};
use crate::place::{Finder, Terminal};
use crate::sftp::Sftp;
use crate::way::{ShellWay, Way};
use crate::x11::{Display, Gate, PROTOCOL};
use crate::{Ask, Error, Field, RemotePath, Whose, root, unreached};

/// For a server to say who it is, once it was reached. Time a person takes to answer is not in it.
const GREET_TIME: Duration = Duration::from_secs(30);
const CONNECT_TIME: Duration = Duration::from_secs(15);
/// Where a server listens. With `GatewayPorts yes` in its settings, it takes no notice.
const LISTEN: &str = "localhost";
const LONGEST_BANNER: usize = 16 << 10;
const KEEPALIVE: Duration = Duration::from_secs(20);
/// How long a script may take, and how much it may say.
const SCRIPT_TIME: Duration = Duration::from_secs(40);
pub(crate) const SCRIPT_OUTPUT: usize = 4 << 20;

const READY: &[u8] = b"sftp-ready";

/// Said in the terminal, where the program would be started.
const NO_WINDOWS: &str = later(
    "This server doesn't show graphical programs. It needs \"X11Forwarding yes\" \
    in its sshd_config, and the program xauth.\r\n",
);

type AskFn = Arc<dyn Fn(Ask) + Send + Sync>;

/// What the connection's own task leaves for others to read.
#[derive(Default)]
struct Notes {
    /// What the server is called in the host list or by its address.
    host: String,
    banner: String,
    /// Why the connection ended.
    lost: Option<String>,
    /// What the server listens for here, by its port.
    remotes: Remotes,
}

type Shared = Arc<Mutex<Notes>>;

fn notes(shared: &Shared) -> std::sync::MutexGuard<'_, Notes> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Client {
    host: String,
    port: u16,
    known_hosts: PathBuf,
    records: Records,
    ask: AskFn,
    notes: Shared,
    /// Set when the server's programs may show windows here.
    gate: Option<Gate>,
    /// A person is looking at its key.
    asking: Arc<AtomicBool>,
}

/// The server `through` did not say whether it can connect to a place.
fn stuck(through: &str, address: &str, port: u16) -> Error {
    Error::Tunnel {
        through: through.to_owned(),
        reason: tf!("{address} did not answer on port {port}", address, port),
    }
}

/// The server `through` did not connect to a place. Other errors stay as they are.
fn no_way(through: &str, address: &str, port: u16, e: Error) -> Error {
    let Error::Ssh(russh::Error::ChannelOpenFailure(why)) = e else {
        return e;
    };
    Error::Tunnel {
        through: through.to_owned(),
        reason: match why {
            ChannelOpenFailure::AdministrativelyProhibited => {
                t("Its SSH server does not allow connections to be passed on (AllowTcpForwarding)")
                    .into()
            }
            _ => tf!("No answer from {address}:{port}", address, port),
        },
    }
}

/// Waits for a server to say who it is, for `patience` and as long as `asking` is set.
async fn greeted<T>(
    patience: Duration,
    greeting: impl Future<Output = Result<T, Error>>,
    asking: &AtomicBool,
    silent: impl FnOnce() -> Error,
) -> Result<T, Error> {
    let mut greeting = std::pin::pin!(greeting);
    loop {
        let was_asking = asking.load(Ordering::Relaxed);
        if let Ok(result) = timeout(patience, &mut greeting).await {
            return result;
        }
        if !was_asking && !asking.load(Ordering::Relaxed) {
            return Err(silent());
        }
    }
}

impl Client {
    async fn check(&self, key: &PublicKey) -> Result<(), Error> {
        let host = self.host.clone();
        let fingerprint = key.fingerprint(HashAlg::Sha256).to_string();
        match self.records.check(key) {
            Verdict::Known => Ok(()),
            Verdict::Revoked => Err(Error::HostKeyRevoked { host }),
            Verdict::Changed { line } => Err(Error::HostKeyChanged {
                host,
                port: self.port,
                fingerprint,
                file: self.known_hosts.clone(),
                line,
            }),
            Verdict::New => {
                let algorithm = key.algorithm().to_string();
                let (answer, answered) = oneshot::channel();
                (self.ask)(Ask::NewHost {
                    host,
                    algorithm,
                    fingerprint,
                    answer,
                });
                self.asking.store(true, Ordering::Relaxed);
                let yes = answered.await.unwrap_or(false);
                self.asking.store(false, Ordering::Relaxed);
                if !yes {
                    return Err(Error::Cancelled);
                }
                learn(&self.known_hosts, &self.host, self.port, key).map_err(|e| Error::KeyFile {
                    path: self.known_hosts.clone(),
                    reason: e.to_string(),
                })
            }
        }
    }
}

impl client::Handler for Client {
    type Error = Error;

    async fn auth_banner(&mut self, banner: &str, _: &mut Session) -> Result<(), Error> {
        let mut notes = notes(&self.notes);
        // A server may send as many as it likes.
        if notes.banner.len() < LONGEST_BANNER {
            notes.banner.push_str(&printable(banner));
        }
        Ok(())
    }

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool, Error> {
        match key {
            PublicKeyOrCertificate::PublicKey { key, .. } => self.check(key).await.map(|()| true),
            // Never offered, so a server that sends one is not following the protocol.
            PublicKeyOrCertificate::Certificate(_) => Ok(false),
        }
    }

    async fn server_channel_open_x11(
        &mut self,
        channel: Channel<Msg>,
        _: &str,
        _: u32,
        reply: client::ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Error> {
        // Dropping the reply refuses.
        if let Some(program) = self.gate.as_ref().and_then(|gate| gate.carry(channel)) {
            reply.accept().await;
            tokio::spawn(program);
        }
        Ok(())
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Channel<Msg>,
        _: &str,
        port: u32,
        _: &str,
        _: u32,
        reply: client::ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Error> {
        // Dropping the reply refuses, as for every port that nobody asked for.
        if let Some(remote) = notes(&self.notes).remotes.get_mut(&port) {
            remote.carry(channel, reply);
        }
        Ok(())
    }

    async fn disconnected(&mut self, reason: DisconnectReason<Error>) -> Result<(), Error> {
        let (text, result) = match reason {
            DisconnectReason::ReceivedDisconnect(info) => (printable(&info.message), Ok(())),
            DisconnectReason::Error(e) => (e.to_string(), Err(e)),
        };
        notes(&self.notes).lost = Some(text);
        result
    }
}

/// A server someone is signed in to. The connection closes when the last user of it is dropped.
pub struct Connection {
    /// The server's own, after those of the hosts it is reached through.
    handles: Vec<Handle<Client>>,
    notes: Shared,
    user: String,
    terminals: Mutex<Terminals>,
    turn: tokio::sync::Mutex<()>,
    gate: Option<Gate>,
}

/// A stream to a port, through a connection that lasts as long as it does.
pub struct Passage {
    stream: ChannelStream<Msg>,
    _connection: Arc<Connection>,
}

impl AsyncRead for Passage {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl AsyncWrite for Passage {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

/// The terminals of a connection by number, in the order they were opened.
#[derive(Default)]
struct Terminals {
    count: u64,
    open: Vec<u64>,
}

impl Connection {
    /// Connects to the last host of `route` through the others, in order. Only that last one may
    /// show windows on `display`, if there is one.
    pub async fn open(
        route: Vec<Host>,
        known_hosts: PathBuf,
        display: Option<Display>,
        ask: impl Fn(Ask) + Send + Sync + 'static,
    ) -> Result<Connection, Error> {
        let ask: AskFn = Arc::new(ask);
        let mut open = Connection {
            handles: Vec::new(),
            notes: Shared::default(),
            user: String::new(),
            terminals: Mutex::default(),
            turn: Default::default(),
            gate: display.and_then(Gate::new),
        };
        for (at, host) in route.iter().enumerate() {
            let last = at + 1 == route.len();
            let gate = open.gate.clone().filter(|_| last);
            open.hop(host, last, &known_hosts, gate, &ask).await?;
        }
        if open.handles.is_empty() {
            return Err(Error::Cancelled);
        }
        Ok(open)
    }

    async fn hop(
        &mut self,
        host: &Host,
        last: bool,
        known_hosts: &Path,
        gate: Option<Gate>,
        ask: &AskFn,
    ) -> Result<(), Error> {
        let greet = || self.greet(host, last, known_hosts, gate.clone(), ask);
        let (mut handle, mut shared) = greet().await?;

        let (answer, answered) = oneshot::channel();
        ask(Ask::Account {
            host: Box::new(host.clone()),
            answer,
        });
        let saved = answered.await.map_err(|_| Error::Cancelled)?;
        let known = saved.as_ref().map(|s| s.user.as_str());
        let known = known.filter(|u| !u.is_empty()).unwrap_or(&host.user);
        let user = if known.is_empty() {
            let field = Field {
                label: t("User name").into(),
                visible: true,
            };
            let title = tf!("Sign in to {host}", host = host.title());
            let whose = Whose {
                host: host.clone(),
                user: String::new(),
            };
            let whose = Some(Box::new(whose));
            let answer = secrets(&**ask, title, String::new(), None, vec![field], whose).await?;
            answer[0].trim().to_owned()
        } else {
            known.to_owned()
        };
        let (mut keys, mut untried, mut note) = (true, 0, "");
        loop {
            // A password that was refused is not sent again.
            let unsent = saved
                .as_ref()
                .filter(|s| keys || !s.sent.load(Ordering::Relaxed));
            let login = Login {
                handle: &mut handle,
                user: user.clone(),
                typed: saved.as_ref().is_some_and(|s| s.typed),
                sent: saved.as_ref().map(|s| s.sent.clone()).unwrap_or_default(),
                saved: unsent.map(|s| s.password.clone()),
                host,
                ask: &**ask,
                keys,
                untried,
                refused: 0,
                note,
                told: false,
                missing: None,
                answered: false,
            };
            match login.run().await? {
                Outcome::SignedIn => break,
                // Only once, as no keys are tried then.
                Outcome::UsedUp {
                    untried: left,
                    note: why,
                } => (keys, untried, note) = (false, left, why),
            }
            (handle, shared) = greet().await?;
        }
        self.handles.push(handle);
        self.notes = shared;
        self.user = user;
        Ok(())
    }

    /// Connects to `host` and checks its key, up to where signing in begins.
    async fn greet(
        &self,
        host: &Host,
        last: bool,
        known_hosts: &Path,
        gate: Option<Gate>,
        ask: &AskFn,
    ) -> Result<(Handle<Client>, Shared), Error> {
        let (address, port) = (host.address.clone(), host.port());
        let unreachable = |reason: String| Error::Unreachable {
            host: match last {
                true => tf!("{address}, port {port}", address, port),
                false => tf!("the jump host {address}, port {port}", address, port),
            },
            reason,
        };
        let silent = || unreachable(t("not an SSH server").into());
        let records = Records::read(known_hosts, &address, port).map_err(|e| Error::KeyFile {
            path: known_hosts.to_path_buf(),
            reason: e.to_string(),
        })?;
        let config = config(&records, host.outdated);
        let shared = Shared::default();
        notes(&shared).host = host.title().to_owned();
        let asking = Arc::new(AtomicBool::new(false));
        let client = Client {
            asking: asking.clone(),
            host: address.clone(),
            port,
            known_hosts: known_hosts.to_path_buf(),
            records,
            ask: ask.clone(),
            notes: shared.clone(),
            gate,
        };

        let handle = match self.handles.last() {
            None => {
                let connecting = async {
                    let places = tokio::net::lookup_host((address.as_str(), port)).await;
                    let places: Vec<_> = places
                        .map_err(|_| t("unknown host name").to_owned())?
                        .collect();
                    let stream = TcpStream::connect(&*places).await;
                    let stream = stream.map_err(|e| unreached(&e))?;
                    stream.set_nodelay(true).map_err(|e| unreached(&e))?;
                    Ok(stream)
                };
                let stream = timeout(CONNECT_TIME, connecting)
                    .await
                    .unwrap_or_else(|_| Err(t("no answer").into()))
                    .map_err(unreachable)?;
                let greeting = client::connect_stream(config, stream, client);
                greeted(GREET_TIME, greeting, &asking, silent).await?
            }
            Some(through) => {
                let opening = through.channel_open_direct_tcpip(
                    address.as_str(),
                    port.into(),
                    "127.0.0.1",
                    0,
                );
                let jump = notes(&self.notes).host.clone();
                let channel = timeout(GREET_TIME, opening)
                    .await
                    .map_err(|_| stuck(&jump, &address, port))?
                    .map_err(|e| no_way(&jump, &address, port, e.into()))?;
                let greeting = client::connect_stream(config, channel.into_stream(), client);
                greeted(GREET_TIME, greeting, &asking, silent).await?
            }
        };
        Ok((handle, shared))
    }

    fn server(&self) -> &Handle<Client> {
        self.handles
            .last()
            .expect("open() never returns an empty route")
    }

    pub fn user(&self) -> &str {
        &self.user
    }

    pub fn is_closed(&self) -> bool {
        self.server().is_closed()
    }

    /// Starts the user's shell.
    pub async fn shell(self: &Arc<Self>, size: Size) -> Result<Wire, Error> {
        Ok(self.terminal(None, size).await?.0)
    }

    /// Starts `command` in a terminal, or the user's shell without one. The number is for
    /// [`Connection::finder`].
    pub async fn terminal(
        self: &Arc<Self>,
        command: Option<&str>,
        size: Size,
    ) -> Result<(Wire, u64), Error> {
        let mut channel = self.server().channel_open_session().await?;
        let (cols, rows, width, height) = pixels(size);
        let modes = [(Pty::IUTF8, 1)];
        channel
            .request_pty(false, "xterm-256color", cols, rows, width, height, &modes)
            .await?;
        // Best effort: if the server accepts TERM_PROGRAM, remote programs (such as croft) can
        // recognize Kitty graphics. The default sshd AcceptEnv usually rejects it silently; the
        // pty still works, and remote programs mostly rely on TERM anyway.
        let _ = channel.set_env(false, "TERM_PROGRAM", "lux").await;
        // A container has its own idea of where windows go, so only the server's own shell asks.
        let windows = match &self.gate {
            Some(gate) if command.is_none() => ask_for_windows(&mut channel, gate).await?,
            _ => true,
        };
        let number = {
            // One at a time, so that the server starts them in the order of their numbers.
            let _turn = self.turn.lock().await;
            match command {
                None => channel.request_shell(true).await?,
                Some(command) => channel.exec(true, command).await?,
            }
            let mut terminals = self.terminals();
            terminals.count += 1;
            let number = terminals.count;
            terminals.open.push(number);
            number
        };
        let (mut from, to) = channel.split();

        let (output, output_rx) = mpsc::channel(OUTPUT_QUEUE);
        let (input, mut input_rx) = mpsc::unbounded_channel();
        let banner = std::mem::take(&mut notes(&self.notes).banner);
        if !banner.is_empty() {
            let text = banner.replace('\n', "\r\n").into_bytes();
            let _ = output.send(FromProgram::Output(text)).await;
        }
        if !windows {
            let text = t(NO_WINDOWS).as_bytes().to_vec();
            let _ = output.send(FromProgram::Output(text)).await;
        }

        // Both tasks hold the connection, so it lasts as long as the shell does.
        let connection = self.clone();
        let reader = tokio::spawn(async move {
            let mut end = None;
            while let Some(message) = from.wait().await {
                let bytes = match message {
                    ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. } => data,
                    ChannelMsg::Failure => {
                        end = Some(End::Lost(t("The server did not start a shell").into()));
                        break;
                    }
                    ChannelMsg::ExitStatus { exit_status } => {
                        end = Some(End::Exited(exit_status));
                        continue;
                    }
                    ChannelMsg::ExitSignal { signal_name, .. } => {
                        end = Some(End::Lost(tf!(
                            "Ended by {signal_name}",
                            signal_name = format!("{signal_name:?}")
                        )));
                        continue;
                    }
                    ChannelMsg::Close => break,
                    _ => continue,
                };
                if output
                    .send(FromProgram::Output(bytes.to_vec()))
                    .await
                    .is_err()
                {
                    return;
                }
            }
            connection.terminals().open.retain(|n| *n != number);
            let lost = || {
                let why = notes(&connection.notes).lost.clone();
                End::Lost(why.unwrap_or_else(|| t("The connection was closed").into()))
            };
            let _ = output
                .send(FromProgram::Ended(end.unwrap_or_else(lost)))
                .await;
        });
        let connection = self.clone();
        tokio::spawn(async move {
            while let Some(message) = input_rx.recv().await {
                let sent = match message {
                    ToProgram::Input(bytes) => to.data_bytes(bytes).await,
                    ToProgram::Resize(size) => {
                        let (cols, rows, width, height) = pixels(size);
                        to.window_change(cols, rows, width, height).await
                    }
                };
                if sent.is_err() {
                    break;
                }
            }
            let _ = to.close().await;
            reader.abort();
            connection.terminals().open.retain(|n| *n != number);
        });
        let wire = Wire {
            output: output_rx,
            input: WireInput::unbounded(input),
            process: None,
            close_guard: None,
        };
        Ok((wire, number))
    }

    fn terminals(&self) -> std::sync::MutexGuard<'_, Terminals> {
        let terminals = self.terminals.lock();
        terminals.unwrap_or_else(PoisonError::into_inner)
    }

    /// Which of the open terminals has this number, and how many there are.
    pub(crate) fn place_of(&self, number: u64) -> Option<(usize, usize)> {
        let open = &self.terminals().open;
        let at = open.iter().position(|n| *n == number)?;
        Some((at, open.len()))
    }

    /// Finds the folder that a terminal is in. Its number is from [`Connection::terminal`].
    /// Nothing is found while a shell in a container is in front.
    pub fn finder(self: &Arc<Self>, number: u64) -> Finder {
        let shell = ShellWay::new(self.clone(), "");
        Finder::new(shell, Terminal::Of(self.clone(), number), false)
    }

    /// The same for a terminal that begins in a container its host can look into. Nothing is found
    /// while something outside of it, or in a container inside it, is in front.
    pub fn finder_through(self: &Arc<Self>, number: u64) -> Finder {
        let shell = ShellWay::new(self.clone(), "");
        Finder::new(shell, Terminal::Of(self.clone(), number), true)
    }

    /// The same for a terminal in a container that its host can't look into. `mark` is in the
    /// environment of what runs in it.
    pub fn finder_in(self: &Arc<Self>, inside: &str, mark: &str) -> Finder {
        let shell = ShellWay::new(self.clone(), inside);
        let mark = RemotePath(format!("/{mark}").into_bytes());
        Finder::new(shell, Terminal::Marked(mark), false)
    }

    /// Runs a script with `/bin/sh`, without a terminal, and returns what it prints.
    ///
    /// The script goes in as input, so the user's own shell never has to read it.
    pub async fn script(&self, script: &str) -> Result<String, Error> {
        self.script_in("", script).await
    }

    /// The same in a container, with a command that runs another one inside it.
    pub async fn script_in(&self, inside: &str, script: &str) -> Result<String, Error> {
        let work = async {
            let mut channel = self.channel().await?;
            let out = said(&mut channel, inside, script).await;
            let _ = channel.close().await;
            out
        };
        timeout(SCRIPT_TIME, work)
            .await
            .map_err(|_| slow_answer())?
    }

    /// The same for something small that is asked often. The channel is closed when `time` is up,
    /// also one that the server only opens later, as it allows just a few at once.
    pub async fn short_script(
        self: &Arc<Self>,
        inside: String,
        script: &'static str,
        time: Duration,
    ) -> Result<String, Error> {
        let connection = self.clone();
        let work = tokio::spawn(async move {
            let mut channel = connection.channel().await?;
            let out = timeout(time, said(&mut channel, &inside, script)).await;
            let _ = channel.close().await;
            out.map_err(|_| slow_answer())?
        });
        match timeout(time, work).await {
            Ok(done) => done.map_err(|_| Error::Cancelled)?,
            Err(_) => Err(slow_answer()),
        }
    }

    pub(crate) async fn channel(&self) -> Result<Channel<Msg>, Error> {
        Ok(self.server().channel_open_session().await?)
    }

    /// A way through this server to a port of it, or of another computer that it reaches.
    /// `localhost` is the server itself.
    pub async fn tunnel(self: &Arc<Self>, address: &str, port: u16) -> Result<Passage, Error> {
        let through = notes(&self.notes).host.clone();
        // On its own, so that closing the tab meanwhile does not abandon it, as in `forward.rs`.
        let (connection, to) = (self.clone(), address.to_owned());
        let opening = tokio::spawn(async move {
            let opening = connection.reach(&to, port, 0);
            timeout(CONNECT_TIME, opening)
                .await
                .map(|opened| opened.map(Channel::into_stream))
        });
        let stream = match opening.await.map_err(|_| Error::Cancelled)? {
            Err(_) => Err(stuck(&through, address, port)),
            Ok(opened) => opened.map_err(|e| no_way(&through, address, port, e)),
        }?;
        Ok(Passage {
            stream,
            _connection: self.clone(),
        })
    }

    /// Has the server connect to a place it can reach. `from` is the port of the program here.
    pub(crate) async fn reach(
        &self,
        host: &str,
        port: u16,
        from: u16,
    ) -> Result<Channel<Msg>, Error> {
        let (server, port, from) = (self.server(), port.into(), from.into());
        Ok(server
            .channel_open_direct_tcpip(host, port, "127.0.0.1", from)
            .await?)
    }

    /// Lets `remote` answer what comes from a port of the server. False when it has one already.
    pub(crate) fn expect(&self, port: u16, remote: Remote) -> bool {
        use std::collections::hash_map::Entry;
        match notes(&self.notes).remotes.entry(port.into()) {
            Entry::Occupied(_) => false,
            Entry::Vacant(free) => {
                free.insert(remote);
                true
            }
        }
    }

    /// Ends what goes through a port of the server, and takes nothing more from it.
    pub(crate) fn forget(&self, port: u16) {
        let gone = notes(&self.notes).remotes.remove(&port.into());
        drop(gone);
    }

    pub(crate) async fn listen_there(&self, port: u16) -> Result<(), Error> {
        self.server().tcpip_forward(LISTEN, port.into()).await?;
        Ok(())
    }

    pub(crate) async fn stop_listening(&self, port: u16) -> Result<(), Error> {
        let server = self.server();
        Ok(server.cancel_tcpip_forward(LISTEN, port.into()).await?)
    }

    /// Opens the server's files.
    pub async fn files(self: &Arc<Self>) -> Result<Files, Error> {
        let channel = self.channel().await?;
        channel.request_subsystem(true, "sftp").await?;
        self.sftp(channel).await
    }

    /// Opens the files of a container, with a command that runs another one inside it.
    pub async fn files_in(self: &Arc<Self>, inside: &str) -> Result<Files, Error> {
        let shell = ShellWay::new(self.clone(), inside);
        let home = shell.home().await?;
        Ok(Files::new(self.clone(), Way::Shell(shell), home))
    }

    /// Opens the server's files as root, through sudo.
    ///
    /// Without a password it only works for someone sudo asks for none. [`Error::Password`] says
    /// that one is needed, or that this was not the right one. It is tried once.
    pub async fn files_as_root(
        self: &Arc<Self>,
        password: Option<Zeroizing<String>>,
    ) -> Result<Files, Error> {
        let mut channel = self.channel().await?;
        let how = if password.is_some() { "-S -p ''" } else { "-n" };
        let command = format!("LC_ALL=C sudo {how} -- {}", sh(&root::script()));
        channel.exec(true, sh(&command)).await?;
        if let Some(password) = password {
            let mut line = Zeroizing::new(Vec::with_capacity(password.len() + 1));
            line.extend_from_slice(password.as_bytes());
            line.push(b'\n');
            channel.data(&line[..]).await?;
        }
        let mut said = Vec::new();
        let mut out = Vec::new();
        let ready = async {
            while let Some(message) = channel.wait().await {
                match message {
                    ChannelMsg::Data { data } => out.extend_from_slice(&data),
                    ChannelMsg::ExtendedData { data, .. } => said.extend_from_slice(&data),
                    ChannelMsg::Failure | ChannelMsg::Close => break,
                    _ => {}
                }
                // Asked again, sudo would take what follows for more passwords.
                let again = |s: &[u8]| String::from_utf8_lossy(s).contains("try again");
                if out.ends_with(READY) || again(&said) || said.len() + out.len() > 1 << 16 {
                    break;
                }
            }
        };
        let answered = timeout(SCRIPT_TIME, ready).await.is_ok();
        if out.ends_with(READY) {
            let (stream, looks) = root::split(channel);
            let (sftp, home) = Sftp::new(stream).await?;
            let way = Way::Sftp(sftp.with(looks));
            return Ok(Files::new(self.clone(), way, home));
        }
        let _ = channel.close().await;
        let said = printable(&String::from_utf8_lossy(&said));
        let wrong = ["password is required", "try again", "incorrect password"];
        if wrong.iter().any(|w| said.contains(w)) {
            return Err(Error::Password);
        }
        let last = said.lines().map(str::trim).rfind(|l| !l.is_empty());
        Err(Error::Files(match last {
            _ if !answered => t("sudo did not answer in time").into(),
            Some(l) if l.contains("not found") => t("There is no sudo on this server").into(),
            Some(last) => last.into(),
            None => t("The server did not open its files with sudo").into(),
        }))
    }

    async fn sftp(self: &Arc<Self>, channel: Channel<Msg>) -> Result<Files, Error> {
        let (sftp, home) = Sftp::new(channel.into_stream()).await?;
        Ok(Files::new(self.clone(), Way::Sftp(sftp), home))
    }
}

/// Tells the server that graphical programs can be shown. False when it does not want to.
async fn ask_for_windows(channel: &mut Channel<Msg>, gate: &Gate) -> Result<bool, Error> {
    channel
        .request_x11(true, false, PROTOCOL, gate.cookie(), 0)
        .await?;
    while let Some(message) = channel.wait().await {
        match message {
            ChannelMsg::Success => return Ok(true),
            ChannelMsg::Failure => return Ok(false),
            _ => {}
        }
    }
    Err(russh::Error::Disconnect.into())
}

/// A command for `/bin/sh`, whatever the user's own shell is.
pub(crate) fn sh(command: &str) -> String {
    format!("/bin/sh -c '{}'", command.replace('\'', "'\\''"))
}

pub(crate) fn slow_answer() -> Error {
    Error::Files(t("The server did not answer in time").into())
}

/// What `/bin/sh` prints when it gets this script as input.
async fn said(channel: &mut Channel<Msg>, inside: &str, script: &str) -> Result<String, Error> {
    let command = format!("{inside} /bin/sh");
    channel.exec(true, command.trim_start()).await?;
    channel.data(script.as_bytes()).await?;
    channel.eof().await?;
    let mut out = Vec::new();
    while let Some(message) = channel.wait().await {
        match message {
            ChannelMsg::Data { data } => out.extend_from_slice(&data),
            ChannelMsg::Failure | ChannelMsg::Close => break,
            _ => {}
        }
        if out.len() > SCRIPT_OUTPUT {
            break;
        }
    }
    Ok(String::from_utf8_lossy(&out).into_owned())
}

impl Drop for Connection {
    fn drop(&mut self) {
        let handles = std::mem::take(&mut self.handles);
        // Say goodbye when there is a runtime to do it on. Dropping the handles ends them anyway.
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                for handle in handles.iter().rev() {
                    let _ = handle.disconnect(Disconnect::ByApplication, "", "").await;
                }
            });
        }
    }
}

fn pixels(size: Size) -> (u32, u32, u32, u32) {
    let (cols, rows) = (u32::from(size.cols), u32::from(size.rows));
    (
        cols,
        rows,
        cols * u32::from(size.cell_width),
        rows * u32::from(size.cell_height),
    )
}

/// Asks first for the kind of key on record, as OpenSSH does. Without that, a server with
/// several keys could show one that isn't on record and look changed.
///
/// `outdated` adds what old equipment needs, after everything better: a server that knows any of
/// that still uses it.
fn config(records: &Records, outdated: bool) -> Arc<client::Config> {
    let mut keys = Preferred::DEFAULT.key.into_owned();
    // A signature over SHA-1 can be forged by now. OpenSSH stopped taking them in 2021.
    if !outdated {
        keys.retain(|key| !matches!(key, Algorithm::Rsa { hash: None }));
    }
    keys.sort_by_key(|key| !records.has(key));
    let mut config = client::Config::default();
    config.preferred = Preferred {
        key: keys.into(),
        ..Preferred::DEFAULT
    };
    if outdated {
        let more = &mut config.preferred;
        // The names after the exchanges are not exchanges, and their place says nothing.
        more.kex.to_mut().extend([
            kex::ECDH_SHA2_NISTP256,
            kex::ECDH_SHA2_NISTP384,
            kex::ECDH_SHA2_NISTP521,
            kex::DH_GEX_SHA1,
            kex::DH_G14_SHA1,
            kex::DH_G1_SHA1,
        ]);
        let ciphers = [
            cipher::AES_256_CBC,
            cipher::AES_192_CBC,
            cipher::AES_128_CBC,
        ];
        more.cipher.to_mut().extend(ciphers);
        more.mac
            .to_mut()
            .extend([mac::HMAC_SHA1_ETM, mac::HMAC_SHA1]);
    }
    config.keepalive_interval = Some(KEEPALIVE);
    config.nodelay = true;
    Arc::new(config)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_silent_server_is_given_up_but_not_while_a_person_reads() {
        let short = Duration::from_millis(40);
        let silent = || Error::Cancelled;
        let never = std::future::pending::<Result<(), Error>>;
        let asking = AtomicBool::new(false);
        let gave_up = greeted(short, never(), &asking, silent).await;
        assert!(matches!(gave_up, Err(Error::Cancelled)));

        asking.store(true, Ordering::Relaxed);
        let answers = async {
            tokio::time::sleep(short * 5).await;
            asking.store(false, Ordering::Relaxed);
            Ok(7)
        };
        assert_eq!(greeted(short, answers, &asking, silent).await.unwrap(), 7);
    }
}
