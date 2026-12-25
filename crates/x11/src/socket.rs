//! Cygwin's Unix sockets, which the X server listens on. Such a socket is a file with a port of
//! this computer and a secret, and both sides have to show the secret first. So nothing listens on
//! the network, and other users of the computer, who can't read the file, get nowhere.

use std::io::{self, Read};
use std::path::Path;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::{Duration, timeout};

const PATIENCE: Duration = Duration::from_secs(10);

pub async fn connect(file: &Path) -> io::Result<TcpStream> {
    let mut text = Vec::new();
    std::fs::File::open(file)?
        .take(256)
        .read_to_end(&mut text)?;
    let (port, secret) = parse(&text).ok_or_else(|| io::Error::other("not a socket"))?;
    let greet = async {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
        stream.set_nodelay(true)?;
        shake_hands(&mut stream, &secret).await?;
        Ok(stream)
    };
    timeout(PATIENCE, greet).await?
}

/// Reads `!<socket >PORT s XXXXXXXX-XXXXXXXX-XXXXXXXX-XXXXXXXX`.
fn parse(text: &[u8]) -> Option<(u16, [u8; 16])> {
    let text = text.strip_prefix(b"!<socket >")?;
    let end = text.iter().position(|b| *b == 0).unwrap_or(text.len());
    let (port, secret) = str::from_utf8(&text[..end]).ok()?.split_once(" s ")?;
    let mut bytes = [0; 16];
    let mut words = secret.split('-');
    for four in bytes.as_chunks_mut::<4>().0 {
        let word = words.next().filter(|w| w.len() == 8)?;
        *four = u32::from_str_radix(word, 16).ok()?.to_le_bytes();
    }
    let port = port.parse().ok().filter(|port| *port != 0)?;
    words.next().is_none().then_some((port, bytes))
}

/// Each side shows the secret, then says who it is: process, user and group. The X server does
/// not care who, only that there is an answer.
async fn shake_hands(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    secret: &[u8; 16],
) -> io::Result<()> {
    stream.write_all(secret).await?;
    let mut answer = [0; 16];
    stream.read_exact(&mut answer).await?;
    if answer != *secret {
        return Err(io::Error::other("something else answers for the X server"));
    }
    let mut who = [0; 12];
    who[..4].copy_from_slice(&std::process::id().to_le_bytes());
    stream.write_all(&who).await?;
    stream.read_exact(&mut who).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &[u8] = b"!<socket >49731 s 01020304-A0B0C0D0-00000000-FFFFFFFF\0";

    #[test]
    fn a_socket_file_names_its_port_and_secret() {
        let (port, secret) = parse(FILE).unwrap();
        assert_eq!(port, 49731);
        assert_eq!(secret[..8], [4, 3, 2, 1, 0xd0, 0xc0, 0xb0, 0xa0]);
        for bad in [
            &b""[..],
            b"!<socket >",
            b"!<socket >0 s 01020304-A0B0C0D0-00000000-FFFFFFFF",
            b"!<socket >70000 s 01020304-A0B0C0D0-00000000-FFFFFFFF",
            b"!<socket >1 s 01020304-A0B0C0D0-00000000",
            b"!<socket >1 s 01020304-A0B0C0D0-00000000-FFFFFFFF-1",
            b"!<symlink>1 s 01020304-A0B0C0D0-00000000-FFFFFFFF",
        ] {
            assert_eq!(parse(bad), None);
        }
    }

    #[tokio::test]
    async fn only_who_knows_the_secret_is_the_x_server() {
        let secret = [7; 16];
        for (shown, good) in [(secret, true), ([8; 16], false)] {
            let (mut near, mut far) = tokio::io::duplex(64);
            let other = async {
                let mut got = [0; 16];
                far.read_exact(&mut got).await.unwrap();
                assert_eq!(got, secret);
                far.write_all(&shown).await.unwrap();
                far.write_all(&[0; 12]).await.unwrap();
            };
            let (greeted, ()) = tokio::join!(shake_hands(&mut near, &secret), other);
            assert_eq!(greeted.is_ok(), good);
        }
    }
}
