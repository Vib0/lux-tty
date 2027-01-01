//! The ZMODEM host: pure Sans-I/O state machine driving one transfer direction over a byte stream.
//!
//! Filesystem operations are emitted as [`IoRequest`] values and resolved via
//! [`Host::handle_io_response`], keeping the protocol loop non-blocking even if disk I/O stalls.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tty_lang::t;

use crate::codec::*;
use crate::io::{IoRequest, IoResponse, UploadEntry};
use crate::name;
use crate::{
    AbortReason, CANCEL_DRAIN, Direction, ModemKind, OO_TIMEOUT, Parser, RETRY_INTERVAL,
    TransferProgress, TransferSummary,
};

/// Upper bound on idle timeout durations so `Instant + Duration` cannot overflow.
const MAX_IDLE_TIMEOUT: Duration = Duration::from_secs(3600);
/// How much upload data is produced per turn, so commands stay responsive.
const PUMP_BUDGET: usize = 64 * 1024;
/// Upload subpacket size. lrzsz grows its blocks but 1 KiB always works.
const BLOCK: usize = 1024;
/// An upload window when the receiver did not name one, so a long upload still
/// gets acknowledgements that prove progress and keep the idle timer fresh.
const DEFAULT_WINDOW: usize = 8192;
/// Maximum number of download write chunks allowed in flight to the I/O worker before
/// applying backpressure on incoming wire bytes.
const MAX_IN_FLIGHT_WRITES: usize = 16;
/// Maximum total bytes of download writes allowed in flight to the I/O worker before
/// applying backpressure on incoming wire bytes.
const MAX_IN_FLIGHT_BYTES: usize = 256 * 1024;
/// Maximum number of queued download ACK entries waiting on disk writes.
const MAX_PENDING_ACKS: usize = 32;
/// How long an uploader waits for the trailing `\r\x8a` of the receiver's final `ZFIN`
/// hex header if it arrives in a separate packet.
const FIN_TAIL_TIMEOUT: Duration = Duration::from_millis(200);

fn deadline_after(now: Instant, d: Duration) -> Instant {
    let clamped = d.min(MAX_IDLE_TIMEOUT);
    now.checked_add(clamped).unwrap_or(now)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    PickDownloadDir {
        token: u64,
    },
    PickUploadFiles {
        token: u64,
    },
    PickDownloadFile {
        token: u64,
    },
    /// Ask the user to confirm a detected XMODEM/YMODEM transfer before taking over.
    ConfirmXymodem {
        token: u64,
        direction: Direction,
        protocol: ModemKind,
    },
    Finished(TransferSummary),
    Aborted {
        direction: Direction,
        reason: AbortReason,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    AwaitingConfirm,
    AwaitingSaveDir,
    AwaitingUploadFiles,
    Receiving,
    Sending,
    Cancelling,
    Done,
}

/// Identifies what kind of data subpacket the receiver expects next.
/// Only `FileData` is permitted to write bytes to a download file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PendingPacket {
    None,
    FileMetadata,
    FileData,
    SenderInit,
    Discard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RecvFilePhase {
    Opening,
    Open,
    Committing,
}

struct RecvFile {
    name: String,
    part: PathBuf,
    expected_size: Option<u64>,
    /// Bytes accepted from the wire (CRC-verified) and queued for disk write.
    received_bytes: u64,
    /// Bytes confirmed written to disk by the I/O worker.
    written_bytes: u64,
    in_flight_writes: usize,
    in_flight_bytes: usize,
    phase: RecvFilePhase,
    commit_sent: bool,
    /// Pending `(offset, is_crcw)` acknowledgements waiting for disk writes to catch up.
    pending_acks: VecDeque<(u64, bool)>,
}

struct Recv {
    dir: PathBuf,
    file: Option<RecvFile>,
    pending_packet: PendingPacket,
    wait_oo: Option<(Instant, u8)>,
}

struct SendFile {
    path: PathBuf,
    name: String,
    size: u64,
    mtime: u64,
    mode: u32,
    offset: u64,
    confirmed: u64,
    /// Monotonic furthest confirmed offset for this file; prevents oscillating
    /// ZRPOS/ZACK loops from resetting the idle timeout.
    high_water: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SendStage {
    OpeningFile,
    WaitFileResp,
    Data,
    WaitAck {
        restart_header: bool,
    },
    WaitEofResp,
    WaitFin,
    /// Draining the `\r\x8a` / `\r\n` tail of the receiver's final `ZFIN` hex header.
    DrainFinTail {
        until: Instant,
    },
}

struct Send {
    queue: VecDeque<UploadEntry>,
    current: Option<SendFile>,
    esc_ctrl: bool,
    use_crc32: bool,
    window: usize,
    window_left: usize,
    first_after_sync: bool,
    read_in_flight: bool,
    stage: SendStage,
}

enum State {
    AwaitingSaveDir,
    CheckingDir,
    AwaitingUploadFiles {
        rx_buf: usize,
        esc_ctrl: bool,
        use_crc32: bool,
    },
    PreparingUpload {
        rx_buf: usize,
        esc_ctrl: bool,
        use_crc32: bool,
    },
    Receiving(Recv),
    /// Upload in progress. `Send::stage` says which reply is awaited.
    Send(Box<Send>),
    Cancelling {
        until: Instant,
        /// True when in-flight binary protocol bytes should be dropped until `until`.
        drain_output: bool,
    },
    Done,
}

pub struct Host {
    token: u64,
    direction: Direction,
    idle_timeout: Duration,
    last_activity: Instant,
    idle_deadline: Instant,
    retry_deadline: Option<Instant>,
    parser: Parser,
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
    finished_reason: Option<AbortReason>,
}

impl Host {
    pub fn start(direction: Direction, token: u64, idle_timeout: Duration, now: Instant) -> Host {
        let idle_timeout = idle_timeout.min(MAX_IDLE_TIMEOUT);
        let pick = match direction {
            Direction::Download => Event::PickDownloadDir { token },
            Direction::Upload => Event::PickUploadFiles { token },
        };
        Host {
            token,
            direction,
            idle_timeout,
            last_activity: now,
            idle_deadline: deadline_after(now, idle_timeout),
            retry_deadline: None,
            parser: Parser::new(),
            output: Vec::new(),
            io_requests: Vec::new(),
            cancelled: Arc::new(AtomicBool::new(false)),
            events: vec![pick],
            state: match direction {
                Direction::Download => State::AwaitingSaveDir,
                Direction::Upload => State::AwaitingUploadFiles {
                    rx_buf: 0,
                    esc_ctrl: false,
                    use_crc32: false,
                },
            },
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
            finished_reason: None,
        }
    }

    pub fn token(&self) -> u64 {
        self.token
    }

    pub fn direction(&self) -> Direction {
        self.direction
    }

    pub fn idle_timeout(&self) -> Duration {
        self.idle_timeout
    }

    pub fn stage(&self) -> Stage {
        match self.state {
            State::AwaitingSaveDir => Stage::AwaitingSaveDir,
            State::AwaitingUploadFiles { .. } => Stage::AwaitingUploadFiles,
            State::CheckingDir | State::Receiving(_) => Stage::Receiving,
            State::PreparingUpload { .. } | State::Send(_) => Stage::Sending,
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

    /// Shared cancellation flag checked by [`crate::DiskIo`] before committing files.
    pub fn cancel_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancelled)
    }

    /// True when the download disk write queue is full (by chunk count, queued bytes, or
    /// pending ACK entries) and the caller should pause reading further bytes from the wire
    /// until the I/O worker drains.
    pub fn io_backpressured(&self) -> bool {
        matches!(
            &self.state,
            State::Receiving(Recv {
                file: Some(file),
                ..
            }) if file.in_flight_writes >= MAX_IN_FLIGHT_WRITES
                || file.in_flight_bytes >= MAX_IN_FLIGHT_BYTES
                || file.pending_acks.len() >= MAX_PENDING_ACKS
        )
    }

    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    pub fn take_progress_dirty(&mut self) -> bool {
        std::mem::replace(&mut self.progress_dirty, false)
    }

    pub fn snapshot(&self, now: Instant) -> TransferProgress {
        TransferProgress {
            protocol: ModemKind::Zmodem,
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

    pub fn next_deadline(&self, now: Instant) -> Option<Instant> {
        let state_deadline = match &self.state {
            State::Done => return None,
            State::Cancelling { until, .. } => Some(*until),
            State::Receiving(recv) => recv
                .wait_oo
                .as_ref()
                .map(|(until, _)| *until)
                .or(Some(self.idle_deadline)),
            State::Send(send) if matches!(send.stage, SendStage::Data) && !send.read_in_flight => {
                Some(now)
            }
            State::Send(send) => match send.stage {
                SendStage::DrainFinTail { until } => Some(until),
                _ => Some(self.idle_deadline),
            },
            _ => Some(self.idle_deadline),
        };
        let mut next = state_deadline?;
        if let Some(retry) = self.retry_deadline
            && !matches!(
                self.state,
                State::AwaitingSaveDir
                    | State::CheckingDir
                    | State::AwaitingUploadFiles { .. }
                    | State::PreparingUpload { .. }
                    | State::Cancelling { .. }
                    | State::Done
            )
        {
            next = next.min(retry);
        }
        if matches!(self.state, State::Receiving(_))
            && !matches!(
                self.state,
                State::Receiving(ref r) if r.wait_oo.is_some()
            )
        {
            next = next.min(self.idle_deadline);
        }
        Some(next)
    }

    /// Sets when useful protocol progress happened and moves the idle deadline.
    fn touch(&mut self, now: Instant) {
        self.last_activity = now;
        self.idle_deadline = deadline_after(now, self.idle_timeout);
    }

    pub fn choose_download_dir(&mut self, token: u64, dir: Option<PathBuf>, now: Instant) {
        if !matches!(self.state, State::AwaitingSaveDir) || token != self.token {
            return;
        }
        let Some(dir) = dir else {
            self.abort(AbortReason::UserCancelled, now);
            return;
        };
        self.touch(now);
        self.started = Some(now);
        self.state = State::CheckingDir;
        self.io_requests.push(IoRequest::CheckDir { dir });
        self.file_name = String::new();
        self.file_index = 0;
        self.transferred = 0;
        self.file_total = None;
        self.progress_dirty = true;
    }

    pub fn choose_upload_files(&mut self, token: u64, files: Option<Vec<PathBuf>>, now: Instant) {
        let State::AwaitingUploadFiles {
            rx_buf,
            esc_ctrl,
            use_crc32,
        } = self.state
        else {
            return;
        };
        if token != self.token {
            return;
        }
        let Some(paths) = files.filter(|f| !f.is_empty()) else {
            self.abort(AbortReason::UserCancelled, now);
            return;
        };
        self.touch(now);
        self.started = Some(now);
        self.state = State::PreparingUpload {
            rx_buf,
            esc_ctrl,
            use_crc32,
        };
        self.io_requests.push(IoRequest::PrepareUploads { paths });
        self.progress_dirty = true;
    }

    pub fn cancel(&mut self, token: Option<u64>, now: Instant) {
        if token.is_some_and(|t| t != self.token) {
            return;
        }
        if matches!(self.state, State::Done | State::Cancelling { .. }) {
            return;
        }
        self.abort(AbortReason::UserCancelled, now);
    }

    /// The file dialog failed while waiting for a choice: stop with that reason.
    pub fn fail(&mut self, token: u64, why: String, now: Instant) {
        if token != self.token
            || !matches!(
                self.state,
                State::AwaitingSaveDir | State::AwaitingUploadFiles { .. }
            )
        {
            return;
        }
        self.abort(AbortReason::DialogFailed(why), now);
    }

    /// The program or connection went away: cleanup without sending anything.
    pub fn disconnect(&mut self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.request_io_cleanup();
        if matches!(self.state, State::Done | State::Cancelling { .. }) {
            return;
        }
        self.events.push(Event::Aborted {
            direction: self.direction,
            reason: AbortReason::Disconnected,
        });
        self.state = State::Done;
    }

    /// Feeds the completion of a previously emitted [`IoRequest`].
    pub fn handle_io_response(&mut self, resp: IoResponse, now: Instant) {
        if matches!(self.state, State::Done | State::Cancelling { .. }) {
            return;
        }
        match resp {
            IoResponse::DirChecked { dir, ok } => {
                if !matches!(self.state, State::CheckingDir) {
                    return;
                }
                if !ok {
                    self.abort(
                        AbortReason::DialogFailed(t("The chosen folder does not exist").into()),
                        now,
                    );
                    return;
                }
                self.touch(now);
                self.state = State::Receiving(Recv {
                    dir,
                    file: None,
                    pending_packet: PendingPacket::None,
                    wait_oo: None,
                });
                self.send_zrinit();
                self.retry_deadline = Some(now + RETRY_INTERVAL);
                self.progress_dirty = true;
            }
            IoResponse::PartCreated(res) => {
                let State::Receiving(recv) = &mut self.state else {
                    return;
                };
                let Some(file) = &mut recv.file else {
                    return;
                };
                if file.phase != RecvFilePhase::Opening {
                    return;
                }
                match res {
                    Ok(()) => {
                        file.phase = RecvFilePhase::Open;
                        self.touch(now);
                        self.output.extend(encode_hex_header(ZRPOS, &with_pos(0)));
                        self.retry_deadline = Some(now + RETRY_INTERVAL);
                    }
                    Err(why) => {
                        self.abort(AbortReason::ProtocolError(why), now);
                    }
                }
            }
            IoResponse::PartWritten(res) => {
                let action = match &mut self.state {
                    State::Receiving(recv) => match &mut recv.file {
                        Some(file) => match res {
                            Ok(n) => {
                                file.in_flight_writes = file.in_flight_writes.saturating_sub(1);
                                file.in_flight_bytes = file.in_flight_bytes.saturating_sub(n);
                                file.written_bytes += n as u64;
                                let mut acks = Vec::new();
                                while let Some(&(ack_pos, is_crcw)) = file.pending_acks.front() {
                                    if ack_pos <= file.written_bytes {
                                        file.pending_acks.pop_front();
                                        acks.push((ack_pos, is_crcw));
                                    } else {
                                        break;
                                    }
                                }
                                let commit = if file.phase == RecvFilePhase::Committing
                                    && file.in_flight_writes == 0
                                    && !file.commit_sent
                                {
                                    file.commit_sent = true;
                                    Some((recv.dir.clone(), file.name.clone(), file.part.clone()))
                                } else {
                                    None
                                };
                                Ok((file.written_bytes, acks, commit))
                            }
                            Err(why) => Err(why),
                        },
                        None => return,
                    },
                    _ => return,
                };
                match action {
                    Ok((written, acks, commit)) => {
                        self.touch(now);
                        self.transferred = written;
                        self.progress_dirty = true;
                        for (ack_pos, is_crcw) in acks {
                            self.output
                                .extend(encode_hex_header(ZACK, &with_pos(ack_pos as u32)));
                            self.retry_deadline = is_crcw.then_some(now + RETRY_INTERVAL);
                        }
                        if let Some((dir, name, part)) = commit {
                            self.retry_deadline = None;
                            self.io_requests
                                .push(IoRequest::CommitPart { dir, name, part });
                        }
                    }
                    Err(why) => {
                        self.abort(AbortReason::ProtocolError(why), now);
                    }
                }
            }
            IoResponse::PartTrimmed(_) => {}
            IoResponse::PartCommitted(res) => {
                let done_bytes = match &mut self.state {
                    State::Receiving(recv) => {
                        let Some(file) = recv.file.take() else {
                            return;
                        };
                        recv.pending_packet = PendingPacket::None;
                        file.received_bytes
                    }
                    _ => return,
                };
                match res {
                    Ok(target) => {
                        self.completed += 1;
                        self.total_bytes += done_bytes;
                        self.paths.push(target);
                        self.progress_dirty = true;
                        self.touch(now);
                        self.send_zrinit();
                        self.retry_deadline = Some(now + RETRY_INTERVAL);
                    }
                    Err(why) => {
                        self.abort(AbortReason::ProtocolError(why), now);
                    }
                }
            }
            IoResponse::UploadsPrepared {
                files,
                skipped,
                too_large,
            } => {
                let State::PreparingUpload {
                    rx_buf,
                    esc_ctrl,
                    use_crc32,
                } = self.state
                else {
                    return;
                };
                self.skipped += skipped.len();
                self.skipped_details.extend(skipped);
                if too_large {
                    self.abort(
                        AbortReason::ProtocolError(
                            t("ZMODEM cannot send files of 4 GiB or more; use the SFTP file manager")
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
                self.touch(now);
                self.total_files = Some(files.len());
                let window = match rx_buf {
                    0 => DEFAULT_WINDOW,
                    n => n,
                };
                self.state = State::Send(Box::new(Send {
                    queue: VecDeque::from(files),
                    current: None,
                    esc_ctrl,
                    use_crc32,
                    window,
                    window_left: window,
                    first_after_sync: true,
                    read_in_flight: false,
                    stage: SendStage::OpeningFile,
                }));
                self.file_index = 0;
                self.start_next_upload(now);
            }
            IoResponse::UploadOpened(res) => {
                let ok = match &mut self.state {
                    State::Send(send) if matches!(send.stage, SendStage::OpeningFile) => {
                        match res {
                            Ok(()) => {
                                send.stage = SendStage::WaitFileResp;
                                Ok(())
                            }
                            Err(why) => Err(why),
                        }
                    }
                    _ => return,
                };
                match ok {
                    Ok(()) => {
                        self.send_zfile();
                        self.retry_deadline = Some(now + RETRY_INTERVAL);
                    }
                    Err(why) => {
                        self.abort(AbortReason::ProtocolError(why), now);
                    }
                }
            }
            IoResponse::UploadRead { offset, result } => {
                let valid = match &mut self.state {
                    State::Send(send) => {
                        send.read_in_flight = false;
                        matches!(send.stage, SendStage::Data)
                            && send.current.as_ref().is_some_and(|f| f.offset == offset)
                    }
                    _ => false,
                };
                if !valid {
                    return;
                }
                match result {
                    Ok(data) => {
                        self.emit_upload_chunk(data, now);
                        // Request the next chunk immediately if still streaming.
                        self.pump(now, self.pump_budget());
                    }
                    Err(why) => {
                        self.abort(AbortReason::ProtocolError(why), now);
                    }
                }
            }
        }
    }

    /// Feeds protocol bytes. Returns bytes that were not part of the protocol (for
    /// example a shell prompt after the final `OO`, or output after cancelling a
    /// dialog wait), which belong on the terminal.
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
        if matches!(
            self.state,
            State::Receiving(Recv {
                wait_oo: Some(_),
                ..
            })
        ) {
            return self.consume_wait_oo(bytes, now);
        }
        if matches!(
            &self.state,
            State::Send(send) if matches!(send.stage, SendStage::DrainFinTail { .. })
        ) {
            return self.consume_fin_tail(bytes, now);
        }
        let (events, offsets) = self.parser.feed_with_offsets(bytes);
        for (event, end) in events.into_iter().zip(offsets) {
            self.handle(event, now);
            if matches!(
                self.state,
                State::Receiving(Recv {
                    wait_oo: Some(_),
                    ..
                })
            ) {
                // ZFIN arrived with trailing bytes in the same chunk (e.g. `ZFIN + OO + $ `).
                self.parser.reset();
                return self.consume_wait_oo(bytes.get(end..).unwrap_or_default(), now);
            }
            if matches!(
                &self.state,
                State::Send(send) if matches!(send.stage, SendStage::DrainFinTail { .. })
            ) {
                // Uploader received ZFIN: consume its hex trailer (`\r\x8a` / `\r\n`) before
                // returning the following shell prompt to the terminal.
                self.parser.reset();
                return self.consume_fin_tail(bytes.get(end..).unwrap_or_default(), now);
            }
            if matches!(self.state, State::Done | State::Cancelling { .. }) {
                let drop_rest = matches!(
                    self.state,
                    State::Cancelling {
                        drain_output: true,
                        ..
                    }
                );
                return match (!drop_rest, bytes.get(end..)) {
                    (true, Some(rest)) => rest.to_vec(),
                    _ => Vec::new(),
                };
            }
        }
        Vec::new()
    }

    /// Consumes optional line endings and two consecutive `'O'` bytes after `ZFIN`.
    /// Any other byte means the peer already returned to the shell; finish immediately so we
    /// neither swallow capital `'O'`s in shell output nor block typing.
    fn consume_wait_oo(&mut self, bytes: &[u8], now: Instant) -> Vec<u8> {
        let State::Receiving(Recv {
            wait_oo: Some((until, ref mut seen)),
            ..
        }) = self.state
        else {
            return bytes.to_vec();
        };
        for (at, &b) in bytes.iter().enumerate() {
            if b == b'O' {
                *seen = seen.saturating_add(1);
                if *seen >= 2 {
                    self.finish(now);
                    return bytes[at + 1..].to_vec();
                }
            } else if *seen == 0 && matches!(b, b'\r' | b'\n' | 0x8a | 0x8d | 0x11) {
                continue;
            } else {
                let had_one = *seen == 1;
                self.finish(now);
                let mut rest = Vec::with_capacity(bytes.len() - at + usize::from(had_one));
                if had_one {
                    rest.push(b'O');
                }
                rest.extend_from_slice(&bytes[at..]);
                return rest;
            }
        }
        if now >= until {
            self.finish(now);
        }
        Vec::new()
    }

    /// Consumes the trailing `\r\x8a` / `\r\n` (and optional `XON 0x11`) of the peer's
    /// final `ZFIN` hex header after an upload completes, handing everything after it back
    /// to the terminal without leaking protocol bytes.
    fn consume_fin_tail(&mut self, bytes: &[u8], now: Instant) -> Vec<u8> {
        let until = match &self.state {
            State::Send(send) => match send.stage {
                SendStage::DrainFinTail { until } => until,
                _ => return bytes.to_vec(),
            },
            _ => return bytes.to_vec(),
        };
        for (at, &b) in bytes.iter().enumerate() {
            match b {
                b'\r' | 0x8d => continue,
                b'\n' | 0x8a => {
                    let mut next = at + 1;
                    if bytes.get(next) == Some(&0x11) {
                        next += 1;
                    }
                    self.finish(now);
                    return bytes[next..].to_vec();
                }
                _ => {
                    self.finish(now);
                    return bytes[at..].to_vec();
                }
            }
        }
        if now >= until {
            self.finish(now);
        }
        Vec::new()
    }

    /// Runs timers: idle timeout, retries, cancel drain and the short ZFIN 'OO' / tail waits.
    pub fn tick(&mut self, now: Instant) {
        match &self.state {
            State::Done => return,
            State::Cancelling { until, .. } => {
                if now >= *until {
                    self.state = State::Done;
                }
                return;
            }
            State::Receiving(Recv {
                wait_oo: Some((until, _)),
                ..
            }) => {
                if now >= *until {
                    self.finish(now);
                }
                return;
            }
            State::Send(send) => {
                if let SendStage::DrainFinTail { until } = send.stage {
                    if now >= until {
                        self.finish(now);
                    }
                    return;
                }
            }
            _ => {}
        }
        if now >= self.idle_deadline {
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

    /// Schedules the next upload read (or emits an empty-file EOF) while streaming.
    pub fn pump(&mut self, now: Instant, budget: usize) {
        if budget == 0 {
            return;
        }
        let next = match &mut self.state {
            State::Send(send) if matches!(send.stage, SendStage::Data) && !send.read_in_flight => {
                let Some(file) = &send.current else {
                    return;
                };
                let remaining = file.size.saturating_sub(file.offset);
                if remaining == 0 {
                    Some((file.offset, 0usize))
                } else {
                    let max_chunk = match send.window {
                        0 => BLOCK,
                        w => BLOCK.min(w).min(send.window_left.max(1)),
                    };
                    let want =
                        usize::try_from(remaining.min(max_chunk as u64)).unwrap_or(max_chunk);
                    send.read_in_flight = true;
                    Some((file.offset, want))
                }
            }
            _ => None,
        };
        if let Some((offset, len)) = next {
            if len == 0 {
                self.emit_upload_chunk(Vec::new(), now);
            } else {
                self.io_requests.push(IoRequest::ReadUpload { offset, len });
            }
        }
    }

    fn retry(&mut self, now: Instant) {
        match &self.state {
            State::Receiving(recv) => match &recv.file {
                Some(file) if file.phase == RecvFilePhase::Open => {
                    let pos = file.received_bytes as u32;
                    self.output.extend(encode_hex_header(ZRPOS, &with_pos(pos)));
                }
                Some(_) => {}
                None => self.send_zrinit(),
            },
            State::Send(send) => match send.stage {
                SendStage::OpeningFile => {}
                SendStage::WaitFileResp => self.send_zfile(),
                SendStage::WaitAck { .. } => {
                    let restart = if let State::Send(send) = &self.state
                        && let Some(file) = &send.current
                    {
                        Some(file.confirmed)
                    } else {
                        None
                    };
                    if let Some(pos) = restart {
                        self.upload_restart(pos, true, true, now);
                    }
                }
                SendStage::WaitEofResp => {
                    if let State::Send(send) = &self.state
                        && let Some(file) = &send.current
                    {
                        let pos = file.offset as u32;
                        self.output.extend(encode_bin_header(
                            ZEOF,
                            &with_pos(pos),
                            send.use_crc32,
                            send.esc_ctrl,
                        ));
                    }
                }
                SendStage::WaitFin => {
                    self.output.extend(encode_hex_header(ZFIN, &with_pos(0)));
                }
                SendStage::Data | SendStage::DrainFinTail { .. } => {}
            },
            _ => {}
        }
    }

    fn handle(&mut self, event: ParseEvent, now: Instant) {
        match event {
            ParseEvent::Cancelled => self.abort(AbortReason::RemoteCancelled, now),
            ParseEvent::Corrupt => match &mut self.state {
                State::Receiving(recv) => {
                    recv.pending_packet = PendingPacket::Discard;
                    if let Some(file) = &recv.file
                        && file.phase == RecvFilePhase::Open
                    {
                        let pos = file.received_bytes as u32;
                        self.output.extend(encode_hex_header(ZRPOS, &with_pos(pos)));
                        self.retry_deadline = Some(now + RETRY_INTERVAL);
                    } else if recv.file.is_none() {
                        self.output.extend(encode_hex_header(ZNAK, &with_pos(0)));
                        self.retry_deadline = Some(now + RETRY_INTERVAL);
                    }
                }
                State::Send(send)
                    if matches!(
                        send.stage,
                        SendStage::WaitFileResp
                            | SendStage::Data
                            | SendStage::WaitAck { .. }
                            | SendStage::WaitEofResp
                    ) =>
                {
                    self.output.extend(encode_hex_header(ZNAK, &with_pos(0)));
                }
                _ => {}
            },
            ParseEvent::Header(header) => self.header(header, now),
            ParseEvent::Subpacket { data, end, crc_ok } => self.subpacket(data, end, crc_ok, now),
        }
    }

    fn header(&mut self, header: Header, now: Instant) {
        match self.direction {
            Direction::Download => self.recv_header(header, now),
            Direction::Upload => self.send_header(header, now),
        }
    }

    // ----- Receiver (remote sz) -----

    fn recv_header(&mut self, header: Header, now: Instant) {
        let pos = pos_of(&header.hdr);
        let State::Receiving(recv) = &mut self.state else {
            // Handshake: absorb repeated ZRQINIT, and react to a remote cancel.
            if matches!(self.state, State::AwaitingSaveDir | State::CheckingDir)
                && matches!(header.ty, ZCAN | ZABORT)
            {
                self.abort(AbortReason::RemoteCancelled, now);
            }
            return;
        };
        match header.ty {
            ZRQINIT => {
                // Reply immediately if the sender re-sent ZRQINIT before receiving our ZRINIT,
                // without touching the idle timer.
                if recv.file.is_none() {
                    self.send_zrinit();
                }
            }
            ZRINIT => {}
            ZCAN | ZABORT => self.abort(AbortReason::RemoteCancelled, now),
            ZSINIT => {
                recv.pending_packet = PendingPacket::SenderInit;
            }
            ZCOMMAND | ZSTDERR => {
                recv.pending_packet = PendingPacket::Discard;
            }
            ZFILE => {
                if recv.file.is_none() {
                    recv.pending_packet = PendingPacket::FileMetadata;
                } else {
                    recv.pending_packet = PendingPacket::Discard;
                }
            }
            ZDATA => {
                if let Some(file) = &recv.file
                    && file.phase == RecvFilePhase::Open
                {
                    if u64::from(pos) == file.received_bytes {
                        recv.pending_packet = PendingPacket::FileData;
                        self.retry_deadline = None;
                    } else {
                        let cur = file.received_bytes as u32;
                        self.output.extend(encode_hex_header(ZRPOS, &with_pos(cur)));
                        recv.pending_packet = PendingPacket::Discard;
                        self.retry_deadline = Some(now + RETRY_INTERVAL);
                    }
                } else {
                    recv.pending_packet = PendingPacket::Discard;
                }
            }
            ZEOF => {
                recv.pending_packet = PendingPacket::None;
                let check = match &recv.file {
                    Some(file) if file.phase == RecvFilePhase::Open => {
                        Some((file.received_bytes, file.expected_size))
                    }
                    _ => None,
                };
                if let Some((received, expected)) = check {
                    if u64::from(pos) != received {
                        self.output
                            .extend(encode_hex_header(ZRPOS, &with_pos(received as u32)));
                        self.retry_deadline = Some(now + RETRY_INTERVAL);
                        return;
                    }
                    if let Some(expected) = expected
                        && expected != received
                    {
                        self.abort(
                            AbortReason::ProtocolError(
                                t("The downloaded file ended before its declared size").into(),
                            ),
                            now,
                        );
                        return;
                    }
                    self.begin_commit_download_file();
                }
            }
            ZFIN => {
                recv.pending_packet = PendingPacket::None;
                if recv.file.is_some() {
                    self.abort(
                        AbortReason::ProtocolError(
                            t("The remote side ended the transfer before finishing the file")
                                .into(),
                        ),
                        now,
                    );
                    return;
                }
                self.output.extend(encode_hex_header(ZFIN, &with_pos(0)));
                if let State::Receiving(recv) = &mut self.state {
                    recv.wait_oo = Some((now + OO_TIMEOUT, 0));
                }
                self.retry_deadline = None;
                self.touch(now);
            }
            ZSKIP => {}
            // The sender could not parse something; ask for the current file again.
            ZNAK if recv.file.is_none() => self.send_zrinit(),
            _ => {}
        }
    }

    fn subpacket(&mut self, data: Vec<u8>, end: u8, crc_ok: bool, now: Instant) {
        if self.direction != Direction::Download {
            return;
        }
        let kind = match &mut self.state {
            State::Receiving(recv) => {
                let current = recv.pending_packet;
                match current {
                    PendingPacket::FileMetadata | PendingPacket::SenderInit => {
                        recv.pending_packet = PendingPacket::None;
                    }
                    PendingPacket::Discard if matches!(end, ZCRCE | ZCRCW) => {
                        recv.pending_packet = PendingPacket::None;
                    }
                    _ => {}
                }
                current
            }
            _ => return,
        };
        match kind {
            PendingPacket::None | PendingPacket::Discard => {}
            PendingPacket::SenderInit => {
                let reply = if crc_ok { ZACK } else { ZNAK };
                self.output.extend(encode_hex_header(reply, &with_pos(0)));
            }
            PendingPacket::FileMetadata => {
                if !crc_ok {
                    self.output.extend(encode_hex_header(ZNAK, &with_pos(0)));
                    self.retry_deadline = Some(now + RETRY_INTERVAL);
                    return;
                }
                self.open_download_file(&data, now);
            }
            PendingPacket::FileData => {
                self.recv_file_data(data, end, crc_ok, now);
            }
        }
    }

    fn recv_file_data(&mut self, data: Vec<u8>, end: u8, crc_ok: bool, now: Instant) {
        let info = match &self.state {
            State::Receiving(recv) => match &recv.file {
                Some(file) if file.phase == RecvFilePhase::Open => {
                    Some((file.received_bytes, file.expected_size))
                }
                _ => None,
            },
            _ => None,
        };
        let Some((cur_bytes, expected_size)) = info else {
            return;
        };
        if !crc_ok {
            if let State::Receiving(recv) = &mut self.state {
                recv.pending_packet = PendingPacket::Discard;
            }
            self.output
                .extend(encode_hex_header(ZRPOS, &with_pos(cur_bytes as u32)));
            self.retry_deadline = Some(now + RETRY_INTERVAL);
            return;
        }
        let next_bytes = cur_bytes.saturating_add(data.len() as u64);
        if next_bytes >= 1 << 32 {
            self.abort(
                AbortReason::ProtocolError(
                    t("ZMODEM cannot receive files of 4 GiB or more; use the SFTP file manager")
                        .into(),
                ),
                now,
            );
            return;
        }
        if let Some(expected) = expected_size
            && next_bytes > expected
        {
            self.abort(
                AbortReason::ProtocolError(
                    t("The downloaded file exceeded its declared size").into(),
                ),
                now,
            );
            return;
        }
        let immediate_ack = {
            let State::Receiving(recv) = &mut self.state else {
                return;
            };
            if matches!(end, ZCRCE | ZCRCW) {
                recv.pending_packet = PendingPacket::None;
            }
            let Some(file) = &mut recv.file else {
                return;
            };
            if !data.is_empty() {
                file.received_bytes = next_bytes;
                file.in_flight_writes += 1;
                file.in_flight_bytes = file.in_flight_bytes.saturating_add(data.len());
                self.io_requests.push(IoRequest::WritePart { data });
                self.retry_deadline = None;
            }
            match end {
                ZCRCQ | ZCRCW => {
                    let is_crcw = end == ZCRCW;
                    if file.in_flight_writes == 0 {
                        Some((file.received_bytes, is_crcw))
                    } else {
                        if let Some((last_pos, last_crcw)) = file.pending_acks.back_mut()
                            && *last_pos == file.received_bytes
                        {
                            // Coalesce repeated ACK requests at the same offset while preserving
                            // ZCRCW wait semantics.
                            *last_crcw |= is_crcw;
                        } else if file.pending_acks.len() < MAX_PENDING_ACKS {
                            file.pending_acks.push_back((file.received_bytes, is_crcw));
                        }
                        None
                    }
                }
                ZCRCE => {
                    self.retry_deadline = Some(now + RETRY_INTERVAL);
                    None
                }
                _ => None,
            }
        };
        if let Some((ack_pos, is_crcw)) = immediate_ack {
            self.output
                .extend(encode_hex_header(ZACK, &with_pos(ack_pos as u32)));
            self.retry_deadline = is_crcw.then_some(now + RETRY_INTERVAL);
        }
    }

    fn open_download_file(&mut self, payload: &[u8], now: Instant) {
        let (raw_name, meta) = split_file_header(payload);
        let Some(name) = name::sanitize(&raw_name) else {
            self.skipped += 1;
            self.touch(now);
            self.output.extend(encode_hex_header(ZSKIP, &with_pos(0)));
            return;
        };
        let parsed = parse_meta(meta);
        if let Some(size) = parsed.size
            && size >= 1 << 32
        {
            self.abort(
                AbortReason::ProtocolError(
                    t("ZMODEM cannot receive files of 4 GiB or more; use the SFTP file manager")
                        .into(),
                ),
                now,
            );
            return;
        }
        let State::Receiving(recv) = &mut self.state else {
            return;
        };
        let part = name::part_path(&recv.dir, &name);
        recv.file = Some(RecvFile {
            name: name.clone(),
            part: part.clone(),
            expected_size: parsed.size,
            received_bytes: 0,
            written_bytes: 0,
            in_flight_writes: 0,
            in_flight_bytes: 0,
            phase: RecvFilePhase::Opening,
            commit_sent: false,
            pending_acks: VecDeque::new(),
        });
        recv.pending_packet = PendingPacket::None;
        self.file_name = name;
        self.file_index += 1;
        self.transferred = 0;
        self.file_total = parsed.size;
        self.progress_dirty = true;
        self.retry_deadline = None;
        self.io_requests.push(IoRequest::CreatePart { part });
    }

    fn begin_commit_download_file(&mut self) {
        let commit = match &mut self.state {
            State::Receiving(recv) => {
                recv.pending_packet = PendingPacket::None;
                let Some(file) = &mut recv.file else {
                    return;
                };
                file.phase = RecvFilePhase::Committing;
                if file.in_flight_writes == 0 && !file.commit_sent {
                    file.commit_sent = true;
                    Some((recv.dir.clone(), file.name.clone(), file.part.clone()))
                } else {
                    None
                }
            }
            _ => None,
        };
        if let Some((dir, name, part)) = commit {
            self.retry_deadline = None;
            self.io_requests
                .push(IoRequest::CommitPart { dir, name, part });
        }
    }

    fn send_zrinit(&mut self) {
        let flags = CANFDX | CANOVIO | CANFC32;
        let hdr = [0, 0, 0, flags];
        self.output.extend(encode_hex_header(ZRINIT, &hdr));
    }

    // ----- Sender (remote rz) -----

    fn upload_restart(&mut self, pos: u64, with_header: bool, first_crcw: bool, now: Instant) {
        let prepared = if let State::Send(send) = &mut self.state {
            if let Some(file) = &mut send.current {
                if pos > file.size {
                    Err(t("The remote side asked for a position past the file").to_owned())
                } else {
                    file.offset = pos;
                    file.confirmed = pos;
                    send.first_after_sync = first_crcw;
                    send.window_left = send.window;
                    send.read_in_flight = false;
                    send.stage = SendStage::Data;
                    Ok(with_header.then_some((pos, send.use_crc32, send.esc_ctrl)))
                }
            } else {
                Ok(None)
            }
        } else {
            Ok(None)
        };
        match prepared {
            Ok(Some((offset, crc32, esc))) => {
                self.output.extend(encode_bin_header(
                    ZDATA,
                    &with_pos(offset as u32),
                    crc32,
                    esc,
                ));
            }
            Ok(None) => {}
            Err(e) => {
                self.abort(AbortReason::ProtocolError(e), now);
                return;
            }
        }
        self.retry_deadline = None;
    }

    fn send_header(&mut self, header: Header, now: Instant) {
        if matches!(
            self.state,
            State::AwaitingUploadFiles { .. } | State::PreparingUpload { .. }
        ) {
            match header.ty {
                ZRINIT => {
                    if let State::AwaitingUploadFiles {
                        rx_buf,
                        esc_ctrl,
                        use_crc32,
                    }
                    | State::PreparingUpload {
                        rx_buf,
                        esc_ctrl,
                        use_crc32,
                    } = &mut self.state
                    {
                        let flags = header.hdr[3];
                        *use_crc32 = flags & CANFC32 != 0;
                        *esc_ctrl = flags & ESCCTL != 0;
                        *rx_buf = usize::from(header.hdr[0]) | (usize::from(header.hdr[1]) << 8);
                    }
                }
                ZCAN | ZABORT => self.abort(AbortReason::RemoteCancelled, now),
                _ => {}
            }
            return;
        }
        let pos = u64::from(pos_of(&header.hdr));
        match header.ty {
            ZCAN | ZABORT => self.abort(AbortReason::RemoteCancelled, now),
            ZFERR => self.abort(
                AbortReason::ProtocolError(t("The remote side could not write the file").into()),
                now,
            ),
            ZFIN => {
                let wait_fin = matches!(
                    &self.state,
                    State::Send(send) if matches!(send.stage, SendStage::WaitFin)
                );
                if wait_fin {
                    self.output.extend_from_slice(b"OO");
                    if let State::Send(send) = &mut self.state {
                        send.stage = SendStage::DrainFinTail {
                            until: now + FIN_TAIL_TIMEOUT,
                        };
                    }
                    self.retry_deadline = None;
                } else if !matches!(
                    self.state,
                    State::AwaitingUploadFiles { .. }
                        | State::PreparingUpload { .. }
                        | State::Done
                        | State::Cancelling { .. }
                ) {
                    self.abort(AbortReason::RemoteCancelled, now);
                }
            }
            ZACK => {
                let info = if let State::Send(send) = &self.state {
                    if let SendStage::WaitAck { restart_header } = send.stage
                        && let Some(file) = &send.current
                    {
                        Some((pos, file.offset, file.high_water, restart_header))
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some((pos, offset, high_water, restart_header)) = info {
                    if pos > offset {
                        return;
                    }
                    let advanced = pos > high_water;
                    if advanced {
                        if let State::Send(send) = &mut self.state
                            && let Some(file) = &mut send.current
                        {
                            file.high_water = pos;
                        }
                        self.touch(now);
                    }
                    if pos < offset {
                        self.upload_restart(pos, true, true, now);
                    } else {
                        if let State::Send(send) = &mut self.state
                            && let Some(file) = &mut send.current
                        {
                            file.confirmed = pos;
                        }
                        if restart_header {
                            self.upload_restart(offset, true, false, now);
                        } else if let State::Send(send) = &mut self.state {
                            send.window_left = send.window;
                            send.stage = SendStage::Data;
                            self.retry_deadline = None;
                        }
                    }
                }
            }
            ZRPOS => {
                let info = if let State::Send(send) = &self.state {
                    if matches!(
                        send.stage,
                        SendStage::WaitFileResp
                            | SendStage::Data
                            | SendStage::WaitAck { .. }
                            | SendStage::WaitEofResp
                    ) {
                        let was_wait_file = matches!(send.stage, SendStage::WaitFileResp);
                        send.current
                            .as_ref()
                            .map(|file| (file.high_water, file.size, was_wait_file))
                    } else {
                        None
                    }
                } else {
                    None
                };
                let Some((high_water, size, was_wait_file)) = info else {
                    return;
                };
                if pos > size {
                    self.abort(
                        AbortReason::ProtocolError(
                            t("The remote side asked for a position past the file").into(),
                        ),
                        now,
                    );
                    return;
                }
                let advanced = pos > high_water;
                if advanced
                    && let State::Send(send) = &mut self.state
                    && let Some(file) = &mut send.current
                {
                    file.high_water = pos;
                }
                self.upload_restart(pos, true, true, now);
                if advanced || was_wait_file {
                    self.touch(now);
                }
            }
            ZSKIP => {
                let skip = matches!(
                    &self.state,
                    State::Send(send)
                        if matches!(
                            send.stage,
                            SendStage::WaitFileResp
                                | SendStage::Data
                                | SendStage::WaitAck { .. }
                                | SendStage::WaitEofResp
                        )
                );
                if skip {
                    self.skipped += 1;
                    self.finish_current_upload(now);
                }
            }
            ZRINIT => {
                let uploaded = match &self.state {
                    State::Send(send) if matches!(send.stage, SendStage::WaitEofResp) => send
                        .current
                        .as_ref()
                        .map(|file| (file.size, file.path.clone())),
                    _ => None,
                };
                if let Some((size, path)) = uploaded {
                    self.completed += 1;
                    self.total_bytes += size;
                    self.paths.push(path);
                    self.finish_current_upload(now);
                }
            }
            _ => {}
        }
    }

    fn finish_current_upload(&mut self, now: Instant) {
        self.touch(now);
        self.progress_dirty = true;
        self.start_next_upload(now);
    }

    fn start_next_upload(&mut self, now: Instant) {
        let next = if let State::Send(send) = &mut self.state {
            send.current = None;
            send.window_left = send.window;
            send.first_after_sync = true;
            send.read_in_flight = false;
            send.queue.pop_front()
        } else {
            return;
        };
        let Some(next) = next else {
            self.io_requests.push(IoRequest::CloseUpload);
            if let State::Send(send) = &mut self.state {
                send.stage = SendStage::WaitFin;
            }
            self.retry_deadline = Some(now + RETRY_INTERVAL);
            self.output.extend(encode_hex_header(ZFIN, &with_pos(0)));
            return;
        };
        let (path, name, size, mtime, mode) = (
            next.path.clone(),
            next.name.clone(),
            next.size,
            next.mtime,
            next.mode,
        );
        if let State::Send(send) = &mut self.state {
            send.current = Some(SendFile {
                path: path.clone(),
                name: name.clone(),
                size,
                mtime,
                mode,
                offset: 0,
                confirmed: 0,
                high_water: 0,
            });
            send.stage = SendStage::OpeningFile;
        }
        self.file_index += 1;
        self.file_name = name;
        self.transferred = 0;
        self.file_total = Some(size);
        self.progress_dirty = true;
        self.retry_deadline = None;
        self.io_requests.push(IoRequest::OpenUpload { path });
    }

    fn send_zfile(&mut self) {
        let State::Send(send) = &self.state else {
            return;
        };
        let Some(current) = &send.current else {
            return;
        };
        let mut payload = Vec::with_capacity(current.name.len() + 80);
        payload.extend_from_slice(current.name.as_bytes());
        payload.push(0);
        let total_left: u64 = send.queue.iter().map(|f| f.size).sum();
        let meta = format!(
            "{} {:o} {:o} {} {}",
            current.size,
            current.mtime,
            current.mode,
            send.queue.len(),
            total_left
        );
        payload.extend_from_slice(meta.as_bytes());
        payload.push(0);
        let hdr = [0, 0, 0, ZCBIN];
        self.output.extend(encode_bin_header(
            ZFILE,
            &hdr,
            send.use_crc32,
            send.esc_ctrl,
        ));
        self.output.extend(encode_subpacket(
            &payload,
            ZCRCW,
            send.use_crc32,
            send.esc_ctrl,
        ));
    }

    fn emit_upload_chunk(&mut self, data: Vec<u8>, now: Instant) {
        let State::Send(send) = &mut self.state else {
            return;
        };
        let Some(file) = &mut send.current else {
            return;
        };
        let eof = file.offset + data.len() as u64 >= file.size;
        let end = if eof {
            ZCRCE
        } else if send.first_after_sync {
            send.first_after_sync = false;
            ZCRCW
        } else if send.window > 0 && data.len() >= send.window_left {
            send.window_left = send.window;
            ZCRCQ
        } else {
            if send.window > 0 {
                send.window_left = send.window_left.saturating_sub(data.len());
            }
            ZCRCG
        };
        let packet = encode_subpacket(&data, end, send.use_crc32, send.esc_ctrl);
        let written = data.len();
        file.offset += written as u64;
        let offset = file.offset;
        let use_crc32 = send.use_crc32;
        let esc_ctrl = send.esc_ctrl;
        self.output.extend(packet);
        self.transferred = offset;
        self.progress_dirty = true;
        match end {
            ZCRCE => {
                self.output.extend(encode_bin_header(
                    ZEOF,
                    &with_pos(offset as u32),
                    use_crc32,
                    esc_ctrl,
                ));
                self.retry_deadline = Some(now + RETRY_INTERVAL);
                send.stage = SendStage::WaitEofResp;
            }
            ZCRCW => {
                self.retry_deadline = Some(now + RETRY_INTERVAL);
                send.stage = SendStage::WaitAck {
                    restart_header: true,
                };
            }
            ZCRCQ => {
                self.retry_deadline = Some(now + RETRY_INTERVAL);
                send.stage = SendStage::WaitAck {
                    restart_header: false,
                };
            }
            _ => {}
        }
    }

    // ----- Shared end and abort handling -----

    fn finish(&mut self, now: Instant) {
        if matches!(self.state, State::Done) {
            return;
        }
        self.request_io_cleanup();
        let duration = self
            .started
            .map_or(Duration::ZERO, |start| now.saturating_duration_since(start));
        self.events.push(Event::Finished(TransferSummary {
            protocol: ModemKind::Zmodem,
            direction: self.direction,
            completed: self.completed,
            skipped: self.skipped,
            total_bytes: self.total_bytes,
            duration,
            paths: std::mem::take(&mut self.paths),
            skipped_details: std::mem::take(&mut self.skipped_details),
        }));
        self.state = State::Done;
        self.retry_deadline = None;
    }

    fn abort(&mut self, reason: AbortReason, now: Instant) {
        if matches!(self.state, State::Done) {
            return;
        }
        self.cancelled.store(true, Ordering::SeqCst);
        let drain_output = matches!(
            self.state,
            State::CheckingDir
                | State::Receiving(_)
                | State::PreparingUpload { .. }
                | State::Send(_)
        ) || matches!(
            reason,
            AbortReason::ProtocolError(_) | AbortReason::IdleTimeout
        );
        self.request_io_cleanup();
        if !matches!(reason, AbortReason::Disconnected) {
            self.output.extend_from_slice(&[0x18; 8]);
            self.output.extend_from_slice(&[0x08; 10]);
            self.output.extend_from_slice(b"\r\n");
        }
        let disconnected = matches!(reason, AbortReason::Disconnected);
        self.finished_reason = Some(reason.clone());
        // Drop any unsent dialog request if the transfer aborted before the UI saw it.
        self.events.retain(|e| {
            !matches!(
                e,
                Event::PickDownloadDir { .. }
                    | Event::PickUploadFiles { .. }
                    | Event::PickDownloadFile { .. }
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

    fn request_io_cleanup(&mut self) {
        match &mut self.state {
            State::CheckingDir | State::Receiving(_) => {
                // Drop any queued download writes or commits that have not been dispatched yet
                // so an aborted transfer can never publish a file afterwards.
                self.io_requests.retain(|r| {
                    !matches!(
                        r,
                        IoRequest::CheckDir { .. }
                            | IoRequest::CreatePart { .. }
                            | IoRequest::WritePart { .. }
                            | IoRequest::CommitPart { .. }
                    )
                });
                self.io_requests.push(IoRequest::AbortDownload);
                if let State::Receiving(recv) = &mut self.state {
                    recv.file = None;
                    recv.pending_packet = PendingPacket::None;
                    recv.wait_oo = None;
                }
            }
            State::PreparingUpload { .. } | State::Send(_) => {
                self.io_requests.retain(|r| {
                    !matches!(
                        r,
                        IoRequest::PrepareUploads { .. }
                            | IoRequest::OpenUpload { .. }
                            | IoRequest::ReadUpload { .. }
                    )
                });
                self.io_requests.push(IoRequest::CloseUpload);
                if let State::Send(send) = &mut self.state {
                    send.current = None;
                    send.queue.clear();
                    send.read_in_flight = false;
                }
            }
            _ => {}
        }
    }

    pub fn pump_budget(&self) -> usize {
        PUMP_BUDGET
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        // Ensure any in-flight CommitPart or write on a background I/O worker sees
        // cancellation if the Host is dropped on pane close or reconnect.
        self.cancelled.store(true, Ordering::SeqCst);
    }
}

fn split_file_header(payload: &[u8]) -> (Cow<'_, str>, &[u8]) {
    let end = payload
        .iter()
        .position(|&b| b == 0)
        .unwrap_or(payload.len());
    let name = String::from_utf8_lossy(&payload[..end]);
    let rest = payload.get(end + 1..).unwrap_or_default();
    let meta_end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
    (name, &rest[..meta_end])
}

struct Meta {
    size: Option<u64>,
}

fn parse_meta(meta: &[u8]) -> Meta {
    let text = std::str::from_utf8(meta).unwrap_or_default();
    let mut parts = text.split_whitespace();
    let size = parts.next().and_then(|s| s.parse::<u64>().ok());
    Meta { size }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Detector, DiskIo};

    fn theme_time() -> Instant {
        Instant::now()
    }

    /// Runs a sender and a receiver against each other over memory buffers.
    fn loop_files(files: &[(&str, &[u8])]) -> (TransferSummary, Vec<(String, Vec<u8>)>) {
        let src = tempfile::tempdir().unwrap();
        let dst = tempfile::tempdir().unwrap();
        let paths: Vec<PathBuf> = files
            .iter()
            .map(|(name, data)| {
                let p = src.path().join(name);
                std::fs::write(&p, data).unwrap();
                p
            })
            .collect();

        let now = theme_time();
        let trigger_rx = encode_hex_header(ZRQINIT, &with_pos(0));
        let trigger_tx = encode_hex_header(ZRINIT, &[0, 0, 0, CANFDX | CANOVIO | CANFC32]);

        let mut recv = Host::start(Direction::Download, 1, Duration::from_secs(120), now);
        let mut send = Host::start(Direction::Upload, 2, Duration::from_secs(120), now);
        let mut recv_io = DiskIo::new();
        let mut send_io = DiskIo::new();
        recv.receive(&trigger_rx, now);
        send.receive(&trigger_tx, now);
        recv.take_events();
        send.take_events();
        recv.choose_download_dir(1, Some(dst.path().to_path_buf()), now);
        send.choose_upload_files(2, Some(paths), now);
        recv_io.drive_sync(&mut recv, now);
        send_io.drive_sync(&mut send, now);

        let mut summary = None;
        let mut aborted = false;
        for _ in 0..2000 {
            let mut moved = false;
            for _ in 0..16 {
                let out = send.take_output();
                if !out.is_empty() {
                    recv.receive(&out, now);
                    recv_io.drive_sync(&mut recv, now);
                    moved = true;
                }
                let out = recv.take_output();
                if !out.is_empty() {
                    send.receive(&out, now);
                    send_io.drive_sync(&mut send, now);
                    moved = true;
                }
                send_io.drive_sync(&mut send, now);
                recv_io.drive_sync(&mut recv, now);
                send.tick(now);
                recv.tick(now);
                if !send.output.is_empty() || !recv.output.is_empty() {
                    moved = true;
                }
            }
            for e in send.take_events() {
                match e {
                    Event::Finished(s) => summary = Some(s),
                    Event::Aborted { reason, .. } => panic!("sender aborted: {reason:?}"),
                    _ => {}
                }
            }
            for e in recv.take_events() {
                if let Event::Aborted { reason, .. } = e {
                    eprintln!("receiver aborted: {reason:?}");
                    aborted = true;
                }
            }
            if aborted || (summary.is_some() && recv.is_done()) {
                break;
            }
            if !moved {
                if summary.is_some() {
                    recv.receive(b"OO", now);
                } else {
                    break;
                }
            }
        }
        assert!(summary.is_some(), "sender did not finish");
        assert!(
            recv.is_done(),
            "receiver did not finish: {:?}",
            recv.stage()
        );
        let mut got = Vec::new();
        for (name, _) in files {
            let target = dst.path().join(name);
            let data = std::fs::read(&target).unwrap_or_else(|e| panic!("{name}: {e}"));
            got.push((name.to_string(), data));
        }
        (summary.unwrap(), got)
    }

    #[test]
    fn a_single_file_downloads() {
        let data: Vec<u8> = (0..=255).cycle().take(5000).collect();
        let (summary, got) = loop_files(&[("a.bin", &data)]);
        assert_eq!(summary.completed, 1);
        assert_eq!(summary.total_bytes, data.len() as u64);
        assert_eq!(summary.paths.len(), 1);
        assert!(summary.paths[0].ends_with("a.bin"));
        assert_eq!(got[0].1, data);
    }

    #[test]
    fn several_files_including_empty_and_utf8_download() {
        let files: [(&str, &[u8]); 3] = [
            ("empty.txt", b""),
            ("中文 名.txt", "你好 zmodem".as_bytes()),
            ("big.log", &vec![0x55u8; 5000]),
        ];
        let (summary, got) = loop_files(&files);
        assert_eq!(summary.completed, 3);
        assert_eq!(summary.paths.len(), files.len());
        for ((name, data), (got_name, got_data)) in files.iter().zip(got) {
            assert_eq!(*name, got_name);
            assert_eq!(*data, got_data);
        }
    }

    #[test]
    fn detector_ignores_broken_crc_and_accepts_split_triggers() {
        let mut d = Detector::new();
        let mut pass = Vec::new();
        let bad = b"**\x18B00000000000001\r\n";
        assert!(d.feed(bad, &mut pass).is_none());
        assert_eq!(pass, bad);

        let good = encode_hex_header(ZRQINIT, &with_pos(0));
        pass.clear();
        let mut trigger = None;
        for &b in &good {
            if trigger.is_none() {
                trigger = d.feed(&[b], &mut pass);
            }
        }
        let trigger = trigger.expect("trigger");
        assert_eq!(trigger.direction, Direction::Download);
        assert_eq!(pass, b"**");
        assert!(good.starts_with(&trigger.bytes[..18]));
    }

    #[test]
    fn crc_error_discards_following_subpackets_until_matching_zdata_retransmit() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let mut io = DiskIo::new();
        let mut host = Host::start(Direction::Download, 1, Duration::from_secs(120), now);
        host.receive(&encode_hex_header(ZRQINIT, &with_pos(0)), now);
        host.choose_download_dir(1, Some(dir.path().to_path_buf()), now);
        io.drive_sync(&mut host, now);

        let mut payload = b"crc.bin\0".to_vec();
        payload.extend_from_slice(b"6 0 644 0 0\0");
        host.receive(&encode_hex_header(ZFILE, &[0, 0, 0, ZCBIN]), now);
        host.receive(&encode_subpacket(&payload, ZCRCW, false, false), now);
        io.drive_sync(&mut host, now);
        let _ = host.take_output();

        // Stream ZDATA(0) + corrupted "abc" + valid in-flight "def".
        host.receive(&encode_hex_header(ZDATA, &with_pos(0)), now);
        let mut bad = encode_subpacket(b"abc", ZCRCG, false, false);
        bad[0] ^= 0xff; // corrupt data byte so CRC fails
        let good_inflight = encode_subpacket(b"def", ZCRCG, false, false);
        let mut stream = bad;
        stream.extend_from_slice(&good_inflight);
        host.receive(&stream, now);
        io.drive_sync(&mut host, now);

        // Offset MUST stay 0 and receiver must have asked for ZRPOS(0).
        assert_eq!(host.snapshot(now).transferred_bytes, 0);
        let out = host.take_output();
        let mut p = Parser::new();
        assert!(
            p.feed(&out).iter().any(|e| matches!(
                e,
                ParseEvent::Header(Header { ty: ZRPOS, hdr, .. }) if pos_of(hdr) == 0
            )),
            "{out:?}"
        );

        // Now sender retransmits cleanly from offset 0.
        host.receive(&encode_hex_header(ZDATA, &with_pos(0)), now);
        host.receive(&encode_subpacket(b"abc", ZCRCG, false, false), now);
        host.receive(&encode_subpacket(b"def", ZCRCE, false, false), now);
        host.receive(&encode_hex_header(ZEOF, &with_pos(6)), now);
        io.drive_sync(&mut host, now);
        host.receive(&encode_hex_header(ZFIN, &with_pos(0)), now);
        let _ = host.receive(b"OO", now);
        assert!(host.is_done());
        assert_eq!(
            std::fs::read(dir.path().join("crc.bin")).unwrap(),
            b"abcdef"
        );
    }

    #[test]
    fn truncated_or_oversized_download_is_rejected_and_cleaned_up() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let mut io = DiskIo::new();

        // Case 1: ZFILE declares 6 bytes, sender only sends 3 bytes + ZEOF(3).
        let mut host = Host::start(Direction::Download, 1, Duration::from_secs(120), now);
        host.receive(&encode_hex_header(ZRQINIT, &with_pos(0)), now);
        host.choose_download_dir(1, Some(dir.path().to_path_buf()), now);
        io.drive_sync(&mut host, now);
        let mut payload = b"short.bin\0".to_vec();
        payload.extend_from_slice(b"6 0 644 0 0\0");
        host.receive(&encode_hex_header(ZFILE, &[0, 0, 0, ZCBIN]), now);
        host.receive(&encode_subpacket(&payload, ZCRCW, false, false), now);
        io.drive_sync(&mut host, now);
        host.receive(&encode_hex_header(ZDATA, &with_pos(0)), now);
        host.receive(&encode_subpacket(b"abc", ZCRCE, false, false), now);
        host.receive(&encode_hex_header(ZEOF, &with_pos(3)), now);
        io.drive_sync(&mut host, now);
        let events = host.take_events();
        assert!(
            events.iter().any(|e| matches!(
                e,
                Event::Aborted {
                    reason: AbortReason::ProtocolError(_),
                    ..
                }
            )),
            "{events:?}"
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);

        // Case 2: ZFILE declares 3 bytes, sender sends 5 bytes.
        let mut host = Host::start(Direction::Download, 2, Duration::from_secs(120), now);
        host.receive(&encode_hex_header(ZRQINIT, &with_pos(0)), now);
        host.choose_download_dir(2, Some(dir.path().to_path_buf()), now);
        io.drive_sync(&mut host, now);
        let mut payload = b"long.bin\0".to_vec();
        payload.extend_from_slice(b"3 0 644 0 0\0");
        host.receive(&encode_hex_header(ZFILE, &[0, 0, 0, ZCBIN]), now);
        host.receive(&encode_subpacket(&payload, ZCRCW, false, false), now);
        io.drive_sync(&mut host, now);
        host.receive(&encode_hex_header(ZDATA, &with_pos(0)), now);
        host.receive(&encode_subpacket(b"abcde", ZCRCE, false, false), now);
        io.drive_sync(&mut host, now);
        let events = host.take_events();
        assert!(
            events.iter().any(|e| matches!(
                e,
                Event::Aborted {
                    reason: AbortReason::ProtocolError(_),
                    ..
                }
            )),
            "{events:?}"
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn zfin_oo_and_shell_prompt_in_same_chunk_returns_prompt() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let mut io = DiskIo::new();
        let mut host = Host::start(Direction::Download, 1, Duration::from_secs(120), now);
        host.receive(&encode_hex_header(ZRQINIT, &with_pos(0)), now);
        host.choose_download_dir(1, Some(dir.path().to_path_buf()), now);
        io.drive_sync(&mut host, now);
        let mut payload = b"sticky.bin\0".to_vec();
        payload.extend_from_slice(b"5 0 644 0 0\0");
        host.receive(&encode_hex_header(ZFILE, &[0, 0, 0, ZCBIN]), now);
        host.receive(&encode_subpacket(&payload, ZCRCW, false, false), now);
        io.drive_sync(&mut host, now);
        host.receive(&encode_hex_header(ZDATA, &with_pos(0)), now);
        host.receive(&encode_subpacket(b"hello", ZCRCE, false, false), now);
        host.receive(&encode_hex_header(ZEOF, &with_pos(5)), now);
        io.drive_sync(&mut host, now);

        let mut sticky = encode_hex_header(ZFIN, &with_pos(0));
        sticky.extend_from_slice(b"OO$ ");
        let rest = host.receive(&sticky, now);
        assert_eq!(rest, b"$ ");
        assert!(host.is_done());
        assert_eq!(
            std::fs::read(dir.path().join("sticky.bin")).unwrap(),
            b"hello"
        );
    }

    #[test]
    fn zsinit_and_other_subpackets_are_isolated_from_file_data() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let mut io = DiskIo::new();
        let mut host = Host::start(Direction::Download, 1, Duration::from_secs(120), now);
        host.receive(&encode_hex_header(ZRQINIT, &with_pos(0)), now);
        host.choose_download_dir(1, Some(dir.path().to_path_buf()), now);
        io.drive_sync(&mut host, now);
        let _ = host.take_output();

        // ZSINIT + subpacket must be acknowledged with ZACK(0).
        host.receive(&encode_hex_header(ZSINIT, &[0, 0, 0, 0]), now);
        host.receive(&encode_subpacket(b"\0", ZCRCW, false, false), now);
        let out = host.take_output();
        let mut p = Parser::new();
        assert!(
            p.feed(&out)
                .iter()
                .any(|e| matches!(e, ParseEvent::Header(Header { ty: ZACK, .. }))),
            "{out:?}"
        );

        // Open a file, then send a stray ZSTDERR subpacket; it must NOT be written to the file.
        let mut payload = b"clean.bin\0".to_vec();
        payload.extend_from_slice(b"5 0 644 0 0\0");
        host.receive(&encode_hex_header(ZFILE, &[0, 0, 0, ZCBIN]), now);
        host.receive(&encode_subpacket(&payload, ZCRCW, false, false), now);
        io.drive_sync(&mut host, now);

        host.receive(&encode_hex_header(ZSTDERR, &with_pos(0)), now);
        host.receive(&encode_subpacket(b"noise", ZCRCW, false, false), now);
        io.drive_sync(&mut host, now);
        assert_eq!(host.snapshot(now).transferred_bytes, 0);

        host.receive(&encode_hex_header(ZDATA, &with_pos(0)), now);
        host.receive(&encode_subpacket(b"hello", ZCRCE, false, false), now);
        host.receive(&encode_hex_header(ZEOF, &with_pos(5)), now);
        io.drive_sync(&mut host, now);
        host.receive(&encode_hex_header(ZFIN, &with_pos(0)), now);
        let _ = host.receive(b"OO", now);
        assert_eq!(
            std::fs::read(dir.path().join("clean.bin")).unwrap(),
            b"hello"
        );
    }

    #[test]
    fn unreadable_upload_files_are_counted_as_skipped_with_reasons() {
        let now = Instant::now();
        let src = tempfile::tempdir().unwrap();
        let good = src.path().join("good.txt");
        let missing = src.path().join("missing.txt");
        let subdir = src.path().join("folder");
        std::fs::write(&good, b"ok").unwrap();
        std::fs::create_dir(&subdir).unwrap();

        let mut io = DiskIo::new();
        let mut host = Host::start(Direction::Upload, 1, Duration::from_secs(120), now);
        let _ = host.take_events();
        host.receive(
            &encode_hex_header(ZRINIT, &[0, 0, 0, CANFDX | CANOVIO | CANFC32]),
            now,
        );
        host.choose_upload_files(1, Some(vec![good.clone(), missing, subdir]), now);
        io.drive_sync(&mut host, now);
        host.receive(&encode_hex_header(ZRPOS, &with_pos(0)), now);
        io.drive_sync(&mut host, now);
        host.receive(
            &encode_hex_header(ZRINIT, &[0, 0, 0, CANFDX | CANOVIO | CANFC32]),
            now,
        );
        io.drive_sync(&mut host, now);
        host.receive(&encode_hex_header(ZFIN, &with_pos(0)), now);
        let summary = host
            .take_events()
            .into_iter()
            .find_map(|e| match e {
                Event::Finished(s) => Some(s),
                _ => None,
            })
            .expect("finished");
        assert_eq!(summary.completed, 1);
        assert_eq!(summary.skipped, 2);
        assert_eq!(summary.skipped_details.len(), 2);
        assert_eq!(summary.paths, vec![good]);
    }

    #[test]
    fn stalled_disk_io_still_triggers_idle_timeout() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let mut host = Host::start(Direction::Download, 1, Duration::from_secs(120), now);
        host.receive(&encode_hex_header(ZRQINIT, &with_pos(0)), now);
        let _ = host.take_events();
        host.choose_download_dir(1, Some(dir.path().to_path_buf()), now);
        // Simulate a hung NFS mount: CheckDir request is never answered.
        assert_eq!(host.take_io_requests().len(), 1);
        host.tick(now + Duration::from_secs(119));
        assert!(!host.is_done());
        host.tick(now + Duration::from_secs(120));
        let events = host.take_events();
        assert!(events.iter().any(|e| matches!(
            e,
            Event::Aborted {
                reason: AbortReason::IdleTimeout,
                ..
            }
        )));
    }

    #[test]
    fn idle_timeout_cancels_and_leaves_no_part_file() {
        let dir = tempfile::tempdir().unwrap();
        let now = Instant::now();
        let mut io = DiskIo::new();
        let mut host = Host::start(Direction::Download, 7, Duration::from_secs(120), now);
        host.receive(&encode_hex_header(ZRQINIT, &with_pos(0)), now);
        host.take_events();
        host.choose_download_dir(7, Some(dir.path().to_path_buf()), now);
        io.drive_sync(&mut host, now);
        // 119s still alive, 120s timed out.
        host.tick(now + Duration::from_secs(119));
        assert!(!host.is_done());
        host.tick(now + Duration::from_secs(120));
        io.drive_sync(&mut host, now + Duration::from_secs(120));
        let aborted = host.take_events();
        assert!(matches!(
            aborted.first(),
            Some(Event::Aborted {
                reason: AbortReason::IdleTimeout,
                ..
            })
        ));
        let out = host.take_output();
        assert!(out.windows(8).any(|w| w == [0x18; 8]));
        host.tick(now + Duration::from_secs(120) + CANCEL_DRAIN);
        assert!(host.is_done());
    }

    #[test]
    fn slow_progress_keeps_a_transfer_alive() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let mut io = DiskIo::new();
        let mut host = Host::start(Direction::Download, 1, Duration::from_secs(120), now);
        host.receive(&encode_hex_header(ZRQINIT, &with_pos(0)), now);
        host.choose_download_dir(1, Some(dir.path().to_path_buf()), now);
        io.drive_sync(&mut host, now);
        let mut payload = b"slow.bin\0".to_vec();
        payload.extend_from_slice(b"10 0 644 0 0\0");
        host.receive(&encode_hex_header(ZFILE, &[0, 0, 0, ZCBIN]), now);
        host.receive(&encode_subpacket(&payload, ZCRCW, false, false), now);
        io.drive_sync(&mut host, now);
        host.take_output();
        host.receive(&encode_hex_header(ZDATA, &with_pos(0)), now);
        let mut t = now;
        for i in 0..10 {
            t += Duration::from_secs(59);
            host.tick(t);
            assert!(!host.is_done(), "timed out at {}s", i * 59);
            host.receive(&encode_subpacket(b"x", ZCRCG, false, false), t);
            io.drive_sync(&mut host, t);
        }
        // Duplicate triggers must not keep a dead transfer alive either.
        t += Duration::from_secs(30);
        host.receive(&encode_hex_header(ZRQINIT, &with_pos(0)), t);
        t += Duration::from_secs(90);
        host.tick(t);
        let events = host.take_events();
        assert!(
            events.iter().any(|e| matches!(
                e,
                Event::Aborted {
                    reason: AbortReason::IdleTimeout,
                    ..
                }
            )),
            "{events:?}"
        );
    }

    #[test]
    fn disconnect_after_cancel_does_not_abort_twice() {
        let now = Instant::now();
        let mut host = Host::start(Direction::Download, 1, Duration::from_secs(120), now);
        let _ = host.take_events();
        host.cancel(Some(1), now);
        let first = host.take_events();
        assert_eq!(first.len(), 1);
        assert!(matches!(
            first[0],
            Event::Aborted {
                reason: AbortReason::UserCancelled,
                ..
            }
        ));
        // The stream ends while the cancel is still draining.
        host.disconnect();
        assert!(host.take_events().is_empty());
    }

    #[test]
    fn final_prompt_after_oo_is_handed_back() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let mut io = DiskIo::new();
        let mut host = Host::start(Direction::Download, 1, Duration::from_secs(120), now);
        host.receive(&encode_hex_header(ZRQINIT, &with_pos(0)), now);
        host.choose_download_dir(1, Some(dir.path().to_path_buf()), now);
        io.drive_sync(&mut host, now);
        let mut payload = b"tail.bin\0".to_vec();
        payload.extend_from_slice(b"5 0 644 0 0\0");
        host.receive(&encode_hex_header(ZFILE, &[0, 0, 0, ZCBIN]), now);
        host.receive(&encode_subpacket(&payload, ZCRCW, false, false), now);
        io.drive_sync(&mut host, now);
        host.receive(&encode_hex_header(ZDATA, &with_pos(0)), now);
        host.receive(&encode_subpacket(b"hello", ZCRCE, false, false), now);
        host.receive(&encode_hex_header(ZEOF, &with_pos(5)), now);
        io.drive_sync(&mut host, now);
        host.receive(&encode_hex_header(ZFIN, &with_pos(0)), now);
        let later = now + Duration::from_secs(2);
        let rest = host.receive(b"OO$ ", later);
        assert_eq!(rest, b"$ ");
        assert!(host.is_done());
        let summary = host
            .take_events()
            .into_iter()
            .find_map(|e| match e {
                Event::Finished(summary) => Some(summary),
                _ => None,
            })
            .expect("finished");
        assert_eq!(summary.total_bytes, 5);
        assert_eq!(summary.duration, Duration::from_secs(2));
        assert_eq!(summary.paths, vec![dir.path().join("tail.bin")]);
        assert_eq!(
            std::fs::read(dir.path().join("tail.bin")).unwrap(),
            b"hello"
        );
    }

    #[test]
    fn a_remote_cancel_while_waiting_for_a_choice_stops_the_transfer() {
        let now = Instant::now();
        let mut host = Host::start(Direction::Download, 1, Duration::from_secs(120), now);
        host.receive(&encode_hex_header(ZRQINIT, &with_pos(0)), now);
        let _ = host.take_events();
        let mut bytes = vec![0x18; 8];
        bytes.extend_from_slice(b"AFTER");
        let rest = host.receive(&bytes, now);
        let events = host.take_events();
        assert!(
            matches!(
                events.first(),
                Some(Event::Aborted {
                    reason: AbortReason::RemoteCancelled,
                    ..
                })
            ),
            "{events:?}"
        );
        assert!(rest.ends_with(b"AFTER"), "{rest:?}");
        assert_eq!(host.stage(), Stage::Cancelling);
    }

    #[test]
    fn a_slow_peer_still_gets_time_to_send_oo_after_zfin() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let mut io = DiskIo::new();
        let mut host = Host::start(Direction::Download, 1, Duration::from_secs(120), now);
        host.receive(&encode_hex_header(ZRQINIT, &with_pos(0)), now);
        host.choose_download_dir(1, Some(dir.path().to_path_buf()), now);
        io.drive_sync(&mut host, now);
        let mut payload = b"slow.bin\0".to_vec();
        payload.extend_from_slice(b"5 0 644 0 0\0");
        host.receive(&encode_hex_header(ZFILE, &[0, 0, 0, ZCBIN]), now);
        host.receive(&encode_subpacket(&payload, ZCRCW, false, false), now);
        io.drive_sync(&mut host, now);
        host.receive(&encode_hex_header(ZDATA, &with_pos(0)), now);
        host.receive(&encode_subpacket(b"hello", ZCRCE, false, false), now);
        host.receive(&encode_hex_header(ZEOF, &with_pos(5)), now);
        io.drive_sync(&mut host, now);
        host.receive(&encode_hex_header(ZFIN, &with_pos(0)), now);
        host.tick(now + CANCEL_DRAIN + Duration::from_millis(1));
        assert!(
            !host.is_done(),
            "the OO wait ended as soon as the cancel drain"
        );
        let late = now + Duration::from_millis(900);
        let rest = host.receive(b"OO$ ", late);
        assert_eq!(rest, b"$ ");
        assert!(host.is_done());
    }

    #[test]
    fn unsafe_download_names_are_skipped_and_counted() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let mut io = DiskIo::new();
        let mut host = Host::start(Direction::Download, 1, Duration::from_secs(120), now);
        host.receive(&encode_hex_header(ZRQINIT, &with_pos(0)), now);
        host.choose_download_dir(1, Some(dir.path().to_path_buf()), now);
        io.drive_sync(&mut host, now);
        let mut payload = b"..\0".to_vec();
        payload.extend_from_slice(b"5 0 644 0 0\0");
        host.receive(&encode_hex_header(ZFILE, &[0, 0, 0, ZCBIN]), now);
        host.receive(&encode_subpacket(&payload, ZCRCW, false, false), now);
        let skip = encode_hex_header(ZSKIP, &with_pos(0));
        let out = host.take_output();
        assert!(
            out.windows(skip.len()).any(|window| window == skip),
            "{out:?}"
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        host.receive(&encode_hex_header(ZFIN, &with_pos(0)), now);
        let later = now + Duration::from_secs(1);
        assert!(host.receive(b"OO", later).is_empty());
        let summary = host
            .take_events()
            .into_iter()
            .find_map(|event| match event {
                Event::Finished(summary) => Some(summary),
                _ => None,
            })
            .expect("finished");
        assert_eq!(summary.completed, 0);
        assert_eq!(summary.skipped, 1);
        assert!(summary.paths.is_empty());
    }

    #[test]
    fn a_dialog_failure_is_reported_with_its_reason() {
        let now = Instant::now();
        let mut host = Host::start(Direction::Upload, 3, Duration::from_secs(120), now);
        let _ = host.take_events();
        host.fail(3, "another dialog is open".into(), now);
        let events = host.take_events();
        assert!(
            matches!(
                events.first(),
                Some(Event::Aborted {
                    reason: AbortReason::DialogFailed(why),
                    ..
                }) if why == "another dialog is open"
            ),
            "{events:?}"
        );
        assert_eq!(host.stage(), Stage::Cancelling);

        let mut host = Host::start(Direction::Download, 4, Duration::from_secs(120), now);
        let _ = host.take_events();
        host.fail(5, "wrong transfer".into(), now);
        assert!(host.take_events().is_empty());
        assert_eq!(host.stage(), Stage::AwaitingSaveDir);
    }

    #[test]
    fn cancel_drain_hands_output_back() {
        let now = Instant::now();
        let mut host = Host::start(Direction::Download, 1, Duration::from_secs(120), now);
        let _ = host.take_events();
        host.cancel(Some(1), now);
        assert_eq!(host.stage(), Stage::Cancelling);
        assert_eq!(host.receive(b"AFTER", now), b"AFTER");
        host.tick(now + CANCEL_DRAIN);
        assert!(host.is_done());
        assert_eq!(host.receive(b"later", now + CANCEL_DRAIN), b"later");
    }

    #[test]
    fn a_download_stops_before_passing_4gib() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let mut io = DiskIo::new();
        let mut host = Host::start(Direction::Download, 1, Duration::from_secs(120), now);
        host.receive(&encode_hex_header(ZRQINIT, &with_pos(0)), now);
        host.choose_download_dir(1, Some(dir.path().to_path_buf()), now);
        io.drive_sync(&mut host, now);
        let mut payload = b"huge.bin\0".to_vec();
        // A declared size just below 4 GiB is accepted; the stream must still not pass it.
        payload.extend_from_slice(b"4294967295 0 644 0 0\0");
        host.receive(&encode_hex_header(ZFILE, &[0, 0, 0, ZCBIN]), now);
        host.receive(&encode_subpacket(&payload, ZCRCW, false, false), now);
        io.drive_sync(&mut host, now);
        host.receive(&encode_hex_header(ZDATA, &with_pos(0)), now);
        if let State::Receiving(recv) = &mut host.state {
            recv.file.as_mut().unwrap().received_bytes = (1 << 32) - 2;
        }
        host.receive(&encode_subpacket(b"abcd", ZCRCG, false, false), now);
        io.drive_sync(&mut host, now);
        let events = host.take_events();
        assert!(
            events.iter().any(|e| matches!(
                e,
                Event::Aborted {
                    reason: AbortReason::ProtocolError(_),
                    ..
                }
            )),
            "{events:?}"
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn uploading_a_truncated_file_aborts_instead_of_spinning() {
        let now = Instant::now();
        let src = tempfile::tempdir().unwrap();
        let path = src.path().join("shrink.bin");
        std::fs::write(&path, vec![b'x'; 20]).unwrap();
        let mut io = DiskIo::new();
        let mut host = Host::start(Direction::Upload, 1, Duration::from_secs(120), now);
        let _ = host.take_events();
        host.receive(
            &encode_hex_header(ZRINIT, &[0, 0, 0, CANFDX | CANOVIO | CANFC32]),
            now,
        );
        host.choose_upload_files(1, Some(vec![path.clone()]), now);
        io.drive_sync(&mut host, now);
        host.receive(&encode_hex_header(ZRPOS, &with_pos(0)), now);
        // The file is shorter than the size recorded when it was chosen.
        std::fs::write(&path, b"").unwrap();
        let _ = host.take_output();
        io.drive_sync(&mut host, now);
        let events = host.take_events();
        assert!(
            events.iter().any(|e| matches!(
                e,
                Event::Aborted {
                    reason: AbortReason::ProtocolError(_),
                    ..
                }
            )),
            "{events:?}"
        );
        assert_eq!(host.stage(), Stage::Cancelling);
        // No flood of empty ZCRCG subpackets: just the cancel sequence.
        assert!(host.take_output().len() < 1024);
    }

    #[test]
    fn oscillating_zrpos_and_zack_cannot_defeat_idle_timeout() {
        let now = Instant::now();
        let src = tempfile::tempdir().unwrap();
        let path = src.path().join("oscillate.bin");
        std::fs::write(&path, vec![b'a'; 10_000]).unwrap();
        let mut io = DiskIo::new();

        let mut host = Host::start(Direction::Upload, 1, Duration::from_secs(120), now);
        let _ = host.take_events();
        host.receive(
            &encode_hex_header(ZRINIT, &[0, 0, 0, CANFDX | CANOVIO | CANFC32]),
            now,
        );
        host.choose_upload_files(1, Some(vec![path]), now);
        io.drive_sync(&mut host, now);
        host.receive(&encode_hex_header(ZRPOS, &with_pos(0)), now);
        io.drive_sync(&mut host, now);
        let _ = host.take_output();
        // First forward ZACK advances high_water to 1024.
        let mut t = now + Duration::from_secs(10);
        host.receive(&encode_hex_header(ZACK, &with_pos(1024)), t);
        io.drive_sync(&mut host, t);
        let _ = host.take_output();
        // Peer now oscillates back to 0 and re-acknowledges 1024 every 30s without ever
        // passing high_water (1024). Idle timeout must still fire at t + 120s.
        for _ in 0..4 {
            t += Duration::from_secs(30);
            host.receive(&encode_hex_header(ZRPOS, &with_pos(0)), t);
            io.drive_sync(&mut host, t);
            host.receive(&encode_hex_header(ZACK, &with_pos(1024)), t);
            host.tick(t);
            let _ = host.take_output();
        }
        let events = host.take_events();
        assert!(
            events.iter().any(|e| matches!(
                e,
                Event::Aborted {
                    reason: AbortReason::IdleTimeout,
                    ..
                }
            )),
            "{events:?}"
        );
    }

    #[test]
    fn streaming_upload_reacts_to_zrpos_and_zskip_in_data_stage() {
        let now = Instant::now();
        let src = tempfile::tempdir().unwrap();
        let f1 = src.path().join("one.bin");
        let f2 = src.path().join("two.bin");
        std::fs::write(&f1, vec![b'1'; 20_000]).unwrap();
        std::fs::write(&f2, vec![b'2'; 100]).unwrap();
        let mut io = DiskIo::new();

        let mut host = Host::start(Direction::Upload, 1, Duration::from_secs(120), now);
        let _ = host.take_events();
        host.receive(
            &encode_hex_header(ZRINIT, &[0, 0, 0, CANFDX | CANOVIO | CANFC32]),
            now,
        );
        host.choose_upload_files(1, Some(vec![f1, f2]), now);
        io.drive_sync(&mut host, now);
        host.receive(&encode_hex_header(ZRPOS, &with_pos(0)), now);
        io.drive_sync(&mut host, now);
        host.receive(&encode_hex_header(ZACK, &with_pos(1024)), now);
        // Pump one read without completing the whole window so we stay in SendStage::Data.
        host.pump(now, 1);
        for req in host.take_io_requests() {
            if let Some(resp) = io.execute(req) {
                host.handle_io_response(resp, now);
            }
        }
        let _ = host.take_output();
        // Full-duplex ZRPOS during SendStage::Data restarts immediately at requested offset.
        host.receive(&encode_hex_header(ZRPOS, &with_pos(512)), now);
        let out = host.take_output();
        let mut p = Parser::new();
        let events = p.feed(&out);
        assert!(
            events.iter().any(|e| matches!(
                e,
                ParseEvent::Header(Header { ty: ZDATA, hdr, .. }) if pos_of(hdr) == 512
            )),
            "{events:?}"
        );
        // ZSKIP during SendStage::Data advances to the second file immediately.
        host.receive(&encode_hex_header(ZSKIP, &with_pos(0)), now);
        io.drive_sync(&mut host, now);
        assert_eq!(host.snapshot(now).file_name, "two.bin");
    }

    #[test]
    fn small_remote_buffer_limits_upload_subpackets() {
        let now = Instant::now();
        let src = tempfile::tempdir().unwrap();
        let path = src.path().join("smallwin.bin");
        std::fs::write(&path, vec![b'z'; 1000]).unwrap();
        let mut io = DiskIo::new();

        let mut host = Host::start(Direction::Upload, 1, Duration::from_secs(120), now);
        let _ = host.take_events();
        // Advertise rx_buf = 256 (0x0100 little-endian in hdr[0..2]).
        host.receive(
            &encode_hex_header(ZRINIT, &[0x00, 0x01, 0, CANFDX | CANOVIO | CANFC32]),
            now,
        );
        host.choose_upload_files(1, Some(vec![path]), now);
        io.drive_sync(&mut host, now);
        host.receive(&encode_hex_header(ZRPOS, &with_pos(0)), now);
        let _ = host.take_output();
        io.drive_sync(&mut host, now);
        let out = host.take_output();
        let mut p = Parser::new();
        let mut wire = encode_bin_header(ZDATA, &with_pos(0), true, false);
        wire.extend(out);
        let events = p.feed(&wire);
        assert!(
            events.iter().any(|e| matches!(
                e,
                ParseEvent::Subpacket { data, crc_ok: true, .. } if data.len() == 256
            )),
            "{events:?}"
        );
    }

    #[test]
    fn mid_transfer_cancel_drains_binary_output_until_cooldown_ends() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let mut io = DiskIo::new();
        let mut host = Host::start(Direction::Download, 1, Duration::from_secs(120), now);
        host.receive(&encode_hex_header(ZRQINIT, &with_pos(0)), now);
        host.choose_download_dir(1, Some(dir.path().to_path_buf()), now);
        io.drive_sync(&mut host, now);
        let mut payload = b"bin.tar.gz\0".to_vec();
        payload.extend_from_slice(b"1000 0 644 0 0\0");
        host.receive(&encode_hex_header(ZFILE, &[0, 0, 0, ZCBIN]), now);
        host.receive(&encode_subpacket(&payload, ZCRCW, false, false), now);
        io.drive_sync(&mut host, now);
        let _ = host.take_events();

        host.cancel(Some(1), now);
        io.drive_sync(&mut host, now);
        assert_eq!(host.stage(), Stage::Cancelling);
        // Binary leftovers during the drain window must be dropped, not dumped to the terminal.
        assert!(host.receive(b"\x1b[2Jbinary-garbage", now).is_empty());
        host.tick(now + CANCEL_DRAIN);
        assert!(host.is_done());
        assert_eq!(host.receive(b"$ ", now + CANCEL_DRAIN), b"$ ");
    }

    #[test]
    fn wait_oo_finishes_on_shell_output_without_eating_capital_o() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let mut io = DiskIo::new();
        let mut host = Host::start(Direction::Download, 1, Duration::from_secs(120), now);
        host.receive(&encode_hex_header(ZRQINIT, &with_pos(0)), now);
        host.choose_download_dir(1, Some(dir.path().to_path_buf()), now);
        io.drive_sync(&mut host, now);
        host.receive(&encode_hex_header(ZFIN, &with_pos(0)), now);
        // Peer skips OO and prints a shell prompt containing capital 'O'.
        let rest = host.receive(b"PROMPT> OK", now);
        assert_eq!(rest, b"PROMPT> OK");
        assert!(host.is_done());

        // Also check single leading 'O' followed by non-'O' restores the 'O'.
        let mut host = Host::start(Direction::Download, 2, Duration::from_secs(120), now);
        host.receive(&encode_hex_header(ZRQINIT, &with_pos(0)), now);
        host.choose_download_dir(2, Some(dir.path().to_path_buf()), now);
        io.drive_sync(&mut host, now);
        host.receive(&encode_hex_header(ZFIN, &with_pos(0)), now);
        assert_eq!(host.receive(b"OK$ ", now), b"OK$ ");
        assert!(host.is_done());
    }

    #[test]
    fn trigger_and_cancel_in_same_chunk_emits_no_pick_event() {
        let now = Instant::now();
        let mut host = Host::start(Direction::Download, 1, Duration::from_secs(120), now);
        let mut wire = encode_hex_header(ZRQINIT, &with_pos(0));
        wire.extend_from_slice(&[0x18; 8]);
        host.receive(&wire, now);
        let events = host.take_events();
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, Event::PickDownloadDir { .. })),
            "{events:?}"
        );
        assert!(events.iter().any(|e| matches!(
            e,
            Event::Aborted {
                reason: AbortReason::RemoteCancelled,
                ..
            }
        )));
    }

    #[test]
    fn repeated_zrqinit_in_receiving_gets_immediate_zrinit_without_touching_idle() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let mut io = DiskIo::new();
        let mut host = Host::start(Direction::Download, 1, Duration::from_secs(120), now);
        host.receive(&encode_hex_header(ZRQINIT, &with_pos(0)), now);
        host.choose_download_dir(1, Some(dir.path().to_path_buf()), now);
        io.drive_sync(&mut host, now);
        let _ = host.take_output();

        let mid = now + Duration::from_secs(60);
        host.receive(&encode_hex_header(ZRQINIT, &with_pos(0)), mid);
        let out = host.take_output();
        let mut p = Parser::new();
        assert!(
            p.feed(&out)
                .iter()
                .any(|e| matches!(e, ParseEvent::Header(Header { ty: ZRINIT, .. }))),
            "{out:?}"
        );
        // Idle timer was NOT reset by the duplicate ZRQINIT.
        host.tick(now + Duration::from_secs(120));
        assert!(host.take_events().iter().any(|e| matches!(
            e,
            Event::Aborted {
                reason: AbortReason::IdleTimeout,
                ..
            }
        )));
    }

    #[test]
    fn remote_cancel_in_same_chunk_as_zeof() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let mut io = DiskIo::new();
        let mut host = Host::start(Direction::Download, 1, Duration::from_secs(120), now);
        host.receive(&encode_hex_header(ZRQINIT, &with_pos(0)), now);
        host.choose_download_dir(1, Some(dir.path().to_path_buf()), now);
        io.drive_sync(&mut host, now);

        let mut payload = b"test\0".to_vec();
        payload.extend_from_slice(b"3 0 644 0 0\0");
        host.receive(&encode_hex_header(ZFILE, &[0, 0, 0, ZCBIN]), now);
        host.receive(&encode_subpacket(&payload, ZCRCW, false, false), now);
        io.drive_sync(&mut host, now);
        host.receive(&encode_hex_header(ZDATA, &with_pos(0)), now);
        host.receive(&encode_subpacket(b"abc", ZCRCE, false, false), now);
        io.drive_sync(&mut host, now);
        let _ = host.take_events();

        // ZEOF(3) immediately followed by 5 CAN bytes in the same chunk.
        let mut chunk = encode_hex_header(ZEOF, &with_pos(3));
        chunk.extend_from_slice(&[0x18; 5]);
        host.receive(&chunk, now);
        let events = host.take_events();
        assert!(events.iter().any(|e| matches!(
            e,
            Event::Aborted {
                reason: AbortReason::RemoteCancelled,
                ..
            }
        )));
        let reqs = host.take_io_requests();
        assert!(
            !reqs
                .iter()
                .any(|r| matches!(r, IoRequest::CommitPart { .. })),
            "CommitPart must be revoked on cancel: {reqs:?}"
        );
        for req in reqs {
            let _ = io.execute(req);
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn cancel_before_pending_commit_does_not_publish_file() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let mut host = Host::start(Direction::Download, 1, Duration::from_secs(120), now);
        let mut io = DiskIo::with_cancel(host.cancel_flag());
        host.receive(&encode_hex_header(ZRQINIT, &with_pos(0)), now);
        host.choose_download_dir(1, Some(dir.path().to_path_buf()), now);
        io.drive_sync(&mut host, now);

        let mut payload = b"pending.bin\0".to_vec();
        payload.extend_from_slice(b"3 0 644 0 0\0");
        host.receive(&encode_hex_header(ZFILE, &[0, 0, 0, ZCBIN]), now);
        host.receive(&encode_subpacket(&payload, ZCRCW, false, false), now);
        io.drive_sync(&mut host, now);
        host.receive(&encode_hex_header(ZDATA, &with_pos(0)), now);
        host.receive(&encode_subpacket(b"abc", ZCRCE, false, false), now);
        io.drive_sync(&mut host, now);

        // ZEOF queues CommitPart, which is dispatched to the I/O worker before cancel arrives.
        host.receive(&encode_hex_header(ZEOF, &with_pos(3)), now);
        let dispatched = host.take_io_requests();
        assert!(
            dispatched
                .iter()
                .any(|r| matches!(r, IoRequest::CommitPart { .. }))
        );

        // User cancels BEFORE the I/O thread executes the already-dispatched CommitPart.
        host.cancel(Some(1), now);
        for req in dispatched {
            assert!(io.execute(req).is_none());
        }
        io.drive_sync(&mut host, now);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn timeout_before_pending_commit_does_not_publish_file() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let mut host = Host::start(Direction::Download, 1, Duration::from_secs(120), now);
        let mut io = DiskIo::with_cancel(host.cancel_flag());
        host.receive(&encode_hex_header(ZRQINIT, &with_pos(0)), now);
        host.choose_download_dir(1, Some(dir.path().to_path_buf()), now);
        io.drive_sync(&mut host, now);

        let mut payload = b"slow-commit.bin\0".to_vec();
        payload.extend_from_slice(b"3 0 644 0 0\0");
        host.receive(&encode_hex_header(ZFILE, &[0, 0, 0, ZCBIN]), now);
        host.receive(&encode_subpacket(&payload, ZCRCW, false, false), now);
        io.drive_sync(&mut host, now);
        host.receive(&encode_hex_header(ZDATA, &with_pos(0)), now);
        host.receive(&encode_subpacket(b"abc", ZCRCE, false, false), now);
        io.drive_sync(&mut host, now);

        // ZEOF dispatches CommitPart; disk stalls past the 120s idle timeout.
        host.receive(&encode_hex_header(ZEOF, &with_pos(3)), now);
        let dispatched = host.take_io_requests();
        host.tick(now + Duration::from_secs(120));
        assert!(host.take_events().iter().any(|e| matches!(
            e,
            Event::Aborted {
                reason: AbortReason::IdleTimeout,
                ..
            }
        )));

        // Even if the stalled disk later wakes up and processes CommitPart, it must not publish.
        for req in dispatched {
            assert!(io.execute(req).is_none());
        }
        io.drive_sync(&mut host, now + Duration::from_secs(120));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn upload_zfin_consumes_hex_tail_both_sticky_and_split() {
        let now = Instant::now();
        let src = tempfile::tempdir().unwrap();
        let path = src.path().join("up.txt");
        std::fs::write(&path, b"hi").unwrap();

        let drive_to_wait_fin = |path: &PathBuf| {
            let mut io = DiskIo::new();
            let mut host = Host::start(Direction::Upload, 1, Duration::from_secs(120), now);
            let _ = host.take_events();
            host.receive(
                &encode_hex_header(ZRINIT, &[0, 0, 0, CANFDX | CANOVIO | CANFC32]),
                now,
            );
            host.choose_upload_files(1, Some(vec![path.clone()]), now);
            io.drive_sync(&mut host, now);
            host.receive(&encode_hex_header(ZRPOS, &with_pos(0)), now);
            io.drive_sync(&mut host, now);
            host.receive(
                &encode_hex_header(ZRINIT, &[0, 0, 0, CANFDX | CANOVIO | CANFC32]),
                now,
            );
            io.drive_sync(&mut host, now);
            host
        };

        // Case 1: ZFIN (`**\x18B08...\r\x8a`) + "$ " in a single chunk.
        let mut host = drive_to_wait_fin(&path);
        let mut sticky = encode_hex_header(ZFIN, &with_pos(0));
        sticky.extend_from_slice(b"$ ");
        let rest = host.receive(&sticky, now);
        assert_eq!(rest, b"$ ");
        assert!(host.is_done());

        // Case 2: ZFIN hex tail split across two chunks (`...\r` then `\x8a$ `).
        let mut host = drive_to_wait_fin(&path);
        let zfin = encode_hex_header(ZFIN, &with_pos(0));
        let split = zfin.len() - 1; // right between `\r` and `\x8a`
        assert!(host.receive(&zfin[..split], now).is_empty());
        assert!(!host.is_done());
        let mut tail = zfin[split..].to_vec();
        tail.extend_from_slice(b"$ ");
        let rest = host.receive(&tail, now);
        assert_eq!(rest, b"$ ");
        assert!(host.is_done());
    }

    #[test]
    fn download_backpressure_triggers_on_byte_limit() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let mut io = DiskIo::new();
        let mut host = Host::start(Direction::Download, 1, Duration::from_secs(120), now);
        host.receive(&encode_hex_header(ZRQINIT, &with_pos(0)), now);
        host.choose_download_dir(1, Some(dir.path().to_path_buf()), now);
        io.drive_sync(&mut host, now);

        let mut payload = b"bigchunks.bin\0".to_vec();
        payload.extend_from_slice(b"524288 0 644 0 0\0");
        host.receive(&encode_hex_header(ZFILE, &[0, 0, 0, ZCBIN]), now);
        host.receive(&encode_subpacket(&payload, ZCRCW, false, false), now);
        io.drive_sync(&mut host, now);
        host.receive(&encode_hex_header(ZDATA, &with_pos(0)), now);

        // Five 64 KiB subpackets (320 KiB >= 256 KiB) trip byte backpressure well before
        // reaching the 16-chunk count limit.
        let chunk = vec![0x42u8; 64 * 1024];
        for _ in 0..4 {
            host.receive(&encode_subpacket(&chunk, ZCRCG, false, false), now);
        }
        assert!(host.io_backpressured());
        io.drive_sync(&mut host, now);
        assert!(!host.io_backpressured());
    }

    #[test]
    fn dropping_host_cancels_dispatched_commit() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let mut host = Host::start(Direction::Download, 1, Duration::from_secs(120), now);
        let cancel_flag = host.cancel_flag();
        let mut io = DiskIo::with_cancel(cancel_flag.clone());
        host.receive(&encode_hex_header(ZRQINIT, &with_pos(0)), now);
        host.choose_download_dir(1, Some(dir.path().to_path_buf()), now);
        io.drive_sync(&mut host, now);

        let mut payload = b"dropped.bin\0".to_vec();
        payload.extend_from_slice(b"3 0 644 0 0\0");
        host.receive(&encode_hex_header(ZFILE, &[0, 0, 0, ZCBIN]), now);
        host.receive(&encode_subpacket(&payload, ZCRCW, false, false), now);
        io.drive_sync(&mut host, now);
        host.receive(&encode_hex_header(ZDATA, &with_pos(0)), now);
        host.receive(&encode_subpacket(b"abc", ZCRCE, false, false), now);
        io.drive_sync(&mut host, now);

        host.receive(&encode_hex_header(ZEOF, &with_pos(3)), now);
        let dispatched = host.take_io_requests();
        assert!(
            dispatched
                .iter()
                .any(|r| matches!(r, IoRequest::CommitPart { .. }))
        );

        // Dropping Host (e.g. closing pane or reconnecting) sets the shared cancel flag.
        drop(host);
        assert!(cancel_flag.load(Ordering::SeqCst));
        for req in dispatched {
            assert!(io.execute(req).is_none());
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn empty_zcrcq_subpackets_coalesce_pending_acks() {
        let now = Instant::now();
        let dir = tempfile::tempdir().unwrap();
        let mut io = DiskIo::new();
        let mut host = Host::start(Direction::Download, 1, Duration::from_secs(120), now);
        host.receive(&encode_hex_header(ZRQINIT, &with_pos(0)), now);
        host.choose_download_dir(1, Some(dir.path().to_path_buf()), now);
        io.drive_sync(&mut host, now);

        let mut payload = b"acks.bin\0".to_vec();
        payload.extend_from_slice(b"100 0 644 0 0\0");
        host.receive(&encode_hex_header(ZFILE, &[0, 0, 0, ZCBIN]), now);
        host.receive(&encode_subpacket(&payload, ZCRCW, false, false), now);
        io.drive_sync(&mut host, now);
        host.receive(&encode_hex_header(ZDATA, &with_pos(0)), now);
        let _ = host.take_output();

        // One non-empty write stays in flight while 1000 empty ZCRCQ + 1 empty ZCRCW arrive.
        host.receive(&encode_subpacket(b"abc", ZCRCG, false, false), now);
        let empty_q = encode_subpacket(b"", ZCRCQ, false, false);
        for _ in 0..1000 {
            host.receive(&empty_q, now);
        }
        host.receive(&encode_subpacket(b"", ZCRCW, false, false), now);

        if let State::Receiving(recv) = &host.state {
            let file = recv.file.as_ref().unwrap();
            assert_eq!(file.in_flight_writes, 1);
            assert_eq!(file.pending_acks.len(), 1);
            assert_eq!(file.pending_acks[0], (3, true));
        } else {
            panic!("expected Receiving state");
        }

        // Once the single write completes, exactly one ZACK(3) is emitted and ZCRCW retry is set.
        io.drive_sync(&mut host, now);
        let out = host.take_output();
        let mut p = Parser::new();
        let acks: Vec<_> = p
            .feed(&out)
            .into_iter()
            .filter(|e| matches!(e, ParseEvent::Header(Header { ty: ZACK, .. })))
            .collect();
        assert_eq!(acks.len(), 1, "{acks:?}");
        assert!(host.retry_deadline.is_some());
    }
}
