//! The few words of the X protocol that Lux itself says to the desktop's display.

use std::io;
use std::path::Path;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::time::{Duration, timeout};

use crate::Cookie;
use crate::address::PROTOCOL;

const PATIENCE: Duration = Duration::from_secs(10);
/// Seconds that a password outlives its last user, should Lux end without taking it back.
const OUTLIVES: u32 = 60;

pub const ERROR: u8 = 0;
pub const REPLY: u8 = 1;
/// The one kind of event that can be longer than 32 bytes.
pub const LONG_EVENT: u8 = 35;

const INTERN_ATOM: u8 = 16;
const GET_INPUT_FOCUS: u8 = 43;
const QUERY_EXTENSION: u8 = 98;

const GENERATE: u8 = 1;
const REVOKE: u8 = 2;
/// Which values follow: how long it lasts, and how far its programs are trusted.
const TIMEOUT_AND_TRUST: u32 = 0b11;
const UNTRUSTED: u32 = 1;

pub fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

pub fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

pub fn put_u32(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

/// A password whose programs the display keeps away from those of the desktop.
#[derive(Clone, Copy)]
pub struct Untrusted {
    pub cookie: Cookie,
    id: u32,
}

pub struct Talk(UnixStream);

impl Talk {
    pub async fn open(socket: &Path, cookie: Option<&Cookie>) -> io::Result<Talk> {
        let greet = async {
            let mut stream = UnixStream::connect(socket).await?;
            let (protocol, secret) = cookie.map_or((&b""[..], &b""[..]), |c| (PROTOCOL, c));
            let mut hello = vec![b'l', 0, 11, 0, 0, 0];
            hello.extend_from_slice(&(protocol.len() as u16).to_le_bytes());
            hello.extend_from_slice(&(secret.len() as u16).to_le_bytes());
            hello.extend_from_slice(&[0; 2]);
            pad(&mut hello, protocol);
            pad(&mut hello, secret);
            stream.write_all(&hello).await?;
            let answer = setup(&mut stream).await?;
            if answer[0] != 1 {
                let why = answer[8..].iter().filter(|b| (32..127).contains(*b));
                let why: String = why.map(|b| char::from(*b)).collect();
                return Err(io::Error::other(why));
            }
            Ok(Talk(stream))
        };
        timeout(PATIENCE, greet).await?
    }

    /// Sends one request that has an answer, and waits for it.
    async fn ask(&mut self, request: &[u8]) -> io::Result<Vec<u8>> {
        let answer = async {
            self.0.write_all(request).await?;
            loop {
                let mut answer = vec![0; 32];
                self.0.read_exact(&mut answer).await?;
                match answer[0] {
                    REPLY => {
                        let more = u64::from(u32_at(&answer, 4)) * 4;
                        let read = (&mut self.0).take(more).read_to_end(&mut answer).await?;
                        if read as u64 == more {
                            return Ok(answer);
                        }
                        return Err(io::ErrorKind::UnexpectedEof.into());
                    }
                    ERROR => return Err(io::Error::other("the display said no")),
                    // Everyone is told when the keyboard changes.
                    _ => {}
                }
            }
        };
        timeout(PATIENCE, answer).await?
    }

    /// Whether the display still answers here.
    pub async fn ping(&mut self) -> io::Result<()> {
        self.ask(&[GET_INPUT_FOCUS, 0, 1, 0]).await.map(drop)
    }

    /// The number that requests of an extension begin with, if this connection may use it.
    pub async fn extension(&mut self, name: &str) -> io::Result<Option<u8>> {
        let answer = self.ask(&named(QUERY_EXTENSION, name)).await?;
        Ok((answer[8] != 0).then_some(answer[9]))
    }

    pub async fn atom(&mut self, name: &str) -> io::Result<u32> {
        let answer = self.ask(&named(INTERN_ATOM, name)).await?;
        Ok(u32_at(&answer, 8))
    }

    /// Makes a new password for programs that are not trusted.
    pub async fn untrusted(&mut self, security: u8) -> io::Result<Untrusted> {
        let mut request = vec![security, GENERATE, 0, 0];
        request.extend_from_slice(&(PROTOCOL.len() as u16).to_le_bytes());
        request.extend_from_slice(&[0; 2]);
        request.extend_from_slice(&TIMEOUT_AND_TRUST.to_le_bytes());
        pad(&mut request, PROTOCOL);
        request.extend_from_slice(&OUTLIVES.to_le_bytes());
        request.extend_from_slice(&UNTRUSTED.to_le_bytes());
        let answer = self.ask(&sized(request)).await?;
        let size = usize::from(u16_at(&answer, 12));
        let cookie = answer.get(32..32 + size).and_then(|c| c.try_into().ok());
        Ok(Untrusted {
            cookie: cookie.ok_or_else(|| io::Error::other("an unknown kind of password"))?,
            id: u32_at(&answer, 8),
        })
    }

    /// Takes a password back. The display ends every program that came in with it.
    pub async fn revoke(&mut self, security: u8, password: &Untrusted) -> io::Result<()> {
        let mut request = vec![security, REVOKE, 2, 0];
        request.extend_from_slice(&password.id.to_le_bytes());
        self.0.write_all(&request).await?;
        self.ping().await
    }
}

/// What a display answers to a greeting, whether it is yes or no.
pub async fn setup(from: &mut UnixStream) -> io::Result<Vec<u8>> {
    let mut answer = vec![0; 8];
    from.read_exact(&mut answer).await?;
    answer.resize(8 + 4 * usize::from(u16_at(&answer, 6)), 0);
    from.read_exact(&mut answer[8..]).await?;
    Ok(answer)
}

fn pad(out: &mut Vec<u8>, part: &[u8]) {
    out.extend_from_slice(part);
    out.resize(out.len().next_multiple_of(4), 0);
}

/// Fills in how long a request is.
fn sized(mut request: Vec<u8>) -> Vec<u8> {
    let words = (request.len() / 4) as u16;
    request[2..4].copy_from_slice(&words.to_le_bytes());
    request
}

/// A request with nothing but a name in it.
fn named(what: u8, name: &str) -> Vec<u8> {
    let mut request = vec![what, 0, 0, 0];
    request.extend_from_slice(&(name.len() as u16).to_le_bytes());
    request.extend_from_slice(&[0; 2]);
    pad(&mut request, name.as_bytes());
    sized(request)
}
