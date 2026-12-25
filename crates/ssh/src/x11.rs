//! Graphical programs of a server, as windows on this computer.
//!
//! The server gets a made-up password for the display. Only who shows it is let through, and the
//! display's real one takes its place here, so no server ever sees that. What was not asked for is
//! refused: a server can't open a window on a connection that has none switched on.

use std::io;
use std::sync::Arc;
use std::time::Duration;

use data_encoding::HEXLOWER;
use futures_util::future::BoxFuture;
use ring::rand::{SecureRandom, SystemRandom};
use russh::Channel;
use russh::client::Msg;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, copy_bidirectional};
use tokio::sync::Semaphore;
use tokio::time::timeout;

/// The one kind of password for a display that everything knows.
pub(crate) const PROTOCOL: &str = "MIT-MAGIC-COOKIE-1";
pub type Cookie = [u8; 16];

/// How long a program may take to introduce itself.
const PATIENCE: Duration = Duration::from_secs(15);
/// How many programs may be connected at once. X servers take about as many.
const PROGRAMS: usize = 200;

pub trait Pipe: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Pipe for T {}

/// A new connection to an X server, and the password it takes.
pub type Opened = io::Result<(Box<dyn Pipe>, Cookie)>;

/// Where the windows go. Called once for each program, the first time when one is really started.
#[derive(Clone)]
pub struct Display(Arc<dyn Fn() -> BoxFuture<'static, Opened> + Send + Sync>);

impl Display {
    pub fn new<F>(open: impl Fn() -> F + Send + Sync + 'static) -> Display
    where
        F: Future<Output = Opened> + Send + 'static,
    {
        Display(Arc::new(move || Box::pin(open())))
    }
}

/// Stands between a server's programs and the display.
#[derive(Clone)]
pub(crate) struct Gate {
    display: Display,
    /// What the server is told.
    cookie: Cookie,
    room: Arc<Semaphore>,
}

impl Gate {
    /// `None` when the system has no random numbers to give.
    pub fn new(display: Display) -> Option<Gate> {
        let mut cookie = Cookie::default();
        SystemRandom::new().fill(&mut cookie).ok()?;
        Some(Gate {
            display,
            cookie,
            room: Arc::new(Semaphore::new(PROGRAMS)),
        })
    }

    pub fn cookie(&self) -> String {
        HEXLOWER.encode(&self.cookie)
    }

    /// Carries one program until it ends. `None` when there are too many.
    pub fn carry(&self, channel: Channel<Msg>) -> Option<impl Future<Output = ()> + use<>> {
        let place = self.room.clone().try_acquire_owned().ok()?;
        let gate = self.clone();
        Some(async move {
            let _place = place;
            // Either side going away is how a program ends, and nothing to report.
            let _ = gate.serve(channel.into_stream()).await;
        })
    }

    async fn serve(&self, mut program: impl Pipe) -> io::Result<()> {
        let hello = timeout(PATIENCE, Hello::read(&mut program)).await??;
        if !hello.shows(&self.cookie) {
            return hello.refuse(&mut program, "Not allowed").await;
        }
        // Why not is nothing the server should know.
        let Ok((mut display, cookie)) = (self.display.0)().await else {
            return hello
                .refuse(&mut program, "The display does not open")
                .await;
        };
        display.write_all(&hello.with(&cookie)).await?;
        copy_bidirectional(&mut program, &mut display).await?;
        Ok(())
    }
}

/// How a program introduces itself to an X server.
struct Hello {
    version: [u8; 4],
    protocol: Vec<u8>,
    secret: Vec<u8>,
}

impl Hello {
    /// Longer names and passwords than any real ones are not worth reading.
    const LONGEST: u16 = 256;

    async fn read(from: &mut (impl AsyncRead + Unpin)) -> io::Result<Hello> {
        let mut head = [0; 12];
        from.read_exact(&mut head).await?;
        let number = |at: usize| u16::from_le_bytes([head[at], head[at + 1]]);
        // Big-endian computers, which are rare, need code in the X server that has had many
        // holes. X.Org switches it off too since 26.1.
        if head[0] != b'l' {
            return Err(io::Error::other("a byte order that is not supported"));
        }
        let (protocol, secret) = (number(6), number(8));
        if protocol.max(secret) > Hello::LONGEST {
            return Err(io::Error::other("not an X11 program"));
        }
        let mut part = async |size: u16| {
            let mut bytes = vec![0; usize::from(size).next_multiple_of(4)];
            from.read_exact(&mut bytes).await?;
            bytes.truncate(size.into());
            Ok::<_, io::Error>(bytes)
        };
        Ok(Hello {
            version: [head[2], head[3], head[4], head[5]],
            protocol: part(protocol).await?,
            secret: part(secret).await?,
        })
    }

    /// Takes the same time wherever the passwords differ.
    fn shows(&self, cookie: &Cookie) -> bool {
        let pairs = self.secret.iter().zip(cookie);
        let differ = std::hint::black_box(pairs.fold(0, |all, (a, b)| all | (a ^ b)));
        self.protocol == PROTOCOL.as_bytes() && self.secret.len() == cookie.len() && differ == 0
    }

    /// The same words with another password.
    fn with(&self, cookie: &Cookie) -> Vec<u8> {
        let mut out = vec![b'l', 0];
        out.extend_from_slice(&self.version);
        out.extend_from_slice(&(PROTOCOL.len() as u16).to_le_bytes());
        out.extend_from_slice(&(cookie.len() as u16).to_le_bytes());
        out.extend_from_slice(&[0; 2]);
        out.extend_from_slice(PROTOCOL.as_bytes());
        out.resize(out.len().next_multiple_of(4), 0);
        out.extend_from_slice(cookie);
        out
    }

    /// Says no the way an X server does, so that the program can show why.
    async fn refuse(&self, to: &mut (impl AsyncWrite + Unpin), why: &str) -> io::Result<()> {
        let mut why: Vec<u8> = why.bytes().filter(|b| (32..127).contains(b)).collect();
        why.truncate(200);
        why.push(b'\n');
        let size = why.len() as u8;
        why.resize(why.len().next_multiple_of(4), 0);
        let mut out = vec![0, size];
        out.extend_from_slice(&self.version);
        out.extend_from_slice(&((why.len() / 4) as u16).to_le_bytes());
        out.extend_from_slice(&why);
        to.write_all(&out).await?;
        to.shutdown().await
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::duplex;

    use super::*;

    fn hello(order: u8, protocol: &str, secret: &[u8]) -> Vec<u8> {
        let mut out = vec![order, 0, 11, 0, 0, 0];
        out.extend_from_slice(&(protocol.len() as u16).to_le_bytes());
        out.extend_from_slice(&(secret.len() as u16).to_le_bytes());
        out.extend_from_slice(&[0; 2]);
        for part in [protocol.as_bytes(), secret] {
            out.extend_from_slice(part);
            out.resize(out.len().next_multiple_of(4), 0);
        }
        out
    }

    /// What the display and the program get when a program says `said`.
    async fn through(said: impl Fn(&Cookie) -> Vec<u8>) -> (Option<Vec<u8>>, Vec<u8>) {
        let (to_display, mut opened) = tokio::sync::mpsc::unbounded_channel();
        let display = Display::new(move || {
            let (near, far) = duplex(4096);
            to_display.send(far).unwrap();
            async { Ok((Box::new(near) as Box<dyn Pipe>, [9; 16])) }
        });
        let gate = Gate::new(display).unwrap();
        let (mut program, channel) = duplex(4096);
        program.write_all(&said(&gate.cookie)).await.unwrap();
        program.shutdown().await.unwrap();
        let (_, (got, told)) = tokio::join!(gate.serve(channel), async {
            // The display hangs up after it has heard everything.
            let mut told = Vec::new();
            let heard = async {
                let mut got = Vec::new();
                let mut display = opened.recv().await?;
                display.read_to_end(&mut got).await.unwrap();
                Some(got)
            };
            let (got, _) = tokio::join!(
                async {
                    timeout(Duration::from_millis(300), heard)
                        .await
                        .ok()
                        .flatten()
                },
                program.read_to_end(&mut told)
            );
            (got, told)
        });
        (got, told)
    }

    #[tokio::test]
    async fn the_right_password_is_swapped_for_the_real_one() {
        let (got, told) = through(|cookie| {
            let mut said = hello(b'l', PROTOCOL, cookie);
            said.extend_from_slice(b"and more");
            said
        })
        .await;
        let mut wanted = hello(b'l', PROTOCOL, &[9; 16]);
        wanted.extend_from_slice(b"and more");
        assert_eq!(got.unwrap(), wanted);
        assert!(told.is_empty());
    }

    #[tokio::test]
    async fn everyone_else_never_reaches_the_display() {
        let refused = async |said: fn(&Cookie) -> Vec<u8>| {
            let (got, told) = through(said).await;
            assert_eq!(got, None);
            told
        };
        let no = refused(|_| hello(b'l', PROTOCOL, &[1; 16])).await;
        assert_eq!((no[0], &no[8..19]), (0, &b"Not allowed"[..]));
        assert_eq!(no.len(), 8 + 4 * usize::from(no[6]));
        assert_eq!(refused(|_| hello(b'l', "", b"")).await[0], 0);
        assert_eq!(refused(|c| hello(b'l', PROTOCOL, &c[..15])).await[0], 0);
        assert_eq!(refused(|_| hello(b'l', PROTOCOL, b"")).await[0], 0);
        assert_eq!(
            refused(|c| hello(b'l', "XDM-AUTHORIZATION-1", c)).await[0],
            0
        );
        // These don't get an answer.
        assert!(refused(|c| hello(b'B', PROTOCOL, c)).await.is_empty());
        assert!(refused(|_| vec![b'l'; 12]).await.is_empty());
        assert!(refused(|_| b"GET /".to_vec()).await.is_empty());
    }
}
