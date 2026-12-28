//! Shows a desktop over VNC.
//!
//! VNC has no encryption worth the name: a password of at most eight characters, and then
//! everything readable. So this takes a stream that somebody else made safe, and never opens one
//! over a network itself.

#![forbid(unsafe_code)]

mod desktop;
mod frame;
pub mod keys;
mod stream;

use std::fmt;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use tty_lang::{t, tf};

use tokio::net::TcpStream;

pub use desktop::{Desktop, open};
pub use frame::Part;
pub use keys::Mods;

/// The mouse buttons that are down, one bit each.
pub mod buttons {
    pub const LEFT: u8 = 1;
    pub const MIDDLE: u8 = 1 << 1;
    pub const RIGHT: u8 = 1 << 2;
    /// A notch of the wheel is a press of one of these.
    pub const WHEEL_UP: u8 = 1 << 3;
    pub const WHEEL_DOWN: u8 = 1 << 4;
    pub const WHEEL_LEFT: u8 = 1 << 5;
    pub const WHEEL_RIGHT: u8 = 1 << 6;
}

/// How many characters are typed at most when text is pasted.
pub const MOST_TYPED: usize = 4000;

/// What a desktop tells.
pub enum News<'a> {
    /// The picture, four bytes a pixel, and which parts of it are new.
    Picture {
        width: u32,
        height: u32,
        rgba: &'a [u8],
        changed: &'a [Part],
    },
    /// What the pointer looks like from now on.
    Cursor(Shape),
    Bell,
    /// Something was copied there.
    Copied(String),
    /// It is over, and why. Nothing follows.
    Ended(String),
}

/// A pointer's picture, four bytes a pixel. An empty one is hidden.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shape {
    pub width: u32,
    pub height: u32,
    /// The pixel that points.
    pub hot: [u32; 2],
    pub rgba: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The password was not right, with what the server says about it.
    Password(String),
    /// The question for the password was not answered.
    Cancelled,
    /// The server wants another kind of sign-in.
    SignIn,
    /// The server says no, and why.
    Refused(String),
    /// Whatever answers there does not speak VNC, or not to the end.
    NotVnc,
    Silent,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Password(said) if said.is_empty() => f.write_str(t("Wrong password")),
            Error::Password(said) => {
                f.write_str(&tf!("The password was not accepted. {said}", said))
            }
            Error::Cancelled => f.write_str(t("Cancelled")),
            Error::SignIn => f.write_str(t(
                "Unsupported authentication. Enable VNC password authentication on the server",
            )),
            Error::Refused(said) => f.write_str(&tf!("The server refused. {said}", said)),
            Error::NotVnc => f.write_str(t("Not a VNC server")),
            Error::Silent => f.write_str(t("The server did not answer in time")),
        }
    }
}

impl std::error::Error for Error {}

/// Connects to a server on this computer.
pub async fn connect_here(port: u16) -> std::io::Result<TcpStream> {
    let here = [
        SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
        SocketAddr::from((Ipv6Addr::LOCALHOST, port)),
    ];
    let stream = TcpStream::connect(&here[..]).await?;
    stream.set_nodelay(true)?;
    Ok(stream)
}

/// Text from a server, without anything but text in it, and not too much of it.
fn printable(text: &str) -> String {
    let clean = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .filter(|c| !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'));
    clean.take(300).collect::<String>().trim().to_owned()
}
