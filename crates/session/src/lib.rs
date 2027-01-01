//! Runs a terminal on a thread of its own.
//!
//! A [`Session`] joins a [`Wire`], the two ends of a running program, to a terminal emulator.
//! Whoever draws it gets a [`Update::Screen`] when there is something new and takes the newest
//! [`Screen`] when ready, so a program that floods its output costs frames, never memory.

mod admin;
mod folder;
mod local;
mod log;
mod session;

pub use admin::{can_be_admin, open_as_admin};
pub use folder::{folder_of, is_elsewhere, linux_home};
pub use local::{Saved, Shell, local_shells, spawn_local};
pub use log::Log;
pub use session::{Session, Update, ZmodemOptions, ZmodemUpdate};
pub use tty_ghostty as terminal;
pub use tty_zmodem::{AbortReason, Direction, ModemKind, TransferProgress, TransferSummary};

use tokio::sync::mpsc;

/// The size of a terminal, in cells and in pixels per cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
    pub cell_width: u16,
    pub cell_height: u16,
}

/// What a program sends.
#[derive(Debug)]
pub enum FromProgram {
    Output(Vec<u8>),
    /// It ended. Nothing follows.
    Ended(End),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    Exited(u32),
    /// It was cut off, and why: the connection dropped, a signal, and so on.
    Lost(String),
}

/// What a program receives.
#[derive(Debug)]
pub enum ToProgram {
    Input(Vec<u8>),
    Resize(Size),
}

/// How many chunks of output may wait. When it is full, whoever reads from the program stops
/// reading, and the program itself waits.
pub const OUTPUT_QUEUE: usize = 32;

/// A running program, as a pair of queues. Dropping the wire ends the program.
pub struct Wire {
    pub output: mpsc::Receiver<FromProgram>,
    pub input: mpsc::UnboundedSender<ToProgram>,
    /// Its number, if it runs on this computer.
    pub process: Option<u32>,
}
