//! A shell that stays open on the other side and runs small scripts one after another.
//!
//! Starting a command in a container can take a second. Here only the first one does.

use std::sync::Arc;
use std::time::Duration;
use tty_lang::t;

use futures_util::FutureExt;
use ring::rand::{SecureRandom, SystemRandom};
use russh::client::Msg;
use russh::{ChannelMsg, ChannelReadHalf, ChannelWriteHalf};
use tokio::runtime::Handle;
use tokio::time::timeout;

use crate::room::Yields;
use crate::{Connection, Error, RemotePath};

/// Only the end of a longer complaint is kept.
const LONGEST: usize = 64 << 10;
/// How long complaints may come after the answer they belong to.
const LAGGING: Duration = Duration::from_millis(300);

/// It ends when this is dropped.
pub struct Talk {
    from: ChannelReadHalf,
    to: Arc<ChannelWriteHalf<Msg>>,
    /// Ends every answer. It can't be guessed, so no file name passes for it.
    mark: String,
    /// To say goodbye on, wherever this is dropped.
    runtime: Handle,
}

/// What a script printed, and how it ended.
pub struct Answer {
    pub out: Vec<u8>,
    pub complaint: Vec<u8>,
    pub status: u32,
    /// The complaint did not come in time. It would turn up in the next answer.
    pub late: bool,
}

impl Drop for Talk {
    fn drop(&mut self) {
        let to = self.to.clone();
        self.runtime.spawn(async move {
            // The end of its input is what ends the shell.
            let _ = to.eof().await;
            let _ = to.close().await;
        });
    }
}

impl Talk {
    /// Starts `before /bin/sh`. `first` runs once, ahead of everything else.
    pub async fn start(connection: &Connection, before: &str, first: &str) -> Result<Talk, Error> {
        let mut random = [0; 16];
        SystemRandom::new()
            .fill(&mut random)
            .map_err(|_| Error::Files(t("There is no randomness").into()))?;
        let channel = connection.channel(Yields::All).await?;
        channel.exec(true, format!("{before} /bin/sh")).await?;
        let (from, to) = channel.split();
        let talk = Talk {
            from,
            to: Arc::new(to),
            mark: data_encoding::HEXLOWER.encode(&random),
            runtime: Handle::current(),
        };
        talk.to
            .data_bytes(format!("{first}\n").into_bytes())
            .await?;
        Ok(talk)
    }

    /// Runs `script` with `paths` as its arguments.
    ///
    /// After an error, or when this is given up halfway, it can't be used any more.
    pub async fn ask(
        &mut self,
        script: &str,
        paths: &[&RemotePath],
        most: usize,
    ) -> Result<Answer, Error> {
        let mark = self.mark.clone();
        let mut question = b"(set --".to_vec();
        for path in paths {
            question.push(b' ');
            quote(&path.0, &mut question);
        }
        // Of its own, so `cd` and `exit` stay in there. Without input, or it would eat what
        // comes next.
        let end = format!("\n) </dev/null\nprintf '\\n%s %s\\n' {mark} $?; echo {mark} >&2\n");
        question.extend_from_slice(b"\n");
        question.extend_from_slice(script.as_bytes());
        question.extend_from_slice(end.as_bytes());
        self.to.data_bytes(question).await?;

        let (mut out, mut complaint) = (Vec::new(), Vec::new());
        let ended = format!("\n{mark} ").into_bytes();
        let (length, status) = loop {
            let seen = out.len();
            self.hear(&mut out, &mut complaint).await?;
            // The mark may have come in two pieces.
            let from = seen.saturating_sub(ended.len() + 8);
            if let Some(at) = find(&out[from..], &ended) {
                let number = &out[from + at + ended.len()..];
                if let Some(end) = number.iter().position(|&b| b == b'\n') {
                    let number = std::str::from_utf8(&number[..end]).ok();
                    let number = number.and_then(|n| n.trim().parse().ok());
                    break (from + at, number.unwrap_or(1));
                }
            }
            if out.len() > most {
                return Err(Error::Files(t("That is too much to show").into()));
            }
        };
        let mut rest = Vec::new();
        let complete = async {
            while find(&complaint, mark.as_bytes()).is_none() {
                self.hear(&mut rest, &mut complaint).await?;
                if rest.len() > LONGEST {
                    return Err(gone());
                }
            }
            Ok::<_, Error>(())
        };
        let late = match timeout(LAGGING, complete).await {
            Ok(done) => done.is_err(),
            Err(_) => true,
        };
        out.truncate(length);
        let length = find(&complaint, mark.as_bytes()).unwrap_or(complaint.len());
        complaint.truncate(length);
        Ok(Answer {
            out,
            complaint,
            status,
            late,
        })
    }

    /// This, unless the other side has ended it since the last answer.
    pub fn still_open(mut self) -> Option<Talk> {
        while let Some(message) = self.from.wait().now_or_never() {
            if let None | Some(ChannelMsg::Eof | ChannelMsg::Close) = message {
                return None;
            }
        }
        Some(self)
    }

    async fn hear(&mut self, out: &mut Vec<u8>, complaint: &mut Vec<u8>) -> Result<(), Error> {
        match self.from.wait().await {
            Some(ChannelMsg::Data { data }) => out.extend_from_slice(&data),
            Some(ChannelMsg::ExtendedData { data, .. }) => {
                complaint.extend_from_slice(&data);
                if complaint.len() > 2 * LONGEST {
                    complaint.drain(..complaint.len() - LONGEST);
                }
            }
            None | Some(ChannelMsg::Failure | ChannelMsg::Eof | ChannelMsg::Close) => {
                return Err(gone());
            }
            Some(_) => {}
        }
        Ok(())
    }
}

fn gone() -> Error {
    Error::Files(t("The connection was lost").into())
}

fn find(all: &[u8], part: &[u8]) -> Option<usize> {
    all.windows(part.len()).position(|w| w == part)
}

/// Puts `text` in quotes, so that a shell takes it for one word whatever is in it.
pub fn quote(text: &[u8], out: &mut Vec<u8>) {
    out.push(b'\'');
    for &b in text {
        if b == b'\'' {
            out.extend_from_slice(b"'\\''");
        } else {
            out.push(b);
        }
    }
    out.push(b'\'');
}
