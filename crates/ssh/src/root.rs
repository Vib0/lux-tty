//! Root's files, and what else is asked while they are open.
//!
//! sudo is asked once, for the server's SFTP program. That one keeps the channel's input and
//! output for itself, and a second sudo could want the password again. So a shell waits beside
//! it, with the same rights, at a pipe that only the SFTP program holds. Lux writes one fixed
//! script into that, as root's files allow it, and the shell prints to the channel's error output.
//! Without that shell the files work all the same.

use std::io;
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicU32, Ordering};
use std::task::{Context, Poll, ready};
use std::time::Duration;

use russh::client::Msg;
use russh::{Channel, ChannelMsg, ChannelReadHalf, ChannelWriteHalf};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::runtime::Handle;
use tokio::sync::{Mutex, mpsc};
use tokio::time::timeout;
use tty_core::LOOK_AS_ROOT;

use crate::connection::{SCRIPT_OUTPUT, slow_answer};
use crate::sftp::Sftp;
use crate::{Error, RemotePath};

/// Starts the server's own SFTP program, which systems keep in different places. The word before
/// it tells that sudo has let go of the input. Its output is 5, and the pipe to the shell is 3.
/// Should that shell be gone, writing there fails and does not end the program.
const SFTP_SERVER: &str = "trap \"\" PIPE; for f in /usr/libexec/openssh /usr/lib/openssh /usr/lib/ssh \
    /usr/libexec /usr/lib/misc; do [ -x $f/sftp-server ] && { printf sftp-ready >&5; exec \
    $f/sftp-server 3>&1 >&5 5>&-; }; done; echo This server has no sftp-server program >&2; exit 1";
/// The pipe, as the SFTP program finds it. Only root can open that.
const PIPE: &str = "/proc/self/fd/3";
/// Nothing of the user's surroundings counts for root: no other programs, no other Docker.
const CLEAN: &str = "/usr/bin/env -i PATH=/usr/sbin:/usr/bin:/sbin:/bin HOME=/root";
/// Each program has 10 seconds, and one of them says before what it is.
const LOOK_TIME: Duration = Duration::from_secs(35);
/// After so many in a row that failed, there is no other. The pipe would be full at some point.
const MOST_FAILED: u32 = 3;
/// Pieces of an answer that may wait. More than that is not kept.
const WAITING: usize = 256;

/// What sudo runs with `/bin/sh -c`. The user's own shell reads it first, whatever that is, so it is
/// one line without single quotes. It also ends up in sudo's log.
pub(crate) fn script() -> String {
    format!("{{ {{ {SFTP_SERVER}; }} | {CLEAN} /bin/sh >&2 5>&-; }} 5>&1")
}

/// What the shell beside the files says, and how many looks there were.
pub(crate) struct Looks {
    said: Mutex<(mpsc::Receiver<Vec<u8>>, u32)>,
    failed: AtomicU32,
}

impl Looks {
    pub fn can_look(&self) -> bool {
        self.failed.load(Ordering::Relaxed) < MOST_FAILED
    }

    /// Has it look once. `None` while it is busy with that.
    pub async fn look(&self, sftp: &Sftp) -> Result<Option<String>, Error> {
        let Ok(mut said) = self.said.try_lock() else {
            return Ok(None);
        };
        let (said, number) = &mut *said;
        if !self.can_look() {
            return Err(slow_answer());
        }
        // Until it has gone well, also when it is given up halfway.
        self.failed.fetch_add(1, Ordering::Relaxed);
        *number += 1;
        while said.try_recv().is_ok() {}
        let answer = async {
            let pipe = RemotePath(PIPE.into());
            let script = format!("n={number}\n{LOOK_AS_ROOT}");
            sftp.append(&pipe, script.as_bytes()).await?;
            // One before that came late has another number.
            let done = format!("\n==done {number}\n");
            let mut out = Vec::new();
            while !out.ends_with(done.as_bytes()) {
                match said.recv().await {
                    Some(more) if out.len() + more.len() <= SCRIPT_OUTPUT => out.extend(more),
                    _ => return Err(slow_answer()),
                }
            }
            Ok(out)
        };
        let out = timeout(LOOK_TIME, answer)
            .await
            .map_err(|_| slow_answer())??;
        self.failed.store(0, Ordering::Relaxed);
        Ok(Some(answer_of(&String::from_utf8_lossy(&out), *number)))
    }
}

/// The part of `said` that is the answer to look `number`, as [`tty_core::read_look`] wants it.
fn answer_of(said: &str, number: u32) -> String {
    let begin = said.rfind("==look 1\n").unwrap_or(0);
    let end = format!("==done {number}\n");
    said[begin..].replace(&end, "==done\n")
}

/// A channel as a stream, with its error output set aside instead of dropped.
pub(crate) struct Stream {
    from: ChannelReadHalf,
    /// What came and is not read yet, from this byte on.
    held: Option<(ChannelMsg, usize)>,
    aside: mpsc::Sender<Vec<u8>>,
    writer: Box<dyn AsyncWrite + Unpin + Send>,
    to: Option<ChannelWriteHalf<Msg>>,
    runtime: Handle,
}

pub(crate) fn split(channel: Channel<Msg>) -> (Stream, Looks) {
    let (from, to) = channel.split();
    let (aside, said) = mpsc::channel(WAITING);
    let stream = Stream {
        from,
        held: None,
        aside,
        writer: Box::new(to.make_writer()),
        to: Some(to),
        runtime: Handle::current(),
    };
    let looks = Looks {
        said: Mutex::new((said, 0)),
        failed: AtomicU32::new(0),
    };
    (stream, looks)
}

impl Drop for Stream {
    fn drop(&mut self) {
        if let Some(to) = self.to.take() {
            self.runtime.spawn(async move {
                let _ = to.close().await;
            });
        }
    }
}

impl AsyncRead for Stream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        loop {
            let (message, at) = match self.held.take() {
                Some(held) => held,
                // It keeps nothing between two calls, so it can be asked anew each time.
                None => match ready!(pin!(self.from.wait()).poll(cx)) {
                    Some(message) => (message, 0),
                    None => return Poll::Ready(Ok(())),
                },
            };
            match &message {
                ChannelMsg::Data { data } if at < data.len() => {
                    let end = data.len().min(at + buf.remaining());
                    buf.put_slice(&data[at..end]);
                    if end < data.len() {
                        self.held = Some((message, end));
                    }
                    return Poll::Ready(Ok(()));
                }
                // Nobody may be waiting for it, and then there is no more room at some point.
                ChannelMsg::ExtendedData { data, .. } => {
                    let _ = self.aside.try_send(data.to_vec());
                }
                ChannelMsg::Eof | ChannelMsg::Close => return Poll::Ready(Ok(())),
                _ => {}
            }
        }
    }
}

impl AsyncWrite for Stream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.writer).poll_write(cx, bytes)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.writer).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.writer).poll_shutdown(cx)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// Any shell takes it, and the one beside does not hold the output that the files go through.
    #[test]
    fn the_script_ends_with_its_files() {
        let run = std::process::Command::new("/bin/sh")
            .args(["-c", &script()])
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        let (out, err) = (
            run.stdout,
            String::from_utf8_lossy(&run.stderr).into_owned(),
        );
        // Without the program, it says so.
        assert!(
            out == b"sftp-ready" || err.contains("no sftp-server"),
            "{err}"
        );
    }

    #[test]
    fn a_late_answer_is_told_apart() {
        let said = "==look 1\n==podman\nhalf==look 1\n==docker\n==end 0\n==done 7\n";
        let own = "==look 1\n==docker\n==end 0\n==done\n";
        assert_eq!(answer_of(said, 7), own);
        assert_eq!(answer_of("==done 6\n", 7), "==done 6\n");
    }
}
