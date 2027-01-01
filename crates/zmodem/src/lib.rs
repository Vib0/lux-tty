//! ZMODEM (`rz` / `sz`) and XMODEM/YMODEM (`rx` / `sx` / `rb` / `sb`) transfers,
//! with no network or UI of its own.
//!
//! The protocols can run over any byte stream. ZMODEM starts when the detector spots
//! a valid ZRQINIT or ZRINIT in a terminal's output; XMODEM/YMODEM are started
//! manually by the UI. The host then takes every byte until the transfer finishes,
//! fails or has been quiet for its idle timeout.

pub mod codec;
pub mod crc;
pub mod detector;
pub mod host;
pub mod io;
pub mod name;
pub mod xymodem;

pub use codec::{Header, ParseEvent, Parser};
pub use detector::{Detector, Trigger};
pub use host::{Event as HostEvent, Host, Stage};
pub use io::{DiskIo, IoRequest, IoResponse, UploadEntry};
pub use xymodem::XymodemHost;

use std::path::PathBuf;
use std::time::Duration;

/// The default time without useful protocol progress before a transfer is ended.
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
/// How often a waiting side retries its last frame without touching the idle timeout.
pub const RETRY_INTERVAL: Duration = Duration::from_secs(10);
/// How long the stream is drained after a cancel sequence.
pub const CANCEL_DRAIN: Duration = Duration::from_millis(300);
/// How long a receiver waits for the peer's `OO` after sending its final ZFIN.
pub const OO_TIMEOUT: Duration = Duration::from_secs(2);

/// Direction of a file transfer, from the local terminal's point of view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// The remote side sends: receive and save files locally.
    Download,
    /// The remote side receives: pick local files and upload them.
    Upload,
}

/// Which file transfer protocol a session is using.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModemKind {
    Zmodem,
    Xmodem,
    Ymodem,
}

impl ModemKind {
    pub fn label(self) -> &'static str {
        match self {
            ModemKind::Zmodem => "ZMODEM",
            ModemKind::Xmodem => "XMODEM",
            ModemKind::Ymodem => "YMODEM",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AbortReason {
    /// No useful protocol progress within the configured idle timeout.
    IdleTimeout,
    /// Cancelled locally (dialog cancelled, cancel button, or Ctrl+C).
    UserCancelled,
    /// Peer sent ZCAN, ZABORT, or five consecutive CAN bytes.
    RemoteCancelled,
    /// The native file/folder dialog failed or was unavailable.
    DialogFailed(String),
    /// Protocol violation or local file I/O error.
    ProtocolError(String),
    /// The underlying shell or connection ended.
    Disconnected,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransferProgress {
    pub protocol: ModemKind,
    pub direction: Direction,
    pub file_name: String,
    pub file_index: usize,
    pub total_files: Option<usize>,
    pub transferred_bytes: u64,
    pub total_bytes: Option<u64>,
    pub idle_secs: u64,
    pub idle_timeout_secs: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransferSummary {
    pub protocol: ModemKind,
    pub direction: Direction,
    pub completed: usize,
    pub skipped: usize,
    pub total_bytes: u64,
    /// Time from choosing the folder/files to the end of the transfer.
    pub duration: Duration,
    /// Full paths of the files that finished: where they were saved, or where they came from.
    pub paths: Vec<PathBuf>,
    /// Files skipped locally (for example deleted or unreadable upload selections), as `(name, why)`.
    pub skipped_details: Vec<(String, String)>,
}
