//! Ports of this computer that lead to a place the server can reach.
//!
//! They are open to this computer only, never to the network around it. What comes in goes over
//! the connection that is there already, and ends with it.

use std::io;
use std::net::Ipv4Addr;
use std::sync::{Arc, Weak};
use std::time::Duration;
use tty_lang::t;

use tokio::io::copy_bidirectional;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use tokio::task::{AbortHandle, JoinSet};
use tokio::time::{sleep, timeout};
use tty_core::Forward;

use crate::{Connection, Error};

/// How many programs may use one port at once. More have to wait.
const PROGRAMS: usize = 200;
/// Before trying again when the system can't take a program, such as with too many files open.
const PAUSE: Duration = Duration::from_millis(200);

/// How long a program may take to say where it wants to go.
const GREETING: Duration = Duration::from_secs(10);
/// How long the server may take to reach the place. Until then the connection is kept.
const PATIENCE: Duration = Duration::from_secs(30);

/// An open port. Dropping it closes the port, and ends what goes through it.
pub struct Tunnel {
    task: AbortHandle,
}

impl Tunnel {
    /// `refused` is called when the server can't or won't reach the place, with the reason.
    ///
    /// The tunnel does not keep the connection: without anyone else using it, it ends.
    pub async fn open(
        connection: &Arc<Connection>,
        forward: &Forward,
        refused: impl Fn(Error) + Send + Sync + 'static,
    ) -> io::Result<Tunnel> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, forward.here)).await?;
        let (connection, forward) = (Arc::downgrade(connection), forward.clone());
        let task = tokio::spawn(listen(listener, connection, forward, Arc::new(refused)));
        Ok(Tunnel {
            task: task.abort_handle(),
        })
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn listen(
    listener: TcpListener,
    connection: Weak<Connection>,
    forward: Forward,
    refused: Arc<dyn Fn(Error) + Send + Sync>,
) {
    let room = Arc::new(Semaphore::new(PROGRAMS));
    // Dropped with this task, and then all in it end too.
    let mut programs = JoinSet::new();
    loop {
        while programs.try_join_next().is_some() {}
        let Ok(place) = room.clone().acquire_owned().await else {
            return;
        };
        let Ok((program, from)) = listener.accept().await else {
            sleep(PAUSE).await;
            continue;
        };
        let Some(connection) = connection.upgrade().filter(|c| !c.is_closed()) else {
            return;
        };
        let (forward, refused) = (forward.clone(), refused.clone());
        programs.spawn(async move {
            let _place = place;
            if let Err(e) = carry(program, from.port(), connection, &forward).await {
                refused(e);
            }
        });
    }
}

async fn carry(
    mut program: TcpStream,
    from: u16,
    connection: Arc<Connection>,
    forward: &Forward,
) -> Result<(), Error> {
    let _ = program.set_nodelay(true);
    let (host, port) = match forward.is_anywhere() {
        false => (forward.host.clone(), forward.port),
        true => match timeout(GREETING, socks::asked(&mut program)).await {
            Ok(Ok(place)) => place,
            // Something else than a proxy was expected here. It has its answer.
            _ => return Ok(()),
        },
    };
    // On its own, so that closing the port meanwhile does not abandon it: the server would keep a
    // channel that nobody ends. A stream that nobody takes ends the channel.
    let opening = tokio::spawn(async move {
        match timeout(PATIENCE, connection.reach(&host, port, from)).await {
            Ok(channel) => Ok(channel?.into_stream()),
            Err(_) => Err(Error::Unreachable {
                host,
                reason: t("the server did not answer in time").into(),
            }),
        }
    });
    let Ok(channel) = opening.await else {
        return Ok(());
    };
    if forward.is_anywhere() {
        // The program shows what went wrong itself, and a page can have many such places.
        let answered = socks::answer(&mut program, channel.is_ok()).await;
        if channel.is_err() || answered.is_err() {
            return Ok(());
        }
    }
    let mut channel = channel?;
    // Either side going away is how it ends, and nothing to report.
    let _ = copy_bidirectional(&mut program, &mut channel).await;
    Ok(())
}

/// What a browser says to a SOCKS proxy, version 5 (RFC 1928). Only connecting, and without a
/// password: the port is open to this computer only.
mod socks {
    use std::io;
    use std::net::{Ipv4Addr, Ipv6Addr};

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    const NO_PASSWORD: u8 = 0;
    const CONNECT: u8 = 1;

    /// Where the program wants to go. Names are left for the server to look up.
    pub async fn asked(program: &mut TcpStream) -> io::Result<(String, u16)> {
        let refuse = |why| Err(io::Error::other(why));
        if program.read_u8().await? != 5 {
            return refuse("not version 5");
        }
        let mut ways = vec![0; program.read_u8().await?.into()];
        program.read_exact(&mut ways).await?;
        if !ways.contains(&NO_PASSWORD) {
            program.write_all(&[5, 0xff]).await?;
            return refuse("wants a password");
        }
        program.write_all(&[5, NO_PASSWORD]).await?;
        let [_, command, _, kind] = {
            let mut head = [0; 4];
            program.read_exact(&mut head).await?;
            head
        };
        let host = match kind {
            1 => Ipv4Addr::from(program.read_u32().await?).to_string(),
            4 => Ipv6Addr::from(program.read_u128().await?).to_string(),
            3 => {
                let mut name = vec![0; program.read_u8().await?.into()];
                program.read_exact(&mut name).await?;
                String::from_utf8(name).map_err(io::Error::other)?
            }
            _ => return refuse("an unknown kind of address"),
        };
        let port = program.read_u16().await?;
        if command != CONNECT || host.is_empty() {
            program.write_all(&reply(7)).await?;
            return refuse("only connecting works");
        }
        Ok((host, port))
    }

    pub async fn answer(program: &mut TcpStream, reached: bool) -> io::Result<()> {
        program.write_all(&reply(if reached { 0 } else { 4 })).await
    }

    fn reply(code: u8) -> [u8; 10] {
        [5, code, 0, 1, 0, 0, 0, 0, 0, 0]
    }
}
