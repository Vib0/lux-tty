//! A small program that stays open on the server and answers questions.

use std::sync::Arc;
use std::time::Duration;
use tty_lang::t;

use russh::client::Msg;
use russh::{ChannelMsg, ChannelReadHalf, ChannelWriteHalf};
use tokio::runtime::Handle;
use tokio::time::timeout;

use crate::connection::sh;
use crate::{Connection, Error};

const PATIENCE: Duration = Duration::from_secs(15);
const MOST: usize = 1 << 20;

/// It ends when this is dropped.
pub struct Watch {
    from: ChannelReadHalf,
    to: Arc<ChannelWriteHalf<Msg>>,
    /// To say goodbye on, wherever this is dropped.
    runtime: Handle,
}

impl Drop for Watch {
    fn drop(&mut self) {
        let to = self.to.clone();
        self.runtime.spawn(async move {
            // The end of its input is what ends the program.
            let _ = to.eof().await;
            let _ = to.close().await;
        });
    }
}

impl Connection {
    /// Starts a script for `/bin/sh` that answers one line at a time. `inside` is a command that
    /// runs another one in a container.
    pub async fn watch(&self, inside: Option<&str>, script: &str) -> Result<Watch, Error> {
        let start = async {
            let channel = self.channel().await?;
            let command = match inside {
                Some(inside) => format!("{inside} {}", sh(script)),
                None => sh(script),
            };
            channel.exec(true, command).await?;
            let (from, to) = channel.split();
            Ok(Watch {
                from,
                to: Arc::new(to),
                runtime: Handle::current(),
            })
        };
        timeout(PATIENCE, start).await.map_err(|_| late())?
    }
}

impl Watch {
    /// Sends `question` and returns the answer, which ends with `end`.
    ///
    /// After an error the two may be out of step, so it can't be used any more.
    pub async fn ask(&mut self, question: &str, end: &str) -> Result<String, Error> {
        let work = async {
            self.to.data(question.as_bytes()).await?;
            let mut out = Vec::new();
            while let Some(message) = self.from.wait().await {
                match message {
                    ChannelMsg::Data { data } => out.extend_from_slice(&data),
                    ChannelMsg::Failure | ChannelMsg::Eof | ChannelMsg::Close => break,
                    _ => continue,
                }
                if out.ends_with(end.as_bytes()) {
                    return Ok(String::from_utf8_lossy(&out).into_owned());
                }
                if out.len() > MOST {
                    break;
                }
            }
            Err(Error::Files(t("The server gave no answer").into()))
        };
        timeout(PATIENCE, work).await.map_err(|_| late())?
    }
}

fn late() -> Error {
    Error::Files(t("The server did not answer in time").into())
}
