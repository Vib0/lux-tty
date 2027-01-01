//! SSH connections: host keys, sign-in, shells and files.
//!
//! The files of this computer are here too, as [`Files::local`].
//!
//! One [`Connection`] signs in once and then carries any number of shells and [`Files`]. It
//! stores no secret. Whatever it needs from the user it asks through [`Ask`].

mod auth;
mod connection;
mod disk;
mod files;
mod forward;
mod knock;
mod known_hosts;
mod place;
mod room;
mod root;
mod sftp;
mod talk;
mod watch;
mod way;
mod x11;

use std::fmt;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use tty_lang::{later, t, tf};

use tokio::sync::oneshot;
use tty_core::{Host, NAME};
pub use zeroize::Zeroizing;

pub use auth::SAVED_WRONG;
pub use connection::{Connection, Passage};
pub use files::{Entry, Files, Kind, Leftover, Progress, RemotePath, Replace, Stamp, is_name_here};
pub use forward::Tunnel;
pub use knock::{Knock, knock};
pub use known_hosts::forget;
pub use place::{Finder, InFront, Shell};
pub use watch::Watch;
pub use x11::{Cookie, Display, Opened, Pipe};

/// Something only the user can answer. Dropping `answer` cancels the connection.
#[derive(Debug)]
pub enum Ask {
    /// The server is new. Its key is saved once this is answered with `true`.
    NewHost {
        host: String,
        algorithm: String,
        fingerprint: String,
        answer: oneshot::Sender<bool>,
    },
    /// The account to sign in with, if one is kept for this host. The server has shown the right
    /// key by now. `None` goes on without.
    Account {
        host: Box<Host>,
        answer: oneshot::Sender<Option<Saved>>,
    },
    /// Passwords, passphrases and one-time codes, and the user name when the host has none.
    Secrets {
        title: String,
        /// What went wrong before, or what else to know.
        note: String,
        /// What the server wrote about it, if anything.
        said: Option<Said>,
        fields: Vec<Field>,
        /// Set when it is the password of an account, which can be kept for next time.
        account: Option<Box<Whose>>,
        answer: oneshot::Sender<Vec<Zeroizing<String>>>,
    },
    /// The server wrote something and asks nothing, such as where to sign in with a browser. The
    /// connection goes on by itself, so there is nothing to answer.
    Notice {
        title: String,
        said: Said,
        answer: oneshot::Sender<()>,
    },
    /// What the last notice says now. `None` once it is over.
    NoticeNow(Option<Said>),
}

/// Text from a server, without what could hide or turn it around. Nothing in it is proven.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Said {
    /// The address of the server that wrote it.
    pub host: String,
    pub text: String,
}

impl Ask {
    /// Whether it is asked because the password that was kept did not work.
    pub fn is_after_saved(&self) -> bool {
        matches!(self, Ask::Secrets { note, .. } if note.starts_with(t(auth::SAVED_WRONG)))
    }
}

/// A user name and password that were kept.
pub struct Saved {
    pub user: String,
    pub password: Zeroizing<String>,
    /// It was typed just now, and is not from the safe.
    pub typed: bool,
    /// Set once it was sent. A key may have opened the door before it.
    pub sent: Arc<AtomicBool>,
}

impl fmt::Debug for Saved {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Saved({})", self.user)
    }
}

/// Whose password is asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Whose {
    pub host: Host,
    pub user: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    pub label: String,
    /// Show what is typed.
    pub visible: bool,
}

#[derive(Debug)]
pub enum Error {
    /// The server's key is not the one on record. Someone may be listening in.
    HostKeyChanged {
        host: String,
        port: u16,
        fingerprint: String,
        file: PathBuf,
        line: usize,
    },
    /// The record says this key must no longer be used.
    HostKeyRevoked {
        host: String,
    },
    Unreachable {
        host: String,
        reason: String,
    },
    /// Signed in, but there was no way on from there.
    Tunnel {
        through: String,
        reason: String,
    },
    /// None of the ways to sign in worked.
    Refused {
        user: String,
        host: String,
        /// Keys that were left out, as servers hang up after a few.
        untried: usize,
    },
    KeyFile {
        path: PathBuf,
        reason: String,
    },
    /// The user closed a question.
    Cancelled,
    /// These names are taken where they should go.
    Exists(Vec<String>),
    /// A file is no longer as it was when it was read.
    Changed,
    /// A file did not get its new content.
    Unsaved {
        /// This also says what became of the old content.
        why: String,
        /// The file as it is now, if it has its old content.
        now: Option<Stamp>,
        /// A copy of it that is still on the server.
        left: Option<RemotePath>,
    },
    /// More rights need the user's password, or another one than was given.
    Password,
    Files(String),
    /// Some of it worked. The rest is named, each with its reason.
    Partly {
        /// Files and folders that were copied or deleted.
        done: usize,
        failed: Vec<(String, String)>,
        /// It did not try all of it.
        stopped: bool,
    },
    /// A folder has more entries than can be shown, maybe without end.
    Endless,
    Ssh(russh::Error),
}

impl Error {
    /// The server lets no more run over this connection, as with `MaxSessions` of sshd. Later there
    /// may be room again.
    pub fn is_no_room(&self) -> bool {
        matches!(self, Error::Ssh(russh::Error::ChannelOpenFailure(_)))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::HostKeyChanged { host, .. } => f.write_str(&tf!(
                "The key of {host} has changed, so {NAME} did not connect",
                host,
                NAME
            )),
            Error::Unsaved { why, .. } => write!(f, "{why}"),
            Error::HostKeyRevoked { host } => {
                f.write_str(&tf!("The key of {host} is marked as revoked", host))
            }
            Error::Unreachable { host, reason } => {
                f.write_str(&tf!("Can't reach {host}: {reason}", host, reason))
            }
            Error::Tunnel { through, reason } => f.write_str(&tf!(
                "Can't get further from {through}. {reason}",
                through,
                reason
            )),
            Error::Refused {
                user,
                host,
                untried,
            } => {
                f.write_str(&tf!("{host} did not let {user} sign in", host, user))?;
                match untried {
                    0 => Ok(()),
                    n => write!(f, ". {}", auth::untried(*n).trim_end_matches('.')),
                }
            }
            Error::KeyFile { path, reason } => write!(f, "{}: {reason}", path.display()),
            Error::Cancelled => f.write_str(t("Cancelled")),
            Error::Exists(names) => {
                f.write_str(&tf!("Already there: {names}", names = names.join(", ")))
            }
            Error::Changed => f.write_str(t("File changed on disk")),
            Error::Password => f.write_str(t("The password was not accepted")),
            Error::Files(reason) => f.write_str(t(reason)),
            Error::Partly { failed, .. } => match failed.as_slice() {
                [(what, reason)] => write!(f, "{what}: {reason}"),
                [(what, reason), rest @ ..] => f.write_str(&tf!(
                    "{what}: {reason}, and {n} more",
                    what,
                    reason,
                    n = rest.len()
                )),
                [] => f.write_str(t("Stopped")),
            },
            Error::Endless => f.write_str(t("Folder too large to list")),
            Error::Ssh(russh::Error::NoCommonAlgo { kind, .. }) => f.write_str(&tf!(
                "Server offers only outdated encryption ({kind})",
                kind = format!("{kind:?}")
            )),
            // Unplugged, asleep, stopped or tired of waiting: the exact words say nothing to anyone.
            Error::Ssh(
                russh::Error::IO(_)
                | russh::Error::HUP
                | russh::Error::Disconnect
                | russh::Error::SendError
                | russh::Error::RecvError,
            ) => f.write_str(t("The connection was lost")),
            Error::Ssh(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Error {}

impl Error {
    /// Whether the server's files need more rights.
    pub fn is_denied(&self) -> bool {
        matches!(self, Error::Files(why) if why.to_lowercase().contains("permission denied"))
    }
}

/// Why a port could not be reached. The system's own words come in its language, so of an error
/// that is not known here there is only the number.
pub fn unreached(e: &io::Error) -> String {
    use io::ErrorKind as Kind;
    let known = match e.kind() {
        Kind::ConnectionRefused => t("no answer or refused"),
        Kind::TimedOut => t("no answer"),
        Kind::HostUnreachable | Kind::NetworkUnreachable => t("no route"),
        Kind::NetworkDown => t("no network"),
        Kind::ConnectionReset | Kind::ConnectionAborted | Kind::UnexpectedEof => {
            t("connection closed immediately")
        }
        Kind::PermissionDenied => t("blocked locally (firewall?)"),
        _ => match e.raw_os_error() {
            Some(number) => return tf!("system error {number}", number),
            None => return e.to_string(),
        },
    };
    known.into()
}

impl From<russh::Error> for Error {
    fn from(e: russh::Error) -> Error {
        Error::Ssh(e)
    }
}

impl From<russh_sftp::client::error::Error> for Error {
    fn from(e: russh_sftp::client::error::Error) -> Error {
        use russh_sftp::client::error::Error as Sftp;
        use russh_sftp::protocol::StatusCode;
        Error::Files(match e {
            Sftp::Status(s) => match s.status_code {
                StatusCode::NoSuchFile => later("No such file or folder").into(),
                StatusCode::PermissionDenied => later("Permission denied").into(),
                // OpenSSH says no more than this, for a full disk as for a folder in use.
                StatusCode::Failure => t("Server operation failed").into(),
                _ => s.error_message,
            },
            Sftp::Timeout => t("The server did not answer in time").into(),
            other => match other.to_string() {
                // The library's words for a session that has ended.
                said if said == "sender dropped" => t("The connection was lost").into(),
                said => said,
            },
        })
    }
}
