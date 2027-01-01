//! XMODEM and YMODEM (`rx`/`sx`/`rb`/`sb`) transfers.
//!
//! Transfers are started manually from the terminal menu. A manually started
//! upload waits for the remote receiver's handshake; a manually started download
//! keeps the terminal usable until the remote sender's first frame arrives.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tty_lang::t;

use crate::crc::crc16;
use crate::host::{Event, Stage};
use crate::io::{IoRequest, IoResponse, UploadEntry};
use crate::name;
use crate::{AbortReason, CANCEL_DRAIN, Direction, ModemKind, TransferProgress, TransferSummary};

pub const SOH: u8 = 0x01;
pub const STX: u8 = 0x02;
pub const EOT: u8 = 0x04;
pub const ACK: u8 = 0x06;
pub const NAK: u8 = 0x15;
pub const CAN: u8 = 0x18;
pub const SUB: u8 = 0x1a;
pub const CRC_REQUEST: u8 = b'C';

/// How often a stalled handshake byte or frame is retried without touching the idle timer.
pub const RETRY_INTERVAL: Duration = Duration::from_secs(3);
/// How long an XMODEM receiver waits for a CRC-16 sender before trying checksum mode.
const CHECKSUM_FALLBACK_DELAY: Duration = Duration::from_secs(9);
/// Largest XMODEM/YMODEM block payload (YMODEM-1K).
const MAX_BLOCK: usize = 1024;
/// Bound on protocol input buffered while waiting for a picker/write.
const MAX_INPUT: usize = 64 * 1024;

fn checksum(data: &[u8]) -> u8 {
    data.iter().fold(0u8, |sum, &b| sum.wrapping_add(b))
}

fn trailing_sub(data: &[u8]) -> usize {
    data.iter().rev().take_while(|&&b| b == SUB).count()
}

/// Encodes one XMODEM/YMODEM block, padding short payloads with `pad`.
pub fn encode_block_padded(blk: u8, data: &[u8], size: usize, crc_mode: bool, pad: u8) -> Vec<u8> {
    debug_assert!(matches!(size, 128 | MAX_BLOCK));
    assert!(data.len() <= size, "block payload exceeds block size");
    let mut out = Vec::with_capacity(size + 5);
    out.push(if size == 128 { SOH } else { STX });
    out.push(blk);
    out.push(!blk);
    out.extend_from_slice(data);
    out.resize(out.len() + size.saturating_sub(data.len()), pad);
    let payload = &out[3..];
    if crc_mode {
        let crc = crc16(payload);
        out.push((crc >> 8) as u8);
        out.push(crc as u8);
    } else {
        out.push(checksum(payload));
    }
    out
}

/// Encodes one XMODEM/YMODEM data block, padding short payloads with SUB (`0x1a`).
pub fn encode_block(blk: u8, data: &[u8], size: usize, crc_mode: bool) -> Vec<u8> {
    encode_block_padded(blk, data, size, crc_mode, SUB)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FrameStatus {
    NeedMore,
    Invalid,
    Valid {
        block: u8,
        data_len: usize,
        consumed: usize,
        crc: bool,
    },
}

/// Parses an XMODEM/YMODEM block from the start of `buf` in CRC-16 or checksum
/// mode.
fn parse_frame(buf: &[u8], crc_mode: bool) -> FrameStatus {
    let Some(&first) = buf.first() else {
        return FrameStatus::NeedMore;
    };
    let size = match first {
        SOH => 128,
        STX => MAX_BLOCK,
        _ => return FrameStatus::Invalid,
    };
    if buf.len() < 3 {
        return FrameStatus::NeedMore;
    }
    if buf[1] ^ buf[2] != 0xff {
        return FrameStatus::Invalid;
    }
    let data_end = 3 + size;
    if crc_mode {
        if buf.len() < data_end + 2 {
            return FrameStatus::NeedMore;
        }
        let data = &buf[3..data_end];
        let sent = u16::from_be_bytes([buf[data_end], buf[data_end + 1]]);
        if crc16(data) == sent {
            FrameStatus::Valid {
                block: buf[1],
                data_len: size,
                consumed: data_end + 2,
                crc: true,
            }
        } else {
            FrameStatus::Invalid
        }
    } else {
        if buf.len() < data_end + 1 {
            return FrameStatus::NeedMore;
        }
        let data = &buf[3..data_end];
        if checksum(data) == buf[data_end] {
            FrameStatus::Valid {
                block: buf[1],
                data_len: size,
                consumed: data_end + 1,
                crc: false,
            }
        } else {
            FrameStatus::Invalid
        }
    }
}

fn frame_consumed(buf: &[u8], crc: bool, block: u8) -> Option<usize> {
    match parse_frame(buf, crc) {
        FrameStatus::Valid {
            block: got,
            consumed,
            ..
        } if got == block => Some(consumed),
        _ => None,
    }
}

/// Finds the first offset of a complete frame with `block`, skipping ordinary
/// leading noise bytes (never skipping CAN or EOT).
fn find_frame_after_noise(buf: &[u8], crc: bool, block: u8) -> Option<(usize, usize)> {
    for i in 0..buf.len() {
        let b = buf[i];
        if matches!(b, CAN | EOT) {
            return None;
        }
        if matches!(b, SOH | STX)
            && let Some(consumed) = frame_consumed(&buf[i..], crc, block)
        {
            return Some((i, consumed));
        }
    }
    None
}

/// Drops complete frames with `block` from the front of `input` (and any
/// leading non-control noise immediately preceding them).
fn drop_leading_frames(input: &mut Vec<u8>, crc: bool, block: u8) {
    let Some((start, first)) = find_frame_after_noise(input, crc, block) else {
        return;
    };
    let mut end = start + first;
    while end < input.len() {
        let Some(consumed) = frame_consumed(&input[end..], crc, block) else {
            break;
        };
        end += consumed;
    }
    input.drain(..end);
}

/// Keeps the first complete frame with `block` and drops consecutive duplicates
/// of it that were buffered while waiting for a local setup step.
fn drop_duplicate_frames_after_first(input: &mut Vec<u8>, crc: bool, block: u8) {
    let Some((start, first)) = find_frame_after_noise(input, crc, block) else {
        return;
    };
    let keep_end = start + first;
    let mut end = keep_end;
    while let Some(consumed) = frame_consumed(&input[end..], crc, block) {
        end += consumed;
    }
    if end > keep_end {
        input.drain(keep_end..end);
    }
}

#[derive(Default)]
struct ParsedHeader {
    name: String,
    size: Option<u64>,
}

fn parse_header(payload: &[u8]) -> Option<ParsedHeader> {
    let end = payload.iter().position(|&b| b == 0)?;
    if end == 0 {
        return None;
    }
    let name = String::from_utf8_lossy(&payload[..end]).into_owned();
    let rest = &payload[end + 1..];
    let field_end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
    let meta = String::from_utf8_lossy(&rest[..field_end]);
    let first = meta
        .split(|c: char| c.is_ascii_whitespace())
        .next()
        .unwrap_or("");
    let size = match first.is_empty() {
        true => None,
        false => first.parse::<u64>().ok(),
    };
    Some(ParsedHeader { name, size })
}

fn header_payload(entry: &UploadEntry) -> Vec<u8> {
    // lrzsz sends "name\0<decimal size> <octal mtime> <octal mode>" with the
    // rest of the 128-byte block zero-padded.
    let mut payload = Vec::with_capacity(entry.name.len() + 48);
    payload.extend_from_slice(entry.name.as_bytes());
    payload.push(0);
    payload
        .extend_from_slice(format!("{} {:o} {:o}", entry.size, entry.mtime, entry.mode).as_bytes());
    payload.push(0);
    payload
}

enum State {
    AwaitingConfirm,
    AwaitingPickDownload,
    CheckingDir { target: Option<PathBuf> },
    AwaitingPickUpload,
    PreparingUpload,
    Receiving(Recv),
    Sending(Box<Send>),
    Committing,
    Cancelling { until: Instant, drain_output: bool },
    Done,
}

struct RecvFile {
    name: String,
    part: PathBuf,
    /// Explicit destination chosen for an XMODEM download; YMODEM uses the folder.
    target: Option<PathBuf>,
    expected_size: Option<u64>,
    received: u64,
    last_padding: usize,
}

enum RecvPhase {
    WaitingPartCreated {
        /// YMODEM metadata block: ACK and ask for data once the part exists.
        metadata: bool,
    },
    Open,
}

struct PendingWrite {
    block: u8,
    len: usize,
}

struct Recv {
    dir: PathBuf,
    file: Option<RecvFile>,
    phase: RecvPhase,
    waiting_metadata: bool,
    expected_block: u8,
    last_block: Option<u8>,
    pending_write: Option<PendingWrite>,
    /// Consecutive CAN bytes seen between valid frames (peer cancellation).
    cancels: u8,
}

struct SendFile {
    path: PathBuf,
    name: String,
    size: u64,
    mtime: u64,
    mode: u32,
    offset: u64,
}

enum SendPhase {
    OpeningFile,
    /// Manually started upload waiting for the remote receiver's C or NAK.
    WaitReceiver,
    WaitHeaderAck,
    WaitHeaderC,
    NeedData,
    ReadingData {
        block: u8,
        encoded_size: usize,
        want: usize,
        offset: u64,
    },
    WaitDataAck,
    WaitEotAck,
    WaitNextC,
}

struct Send {
    queue: VecDeque<UploadEntry>,
    current: Option<SendFile>,
    xmodem: bool,
    crc_mode: bool,
    block: u8,
    phase: SendPhase,
    pending: Option<Vec<u8>>,
    pending_actual: usize,
    header_naks: u8,
    block1_naks: u8,
    xmodem_empty_sent: bool,
}

enum CommitDest {
    Dir { dir: PathBuf, name: String },
    File { target: PathBuf },
}

struct PendingCommit {
    actual_len: u64,
    xmodem: bool,
    dest: CommitDest,
    part: PathBuf,
}

impl PendingCommit {
    fn request(&self) -> IoRequest {
        match &self.dest {
            CommitDest::Dir { dir, name } => IoRequest::CommitPart {
                dir: dir.clone(),
                name: name.clone(),
                part: self.part.clone(),
            },
            CommitDest::File { target } => IoRequest::CommitTarget {
                part: self.part.clone(),
                target: target.clone(),
            },
        }
    }
}

pub struct XymodemHost {
    token: u64,
    direction: Direction,
    protocol: ModemKind,
    idle_timeout: Duration,
    last_activity: Instant,
    idle_deadline: Instant,
    retry_deadline: Option<Instant>,
    /// Receiving mode: true for CRC-16 blocks, false for 8-bit checksums.
    recv_crc: bool,
    /// Consecutive CAN bytes from an upload receiver, across input chunks.
    upload_cancels: u8,
    /// The pending input was ordinary output when a pending confirmation ended.
    restore_input: bool,
    /// Receiver handshake seen before the first block: true for C, false for NAK.
    upload_crc: Option<bool>,
    /// Reached Done through finish() rather than abort, rejection or disconnect.
    finished_normally: bool,
    /// Initial receiver handshake was sent before the save location was chosen.
    announced: bool,
    /// A protocol byte was sent to the peer or a peer handshake/frame was seen.
    /// Cancelling before this point must not write CAN into an ordinary terminal.
    remote_engaged: bool,
    /// An upload begun from the menu waits for the receiver's handshake and keeps
    /// terminal input usable until then.
    manual_upload_wait: bool,
    /// A download begun from the menu keeps the terminal usable until the first
    /// protocol frame arrives, so the remote sender can be started after choosing
    /// the save location.
    manual_download_wait: bool,
    /// When an XMODEM download should retry in checksum mode if no valid CRC frame came.
    checksum_fallback: Option<Instant>,
    output: Vec<u8>,
    io_requests: Vec<IoRequest>,
    cancelled: Arc<AtomicBool>,
    events: Vec<Event>,
    state: State,
    completed: usize,
    skipped: usize,
    skipped_details: Vec<(String, String)>,
    total_bytes: u64,
    started: Option<Instant>,
    paths: Vec<PathBuf>,
    file_name: String,
    file_index: usize,
    total_files: Option<usize>,
    transferred: u64,
    file_total: Option<u64>,
    progress_dirty: bool,
    input: Vec<u8>,
    pending_commit: Option<PendingCommit>,
}

/// Upper bound so `Instant + Duration` cannot overflow.
const MAX_IDLE: Duration = Duration::from_secs(3600);

fn deadline_after(now: Instant, d: Duration) -> Instant {
    now.checked_add(d.min(MAX_IDLE)).unwrap_or(now)
}

enum ManualDownloadSplit {
    Pass(Vec<u8>),
    Hold { pass: Vec<u8>, held: Vec<u8> },
    Frame { pass: Vec<u8>, rest: Vec<u8> },
}

/// Splits ordinary terminal output from the first valid XMODEM/YMODEM frame while
/// a manual download waits for the remote sender to start.
fn split_manual_download(
    buf: &[u8],
    crc: bool,
    ymodem: bool,
    expected_block: u8,
) -> ManualDownloadSplit {
    for i in 0..buf.len() {
        if !matches!(buf[i], SOH | STX) {
            continue;
        }
        match parse_frame(&buf[i..], crc) {
            FrameStatus::Valid { block, .. }
                if block == if ymodem { 0 } else { expected_block } =>
            {
                return ManualDownloadSplit::Frame {
                    pass: buf[..i].to_vec(),
                    rest: buf[i..].to_vec(),
                };
            }
            FrameStatus::NeedMore => {
                return ManualDownloadSplit::Hold {
                    pass: buf[..i].to_vec(),
                    held: buf[i..].to_vec(),
                };
            }
            _ => {}
        }
    }
    ManualDownloadSplit::Pass(buf.to_vec())
}

fn is_upload_handshake_at(bytes: &[u8], i: usize, only_handshakes: bool) -> bool {
    let b = bytes[i];
    if b == NAK {
        // NAK (0x15) is a non-printable control character, not part of ordinary text.
        return true;
    }
    if b != CRC_REQUEST {
        return false;
    }
    if only_handshakes {
        return true;
    }
    // Real lrzsz `rb` prints `rb waiting to receive.C` without a newline before `C`.
    let prev_ok = i > 0
        && (matches!(bytes[i - 1], b'\r' | b'\n') || bytes[..i].ends_with(b"receive."));
    let next_ok = bytes
        .get(i + 1)
        .is_none_or(|&n| !n.is_ascii_graphic() || n == b);
    prev_ok && next_ok
}

/// Finds a receiver handshake byte in terminal output while a manual upload is
/// waiting, ignoring `C` inside ordinary words and prompts.
fn find_upload_handshake(bytes: &[u8]) -> Option<(usize, u8)> {
    let only_handshakes = !bytes.is_empty()
        && bytes
            .iter()
            .all(|&b| matches!(b, CRC_REQUEST | NAK | b'\r' | b'\n' | b' ' | b'\t'));
    for (i, &b) in bytes.iter().enumerate() {
        if is_upload_handshake_at(bytes, i, only_handshakes) {
            return Some((i, b));
        }
    }
    None
}

impl XymodemHost {
    pub fn start(
        protocol: ModemKind,
        direction: Direction,
        token: u64,
        idle_timeout: Duration,
        now: Instant,
    ) -> XymodemHost {
        let protocol = match protocol {
            ModemKind::Zmodem => ModemKind::Ymodem,
            other => other,
        };
        let idle_timeout = idle_timeout.min(MAX_IDLE);
        let events = vec![Event::ConfirmXymodem {
            token,
            direction,
            protocol,
        }];
        XymodemHost {
            token,
            direction,
            protocol,
            idle_timeout,
            last_activity: now,
            idle_deadline: deadline_after(now, idle_timeout),
            retry_deadline: None,
            recv_crc: true,
            upload_cancels: 0,
            restore_input: false,
            upload_crc: None,
            finished_normally: false,
            announced: false,
            remote_engaged: false,
            manual_upload_wait: false,
            manual_download_wait: false,
            checksum_fallback: None,
            output: Vec::new(),
            io_requests: Vec::new(),
            cancelled: Arc::new(AtomicBool::new(false)),
            events,
            state: State::AwaitingConfirm,
            completed: 0,
            skipped: 0,
            skipped_details: Vec::new(),
            total_bytes: 0,
            started: None,
            paths: Vec::new(),
            file_name: String::new(),
            file_index: 0,
            total_files: None,
            transferred: 0,
            file_total: None,
            progress_dirty: false,
            input: Vec::new(),
            pending_commit: None,
        }
    }

    pub fn token(&self) -> u64 {
        self.token
    }

    pub fn direction(&self) -> Direction {
        self.direction
    }

    pub fn protocol(&self) -> ModemKind {
        self.protocol
    }

    pub fn idle_timeout(&self) -> Duration {
        self.idle_timeout
    }

    /// Locks the block checksum mode for incoming frames (CRC-16 unless a checksum
    /// or the user picked a checksum transfer).
    pub fn set_receive_crc(&mut self, crc: bool) {
        self.recv_crc = crc;
        self.checksum_fallback = None;
    }

    fn recv_start_byte(&self) -> u8 {
        if self.recv_crc { CRC_REQUEST } else { NAK }
    }

    /// Remembers a receiver handshake byte (`C` or NAK) seen with a prompt, to pick
    /// CRC-16 or checksum mode for the first XMODEM upload block.
    pub fn note_upload_handshake(&mut self, handshake: u8) {
        match handshake {
            CRC_REQUEST => {
                self.remote_engaged = true;
                self.upload_crc = Some(true);
                self.manual_upload_wait = false;
            }
            NAK => {
                self.remote_engaged = true;
                self.upload_crc = Some(false);
                self.manual_upload_wait = false;
            }
            _ => {}
        }
    }

    /// Picks up a receiver handshake byte from a chunk of terminal output without
    /// treating an uppercase `C` inside a prompt, word, or file name as a handshake.
    fn note_upload_handshake_bytes(&mut self, bytes: &[u8]) {
        let only_handshakes = !bytes.is_empty()
            && bytes
                .iter()
                .all(|&b| matches!(b, CRC_REQUEST | NAK | b'\r' | b'\n' | b' ' | b'\t'));
        for (i, &b) in bytes.iter().enumerate() {
            if is_upload_handshake_at(bytes, i, only_handshakes) {
                self.note_upload_handshake(b);
            }
        }
    }

    /// Sends the initial receiver handshake immediately after confirmation, before
    /// the user chooses a save folder. Silent lrzsz senders (`sb`, `sz --ymodem`)
    /// otherwise wait 20 seconds and fall back to ZMODEM.
    pub fn announce_download(&mut self, now: Instant) -> bool {
        if self.direction != Direction::Download
            || self.announced
            || !matches!(
                self.state,
                State::AwaitingPickDownload | State::CheckingDir { .. }
            )
            || !self.input.is_empty()
        {
            return false;
        }
        self.announced = true;
        let byte = self.recv_start_byte();
        self.write_protocol(&[byte]);
        self.touch(now);
        true
    }

    /// Marks an upload requested from the menu. It waits for the remote receiver's
    /// handshake before the first block and keeps the terminal usable while waiting.
    pub fn note_manual_upload(&mut self) {
        if self.direction == Direction::Upload {
            self.manual_upload_wait = true;
        }
    }

    /// Marks a download requested from the menu. Ordinary terminal output and typing
    /// stay usable until the remote sender's first frame arrives.
    pub fn note_manual_download(&mut self) {
        if self.direction == Direction::Download {
            self.manual_download_wait = true;
        }
    }

    fn download_waiting_for_first_frame(&self) -> bool {
        self.direction == Direction::Download
            && self.manual_download_wait
            && match &self.state {
                State::Receiving(recv) => {
                    matches!(recv.phase, RecvPhase::Open)
                        && recv.pending_write.is_none()
                        && recv.last_block.is_none()
                        && recv.file.as_ref().is_none_or(|file| file.received == 0)
                        && match self.protocol {
                            ModemKind::Ymodem => recv.waiting_metadata && recv.file.is_none(),
                            ModemKind::Xmodem => !recv.waiting_metadata && recv.file.is_some(),
                            ModemKind::Zmodem => false,
                        }
                }
                _ => false,
            }
    }

    /// True while a manually started transfer still lets the user use the remote shell:
    /// starting a receiver for an upload, or starting the sender for a download.
    pub fn accepts_terminal_input(&self) -> bool {
        self.download_waiting_for_first_frame()
            || (self.direction == Direction::Upload
                && self.manual_upload_wait
                && match &self.state {
                    State::AwaitingPickUpload | State::PreparingUpload => true,
                    State::Sending(send) => {
                        matches!(send.phase, SendPhase::OpeningFile | SendPhase::WaitReceiver)
                    }
                    _ => false,
                })
    }

    /// True when the transfer completed normally (not aborted, rejected or cut off).
    pub fn finished_normally(&self) -> bool {
        self.finished_normally
    }

    pub fn stage(&self) -> Stage {
        match self.state {
            State::AwaitingConfirm => Stage::AwaitingConfirm,
            State::AwaitingPickDownload | State::CheckingDir { .. } => Stage::AwaitingSaveDir,
            State::AwaitingPickUpload | State::PreparingUpload => Stage::AwaitingUploadFiles,
            State::Receiving(_) | State::Committing => Stage::Receiving,
            State::Sending(_) => Stage::Sending,
            State::Cancelling { .. } => Stage::Cancelling,
            State::Done => Stage::Done,
        }
    }

    pub fn is_done(&self) -> bool {
        matches!(self.state, State::Done)
    }

    pub fn take_output(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.output)
    }

    pub fn take_io_requests(&mut self) -> Vec<IoRequest> {
        std::mem::take(&mut self.io_requests)
    }

    pub fn has_io_requests(&self) -> bool {
        !self.io_requests.is_empty()
    }

    pub fn io_backpressured(&self) -> bool {
        match &self.state {
            State::AwaitingConfirm | State::AwaitingPickDownload | State::CheckingDir { .. } => {
                self.input.len() >= MAX_INPUT / 2
            }
            State::Receiving(recv) => {
                recv.pending_write.is_some()
                    || matches!(recv.phase, RecvPhase::WaitingPartCreated { .. })
                    || self.input.len() >= MAX_INPUT / 2
            }
            State::Committing => true,
            _ => false,
        }
    }

    pub fn cancel_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancelled)
    }

    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    /// Bytes buffered before a download was confirmed, to restore on rejection.
    pub fn take_pending_input(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.input)
    }

    /// Bytes to restore to the terminal when a pending confirmation ended.
    pub fn take_restore_input(&mut self) -> Vec<u8> {
        match self.restore_input {
            true => {
                self.restore_input = false;
                std::mem::take(&mut self.input)
            }
            false => Vec::new(),
        }
    }

    pub fn take_progress_dirty(&mut self) -> bool {
        std::mem::replace(&mut self.progress_dirty, false)
    }

    pub fn snapshot(&self, now: Instant) -> TransferProgress {
        TransferProgress {
            protocol: self.protocol,
            direction: self.direction,
            file_name: self.file_name.clone(),
            file_index: self.file_index,
            total_files: self.total_files,
            transferred_bytes: self.transferred,
            total_bytes: self.file_total,
            idle_secs: now.saturating_duration_since(self.last_activity).as_secs(),
            idle_timeout_secs: self.idle_timeout.as_secs(),
        }
    }

    pub fn next_deadline(&self, _now: Instant) -> Option<Instant> {
        let state_deadline = match &self.state {
            State::Done => return None,
            State::Cancelling { until, .. } => Some(*until),
            State::AwaitingPickDownload | State::AwaitingPickUpload => None,
            _ => Some(self.idle_deadline),
        };
        let mut next = state_deadline;
        if let Some(retry) = self.retry_deadline
            && !matches!(
                self.state,
                State::AwaitingConfirm
                    | State::AwaitingPickDownload
                    | State::AwaitingPickUpload
                    | State::Cancelling { .. }
                    | State::Done
            )
        {
            next = Some(next.map_or(retry, |n| n.min(retry)));
        }
        next
    }

    fn touch(&mut self, now: Instant) {
        self.last_activity = now;
        self.idle_deadline = deadline_after(now, self.idle_timeout);
    }

    /// Records protocol output and marks the connection as engaged with the peer.
    fn write_protocol(&mut self, bytes: &[u8]) {
        if !bytes.is_empty() {
            self.remote_engaged = true;
            self.output.extend_from_slice(bytes);
        }
    }

    fn idle_paused(&self) -> bool {
        matches!(
            self.state,
            State::AwaitingPickDownload | State::AwaitingPickUpload
        )
    }

    pub fn confirm(&mut self, token: u64, accept: bool, now: Instant) -> bool {
        if !matches!(self.state, State::AwaitingConfirm) || token != self.token {
            return false;
        }
        if !accept {
            // Rejecting a pending candidate is not a protocol cancellation: it may
            // have been ordinary output, so nothing is sent to the remote side.
            self.retry_deadline = None;
            self.state = State::Done;
            return true;
        }
        self.touch(now);
        self.started = Some(now);
        if self.direction == Direction::Upload {
            // Bytes buffered while asking for confirmation were terminal output or
            // handshake retries; they must not be parsed as answers to our blocks.
            self.input.clear();
        }
        self.state = match self.direction {
            Direction::Download => State::AwaitingPickDownload,
            Direction::Upload => State::AwaitingPickUpload,
        };
        self.events.push(match self.direction {
            Direction::Download if self.protocol == ModemKind::Xmodem => {
                Event::PickDownloadFile { token }
            }
            Direction::Download => Event::PickDownloadDir { token },
            Direction::Upload => Event::PickUploadFiles { token },
        });
        self.retry_deadline = None;
        true
    }

    pub fn choose_download_file(
        &mut self,
        token: u64,
        path: Option<PathBuf>,
        now: Instant,
    ) -> bool {
        if token != self.token || !matches!(self.state, State::AwaitingPickDownload) {
            return false;
        }
        let Some(path) = path else {
            self.abort(AbortReason::UserCancelled, now);
            return true;
        };
        let Some(file_name) = path.file_name() else {
            self.abort(
                AbortReason::DialogFailed(t("The chosen file name is not valid").into()),
                now,
            );
            return true;
        };
        let display = file_name.to_string_lossy();
        if file_name.is_empty() || display == "." || display == ".." {
            self.abort(
                AbortReason::DialogFailed(t("The chosen file name is not valid").into()),
                now,
            );
            return true;
        }
        let dir = match path.parent() {
            Some(dir) if !dir.as_os_str().is_empty() => dir.to_path_buf(),
            Some(_) => PathBuf::from("."),
            None => {
                self.abort(
                    AbortReason::DialogFailed(t("The chosen folder does not exist").into()),
                    now,
                );
                return true;
            }
        };
        self.touch(now);
        self.state = State::CheckingDir { target: Some(path) };
        self.io_requests.push(IoRequest::CheckDir { dir });
        self.progress_dirty = true;
        true
    }

    pub fn choose_download_dir(&mut self, token: u64, dir: Option<PathBuf>, now: Instant) -> bool {
        if token != self.token || !matches!(self.state, State::AwaitingPickDownload) {
            return false;
        }
        let Some(dir) = dir else {
            self.abort(AbortReason::UserCancelled, now);
            return true;
        };
        self.touch(now);
        self.state = State::CheckingDir { target: None };
        self.io_requests.push(IoRequest::CheckDir { dir });
        self.progress_dirty = true;
        true
    }

    pub fn choose_upload_files(
        &mut self,
        token: u64,
        files: Option<Vec<PathBuf>>,
        now: Instant,
    ) -> bool {
        if token != self.token || !matches!(self.state, State::AwaitingPickUpload) {
            return false;
        }
        let Some(paths) = files.filter(|f| !f.is_empty()) else {
            self.abort(AbortReason::UserCancelled, now);
            return true;
        };
        self.touch(now);
        self.state = State::PreparingUpload;
        self.io_requests.push(IoRequest::PrepareUploads { paths });
        self.progress_dirty = true;
        true
    }

    pub fn cancel(&mut self, token: Option<u64>, now: Instant) -> bool {
        if token.is_some_and(|t| t != self.token) {
            return false;
        }
        if matches!(self.state, State::Done | State::Cancelling { .. }) {
            return false;
        }
        self.abort(AbortReason::UserCancelled, now);
        true
    }

    pub fn fail(&mut self, token: u64, why: String, now: Instant) -> bool {
        if token != self.token
            || !matches!(
                self.state,
                State::AwaitingConfirm | State::AwaitingPickDownload | State::AwaitingPickUpload
            )
        {
            return false;
        }
        self.abort(AbortReason::DialogFailed(why), now);
        true
    }

    pub fn disconnect(&mut self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.request_io_cleanup();
        if matches!(self.state, State::Done | State::Cancelling { .. }) {
            return;
        }
        self.events.retain(|e| {
            !matches!(
                e,
                Event::PickDownloadDir { .. }
                    | Event::PickDownloadFile { .. }
                    | Event::PickUploadFiles { .. }
                    | Event::ConfirmXymodem { .. }
            )
        });
        self.events.push(Event::Aborted {
            direction: self.direction,
            reason: AbortReason::Disconnected,
        });
        self.retry_deadline = None;
        self.state = State::Done;
    }

    pub fn pump(&mut self, _now: Instant, _budget: usize) {}

    pub fn pump_budget(&self) -> usize {
        0
    }

    /// Feeds protocol bytes. Returns bytes that belong on the terminal after the
    /// transfer ends or is cancelled without draining.
    pub fn receive(&mut self, bytes: &[u8], now: Instant) -> Vec<u8> {
        if matches!(self.state, State::Done) {
            return bytes.to_vec();
        }
        if let State::Cancelling { drain_output, .. } = self.state {
            return if drain_output {
                Vec::new()
            } else {
                bytes.to_vec()
            };
        }
        let confirming = matches!(self.state, State::AwaitingConfirm);
        // Upload input is only handshake/control bytes. Download input can carry framed
        // binary data containing any byte sequence, so cancellation is detected only
        // outside frames by the receiver parser.
        if self.direction == Direction::Upload {
            // Before the user confirms, bytes are ordinary output (or handshake retries)
            // and must never abort the candidate.
            if !confirming {
                let mut first_can = None;
                let mut cancelled = false;
                for (i, &b) in bytes.iter().enumerate() {
                    if b == CAN {
                        if first_can.is_none() {
                            first_can = Some(i);
                        }
                        self.upload_cancels = self.upload_cancels.saturating_add(1);
                        if self.upload_cancels >= 2 {
                            cancelled = true;
                            break;
                        }
                    } else {
                        first_can = None;
                        self.upload_cancels = 0;
                    }
                }
                if cancelled {
                    let prefix = if self.manual_upload_wait {
                        bytes[..first_can.unwrap_or(0)].to_vec()
                    } else {
                        Vec::new()
                    };
                    self.remote_engaged = true;
                    self.abort(AbortReason::RemoteCancelled, now);
                    return prefix;
                }
            }
            // A manual upload keeps the shell usable: output goes back to the terminal
            // until the remote receiver sends its handshake.
            if self.manual_upload_wait
                && (matches!(
                    self.state,
                    State::AwaitingPickUpload | State::PreparingUpload
                ) || matches!(
                    &self.state,
                    State::Sending(send)
                        if matches!(send.phase, SendPhase::OpeningFile | SendPhase::WaitReceiver)
                ))
            {
                let waiting_receiver = matches!(
                    &self.state,
                    State::Sending(send) if matches!(send.phase, SendPhase::WaitReceiver)
                );
                if let Some((at, handshake)) = find_upload_handshake(bytes) {
                    let mut end = at + 1;
                    while bytes.get(end) == Some(&handshake) {
                        end += 1;
                    }
                    let mut shown = Vec::with_capacity(bytes.len() - (end - at));
                    shown.extend_from_slice(&bytes[..at]);
                    shown.extend_from_slice(&bytes[end..]);
                    self.note_upload_handshake(handshake);
                    if waiting_receiver {
                        self.begin_upload_after_receiver(now);
                    }
                    return shown;
                }
                // The user is still starting the receiver; ordinary shell output
                // must not count as protocol progress or extend the idle timeout.
                return bytes.to_vec();
            }
            // Before sending the first data block, C/NAK tells us CRC or checksum mode.
            if matches!(
                self.state,
                State::AwaitingConfirm | State::AwaitingPickUpload | State::PreparingUpload
            ) {
                self.note_upload_handshake_bytes(bytes);
            }
        }
        let mut manual_pass = None;
        if self.download_waiting_for_first_frame() {
            let mut combined = std::mem::take(&mut self.input);
            combined.extend_from_slice(bytes);
            let (ymodem, expected_block) = match &self.state {
                State::Receiving(recv) => (self.protocol == ModemKind::Ymodem, recv.expected_block),
                _ => (false, 1),
            };
            match split_manual_download(&combined, self.recv_crc, ymodem, expected_block) {
                ManualDownloadSplit::Pass(pass) => {
                    if let Some(before_cancel) = self.scan_manual_download_cancel(&pass, now) {
                        return before_cancel;
                    }
                    return pass;
                }
                ManualDownloadSplit::Hold { pass, held } => {
                    if let Some(before_cancel) = self.scan_manual_download_cancel(&pass, now) {
                        return before_cancel;
                    }
                    self.input = held;
                    // Extend the retry timer while waiting for the rest of a split block
                    // so retry() does not wipe out an in-flight header/block.
                    self.retry_deadline = Some(now + RETRY_INTERVAL);
                    return pass;
                }
                ManualDownloadSplit::Frame { pass, rest } => {
                    if let State::Receiving(recv) = &mut self.state {
                        recv.cancels = 0;
                    }
                    self.manual_download_wait = false;
                    self.remote_engaged = true;
                    if rest.len() > MAX_INPUT {
                        self.abort(
                            AbortReason::ProtocolError(
                                t("Too much unexpected data from the remote side").into(),
                            ),
                            now,
                        );
                        return pass;
                    }
                    self.input = rest;
                    if matches!(
                        &self.state,
                        State::Receiving(recv)
                            if recv.pending_write.is_none()
                                && matches!(recv.phase, RecvPhase::Open)
                    ) {
                        self.process_receive(now);
                    }
                    manual_pass = Some(pass);
                }
            }
        }
        if manual_pass.is_none() {
            match &self.state {
                State::AwaitingConfirm => {
                    // Keep all output during the confirmation, whichever direction was
                    // guessed, so rejecting or timing out can restore it to the terminal.
                    // Backpressure pauses reads at MAX_INPUT / 2; never return tail bytes
                    // ahead of the buffered head out of order.
                    if self.input.len() < MAX_INPUT {
                        let room = MAX_INPUT - self.input.len();
                        let take = bytes.len().min(room);
                        self.input.extend_from_slice(&bytes[..take]);
                    }
                    return Vec::new();
                }
                State::AwaitingPickDownload
                | State::AwaitingPickUpload
                | State::CheckingDir { .. }
                | State::PreparingUpload
                | State::Committing => {
                    // While waiting for the user or local setup, keep only download bytes
                    // (the initial frame and any retransmission). Upload handshake bytes
                    // are ignored so stale NAKs cannot reject our first data block later.
                    if self.direction == Direction::Download && self.input.len() < MAX_INPUT {
                        let room = MAX_INPUT - self.input.len();
                        let take = bytes.len().min(room);
                        self.input.extend_from_slice(&bytes[..take]);
                    }
                    return Vec::new();
                }
                State::Receiving(_) => {
                    let can_parse = matches!(
                        &self.state,
                        State::Receiving(recv)
                            if recv.pending_write.is_none() && matches!(recv.phase, RecvPhase::Open)
                    );
                    if self.input.len() + bytes.len() > MAX_INPUT {
                        self.abort(
                            AbortReason::ProtocolError(
                                t("Too much unexpected data from the remote side").into(),
                            ),
                            now,
                        );
                        return Vec::new();
                    }
                    self.input.extend_from_slice(bytes);
                    if can_parse {
                        self.process_receive(now);
                    }
                }
                State::Sending(_) => {
                    if self.input.len() + bytes.len() > MAX_INPUT {
                        self.abort(
                            AbortReason::ProtocolError(
                                t("Too much unexpected data from the remote side").into(),
                            ),
                            now,
                        );
                        return Vec::new();
                    }
                    self.input.extend_from_slice(bytes);
                    self.process_send(now);
                }
                State::Cancelling { .. } | State::Done => {}
            }
        }
        let mut out = manual_pass.unwrap_or_default();
        let tail = match self.state {
            State::Done => std::mem::take(&mut self.input),
            State::Cancelling {
                drain_output: false,
                ..
            } => std::mem::take(&mut self.input),
            State::Cancelling { .. } => {
                self.input.clear();
                Vec::new()
            }
            _ => Vec::new(),
        };
        out.extend(tail);
        out
    }

    /// Tracks consecutive CAN bytes while waiting for a manual download's first
    /// frame so a remote sender that aborts before Block 0/1 still cancels promptly.
    fn scan_manual_download_cancel(&mut self, pass: &[u8], now: Instant) -> Option<Vec<u8>> {
        let mut first_can = None;
        for (i, &b) in pass.iter().enumerate() {
            if b == CAN {
                if first_can.is_none() {
                    first_can = Some(i);
                }
                let count = match &mut self.state {
                    State::Receiving(recv) => {
                        recv.cancels = recv.cancels.saturating_add(1);
                        recv.cancels
                    }
                    _ => 0,
                };
                if count >= 2 {
                    self.remote_engaged = true;
                    self.abort(AbortReason::RemoteCancelled, now);
                    return Some(pass[..first_can.unwrap_or(0)].to_vec());
                }
            } else {
                first_can = None;
                if let State::Receiving(recv) = &mut self.state {
                    recv.cancels = 0;
                }
            }
        }
        None
    }

    pub fn tick(&mut self, now: Instant) {
        match &self.state {
            State::Done => return,
            State::Cancelling { until, .. } => {
                if now >= *until {
                    self.state = State::Done;
                }
                return;
            }
            _ => {}
        }
        if !self.idle_paused() && now >= self.idle_deadline {
            self.abort(AbortReason::IdleTimeout, now);
            return;
        }
        if let Some(retry) = self.retry_deadline
            && now >= retry
        {
            self.retry(now);
            self.retry_deadline = Some(now + RETRY_INTERVAL);
        }
    }

    fn retry(&mut self, now: Instant) {
        let receiving = match &self.state {
            State::Receiving(recv)
                if matches!(recv.phase, RecvPhase::Open) && recv.pending_write.is_none() =>
            {
                let started =
                    recv.file.as_ref().is_some_and(|f| f.received > 0) || recv.last_block.is_some();
                Some((recv.waiting_metadata, started, recv.file.is_some()))
            }
            _ => None,
        };
        if let Some((waiting_metadata, started, has_file)) = receiving {
            if self.protocol == ModemKind::Xmodem
                && self.recv_crc
                && !started
                && has_file
                && self.checksum_fallback.is_some_and(|at| now >= at)
            {
                self.recv_crc = false;
                self.checksum_fallback = None;
            }
            let byte = if waiting_metadata || !started {
                self.recv_start_byte()
            } else {
                NAK
            };
            // Drop any stalled partial frame so the sender's retry parses cleanly.
            self.input.clear();
            self.write_protocol(&[byte]);
        }
        if let State::Sending(send) = &self.state
            && matches!(
                send.phase,
                SendPhase::WaitHeaderAck | SendPhase::WaitDataAck | SendPhase::WaitEotAck
            )
            && let Some(pending) = &send.pending
        {
            let pending = pending.clone();
            self.write_protocol(&pending);
        }
        // Do not touch the idle timer: retries alone are not progress.
    }

    fn process_receive(&mut self, now: Instant) {
        let mut pos = 0;
        loop {
            let can_parse = match &self.state {
                State::Receiving(recv) => {
                    recv.pending_write.is_none() && matches!(recv.phase, RecvPhase::Open)
                }
                _ => false,
            };
            if !can_parse || pos >= self.input.len() {
                break;
            }
            let first = self.input[pos];
            if first != CAN
                && let State::Receiving(recv) = &mut self.state
            {
                recv.cancels = 0;
            }
            match first {
                CAN => {
                    self.remote_engaged = true;
                    pos += 1;
                    let count = match &mut self.state {
                        State::Receiving(recv) => {
                            recv.cancels = recv.cancels.saturating_add(1);
                            recv.cancels
                        }
                        _ => 0,
                    };
                    if count >= 2 {
                        self.abort(AbortReason::RemoteCancelled, now);
                        break;
                    }
                    continue;
                }
                SOH | STX => {
                    self.remote_engaged = true;
                    match parse_frame(&self.input[pos..], self.recv_crc) {
                        FrameStatus::NeedMore => {
                            // Arm/extend the retry timer while waiting for the rest of a
                            // split block (does not touch idle_deadline).
                            self.retry_deadline = Some(now + RETRY_INTERVAL);
                            break;
                        }
                        FrameStatus::Invalid => {
                            let before_first = match &self.state {
                                State::Receiving(recv) => {
                                    let started =
                                        recv.file.as_ref().is_some_and(|f| f.received > 0)
                                            || recv.last_block.is_some();
                                    recv.waiting_metadata || !started
                                }
                                _ => false,
                            };
                            let reply = if before_first {
                                self.recv_start_byte()
                            } else {
                                NAK
                            };
                            let frame_len = match self.input.get(pos) {
                                Some(&SOH) => 3 + 128 + if self.recv_crc { 2 } else { 1 },
                                Some(&STX) => 3 + MAX_BLOCK + if self.recv_crc { 2 } else { 1 },
                                _ => 1,
                            };
                            if self.input.len() - pos >= 3
                                && self.input[pos + 1] ^ self.input[pos + 2] == 0xff
                            {
                                let drop = frame_len.min(self.input.len() - pos);
                                pos += drop;
                            } else if let Some(can_at) =
                                self.input[pos..].windows(2).position(|w| w == [CAN, CAN])
                            {
                                pos += can_at;
                            } else {
                                pos = self.input.len();
                            }
                            if self.input[pos..].starts_with(&[CAN, CAN]) {
                                continue;
                            }
                            self.write_protocol(&[reply]);
                            self.retry_deadline = Some(now + RETRY_INTERVAL);
                            break;
                        }
                        FrameStatus::Valid {
                            block,
                            data_len,
                            consumed,
                            ..
                        } => {
                            let payload = self.input[pos + 3..pos + 3 + data_len].to_vec();
                            pos += consumed;
                            self.handle_recv_block(block, payload, now);
                        }
                    }
                }
                EOT => {
                    self.remote_engaged = true;
                    pos += 1;
                    self.handle_recv_eot(now);
                }
                _ => {
                    pos += 1;
                }
            }
        }
        if pos > 0 {
            self.input.drain(..pos);
        }
    }

    fn process_send(&mut self, now: Instant) {
        let input = std::mem::take(&mut self.input);
        let mut consumed = 0;
        for &b in &input {
            match b {
                ACK => self.handle_send_ack(now),
                NAK => self.handle_send_nak(now),
                CRC_REQUEST => self.handle_send_c(now),
                _ => {}
            }
            consumed += 1;
            if matches!(self.state, State::Done | State::Cancelling { .. }) {
                break;
            }
        }
        if consumed < input.len() {
            self.input.extend_from_slice(&input[consumed..]);
        }
    }

    fn handle_recv_block(&mut self, block: u8, payload: Vec<u8>, now: Instant) {
        let waiting_metadata = match &self.state {
            State::Receiving(recv) => recv.waiting_metadata,
            _ => return,
        };
        self.remote_engaged = true;
        self.manual_download_wait = false;
        self.checksum_fallback = None;
        if waiting_metadata {
            if block != 0 {
                let byte = self.recv_start_byte();
                self.write_protocol(&[byte]);
                self.retry_deadline = Some(now + RETRY_INTERVAL);
                return;
            }
            if payload.first() == Some(&0) || payload.iter().all(|&b| b == 0) {
                self.write_protocol(&[ACK]);
                self.finish(now);
                return;
            }
            let Some(header) = parse_header(&payload) else {
                self.abort(
                    AbortReason::ProtocolError(
                        t("The remote side sent an invalid file header").into(),
                    ),
                    now,
                );
                return;
            };
            let Some(name) = name::sanitize(&header.name) else {
                self.abort(
                    AbortReason::ProtocolError(
                        t("The remote side sent an unsafe file name").into(),
                    ),
                    now,
                );
                return;
            };
            let dir = match &self.state {
                State::Receiving(recv) => recv.dir.clone(),
                _ => return,
            };
            let part = name::part_path(&dir, &name);
            if let State::Receiving(recv) = &mut self.state {
                recv.file = Some(RecvFile {
                    name: name.clone(),
                    part: part.clone(),
                    target: None,
                    expected_size: header.size,
                    received: 0,
                    last_padding: 0,
                });
                recv.phase = RecvPhase::WaitingPartCreated { metadata: true };
            }
            self.file_name = name;
            self.file_index += 1;
            self.transferred = 0;
            self.file_total = header.size;
            self.progress_dirty = true;
            self.io_requests.push(IoRequest::CreatePart { part });
            self.touch(now);
            return;
        }

        let (expected, last_block, expected_size, received) = match &self.state {
            State::Receiving(recv) => (
                recv.expected_block,
                recv.last_block,
                recv.file.as_ref().and_then(|f| f.expected_size),
                recv.file.as_ref().map_or(0, |f| f.received),
            ),
            _ => return,
        };
        if block == 0 && self.protocol == ModemKind::Ymodem && received == 0 && last_block.is_none()
        {
            // The sender re-sent its metadata block because our ACK got lost.
            let byte = self.recv_start_byte();
            self.write_protocol(&[ACK, byte]);
            self.retry_deadline = Some(now + RETRY_INTERVAL);
            return;
        }
        if last_block == Some(block) {
            self.write_protocol(&[ACK]);
            self.retry_deadline = Some(now + RETRY_INTERVAL);
            return;
        }
        if block != expected {
            self.write_protocol(&[NAK]);
            self.retry_deadline = Some(now + RETRY_INTERVAL);
            return;
        }
        let mut actual = payload.len();
        if let Some(expected_size) = expected_size {
            if received >= expected_size && (expected_size > 0 || last_block.is_some()) {
                self.abort(
                    AbortReason::ProtocolError(
                        t("The downloaded file exceeded its declared size").into(),
                    ),
                    now,
                );
                return;
            }
            if payload.len() as u64 > expected_size.saturating_sub(received) {
                let rest = &payload[expected_size.saturating_sub(received) as usize..];
                if rest.iter().any(|&b| b != SUB && b != 0) {
                    self.abort(
                        AbortReason::ProtocolError(
                            t("The downloaded file exceeded its declared size").into(),
                        ),
                        now,
                    );
                    return;
                }
                actual = expected_size.saturating_sub(received) as usize;
            }
        }
        if actual == 0 {
            if let State::Receiving(recv) = &mut self.state {
                recv.last_block = Some(block);
                recv.expected_block = block.wrapping_add(1);
                if let Some(file) = &mut recv.file {
                    file.last_padding = 0;
                }
            }
            self.write_protocol(&[ACK]);
            self.retry_deadline = Some(now + RETRY_INTERVAL);
            return;
        }
        let data = payload[..actual].to_vec();
        let padding = trailing_sub(&data);
        if let State::Receiving(recv) = &mut self.state {
            recv.pending_write = Some(PendingWrite { block, len: actual });
            if let Some(file) = &mut recv.file {
                file.last_padding = padding;
            }
        }
        self.io_requests.push(IoRequest::WritePart { data });
    }

    fn handle_recv_eot(&mut self, now: Instant) {
        self.manual_download_wait = false;
        let info = match &self.state {
            State::Receiving(recv) => {
                if recv.waiting_metadata && recv.file.is_none() {
                    None
                } else {
                    let Some(file) = &recv.file else {
                        return;
                    };
                    if let Some(expected) = file.expected_size
                        && file.received < expected
                    {
                        self.abort(
                            AbortReason::ProtocolError(
                                t("The downloaded file ended before its declared size").into(),
                            ),
                            now,
                        );
                        return;
                    }
                    let actual = match self.protocol {
                        ModemKind::Xmodem => file.received.saturating_sub(file.last_padding as u64),
                        _ => file.received,
                    };
                    let trim = (self.protocol == ModemKind::Xmodem && actual < file.received)
                        .then_some(actual);
                    Some((
                        actual,
                        trim,
                        recv.dir.clone(),
                        file.name.clone(),
                        file.part.clone(),
                        file.target.clone(),
                    ))
                }
            }
            _ => return,
        };
        let Some((actual, trim, dir, name, part, target)) = info else {
            if self.protocol == ModemKind::Ymodem {
                // A repeated EOT while waiting for the next header is a sender retry,
                // not the end of the batch (which is an empty block 0).
                let byte = self.recv_start_byte();
                self.write_protocol(&[ACK, byte]);
                self.retry_deadline = Some(now + RETRY_INTERVAL);
            } else {
                self.write_protocol(&[ACK]);
                self.finish(now);
            }
            return;
        };
        let dest = match target {
            Some(target) => CommitDest::File { target },
            None => CommitDest::Dir { dir, name },
        };
        self.pending_commit = Some(PendingCommit {
            actual_len: actual,
            xmodem: self.protocol == ModemKind::Xmodem,
            dest,
            part,
        });
        self.state = State::Committing;
        self.retry_deadline = None;
        self.touch(now);
        match trim {
            Some(len) => self.io_requests.push(IoRequest::TrimPart { len }),
            None => {
                if let Some(req) = self.pending_commit.as_ref().map(PendingCommit::request) {
                    self.io_requests.push(req);
                }
            }
        }
    }

    fn handle_send_ack(&mut self, now: Instant) {
        let action = match &mut self.state {
            State::Sending(send) => match &send.phase {
                SendPhase::WaitHeaderAck => {
                    send.pending = None;
                    send.phase = SendPhase::WaitHeaderC;
                    Some(1u8)
                }
                SendPhase::WaitDataAck => {
                    let actual = send.pending_actual as u64;
                    if let Some(file) = &mut send.current {
                        file.offset += actual;
                    }
                    send.pending = None;
                    send.block1_naks = 0;
                    send.block = send.block.wrapping_add(1);
                    send.phase = SendPhase::NeedData;
                    Some(2u8)
                }
                SendPhase::WaitEotAck => Some(3u8),
                _ => None,
            },
            _ => None,
        };
        match action {
            None => {}
            Some(1) => {
                self.retry_deadline = None;
                self.touch(now);
            }
            Some(2) => {
                self.retry_deadline = None;
                if let State::Sending(send) = &self.state
                    && let Some(file) = &send.current
                {
                    self.transferred = file.offset;
                }
                self.progress_dirty = true;
                self.touch(now);
                self.after_data_ack(now);
            }
            Some(3) => {
                self.complete_current(now);
                if self.protocol == ModemKind::Xmodem {
                    self.finish(now);
                } else {
                    if let State::Sending(send) = &mut self.state {
                        send.pending = None;
                        send.phase = SendPhase::WaitNextC;
                    }
                    self.retry_deadline = None;
                    self.touch(now);
                }
            }
            _ => {}
        }
    }

    fn handle_send_nak(&mut self, now: Instant) {
        if matches!(
            &self.state,
            State::Sending(send) if matches!(send.phase, SendPhase::WaitReceiver)
        ) {
            self.upload_crc = Some(false);
            self.manual_upload_wait = false;
            self.retry_deadline = None;
            self.begin_upload_after_receiver(now);
            return;
        }
        let mut resend = None;
        let mut downgraded_crc = false;
        let fallback = match &mut self.state {
            State::Sending(send) => match &send.phase {
                SendPhase::WaitHeaderAck => {
                    if send.header_naks == 0 {
                        send.header_naks = 1;
                        resend = send.pending.clone();
                        None
                    } else if self.protocol == ModemKind::Ymodem {
                        Some(true)
                    } else {
                        None
                    }
                }
                SendPhase::WaitDataAck => {
                    let first_block = send.current.as_ref().is_some_and(|f| f.offset == 0);
                    if send.xmodem && send.crc_mode && first_block {
                        send.block1_naks = send.block1_naks.saturating_add(1);
                        if send.block1_naks >= 3
                            && let Some(old) = &send.pending
                        {
                            let size = match old.first() {
                                Some(&SOH) => Some(128),
                                Some(&STX) => Some(MAX_BLOCK),
                                _ => None,
                            };
                            if let Some(size) = size
                                && old.len() >= 3 + size
                            {
                                let payload = old[3..3 + size].to_vec();
                                let block = old[1];
                                send.crc_mode = false;
                                send.block1_naks = 0;
                                let frame = encode_block(block, &payload, size, false);
                                send.pending = Some(frame.clone());
                                resend = Some(frame);
                                downgraded_crc = true;
                            }
                        }
                    }
                    if resend.is_none() {
                        resend = send.pending.clone();
                    }
                    None
                }
                SendPhase::WaitEotAck => {
                    resend = send.pending.clone();
                    None
                }
                _ => None,
            },
            _ => None,
        };
        if downgraded_crc {
            self.upload_crc = Some(false);
        }
        if let Some(frame) = resend {
            self.write_protocol(&frame);
            self.retry_deadline = Some(now + RETRY_INTERVAL);
        }
        if fallback.is_some() {
            // The remote receiver rejected our YMODEM metadata block twice: it is
            // an XMODEM receiver. Send the first file as raw XMODEM blocks.
            self.protocol = ModemKind::Xmodem;
            let remaining = match &mut self.state {
                State::Sending(send) => {
                    let skipped: Vec<UploadEntry> = send.queue.drain(..).collect();
                    for entry in skipped {
                        self.skipped += 1;
                        self.skipped_details
                            .push((entry.name, t("XMODEM sends only one file").into()));
                    }
                    if let Some(file) = &mut send.current {
                        file.offset = 0;
                    }
                    send.xmodem = true;
                    send.crc_mode = self.upload_crc.unwrap_or(false);
                    send.block = 1;
                    send.block1_naks = 0;
                    send.pending = None;
                    send.xmodem_empty_sent = false;
                    send.phase = SendPhase::NeedData;
                    true
                }
                _ => false,
            };
            if remaining {
                self.total_files = Some(1);
                self.file_index = self.file_index.max(1);
                self.retry_deadline = None;
                self.request_block(now);
            }
        }
    }

    fn handle_send_c(&mut self, now: Instant) {
        let xmodem = self.protocol == ModemKind::Xmodem;
        let action = match &mut self.state {
            State::Sending(send) => match &send.phase {
                SendPhase::WaitHeaderAck => None,
                SendPhase::WaitHeaderC => {
                    send.phase = SendPhase::NeedData;
                    Some(0u8)
                }
                SendPhase::WaitDataAck if xmodem && !send.crc_mode => Some(3u8),
                SendPhase::WaitNextC if self.protocol == ModemKind::Ymodem => Some(1u8),
                SendPhase::WaitEotAck if self.protocol == ModemKind::Ymodem => Some(2u8),
                SendPhase::WaitReceiver => Some(5u8),
                _ => None,
            },
            _ => None,
        };
        match action {
            Some(0) => {
                self.retry_deadline = Some(now + RETRY_INTERVAL);
                self.touch(now);
                self.request_block(now);
            }
            Some(1) => {
                self.touch(now);
                self.start_next_upload(now);
            }
            Some(2) => {
                self.complete_current(now);
                self.touch(now);
                self.start_next_upload(now);
            }
            Some(3) => {
                // An XMODEM-CRC receiver answered our checksum block with C:
                // rebuild the same block with CRC-16 under the current checksum mode
                // hint, then resend it.
                let frame = match &mut self.state {
                    State::Sending(send) => {
                        let Some(old) = &send.pending else {
                            return;
                        };
                        let size = match old.first() {
                            Some(&SOH) => 128,
                            Some(&STX) => MAX_BLOCK,
                            _ => return,
                        };
                        if old.len() < 3 + size {
                            return;
                        }
                        let payload = old[3..3 + size].to_vec();
                        let block = old[1];
                        send.crc_mode = true;
                        let frame = encode_block(block, &payload, size, true);
                        send.pending = Some(frame.clone());
                        frame
                    }
                    _ => return,
                };
                self.upload_crc = Some(true);
                self.write_protocol(&frame);
                self.retry_deadline = Some(now + RETRY_INTERVAL);
                self.touch(now);
            }
            Some(5) => {
                self.upload_crc = Some(true);
                self.manual_upload_wait = false;
                self.retry_deadline = None;
                self.begin_upload_after_receiver(now);
            }
            _ => {}
        }
    }

    fn begin_upload_after_receiver(&mut self, now: Instant) {
        if self.protocol == ModemKind::Ymodem {
            self.touch(now);
            self.send_header_block(now);
            return;
        }
        let crc_mode = self.upload_crc.unwrap_or(false);
        if let State::Sending(send) = &mut self.state {
            send.crc_mode = crc_mode;
            send.phase = SendPhase::NeedData;
        }
        self.touch(now);
        self.request_block(now);
    }

    fn after_data_ack(&mut self, now: Instant) {
        let done = match &self.state {
            State::Sending(send) => send
                .current
                .as_ref()
                .is_some_and(|file| file.offset >= file.size),
            _ => false,
        };
        if done {
            self.send_eot(now);
        } else {
            self.request_block(now);
        }
    }

    fn complete_current(&mut self, now: Instant) {
        let Some((path, size)) = (match &mut self.state {
            State::Sending(send) => send.current.as_ref().map(|f| (f.path.clone(), f.size)),
            _ => None,
        }) else {
            return;
        };
        self.completed += 1;
        self.total_bytes += size;
        self.paths.push(path);
        self.progress_dirty = true;
        self.touch(now);
    }

    fn retry_deadline_after(&mut self, now: Instant) {
        self.retry_deadline = Some(now + RETRY_INTERVAL);
    }

    fn abort(&mut self, reason: AbortReason, now: Instant) {
        if matches!(self.state, State::Done) {
            return;
        }
        self.cancelled.store(true, Ordering::SeqCst);
        self.manual_download_wait = false;
        self.checksum_fallback = None;
        let confirming = matches!(self.state, State::AwaitingConfirm);
        if confirming {
            self.restore_input = true;
        }
        let drain_output = !confirming && self.remote_engaged;
        self.request_io_cleanup();
        if !confirming && self.remote_engaged && !matches!(reason, AbortReason::Disconnected) {
            self.write_protocol(&[CAN; 5]);
        }
        let disconnected = matches!(reason, AbortReason::Disconnected);
        self.events.retain(|e| {
            !matches!(
                e,
                Event::PickDownloadDir { .. }
                    | Event::PickDownloadFile { .. }
                    | Event::PickUploadFiles { .. }
                    | Event::ConfirmXymodem { .. }
            )
        });
        self.events.push(Event::Aborted {
            direction: self.direction,
            reason,
        });
        self.retry_deadline = None;
        self.state = match disconnected {
            true => State::Done,
            false => State::Cancelling {
                until: now + CANCEL_DRAIN,
                drain_output,
            },
        };
    }

    fn finish(&mut self, now: Instant) {
        if matches!(self.state, State::Done) {
            return;
        }
        self.manual_download_wait = false;
        self.checksum_fallback = None;
        self.request_io_cleanup();
        let duration = self
            .started
            .map_or(Duration::ZERO, |start| now.saturating_duration_since(start));
        self.finished_normally = true;
        self.events.push(Event::Finished(TransferSummary {
            protocol: self.protocol,
            direction: self.direction,
            completed: self.completed,
            skipped: self.skipped,
            total_bytes: self.total_bytes,
            duration,
            paths: std::mem::take(&mut self.paths),
            skipped_details: std::mem::take(&mut self.skipped_details),
        }));
        self.retry_deadline = None;
        self.state = State::Done;
    }

    fn request_io_cleanup(&mut self) {
        match &mut self.state {
            State::CheckingDir { .. } | State::Receiving(_) | State::Committing => {
                self.io_requests.retain(|r| {
                    !matches!(
                        r,
                        IoRequest::CheckDir { .. }
                            | IoRequest::CreatePart { .. }
                            | IoRequest::WritePart { .. }
                            | IoRequest::TrimPart { .. }
                            | IoRequest::CommitPart { .. }
                            | IoRequest::CommitTarget { .. }
                    )
                });
                self.io_requests.push(IoRequest::AbortDownload);
                if let State::Receiving(recv) = &mut self.state {
                    recv.file = None;
                    recv.pending_write = None;
                }
            }
            State::PreparingUpload | State::Sending(_) => {
                self.io_requests.retain(|r| {
                    !matches!(
                        r,
                        IoRequest::PrepareUploads { .. }
                            | IoRequest::OpenUpload { .. }
                            | IoRequest::ReadUpload { .. }
                    )
                });
                self.io_requests.push(IoRequest::CloseUpload);
                if let State::Sending(send) = &mut self.state {
                    send.current = None;
                    send.queue.clear();
                }
            }
            _ => {}
        }
    }

    fn start_next_upload(&mut self, now: Instant) {
        let next = match &mut self.state {
            State::Sending(send) => send.queue.pop_front(),
            _ => return,
        };
        let Some(entry) = next else {
            self.send_end_header(now);
            return;
        };
        if let State::Sending(send) = &mut self.state {
            send.current = Some(SendFile {
                path: entry.path.clone(),
                name: entry.name.clone(),
                size: entry.size,
                mtime: entry.mtime,
                mode: entry.mode,
                offset: 0,
            });
            send.block = 1;
            send.pending = None;
            send.pending_actual = 0;
            send.header_naks = 0;
            send.block1_naks = 0;
            send.xmodem_empty_sent = false;
            send.phase = SendPhase::OpeningFile;
        }
        self.file_index += 1;
        self.file_name = entry.name.clone();
        self.transferred = 0;
        self.file_total = Some(entry.size);
        self.progress_dirty = true;
        self.retry_deadline = None;
        self.io_requests
            .push(IoRequest::OpenUpload { path: entry.path });
    }

    fn send_header_block(&mut self, now: Instant) {
        let payload = match &self.state {
            State::Sending(send) => match &send.current {
                Some(current) => {
                    let entry = UploadEntry {
                        path: current.path.clone(),
                        name: current.name.clone(),
                        size: current.size,
                        mtime: current.mtime,
                        mode: current.mode,
                    };
                    header_payload(&entry)
                }
                None => return,
            },
            _ => return,
        };
        if payload.len() > MAX_BLOCK {
            self.abort(
                AbortReason::ProtocolError(t("The file name is too long for YMODEM").into()),
                now,
            );
            return;
        }
        let size = if payload.len() <= 128 { 128 } else { MAX_BLOCK };
        let frame = match &mut self.state {
            State::Sending(send) => {
                let frame = encode_block_padded(0, &payload, size, send.crc_mode, 0);
                send.pending = Some(frame.clone());
                send.pending_actual = 0;
                send.phase = SendPhase::WaitHeaderAck;
                frame
            }
            _ => return,
        };
        self.write_protocol(&frame);
        self.retry_deadline_after(now);
    }

    fn request_block(&mut self, now: Instant) {
        let next = match &mut self.state {
            State::Sending(send) => {
                let Some(current) = &send.current else {
                    return;
                };
                let remaining = current.size.saturating_sub(current.offset);
                if send.xmodem {
                    if remaining == 0 {
                        if !send.xmodem_empty_sent {
                            // XMODEM still needs one padded block for an empty file.
                            Some((current.offset, 0usize, 128usize, send.block, true))
                        } else {
                            None
                        }
                    } else {
                        let want = usize::try_from(remaining.min(128)).unwrap_or(128);
                        Some((current.offset, want, 128, send.block, false))
                    }
                } else {
                    if remaining == 0 {
                        None
                    } else {
                        let size = if remaining > 128 { MAX_BLOCK } else { 128 };
                        let want = usize::try_from(remaining.min(size as u64)).unwrap_or(size);
                        Some((current.offset, want, size, send.block, false))
                    }
                }
            }
            _ => None,
        };
        let Some((offset, want, encoded_size, block, empty_xmodem)) = next else {
            self.send_eot(now);
            return;
        };
        if empty_xmodem {
            if let State::Sending(send) = &mut self.state {
                send.xmodem_empty_sent = true;
            }
            self.emit_send_block(Vec::new(), block, 128, 0, now);
            return;
        }
        if let State::Sending(send) = &mut self.state {
            send.phase = SendPhase::ReadingData {
                block,
                encoded_size,
                want,
                offset,
            };
        }
        self.io_requests
            .push(IoRequest::ReadUpload { offset, len: want });
    }

    fn emit_send_block(
        &mut self,
        data: Vec<u8>,
        block: u8,
        encoded_size: usize,
        actual: usize,
        now: Instant,
    ) {
        let frame = match &mut self.state {
            State::Sending(send) => {
                let frame = encode_block(block, &data, encoded_size, send.crc_mode);
                send.pending = Some(frame.clone());
                send.pending_actual = actual;
                send.phase = SendPhase::WaitDataAck;
                frame
            }
            _ => return,
        };
        self.write_protocol(&frame);
        self.retry_deadline_after(now);
        self.progress_dirty = true;
    }

    fn send_eot(&mut self, now: Instant) {
        if let State::Sending(send) = &mut self.state {
            send.pending = Some(vec![EOT]);
            send.pending_actual = 0;
            send.phase = SendPhase::WaitEotAck;
        }
        self.write_protocol(&[EOT]);
        self.retry_deadline_after(now);
    }

    fn send_end_header(&mut self, now: Instant) {
        let frame = match &self.state {
            State::Sending(send) => {
                let zeros = [0u8; 128];
                encode_block_padded(0, &zeros, 128, send.crc_mode, 0)
            }
            _ => return,
        };
        self.write_protocol(&frame);
        // lrzsz rb often exits right after receiving the empty end block without
        // sending a final ACK, so the batch is complete once the block is sent.
        self.finish(now);
    }

    pub fn handle_io_response(&mut self, resp: IoResponse, now: Instant) {
        if matches!(self.state, State::Done | State::Cancelling { .. }) {
            return;
        }
        match resp {
            IoResponse::DirChecked { dir, ok } => {
                let target = match &self.state {
                    State::CheckingDir { target } => target.clone(),
                    _ => return,
                };
                if !ok {
                    self.abort(
                        AbortReason::DialogFailed(t("The chosen folder does not exist").into()),
                        now,
                    );
                    return;
                }
                self.touch(now);
                if self.direction == Direction::Download {
                    if self.protocol == ModemKind::Xmodem {
                        let Some(target) = target else {
                            self.abort(
                                AbortReason::DialogFailed(
                                    t("The chosen file name is not valid").into(),
                                ),
                                now,
                            );
                            return;
                        };
                        let Some(file_name) = target.file_name() else {
                            self.abort(
                                AbortReason::DialogFailed(
                                    t("The chosen file name is not valid").into(),
                                ),
                                now,
                            );
                            return;
                        };
                        let name = file_name.to_string_lossy().into_owned();
                        if name.is_empty() || name == "." || name == ".." {
                            self.abort(
                                AbortReason::DialogFailed(
                                    t("The chosen file name is not valid").into(),
                                ),
                                now,
                            );
                            return;
                        }
                        let part_name = name::sanitize(&name).unwrap_or_else(|| "download".into());
                        let part = name::part_path(&dir, &part_name);
                        self.state = State::Receiving(Recv {
                            dir,
                            file: Some(RecvFile {
                                name: name.clone(),
                                part: part.clone(),
                                target: Some(target),
                                expected_size: None,
                                received: 0,
                                last_padding: 0,
                            }),
                            phase: RecvPhase::WaitingPartCreated { metadata: false },
                            waiting_metadata: false,
                            expected_block: 1,
                            last_block: None,
                            pending_write: None,
                            cancels: 0,
                        });
                        self.file_name = name;
                        self.file_index = 1;
                        self.total_files = Some(1);
                        self.transferred = 0;
                        self.file_total = None;
                        self.progress_dirty = true;
                        self.io_requests.push(IoRequest::CreatePart { part });
                    } else {
                        self.state = State::Receiving(Recv {
                            dir,
                            file: None,
                            phase: RecvPhase::Open,
                            waiting_metadata: true,
                            expected_block: 0,
                            last_block: None,
                            pending_write: None,
                            cancels: 0,
                        });
                        self.file_name.clear();
                        self.file_index = 0;
                        self.total_files = None;
                        self.transferred = 0;
                        self.file_total = None;
                        self.progress_dirty = true;
                        self.process_receive(now);
                        let waiting = matches!(
                            &self.state,
                            State::Receiving(recv)
                                if matches!(recv.phase, RecvPhase::Open) && recv.waiting_metadata
                        );
                        if waiting {
                            if self.input.is_empty() {
                                let byte = self.recv_start_byte();
                                self.write_protocol(&[byte]);
                            }
                            self.retry_deadline = Some(now + RETRY_INTERVAL);
                        }
                    }
                }
            }
            IoResponse::PartCreated(res) => {
                let metadata = match &self.state {
                    State::Receiving(recv) => match recv.phase {
                        RecvPhase::WaitingPartCreated { metadata } => Some(metadata),
                        _ => None,
                    },
                    _ => None,
                };
                let Some(metadata) = metadata else {
                    return;
                };
                match res {
                    Ok(()) => {
                        if let State::Receiving(recv) = &mut self.state {
                            recv.phase = RecvPhase::Open;
                            if metadata {
                                recv.waiting_metadata = false;
                                recv.expected_block = 1;
                                recv.last_block = None;
                            }
                        }
                        if metadata {
                            // Retransmitted metadata headers may have been buffered
                            // while waiting for the part file. One ACK+C is enough.
                            drop_leading_frames(&mut self.input, self.recv_crc, 0);
                            let byte = self.recv_start_byte();
                            self.write_protocol(&[ACK, byte]);
                            self.retry_deadline = Some(now + RETRY_INTERVAL);
                            self.touch(now);
                            self.process_receive(now);
                        } else {
                            let expected = match &self.state {
                                State::Receiving(recv) => recv.expected_block,
                                _ => 1,
                            };
                            drop_duplicate_frames_after_first(
                                &mut self.input,
                                self.recv_crc,
                                expected,
                            );
                            self.process_receive(now);
                            if !matches!(self.state, State::Receiving(_)) {
                                return;
                            }
                            let open = matches!(
                                &self.state,
                                State::Receiving(recv)
                                    if matches!(recv.phase, RecvPhase::Open)
                                        && recv.pending_write.is_none()
                            );
                            let started = matches!(
                                &self.state,
                                State::Receiving(recv)
                                    if recv.pending_write.is_some() || recv.last_block.is_some()
                            );
                            if open {
                                if self.input.is_empty() && !started {
                                    let byte = self.recv_start_byte();
                                    self.write_protocol(&[byte]);
                                }
                                if self.protocol == ModemKind::Xmodem
                                    && self.recv_crc
                                    && !started
                                    && self.checksum_fallback.is_none()
                                {
                                    self.checksum_fallback = Some(now + CHECKSUM_FALLBACK_DELAY);
                                }
                                self.retry_deadline = Some(now + RETRY_INTERVAL);
                            }
                        }
                    }
                    Err(why) => self.abort(AbortReason::ProtocolError(why), now),
                }
            }
            IoResponse::PartWritten(res) => {
                let pending = match &mut self.state {
                    State::Receiving(recv) => recv.pending_write.take(),
                    _ => None,
                };
                let Some(pending) = pending else {
                    return;
                };
                match res {
                    Ok(n) => {
                        if n != pending.len {
                            self.abort(
                                AbortReason::ProtocolError(
                                    t("Could not write the downloaded file").into(),
                                ),
                                now,
                            );
                            return;
                        }
                        if let State::Receiving(recv) = &mut self.state {
                            if let Some(file) = &mut recv.file {
                                file.received += n as u64;
                                self.transferred = file.received;
                            }
                            recv.last_block = Some(pending.block);
                            recv.expected_block = pending.block.wrapping_add(1);
                        }
                        self.progress_dirty = true;
                        self.touch(now);
                        self.write_protocol(&[ACK]);
                        self.process_receive(now);
                        let waiting = matches!(
                            &self.state,
                            State::Receiving(recv)
                                if matches!(recv.phase, RecvPhase::Open)
                                    && recv.pending_write.is_none()
                        );
                        if waiting {
                            self.retry_deadline = Some(now + RETRY_INTERVAL);
                        } else if matches!(self.state, State::Receiving(_)) {
                            self.retry_deadline = None;
                        }
                    }
                    Err(why) => self.abort(AbortReason::ProtocolError(why), now),
                }
            }
            IoResponse::PartTrimmed(res) => {
                if !matches!(self.state, State::Committing) {
                    return;
                }
                match res {
                    Ok(()) => {
                        if let Some(req) = self.pending_commit.as_ref().map(PendingCommit::request)
                        {
                            self.io_requests.push(req);
                        }
                    }
                    Err(why) => self.abort(AbortReason::ProtocolError(why), now),
                }
            }
            IoResponse::PartCommitted(res) => {
                if !matches!(self.state, State::Committing) {
                    return;
                }
                let Some(commit) = self.pending_commit.take() else {
                    return;
                };
                match res {
                    Ok(target) => {
                        self.completed += 1;
                        self.total_bytes += commit.actual_len;
                        self.paths.push(target);
                        self.progress_dirty = true;
                        self.write_protocol(&[ACK]);
                        if commit.xmodem {
                            self.finish(now);
                        } else {
                            let dir = match commit.dest {
                                CommitDest::Dir { dir, .. }
                                    if matches!(self.state, State::Committing) =>
                                {
                                    Some(dir)
                                }
                                _ => None,
                            };
                            if let Some(dir) = dir {
                                self.state = State::Receiving(Recv {
                                    dir,
                                    file: None,
                                    phase: RecvPhase::Open,
                                    waiting_metadata: true,
                                    expected_block: 0,
                                    last_block: None,
                                    pending_write: None,
                                    cancels: 0,
                                });
                                self.file_name.clear();
                                self.file_total = None;
                                self.transferred = 0;
                                self.progress_dirty = true;
                                self.touch(now);
                                self.process_receive(now);
                                let waiting = matches!(
                                    &self.state,
                                    State::Receiving(recv)
                                        if matches!(recv.phase, RecvPhase::Open)
                                            && recv.waiting_metadata
                                );
                                if waiting {
                                    if self.input.is_empty() {
                                        let byte = self.recv_start_byte();
                                        self.write_protocol(&[byte]);
                                    }
                                    self.retry_deadline = Some(now + RETRY_INTERVAL);
                                }
                            }
                        }
                    }
                    Err(why) => self.abort(AbortReason::ProtocolError(why), now),
                }
            }
            IoResponse::UploadsPrepared {
                mut files,
                skipped,
                too_large,
            } => {
                if !matches!(self.state, State::PreparingUpload) {
                    return;
                }
                self.skipped += skipped.len();
                self.skipped_details.extend(skipped);
                if too_large {
                    self.abort(
                        AbortReason::ProtocolError(
                            t("XMODEM/YMODEM cannot send files of 4 GiB or more; use the SFTP file manager")
                                .into(),
                        ),
                        now,
                    );
                    return;
                }
                if files.is_empty() {
                    self.abort(
                        AbortReason::ProtocolError(t("No selected file could be read").into()),
                        now,
                    );
                    return;
                }
                if self.protocol == ModemKind::Xmodem && files.len() > 1 {
                    let extras: Vec<UploadEntry> = files.split_off(1);
                    for entry in extras {
                        self.skipped += 1;
                        self.skipped_details
                            .push((entry.name, t("XMODEM sends only one file").into()));
                    }
                }
                self.touch(now);
                self.total_files = Some(files.len());
                let crc_mode = match self.protocol {
                    ModemKind::Ymodem => true,
                    _ => self.upload_crc.unwrap_or(false),
                };
                self.state = State::Sending(Box::new(Send {
                    queue: VecDeque::from(files),
                    current: None,
                    xmodem: self.protocol == ModemKind::Xmodem,
                    crc_mode,
                    block: 1,
                    phase: SendPhase::OpeningFile,
                    pending: None,
                    pending_actual: 0,
                    header_naks: 0,
                    block1_naks: 0,
                    xmodem_empty_sent: false,
                }));
                self.file_index = 0;
                self.start_next_upload(now);
            }
            IoResponse::UploadOpened(res) => match res {
                Ok(()) => {
                    if self.manual_upload_wait && self.upload_crc.is_none() {
                        if let State::Sending(send) = &mut self.state {
                            send.phase = SendPhase::WaitReceiver;
                        }
                        self.retry_deadline = None;
                        self.touch(now);
                        return;
                    }
                    self.manual_upload_wait = false;
                    let crc_mode = self.upload_crc.unwrap_or(false);
                    if let State::Sending(send) = &mut self.state
                        && send.xmodem
                    {
                        send.crc_mode = crc_mode;
                    }
                    let header = matches!(&self.state, State::Sending(send) if matches!(send.phase, SendPhase::OpeningFile) && self.protocol == ModemKind::Ymodem);
                    if header {
                        self.send_header_block(now);
                    } else if matches!(&self.state, State::Sending(send) if matches!(send.phase, SendPhase::OpeningFile))
                    {
                        if let State::Sending(send) = &mut self.state {
                            send.phase = SendPhase::NeedData;
                        }
                        self.request_block(now);
                    }
                }
                Err(why) => self.abort(AbortReason::ProtocolError(why), now),
            },
            IoResponse::UploadRead { offset, result } => {
                let check = match &self.state {
                    State::Sending(send) => match send.phase {
                        SendPhase::ReadingData {
                            block,
                            encoded_size,
                            want,
                            offset: expected,
                        } if expected == offset => Some((block, encoded_size, want)),
                        _ => None,
                    },
                    _ => None,
                };
                let Some((block, encoded_size, want)) = check else {
                    return;
                };
                match result {
                    Ok(data) => {
                        if data.len() != want {
                            self.abort(
                                AbortReason::ProtocolError(t("Could not read the file").into()),
                                now,
                            );
                            return;
                        }
                        self.emit_send_block(data, block, encoded_size, want, now);
                    }
                    Err(why) => self.abort(AbortReason::ProtocolError(why), now),
                }
            }
        }
    }
}

impl Drop for XymodemHost {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DiskIo;
    use std::time::Duration;

    fn drive(io: &mut DiskIo, host: &mut XymodemHost, now: Instant) {
        loop {
            host.pump(now, host.pump_budget());
            let reqs = host.take_io_requests();
            if reqs.is_empty() {
                break;
            }
            for req in reqs {
                if let Some(resp) = io.execute(req) {
                    host.handle_io_response(resp, now);
                }
            }
        }
    }

    fn output(host: &mut XymodemHost) -> Vec<u8> {
        host.take_output()
    }

    #[test]
    fn xmodem_downloads_one_file_and_trims_padding() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("x.bin");
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Xmodem,
            Direction::Download,
            1,
            Duration::from_secs(120),
            now,
        );
        host.set_receive_crc(false);
        assert!(matches!(
            host.take_events().as_slice(),
            [Event::ConfirmXymodem { .. }]
        ));
        assert!(host.confirm(1, true, now));
        assert!(host.choose_download_file(1, Some(target.clone()), now));
        drive(&mut io, &mut host, now);
        // The initial checksum-mode block was buffered before confirmation.
        let frame = encode_block(1, b"abc", 128, false);
        host.receive(&frame, now);
        drive(&mut io, &mut host, now);
        assert_eq!(output(&mut host).last(), Some(&ACK));
        host.receive(&[EOT], now);
        drive(&mut io, &mut host, now);
        assert!(host.is_done());
        assert_eq!(std::fs::read(&target).unwrap(), b"abc");
    }

    fn header_frame(name: &str, size_decimal: &str) -> Vec<u8> {
        let mut payload = name.as_bytes().to_vec();
        payload.push(0);
        payload.extend_from_slice(size_decimal.as_bytes());
        payload.push(0);
        encode_block(0, &payload, 128, true)
    }

    #[test]
    fn ymodem_downloads_batch_and_ends_on_empty_header() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Ymodem,
            Direction::Download,
            7,
            Duration::from_secs(120),
            now,
        );
        host.take_events();
        assert!(host.confirm(7, true, now));
        assert!(host.choose_download_dir(7, Some(dir.path().to_path_buf()), now));
        drive(&mut io, &mut host, now);
        assert!(output(&mut host).contains(&CRC_REQUEST));

        // First file, 3 bytes.
        host.receive(&header_frame("one.txt", "3"), now);
        drive(&mut io, &mut host, now);
        let out = output(&mut host);
        assert!(out.contains(&ACK));
        host.receive(&encode_block(1, b"abc", 128, true), now);
        drive(&mut io, &mut host, now);
        assert_eq!(output(&mut host), vec![ACK]);
        host.receive(&[EOT], now);
        drive(&mut io, &mut host, now);
        let out = output(&mut host);
        assert!(out.ends_with(&[ACK, CRC_REQUEST]), "{out:?}");
        assert_eq!(std::fs::read(dir.path().join("one.txt")).unwrap(), b"abc");

        // Second file, empty.
        host.receive(&header_frame("empty", "0"), now);
        drive(&mut io, &mut host, now);
        assert!(output(&mut host).contains(&ACK));
        host.receive(&[EOT], now);
        drive(&mut io, &mut host, now);
        assert_eq!(std::fs::read(dir.path().join("empty")).unwrap(), b"");
        assert!(host.stage() != Stage::Done);

        // Empty header ends the batch.
        host.receive(&encode_block(0, &[0u8; 128], 128, true), now);
        assert!(host.is_done());
        let events = host.take_events();
        let summary = events
            .iter()
            .find_map(|e| match e {
                Event::Finished(summary) => Some(summary),
                _ => None,
            })
            .expect("finished summary");
        assert_eq!(summary.protocol, ModemKind::Ymodem);
        assert_eq!(summary.completed, 2);
        assert_eq!(summary.total_bytes, 3);
    }

    #[test]
    fn ymodem_uploads_batch_and_falls_back_to_xmodem() {
        let now = Instant::now();
        let src = tempfile::tempdir().unwrap();
        let file = src.path().join("up.bin");
        std::fs::write(&file, b"hello").unwrap();
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Ymodem,
            Direction::Upload,
            9,
            Duration::from_secs(120),
            now,
        );
        host.take_events();
        assert!(host.confirm(9, true, now));
        assert!(host.choose_upload_files(9, Some(vec![file.clone()]), now));
        drive(&mut io, &mut host, now);
        let header = output(&mut host);
        assert!(matches!(
            parse_frame(&header, true),
            FrameStatus::Valid { block: 0, .. }
        ));
        host.receive(&[ACK], now);
        host.receive(&[CRC_REQUEST], now);
        drive(&mut io, &mut host, now);
        let data = output(&mut host);
        assert!(matches!(
            parse_frame(&data, true),
            FrameStatus::Valid {
                block: 1,
                crc: true,
                ..
            }
        ));
        host.receive(&[ACK], now);
        let eot = output(&mut host);
        assert_eq!(eot, vec![EOT]);
        host.receive(&[ACK], now);
        host.receive(&[CRC_REQUEST], now);
        let end = output(&mut host);
        assert!(matches!(
            parse_frame(&end, true),
            FrameStatus::Valid { block: 0, .. }
        ));
        host.receive(&[ACK], now);
        assert!(host.is_done());

        // Same file to an XMODEM receiver: two NAKs on the YMODEM header switch mode.
        let mut host = XymodemHost::start(
            ModemKind::Ymodem,
            Direction::Upload,
            10,
            Duration::from_secs(120),
            now,
        );
        host.take_events();
        assert!(host.confirm(10, true, now));
        assert!(host.choose_upload_files(10, Some(vec![file]), now));
        drive(&mut io, &mut host, now);
        let _ = output(&mut host);
        host.receive(&[NAK], now);
        let resend = output(&mut host);
        assert!(matches!(
            parse_frame(&resend, true),
            FrameStatus::Valid { block: 0, .. }
        ));
        host.receive(&[NAK], now);
        drive(&mut io, &mut host, now);
        let data = output(&mut host);
        assert!(
            matches!(
                parse_frame(&data, false),
                FrameStatus::Valid {
                    block: 1,
                    crc: false,
                    ..
                }
            ),
            "{data:?}"
        );
        host.receive(&[ACK], now);
        assert_eq!(output(&mut host), vec![EOT]);
        // A stray C after EOT must not start a YMODEM end header on XMODEM.
        host.receive(&[CRC_REQUEST], now);
        assert!(output(&mut host).is_empty());
        assert!(!host.is_done());
        host.receive(&[ACK], now);
        assert!(host.is_done());
    }

    #[test]
    fn long_ymodem_header_uses_a_zero_padded_1k_block() {
        let now = Instant::now();
        let src = tempfile::tempdir().unwrap();
        let name = "a".repeat(130);
        let file = src.path().join(&name);
        std::fs::write(&file, b"hello").unwrap();
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Ymodem,
            Direction::Upload,
            11,
            Duration::from_secs(120),
            now,
        );
        host.take_events();
        assert!(host.confirm(11, true, now));
        assert!(host.choose_upload_files(11, Some(vec![file]), now));
        drive(&mut io, &mut host, now);
        let header = output(&mut host);
        assert_eq!(header.first(), Some(&STX), "{header:?}");
        assert!(matches!(
            parse_frame(&header, true),
            FrameStatus::Valid {
                block: 0,
                consumed: 1029,
                crc: true,
                ..
            }
        ));
        assert!(
            header[3 + 200..3 + MAX_BLOCK].iter().all(|&b| b == 0),
            "YMODEM header padding must be NUL, not SUB"
        );
    }

    #[test]
    fn xmodem_download_keeps_can_bytes_and_aborts_on_cancel() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let mut io = DiskIo::new();
        let target = dir.path().join("can.bin");
        let mut host = XymodemHost::start(
            ModemKind::Xmodem,
            Direction::Download,
            11,
            Duration::from_secs(120),
            now,
        );
        host.take_events();
        assert!(host.confirm(11, true, now));
        assert!(host.choose_download_file(11, Some(target.clone()), now));
        drive(&mut io, &mut host, now);
        let _ = output(&mut host);
        let payload = vec![CAN, CAN, b'X', b'Y'];
        let frame = encode_block(1, &payload, 128, true);
        host.receive(&frame, now);
        drive(&mut io, &mut host, now);
        assert_eq!(output(&mut host).last(), Some(&ACK));
        host.receive(&[EOT], now);
        drive(&mut io, &mut host, now);
        assert!(host.is_done());
        assert_eq!(std::fs::read(&target).unwrap(), payload);

        let mut host = XymodemHost::start(
            ModemKind::Xmodem,
            Direction::Download,
            12,
            Duration::from_secs(120),
            now,
        );
        host.take_events();
        assert!(host.confirm(12, true, now));
        assert!(host.choose_download_file(12, Some(dir.path().join("cancel.bin")), now));
        drive(&mut io, &mut host, now);
        let _ = output(&mut host);
        let _ = host.take_events();
        host.receive(&[CAN], now);
        assert!(host.take_events().is_empty());
        host.receive(&[CAN], now);
        let events = host.take_events();
        assert!(
            matches!(
                events.as_slice(),
                [Event::Aborted {
                    reason: AbortReason::RemoteCancelled,
                    ..
                }]
            ),
            "{events:?}"
        );
        assert!(host.take_output().contains(&CAN));
    }

    #[test]
    fn xmodem_upload_uses_checksum_and_skips_extra_files() {
        let now = Instant::now();
        let src = tempfile::tempdir().unwrap();
        let one = src.path().join("one.bin");
        let two = src.path().join("two.bin");
        std::fs::write(&one, b"hello").unwrap();
        std::fs::write(&two, b"world").unwrap();
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Xmodem,
            Direction::Upload,
            13,
            Duration::from_secs(120),
            now,
        );
        host.take_events();
        assert!(host.confirm(13, true, now));
        assert!(host.choose_upload_files(13, Some(vec![one.clone(), two]), now));
        drive(&mut io, &mut host, now);
        let out = output(&mut host);
        assert!(
            matches!(
                parse_frame(&out, false),
                FrameStatus::Valid {
                    block: 1,
                    crc: false,
                    ..
                }
            ),
            "{out:?}"
        );
        host.receive(&[ACK], now);
        assert_eq!(output(&mut host), vec![EOT]);
        host.receive(&[ACK], now);
        assert!(host.is_done());
        let summary = host
            .take_events()
            .into_iter()
            .find_map(|e| match e {
                Event::Finished(summary) => Some(summary),
                _ => None,
            })
            .expect("finished summary");
        assert_eq!(summary.protocol, ModemKind::Xmodem);
        assert_eq!(summary.completed, 1);
        assert_eq!(summary.skipped, 1);
        assert_eq!(summary.total_bytes, 5);
        assert_eq!(summary.paths, vec![one]);
    }

    #[test]
    fn rejecting_candidate_does_not_send_cancel_and_restores_input() {
        let now = Instant::now();
        let mut host = XymodemHost::start(
            ModemKind::Ymodem,
            Direction::Download,
            14,
            Duration::from_secs(120),
            now,
        );
        assert!(matches!(
            host.take_events().as_slice(),
            [Event::ConfirmXymodem {
                protocol: ModemKind::Ymodem,
                ..
            }]
        ));
        let buffered = b"ordinary output";
        host.receive(buffered, now);
        assert!(host.take_output().is_empty());
        assert!(host.confirm(14, false, now));
        assert!(host.is_done());
        assert!(host.take_output().is_empty());
        assert_eq!(host.take_pending_input(), buffered);
        assert!(host.take_events().is_empty());
    }

    #[test]
    fn retries_nak_for_a_lost_data_block() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let mut io = DiskIo::new();
        let target = dir.path().join("retry.bin");
        let mut host = XymodemHost::start(
            ModemKind::Xmodem,
            Direction::Download,
            15,
            Duration::from_secs(120),
            now,
        );
        host.take_events();
        assert!(host.confirm(15, true, now));
        assert!(host.choose_download_file(15, Some(target), now));
        drive(&mut io, &mut host, now);
        assert!(output(&mut host).contains(&CRC_REQUEST));
        host.receive(&encode_block(1, b"abc", 128, true), now);
        drive(&mut io, &mut host, now);
        assert_eq!(output(&mut host).last(), Some(&ACK));
        let later = now + RETRY_INTERVAL + Duration::from_millis(1);
        host.tick(later);
        let out = output(&mut host);
        assert!(out.contains(&NAK), "{out:?}");
        assert!(!out.contains(&CRC_REQUEST));
    }

    #[test]
    fn ymodem_repeated_eot_does_not_end_a_batch() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Ymodem,
            Direction::Download,
            20,
            Duration::from_secs(120),
            now,
        );
        host.take_events();
        assert!(host.confirm(20, true, now));
        assert!(host.choose_download_dir(20, Some(dir.path().to_path_buf()), now));
        drive(&mut io, &mut host, now);
        let _ = output(&mut host);

        host.receive(&header_frame("one.txt", "3"), now);
        drive(&mut io, &mut host, now);
        let _ = output(&mut host);
        host.receive(&encode_block(1, b"abc", 128, true), now);
        drive(&mut io, &mut host, now);
        let _ = output(&mut host);

        // First EOT starts commit; a duplicate EOT arrives before commit completes.
        host.receive(&[EOT], now);
        host.receive(&[EOT], now);
        drive(&mut io, &mut host, now);
        assert!(
            !host.is_done(),
            "duplicate EOT must not end the YMODEM batch"
        );
        let out = output(&mut host);
        assert!(out.contains(&ACK) && out.contains(&CRC_REQUEST), "{out:?}");

        // The next file still arrives after the duplicate EOT.
        host.receive(&header_frame("two.txt", "3"), now);
        drive(&mut io, &mut host, now);
        let _ = output(&mut host);
        host.receive(&encode_block(1, b"xyz", 128, true), now);
        drive(&mut io, &mut host, now);
        let _ = output(&mut host);
        host.receive(&[EOT], now);
        drive(&mut io, &mut host, now);
        let _ = output(&mut host);
        host.receive(&encode_block(0, &[0u8; 128], 128, true), now);
        drive(&mut io, &mut host, now);
        assert!(host.is_done());
        assert_eq!(std::fs::read(dir.path().join("one.txt")).unwrap(), b"abc");
        assert_eq!(std::fs::read(dir.path().join("two.txt")).unwrap(), b"xyz");
    }

    #[test]
    fn upload_cancels_across_input_chunks() {
        let now = Instant::now();
        let mut host = XymodemHost::start(
            ModemKind::Ymodem,
            Direction::Upload,
            21,
            Duration::from_secs(120),
            now,
        );
        host.take_events();
        assert!(host.confirm(21, true, now));
        let _ = host.take_events();
        host.receive(&[CAN], now);
        assert!(!host.is_done());
        host.receive(&[CAN], now);
        let events = host.take_events();
        assert!(
            matches!(
                events.as_slice(),
                [Event::Aborted {
                    reason: AbortReason::RemoteCancelled,
                    ..
                }]
            ),
            "{events:?}"
        );
        assert!(host.take_output().contains(&CAN));
    }

    #[test]
    fn upload_candidate_rejection_restores_buffered_output() {
        let now = Instant::now();
        let mut host = XymodemHost::start(
            ModemKind::Ymodem,
            Direction::Upload,
            30,
            Duration::from_secs(120),
            now,
        );
        host.take_events();
        let buffered = b"ordinary upload-candidate output";
        host.receive(buffered, now);
        assert!(host.take_output().is_empty());
        // Two CAN bytes while unconfirmed are output, not a remote cancellation.
        host.receive(&[CAN, CAN], now);
        assert!(host.take_events().is_empty());
        assert!(host.confirm(30, false, now));
        assert!(host.is_done());
        let mut expected = b"ordinary upload-candidate output".to_vec();
        expected.extend_from_slice(&[CAN, CAN]);
        assert_eq!(host.take_pending_input(), expected);
    }

    #[test]
    fn xmodem_upload_uses_crc_when_receiver_requests_it() {
        let now = Instant::now();
        let src = tempfile::tempdir().unwrap();
        let file = src.path().join("crc.bin");
        std::fs::write(&file, b"hello").unwrap();
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Xmodem,
            Direction::Upload,
            31,
            Duration::from_secs(120),
            now,
        );
        host.take_events();
        host.note_upload_handshake(CRC_REQUEST);
        host.receive(b"stale text", now);
        assert!(host.confirm(31, true, now));
        assert!(host.choose_upload_files(31, Some(vec![file]), now));
        drive(&mut io, &mut host, now);
        let out = output(&mut host);
        assert!(
            matches!(
                parse_frame(&out, true),
                FrameStatus::Valid {
                    block: 1,
                    crc: true,
                    ..
                }
            ),
            "{out:?}"
        );
    }

    #[test]
    fn xmodem_upload_switches_pending_block_to_crc_on_c() {
        let now = Instant::now();
        let src = tempfile::tempdir().unwrap();
        let file = src.path().join("switch.bin");
        std::fs::write(&file, b"hello").unwrap();
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Xmodem,
            Direction::Upload,
            32,
            Duration::from_secs(120),
            now,
        );
        host.take_events();
        assert!(host.confirm(32, true, now));
        assert!(host.choose_upload_files(32, Some(vec![file]), now));
        drive(&mut io, &mut host, now);
        let first = output(&mut host);
        assert!(matches!(
            parse_frame(&first, false),
            FrameStatus::Valid { crc: false, .. }
        ));
        host.receive(&[CRC_REQUEST], now);
        let second = output(&mut host);
        assert!(
            matches!(
                parse_frame(&second, true),
                FrameStatus::Valid {
                    block: 1,
                    crc: true,
                    ..
                }
            ),
            "{second:?}"
        );
        host.receive(&[ACK], now);
        assert_eq!(output(&mut host), vec![EOT]);
    }

    #[test]
    fn filename_uppercase_c_does_not_select_crc_mode() {
        let now = Instant::now();
        let src = tempfile::tempdir().unwrap();
        let file = src.path().join("up.bin");
        std::fs::write(&file, b"hello").unwrap();
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Xmodem,
            Direction::Upload,
            34,
            Duration::from_secs(120),
            now,
        );
        host.take_events();
        // A split rx prompt containing an uppercase C in the file name, before NAK arrives.
        host.receive(b" FILE-C.txt\r\n", now);
        assert!(host.confirm(34, true, now));
        assert!(host.choose_upload_files(34, Some(vec![file]), now));
        drive(&mut io, &mut host, now);
        let out = output(&mut host);
        assert!(
            matches!(
                parse_frame(&out, false),
                FrameStatus::Valid { crc: false, .. }
            ),
            "{out:?}"
        );
    }

    #[test]
    fn standalone_c_chunk_selects_crc_mode() {
        let now = Instant::now();
        let src = tempfile::tempdir().unwrap();
        let file = src.path().join("up.bin");
        std::fs::write(&file, b"hello").unwrap();
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Xmodem,
            Direction::Upload,
            35,
            Duration::from_secs(120),
            now,
        );
        host.take_events();
        host.receive(b"C", now);
        assert!(host.confirm(35, true, now));
        assert!(host.choose_upload_files(35, Some(vec![file]), now));
        drive(&mut io, &mut host, now);
        let out = output(&mut host);
        assert!(matches!(
            parse_frame(&out, true),
            FrameStatus::Valid { crc: true, .. }
        ));
    }

    #[test]
    fn xmodem_fallback_keeps_crc_handshake_mode() {
        let now = Instant::now();
        let src = tempfile::tempdir().unwrap();
        let file = src.path().join("crc-fallback.bin");
        std::fs::write(&file, b"hello").unwrap();
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Ymodem,
            Direction::Upload,
            36,
            Duration::from_secs(120),
            now,
        );
        host.take_events();
        host.note_upload_handshake(CRC_REQUEST);
        assert!(host.confirm(36, true, now));
        assert!(host.choose_upload_files(36, Some(vec![file]), now));
        drive(&mut io, &mut host, now);
        let header = output(&mut host);
        assert!(matches!(
            parse_frame(&header, true),
            FrameStatus::Valid {
                block: 0,
                crc: true,
                ..
            }
        ));
        host.receive(&[NAK], now);
        let _ = output(&mut host);
        host.receive(&[NAK], now);
        drive(&mut io, &mut host, now);
        let data = output(&mut host);
        assert!(
            matches!(
                parse_frame(&data, true),
                FrameStatus::Valid {
                    block: 1,
                    crc: true,
                    ..
                }
            ),
            "{data:?}"
        );
    }

    #[test]
    fn announce_download_sends_c_before_pick_and_does_not_duplicate() {
        let now = Instant::now();
        let mut host = XymodemHost::start(
            ModemKind::Ymodem,
            Direction::Download,
            37,
            Duration::from_secs(120),
            now,
        );
        host.take_events();
        assert!(host.confirm(37, true, now));
        assert!(host.announce_download(now));
        assert_eq!(output(&mut host), vec![CRC_REQUEST]);
        assert!(!host.announce_download(now));
        assert!(output(&mut host).is_empty());
        // A frame trigger already has input; it must not send an extra C.
        let mut host = XymodemHost::start(
            ModemKind::Ymodem,
            Direction::Download,
            38,
            Duration::from_secs(120),
            now,
        );
        host.take_events();
        host.receive(b"\x01frame", now);
        assert!(host.confirm(38, true, now));
        assert!(!host.announce_download(now));
    }

    #[test]
    fn announced_download_accepts_buffered_header_after_folder_pick() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Ymodem,
            Direction::Download,
            39,
            Duration::from_secs(120),
            now,
        );
        host.take_events();
        assert!(host.confirm(39, true, now));
        assert!(host.announce_download(now));
        let _ = output(&mut host);
        // The sender answers C with its header while the folder picker is open.
        let mut payload = b"early.txt\0".to_vec();
        payload.extend_from_slice(b"3 0 644\0");
        host.receive(&encode_block(0, &payload, 128, true), now);
        assert!(host.choose_download_dir(39, Some(dir.path().to_path_buf()), now));
        drive(&mut io, &mut host, now);
        let out = output(&mut host);
        assert!(out.contains(&ACK) && out.contains(&CRC_REQUEST), "{out:?}");
        host.receive(&encode_block(1, b"abc", 128, true), now);
        drive(&mut io, &mut host, now);
        let _ = output(&mut host);
        host.receive(&[EOT], now);
        drive(&mut io, &mut host, now);
        let _ = output(&mut host);
        host.receive(&encode_block(0, &[0u8; 128], 128, true), now);
        drive(&mut io, &mut host, now);
        assert!(host.is_done());
        assert_eq!(std::fs::read(dir.path().join("early.txt")).unwrap(), b"abc");
    }

    #[test]
    fn manual_upload_waits_for_receiver_and_passes_output_through() {
        let now = Instant::now();
        let src = tempfile::tempdir().unwrap();
        let file = src.path().join("up.bin");
        std::fs::write(&file, b"hello").unwrap();
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Ymodem,
            Direction::Upload,
            40,
            Duration::from_secs(120),
            now,
        );
        host.take_events();
        host.note_manual_upload();
        assert!(host.confirm(40, true, now));
        assert!(matches!(
            host.take_events().as_slice(),
            [Event::PickUploadFiles { .. }]
        ));
        assert!(host.accepts_terminal_input());
        assert!(host.choose_upload_files(40, Some(vec![file]), now));
        drive(&mut io, &mut host, now);
        assert!(
            output(&mut host).is_empty(),
            "no block before the receiver asks"
        );
        assert!(host.accepts_terminal_input());
        assert_eq!(host.receive(b"rb --ymodem\r\n", now), b"rb --ymodem\r\n");
        assert!(host.accepts_terminal_input());
        assert_eq!(
            host.receive(b"ready to receive\r\nC", now),
            b"ready to receive\r\n"
        );
        assert!(!host.accepts_terminal_input());
        let header = output(&mut host);
        assert!(
            matches!(
                parse_frame(&header, true),
                FrameStatus::Valid { block: 0, .. }
            ),
            "{header:?}"
        );
        host.receive(&[ACK], now);
        host.receive(&[CRC_REQUEST], now);
        drive(&mut io, &mut host, now);
        let data = output(&mut host);
        assert!(matches!(
            parse_frame(&data, true),
            FrameStatus::Valid {
                block: 1,
                crc: true,
                ..
            }
        ));
        host.receive(&[ACK], now);
        assert_eq!(output(&mut host), vec![EOT]);
        host.receive(&[ACK], now);
        host.receive(&[CRC_REQUEST], now);
        let end = output(&mut host);
        assert!(matches!(
            parse_frame(&end, true),
            FrameStatus::Valid { block: 0, .. }
        ));
        host.receive(&[ACK], now);
        assert!(host.is_done());
    }

    #[test]
    fn manual_xmodem_upload_waits_for_checksum_handshake() {
        let now = Instant::now();
        let src = tempfile::tempdir().unwrap();
        let file = src.path().join("up.bin");
        std::fs::write(&file, b"hello").unwrap();
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Xmodem,
            Direction::Upload,
            41,
            Duration::from_secs(120),
            now,
        );
        host.take_events();
        host.note_manual_upload();
        assert!(host.confirm(41, true, now));
        assert!(host.choose_upload_files(41, Some(vec![file]), now));
        drive(&mut io, &mut host, now);
        assert!(output(&mut host).is_empty());
        assert!(host.receive(&[NAK], now).is_empty());
        drive(&mut io, &mut host, now);
        let frame = output(&mut host);
        assert!(
            matches!(
                parse_frame(&frame, false),
                FrameStatus::Valid {
                    block: 1,
                    crc: false,
                    ..
                }
            ),
            "{frame:?}"
        );
        host.receive(&[ACK], now);
        assert_eq!(output(&mut host), vec![EOT]);
        host.receive(&[ACK], now);
        assert!(host.is_done());
    }

    #[test]
    fn aborted_transfer_is_not_finished_normally() {
        let now = Instant::now();
        let mut host = XymodemHost::start(
            ModemKind::Xmodem,
            Direction::Download,
            33,
            Duration::from_secs(120),
            now,
        );
        host.take_events();
        assert!(host.confirm(33, true, now));
        assert!(host.cancel(Some(33), now));
        assert!(!host.is_done());
        host.tick(now + CANCEL_DRAIN + Duration::from_millis(1));
        assert!(host.is_done());
        assert!(!host.finished_normally());
    }

    #[test]
    fn idle_timeout_while_confirming_does_not_touch_the_terminal() {
        let now = Instant::now();
        let mut host = XymodemHost::start(
            ModemKind::Xmodem,
            Direction::Download,
            16,
            Duration::from_millis(100),
            now,
        );
        host.take_events();
        host.receive(b"hidden", now);
        host.tick(now + Duration::from_millis(200));
        let events = host.take_events();
        assert!(
            matches!(
                events.as_slice(),
                [Event::Aborted {
                    reason: AbortReason::IdleTimeout,
                    ..
                }]
            ),
            "{events:?}"
        );
        assert!(host.take_output().is_empty());
        assert_eq!(host.take_restore_input(), b"hidden");
        assert!(host.take_restore_input().is_empty());
    }

    #[test]
    fn checksum_download_sends_nak_not_c_on_start_and_retry() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("cksum.bin");
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Xmodem,
            Direction::Download,
            37,
            Duration::from_secs(120),
            now,
        );
        host.set_receive_crc(false);
        host.take_events();
        assert!(host.confirm(37, true, now));
        assert!(host.choose_download_file(37, Some(target), now));
        drive(&mut io, &mut host, now);
        let init = output(&mut host);
        assert_eq!(init, vec![NAK]);
        host.tick(now + RETRY_INTERVAL + Duration::from_millis(1));
        let retry = output(&mut host);
        assert_eq!(retry, vec![NAK]);
    }

    #[test]
    fn stalled_partial_frame_arms_retry_and_recovers_on_retransmit() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("partial.bin");
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Xmodem,
            Direction::Download,
            38,
            Duration::from_secs(120),
            now,
        );
        host.take_events();
        assert!(host.confirm(38, true, now));
        assert!(host.choose_download_file(38, Some(target.clone()), now));
        drive(&mut io, &mut host, now);
        let _ = output(&mut host);

        let b1 = encode_block(1, &[b'A'; 128], 128, true);
        let b2 = encode_block(2, b"tail", 128, true);
        // Send Block 1 plus only the first 20 bytes of Block 2 (truncated).
        let mut first = b1;
        first.extend_from_slice(&b2[..20]);
        host.receive(&first, now);
        drive(&mut io, &mut host, now);
        assert_eq!(output(&mut host), vec![ACK]);

        // After RETRY_INTERVAL with no remaining bytes, retry must discard the stalled
        // partial frame and request retransmission with NAK.
        let t1 = now + RETRY_INTERVAL + Duration::from_millis(1);
        host.tick(t1);
        assert_eq!(output(&mut host), vec![NAK]);

        // Full retransmission of Block 2 now parses cleanly and completes the file.
        host.receive(&b2, t1);
        drive(&mut io, &mut host, t1);
        assert_eq!(output(&mut host), vec![ACK]);
        host.receive(&[EOT], t1);
        drive(&mut io, &mut host, t1);
        assert!(host.is_done());
        let mut expected = vec![b'A'; 128];
        expected.extend_from_slice(b"tail");
        assert_eq!(std::fs::read(&target).unwrap(), expected);
    }

    #[test]
    fn ymodem_duplicate_eot_with_next_header_in_same_chunk_continues() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Ymodem,
            Direction::Download,
            39,
            Duration::from_secs(120),
            now,
        );
        host.take_events();
        assert!(host.confirm(39, true, now));
        assert!(host.choose_download_dir(39, Some(dir.path().to_path_buf()), now));
        drive(&mut io, &mut host, now);
        let _ = output(&mut host);

        host.receive(&header_frame("first.txt", "3"), now);
        drive(&mut io, &mut host, now);
        let _ = output(&mut host);
        host.receive(&encode_block(1, b"abc", 128, true), now);
        drive(&mut io, &mut host, now);
        let _ = output(&mut host);

        // First EOT enters Committing; duplicate EOT + Block 0 of second file arrive together.
        host.receive(&[EOT], now);
        let mut combined = vec![EOT];
        combined.extend_from_slice(&header_frame("second.txt", "3"));
        host.receive(&combined, now);
        drive(&mut io, &mut host, now);
        let _ = output(&mut host);

        // Second file's header must already be processed without waiting for a retry.
        host.receive(&encode_block(1, b"xyz", 128, true), now);
        drive(&mut io, &mut host, now);
        assert_eq!(output(&mut host), vec![ACK]);
        host.receive(&[EOT], now);
        drive(&mut io, &mut host, now);
        let _ = output(&mut host);
        host.receive(&encode_block(0, &[0u8; 128], 128, true), now);
        drive(&mut io, &mut host, now);
        assert!(host.is_done());
        assert_eq!(std::fs::read(dir.path().join("first.txt")).unwrap(), b"abc");
        assert_eq!(
            std::fs::read(dir.path().join("second.txt")).unwrap(),
            b"xyz"
        );
    }

    #[test]
    fn corrupted_frame_followed_by_cancel_still_aborts() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Xmodem,
            Direction::Download,
            40,
            Duration::from_secs(120),
            now,
        );
        host.take_events();
        assert!(host.confirm(40, true, now));
        assert!(host.choose_download_file(40, Some(dir.path().join("bad.bin")), now));
        drive(&mut io, &mut host, now);
        let _ = output(&mut host);
        let _ = host.take_events();

        let mut bad = encode_block(1, b"abc", 128, true);
        let last = bad.len() - 1;
        bad[last] ^= 0xff;
        bad.extend_from_slice(&[CAN, CAN]);
        host.receive(&bad, now);
        let events = host.take_events();
        assert!(
            matches!(
                events.as_slice(),
                [Event::Aborted {
                    reason: AbortReason::RemoteCancelled,
                    ..
                }]
            ),
            "{events:?}"
        );
    }

    #[test]
    fn awaiting_confirm_overflow_does_not_emit_out_of_order_tail() {
        let now = Instant::now();
        let mut host = XymodemHost::start(
            ModemKind::Ymodem,
            Direction::Upload,
            41,
            Duration::from_secs(120),
            now,
        );
        host.take_events();
        let head = vec![b'A'; MAX_INPUT];
        assert!(host.receive(&head, now).is_empty());
        assert!(host.receive(b"TAIL", now).is_empty());
        assert!(host.confirm(41, false, now));
        assert_eq!(host.take_pending_input(), head);
    }

    #[test]
    fn word_starting_with_c_after_newline_does_not_select_crc_mode() {
        let now = Instant::now();
        let src = tempfile::tempdir().unwrap();
        let file = src.path().join("up.bin");
        std::fs::write(&file, b"hello").unwrap();
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Xmodem,
            Direction::Upload,
            42,
            Duration::from_secs(120),
            now,
        );
        host.take_events();
        host.receive(b" got.bin\r\nCompiling...\r\n", now);
        assert!(host.confirm(42, true, now));
        assert!(host.choose_upload_files(42, Some(vec![file]), now));
        drive(&mut io, &mut host, now);
        let out = output(&mut host);
        assert!(
            matches!(
                parse_frame(&out, false),
                FrameStatus::Valid { crc: false, .. }
            ),
            "{out:?}"
        );
    }

    #[test]
    fn cancel_before_upload_handshake_does_not_write_can() {
        let now = Instant::now();
        let mut host = XymodemHost::start(
            ModemKind::Ymodem,
            Direction::Upload,
            50,
            Duration::from_secs(30),
            now,
        );
        host.take_events();
        host.note_manual_upload();
        assert!(host.confirm(50, true, now));
        let _ = host.take_events();
        assert!(host.choose_upload_files(50, None, now));
        assert!(host.take_output().is_empty());
        assert!(matches!(
            host.take_events().as_slice(),
            [Event::Aborted {
                reason: AbortReason::UserCancelled,
                ..
            }]
        ));

        let src = tempfile::tempdir().unwrap();
        let file = src.path().join("up.bin");
        std::fs::write(&file, b"hello").unwrap();
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Xmodem,
            Direction::Upload,
            51,
            Duration::from_millis(100),
            now,
        );
        host.take_events();
        host.note_manual_upload();
        assert!(host.confirm(51, true, now));
        let _ = host.take_events();
        assert!(host.choose_upload_files(51, Some(vec![file]), now));
        drive(&mut io, &mut host, now);
        assert!(host.take_output().is_empty());
        let _ = host.receive(
            b"ordinary shell output\r\n",
            now + Duration::from_millis(50),
        );
        assert!(host.take_output().is_empty());
        host.tick(now + Duration::from_millis(150));
        let events = host.take_events();
        assert!(
            matches!(
                events.as_slice(),
                [Event::Aborted {
                    reason: AbortReason::IdleTimeout,
                    ..
                }]
            ),
            "{events:?}"
        );
        assert!(host.take_output().is_empty());
    }

    #[test]
    fn download_cancel_after_announce_sends_can_and_drains_protocol_bytes() {
        let now = Instant::now();
        let mut host = XymodemHost::start(
            ModemKind::Ymodem,
            Direction::Download,
            52,
            Duration::from_secs(30),
            now,
        );
        host.take_events();
        host.note_manual_download();
        assert!(host.confirm(52, true, now));
        assert!(host.announce_download(now));
        let _ = host.take_output();
        let _ = host.take_events();
        assert!(host.choose_download_dir(52, None, now));
        let out = host.take_output();
        assert!(out.contains(&CAN), "{out:?}");
        let header = header_frame("late.txt", "3");
        assert!(host.receive(&header, now).is_empty());
        host.tick(now + CANCEL_DRAIN + Duration::from_millis(1));
        assert!(host.is_done());
    }

    #[test]
    fn picker_pauses_idle_timeout_until_chosen() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Ymodem,
            Direction::Download,
            53,
            Duration::from_millis(100),
            now,
        );
        host.take_events();
        assert!(host.confirm(53, true, now));
        let _ = host.take_events();
        assert_eq!(host.next_deadline(now), None);
        let later = now + Duration::from_secs(1);
        host.tick(later);
        assert!(host.take_events().is_empty());
        assert!(!host.is_done());
        assert!(host.choose_download_dir(53, Some(dir.path().to_path_buf()), later));
        assert!(host.next_deadline(later).is_some());
        drive(&mut io, &mut host, later);
        let _ = output(&mut host);
        host.tick(later + Duration::from_millis(50));
        assert!(host.take_events().is_empty());
        host.tick(later + Duration::from_millis(150));
        let events = host.take_events();
        assert!(
            matches!(
                events.as_slice(),
                [Event::Aborted {
                    reason: AbortReason::IdleTimeout,
                    ..
                }]
            ),
            "{events:?}"
        );
    }

    #[test]
    fn buffered_duplicate_headers_get_one_ack_and_c() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Ymodem,
            Direction::Download,
            54,
            Duration::from_secs(120),
            now,
        );
        host.take_events();
        assert!(host.confirm(54, true, now));
        let _ = host.take_events();
        let header = header_frame("dup.txt", "3");
        for _ in 0..3 {
            host.receive(&header, now);
        }
        assert!(host.choose_download_dir(54, Some(dir.path().to_path_buf()), now));
        drive(&mut io, &mut host, now);
        let out = output(&mut host);
        assert_eq!(
            out.iter().filter(|&&b| b == ACK).count(),
            1,
            "one header ACK expected: {out:?}"
        );
        assert_eq!(
            out.iter().filter(|&&b| b == CRC_REQUEST).count(),
            1,
            "one C expected: {out:?}"
        );

        host.receive(&encode_block(1, b"abc", 128, true), now);
        drive(&mut io, &mut host, now);
        let _ = output(&mut host);
        host.receive(&[EOT], now);
        drive(&mut io, &mut host, now);
        let _ = output(&mut host);
        host.receive(&encode_block(0, &[0u8; 128], 128, true), now);
        assert!(host.is_done());
        assert_eq!(std::fs::read(dir.path().join("dup.txt")).unwrap(), b"abc");
    }

    #[test]
    fn buffered_duplicate_xmodem_blocks_get_one_ack() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("dup.bin");
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Xmodem,
            Direction::Download,
            55,
            Duration::from_secs(120),
            now,
        );
        host.take_events();
        assert!(host.confirm(55, true, now));
        assert!(host.choose_download_file(55, Some(target.clone()), now));
        let frame = encode_block(1, b"abc", 128, true);
        host.receive(&frame, now);
        host.receive(&frame, now);
        drive(&mut io, &mut host, now);
        let out = output(&mut host);
        assert_eq!(out.iter().filter(|&&b| b == ACK).count(), 1, "{out:?}");
        host.receive(&[EOT], now);
        drive(&mut io, &mut host, now);
        assert!(host.is_done());
        assert_eq!(std::fs::read(&target).unwrap(), b"abc");
    }

    #[test]
    fn xmodem_explicit_target_overwrites_existing_file() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("report.bin");
        std::fs::write(&target, b"old").unwrap();
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Xmodem,
            Direction::Download,
            56,
            Duration::from_secs(120),
            now,
        );
        host.take_events();
        assert!(host.confirm(56, true, now));
        assert!(host.choose_download_file(56, Some(target.clone()), now));
        drive(&mut io, &mut host, now);
        let _ = output(&mut host);
        host.receive(&encode_block(1, b"hello", 128, true), now);
        drive(&mut io, &mut host, now);
        let _ = output(&mut host);
        host.receive(&[EOT], now);
        drive(&mut io, &mut host, now);
        assert!(host.is_done());
        assert_eq!(std::fs::read(&target).unwrap(), b"hello");
        assert!(!dir.path().join("report (1).bin").exists());
    }

    #[test]
    fn manual_download_keeps_terminal_usable_until_sender_frame() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Ymodem,
            Direction::Download,
            57,
            Duration::from_secs(120),
            now,
        );
        host.take_events();
        host.note_manual_download();
        assert!(host.confirm(57, true, now));
        let _ = host.take_events();
        assert!(host.choose_download_dir(57, Some(dir.path().to_path_buf()), now));
        drive(&mut io, &mut host, now);
        let _ = output(&mut host);
        assert!(host.accepts_terminal_input());
        assert_eq!(
            host.receive(b"$ sb late.txt\r\n", now),
            b"$ sb late.txt\r\n"
        );
        let header = header_frame("late.txt", "3");
        let cut = 10;
        assert!(host.receive(&header[..cut], now).is_empty());
        assert!(host.accepts_terminal_input());
        let pass = host.receive(&header[cut..], now);
        assert!(pass.is_empty(), "{pass:?}");
        assert!(!host.accepts_terminal_input());
        drive(&mut io, &mut host, now);
        let out = output(&mut host);
        assert!(out.contains(&ACK) && out.contains(&CRC_REQUEST), "{out:?}");

        host.receive(&encode_block(1, b"abc", 128, true), now);
        drive(&mut io, &mut host, now);
        let _ = output(&mut host);
        host.receive(&[EOT], now);
        drive(&mut io, &mut host, now);
        let _ = output(&mut host);
        host.receive(&encode_block(0, &[0u8; 128], 128, true), now);
        assert!(host.is_done());
        assert_eq!(std::fs::read(dir.path().join("late.txt")).unwrap(), b"abc");
    }

    #[test]
    fn xmodem_download_falls_back_to_checksum_mode() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("legacy.bin");
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Xmodem,
            Direction::Download,
            58,
            Duration::from_secs(30),
            now,
        );
        host.take_events();
        assert!(host.confirm(58, true, now));
        assert!(host.choose_download_file(58, Some(target.clone()), now));
        drive(&mut io, &mut host, now);
        let first = output(&mut host);
        assert!(first.contains(&CRC_REQUEST), "{first:?}");
        let mut t = now;
        let mut switched = false;
        for _ in 0..5 {
            t += RETRY_INTERVAL + Duration::from_millis(1);
            host.tick(t);
            let out = output(&mut host);
            if out.contains(&NAK) {
                assert!(!out.contains(&CRC_REQUEST), "{out:?}");
                switched = true;
                break;
            }
        }
        assert!(switched, "checksum fallback was not attempted");
        host.receive(&encode_block(1, b"legacy", 128, false), t);
        drive(&mut io, &mut host, t);
        assert_eq!(output(&mut host).last(), Some(&ACK));
        host.receive(&[EOT], t);
        drive(&mut io, &mut host, t);
        assert!(host.is_done());
        assert_eq!(std::fs::read(&target).unwrap(), b"legacy");
    }

    #[test]
    fn manual_upload_recognizes_rb_prompt_without_newline_and_raw_nak() {
        let now = Instant::now();
        let src = tempfile::tempdir().unwrap();
        let file = src.path().join("up.bin");
        std::fs::write(&file, b"hello").unwrap();

        // Real lrzsz `rb` prints `rb waiting to receive.C` on a PTY without a newline before `C`.
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Ymodem,
            Direction::Upload,
            59,
            Duration::from_secs(30),
            now,
        );
        host.take_events();
        host.note_manual_upload();
        assert!(host.confirm(59, true, now));
        assert!(host.choose_upload_files(59, Some(vec![file.clone()]), now));
        drive(&mut io, &mut host, now);
        assert!(output(&mut host).is_empty());
        let shown = host.receive(b"rb waiting to receive.C", now);
        assert_eq!(shown, b"rb waiting to receive.");
        let header = output(&mut host);
        assert!(
            matches!(parse_frame(&header, true), FrameStatus::Valid { block: 0, .. }),
            "{header:?}"
        );

        // Raw NAK (0x15) after text without a newline starts checksum XMODEM upload immediately.
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Xmodem,
            Direction::Upload,
            60,
            Duration::from_secs(30),
            now,
        );
        host.take_events();
        host.note_manual_upload();
        assert!(host.confirm(60, true, now));
        assert!(host.choose_upload_files(60, Some(vec![file]), now));
        drive(&mut io, &mut host, now);
        let shown = host.receive(b"ready.\x15", now);
        assert_eq!(shown, b"ready.");
        drive(&mut io, &mut host, now);
        let block = output(&mut host);
        assert!(
            matches!(
                parse_frame(&block, false),
                FrameStatus::Valid { block: 1, crc: false, .. }
            ),
            "{block:?}"
        );
    }

    #[test]
    fn manual_upload_passes_shell_output_while_picking_and_does_not_drain_on_cancel() {
        let now = Instant::now();
        let src = tempfile::tempdir().unwrap();
        let file = src.path().join("up.bin");
        std::fs::write(&file, b"hello").unwrap();
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Ymodem,
            Direction::Upload,
            61,
            Duration::from_secs(30),
            now,
        );
        host.take_events();
        host.note_manual_upload();
        assert!(host.confirm(61, true, now));
        let _ = host.take_events();
        // While picking files, ordinary terminal output stays visible.
        assert_eq!(host.receive(b"$ echo hi\r\nhi\r\n", now), b"$ echo hi\r\nhi\r\n");
        assert!(host.choose_upload_files(61, Some(vec![file]), now));
        drive(&mut io, &mut host, now);
        // Cancelling before any remote handshake must not send CAN or drain shell output.
        assert!(host.cancel(Some(61), now));
        assert!(output(&mut host).is_empty());
        assert_eq!(host.receive(b"$ prompt ", now), b"$ prompt ");
    }

    #[test]
    fn manual_download_aborts_on_remote_cancel_before_first_frame() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Ymodem,
            Direction::Download,
            62,
            Duration::from_secs(30),
            now,
        );
        host.take_events();
        host.note_manual_download();
        assert!(host.confirm(62, true, now));
        assert!(host.choose_download_dir(62, Some(dir.path().to_path_buf()), now));
        drive(&mut io, &mut host, now);
        let _ = output(&mut host);
        let _ = host.take_events();

        let shown = host.receive(b"sb: failed\r\n\x18\x18\x18", now);
        assert_eq!(shown, b"sb: failed\r\n");
        let events = host.take_events();
        assert!(
            matches!(
                events.as_slice(),
                [Event::Aborted {
                    reason: AbortReason::RemoteCancelled,
                    ..
                }]
            ),
            "{events:?}"
        );
    }

    #[test]
    fn manual_download_hold_extends_retry_deadline_for_split_frame() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Ymodem,
            Direction::Download,
            63,
            Duration::from_secs(30),
            now,
        );
        host.take_events();
        host.note_manual_download();
        assert!(host.confirm(63, true, now));
        assert!(host.choose_download_dir(63, Some(dir.path().to_path_buf()), now));
        drive(&mut io, &mut host, now);
        let _ = output(&mut host);

        let header = header_frame("split.txt", "3");
        let mid = now + RETRY_INTERVAL - Duration::from_millis(50);
        // First half of Block 0 arrives right before the initial retry deadline.
        assert!(host.receive(&header[..40], mid).is_empty());
        // Ticking right past the original retry deadline must not clear the held half.
        let after = now + RETRY_INTERVAL + Duration::from_millis(20);
        host.tick(after);
        assert!(output(&mut host).is_empty());
        assert!(host.receive(&header[40..], after).is_empty());
        drive(&mut io, &mut host, after);
        let out = output(&mut host);
        assert!(out.contains(&ACK) && out.contains(&CRC_REQUEST), "{out:?}");
    }

    #[test]
    fn buffered_duplicates_after_leading_banner_get_one_ack() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("dup-banner.bin");
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Xmodem,
            Direction::Download,
            64,
            Duration::from_secs(30),
            now,
        );
        host.take_events();
        assert!(host.confirm(64, true, now));
        assert!(host.announce_download(now));
        let _ = output(&mut host);

        let block = encode_block(1, b"abc", 128, true);
        let mut buffered = b"Give your local XMODEM receive command now.\r\n".to_vec();
        buffered.extend_from_slice(&block);
        buffered.extend_from_slice(&block);
        buffered.extend_from_slice(&block);
        host.receive(&buffered, now);

        assert!(host.choose_download_file(64, Some(target.clone()), now));
        drive(&mut io, &mut host, now);
        assert_eq!(output(&mut host), vec![ACK]);
        host.receive(&[EOT], now);
        drive(&mut io, &mut host, now);
        assert!(host.is_done());
        assert_eq!(std::fs::read(&target).unwrap(), b"abc");
    }

    #[test]
    fn relative_download_file_path_uses_current_directory() {
        let now = Instant::now();
        let mut host = XymodemHost::start(
            ModemKind::Xmodem,
            Direction::Download,
            65,
            Duration::from_secs(30),
            now,
        );
        host.take_events();
        assert!(host.confirm(65, true, now));
        assert!(host.choose_download_file(65, Some(PathBuf::from("rel.bin")), now));
        assert!(matches!(
            host.take_io_requests().as_slice(),
            [IoRequest::CheckDir { dir }] if dir == &PathBuf::from(".")
        ));
    }

    #[test]
    fn ymodem_rejects_extra_zero_padding_block_after_declared_size() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Ymodem,
            Direction::Download,
            66,
            Duration::from_secs(30),
            now,
        );
        host.take_events();
        assert!(host.confirm(66, true, now));
        assert!(host.choose_download_dir(66, Some(dir.path().to_path_buf()), now));
        drive(&mut io, &mut host, now);
        let _ = output(&mut host);

        host.receive(&header_frame("exact.txt", "3"), now);
        drive(&mut io, &mut host, now);
        let _ = output(&mut host);
        host.receive(&encode_block(1, b"abc", 128, true), now);
        drive(&mut io, &mut host, now);
        assert_eq!(output(&mut host), vec![ACK]);
        let _ = host.take_events();

        // A second data block after all 3 declared bytes were received must abort.
        host.receive(&encode_block(2, &[SUB; 128], 128, true), now);
        let events = host.take_events();
        assert!(
            matches!(
                events.as_slice(),
                [Event::Aborted {
                    reason: AbortReason::ProtocolError(_),
                    ..
                }]
            ),
            "{events:?}"
        );
    }

    #[test]
    fn xmodem_crc_upload_downgrades_to_checksum_after_repeated_naks() {
        let now = Instant::now();
        let src = tempfile::tempdir().unwrap();
        let file = src.path().join("fallback.bin");
        std::fs::write(&file, b"hello").unwrap();
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Xmodem,
            Direction::Upload,
            67,
            Duration::from_secs(30),
            now,
        );
        host.take_events();
        host.note_upload_handshake(CRC_REQUEST);
        assert!(host.confirm(67, true, now));
        assert!(host.choose_upload_files(67, Some(vec![file]), now));
        drive(&mut io, &mut host, now);
        let first = output(&mut host);
        assert!(matches!(
            parse_frame(&first, true),
            FrameStatus::Valid { block: 1, crc: true, .. }
        ));
        // First two NAKs retry CRC-16 in case of line noise.
        host.receive(&[NAK], now);
        assert!(matches!(
            parse_frame(&output(&mut host), true),
            FrameStatus::Valid { block: 1, crc: true, .. }
        ));
        host.receive(&[NAK], now);
        assert!(matches!(
            parse_frame(&output(&mut host), true),
            FrameStatus::Valid { block: 1, crc: true, .. }
        ));
        // Third consecutive NAK on Block 1 downgrades to 8-bit checksum.
        host.receive(&[NAK], now);
        let downgraded = output(&mut host);
        assert!(
            matches!(
                parse_frame(&downgraded, false),
                FrameStatus::Valid { block: 1, crc: false, .. }
            ),
            "{downgraded:?}"
        );
        host.receive(&[ACK], now);
        assert_eq!(output(&mut host), vec![EOT]);
        host.receive(&[ACK], now);
        assert!(host.is_done());
    }

    #[test]
    fn manual_upload_strips_repeated_handshake_and_keeps_error_before_cancel() {
        let now = Instant::now();
        let src = tempfile::tempdir().unwrap();
        let file = src.path().join("up.bin");
        std::fs::write(&file, b"hello").unwrap();
        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Ymodem,
            Direction::Upload,
            68,
            Duration::from_secs(30),
            now,
        );
        host.take_events();
        host.note_manual_upload();
        assert!(host.confirm(68, true, now));
        assert!(host.choose_upload_files(68, Some(vec![file.clone()]), now));
        drive(&mut io, &mut host, now);
        let shown = host.receive(b"rb waiting to receive.CC", now);
        assert_eq!(shown, b"rb waiting to receive.");

        let mut io = DiskIo::new();
        let mut host = XymodemHost::start(
            ModemKind::Ymodem,
            Direction::Upload,
            69,
            Duration::from_secs(30),
            now,
        );
        host.take_events();
        host.note_manual_upload();
        assert!(host.confirm(69, true, now));
        assert!(host.choose_upload_files(69, Some(vec![file]), now));
        drive(&mut io, &mut host, now);
        let _ = host.take_events();
        let shown = host.receive(b"rb: permission denied\r\n\x18\x18", now);
        assert_eq!(shown, b"rb: permission denied\r\n");
        assert!(matches!(
            host.take_events().as_slice(),
            [Event::Aborted {
                reason: AbortReason::RemoteCancelled,
                ..
            }]
        ));
    }
}
