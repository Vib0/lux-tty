//! Whether something answers on a port, without a word to it.

use std::io::ErrorKind;
use std::time::Duration;
use tty_lang::t;

use tokio::net::{TcpStream, lookup_host};
use tokio::time::timeout;

use crate::unreached;

/// Long enough for a packet that got lost to be sent again.
const PATIENCE: Duration = Duration::from_secs(4);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Knock {
    Open,
    /// Nothing answers, and why.
    Closed(String),
    /// It says more about this computer or its network than about the other one.
    Unclear(String),
}

/// Connects to a port and lets go of it at once.
pub async fn knock(address: &str, port: u16) -> Knock {
    let work = async {
        let Ok(places) = lookup_host((address, port)).await else {
            return Knock::Unclear(t("no computer of that name was found").into());
        };
        let places: Vec<_> = places.collect();
        match TcpStream::connect(&*places).await {
            Ok(_) => Knock::Open,
            Err(e) => {
                let why = unreached(&e);
                match e.kind() {
                    ErrorKind::ConnectionRefused
                    | ErrorKind::ConnectionReset
                    | ErrorKind::TimedOut
                    | ErrorKind::HostUnreachable => Knock::Closed(why),
                    _ => Knock::Unclear(why),
                }
            }
        }
    };
    let late = |_| Knock::Closed(t("no answer").into());
    timeout(PATIENCE, work).await.unwrap_or_else(late)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn tells_an_open_port_from_a_closed_one() {
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = server.local_addr().unwrap().port();
        assert_eq!(knock("127.0.0.1", port).await, Knock::Open);
        drop(server);
        assert!(matches!(knock("127.0.0.1", port).await, Knock::Closed(_)));
    }
}
