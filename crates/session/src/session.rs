use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};
use tty_lang::t;

use tokio::sync::{Notify, mpsc};
use tty_ghostty::{Event, KeyPress, MouseEvent, Screen, Scroll, Select, Terminal, Theme};

use crate::log::Log;
use crate::{
    DropGuard, End, FromProgram, SERIAL_TX_LIMIT, SERIAL_TX_QUEUE, SendError, Size, Wire, WireInput,
};

/// How a serial device ends the lines it sends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReceiveNewline {
    /// Let the terminal show CR, LF and CRLF as full line ends.
    Auto,
    /// CR only, `\r`.
    Cr,
    /// CR and LF, `\r\n`.
    CrLf,
    /// LF only, `\n`.
    Lf,
}

/// What Enter sends to a serial device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendNewline {
    /// CR only, `\r`.
    Cr,
    /// CR and LF, `\r\n`.
    CrLf,
    /// LF only, `\n`.
    Lf,
}

/// What a new session does besides running its program.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// Show what the user types in the terminal, for a device that does not echo it itself.
    pub local_echo: bool,
    /// How a serial device ends what it sends; `None` leaves output as printed.
    pub receive_newline: Option<ReceiveNewline>,
    /// What Enter sends on a serial line; `None` leaves input as encoded.
    pub send_newline: Option<SendNewline>,
}

/// Fixes the line ends a serial device prints so each starts a new line on the terminal.
///
/// The byte before is kept across chunks, because a device may be read at any boundary: a `\r` at
/// the end of one chunk followed by `\n` at the start of the next is already a line end.
#[derive(Clone, Debug)]
pub struct ReceiveEnds {
    mode: ReceiveNewline,
    prev_was_cr: bool,
    skip_lf: bool,
    buf: Vec<u8>,
}

impl ReceiveEnds {
    pub fn new(mode: ReceiveNewline) -> ReceiveEnds {
        ReceiveEnds {
            mode,
            prev_was_cr: false,
            skip_lf: false,
            buf: Vec::new(),
        }
    }

    /// Forgets the last byte of the old program, so it does not change the first line of the new.
    pub fn reset(&mut self) {
        self.prev_was_cr = false;
        self.skip_lf = false;
    }

    pub fn convert<'a>(&'a mut self, bytes: &'a [u8]) -> &'a [u8] {
        if bytes.is_empty() {
            return bytes;
        }
        match self.mode {
            ReceiveNewline::CrLf => bytes,
            ReceiveNewline::Lf => {
                let prev = self.prev_was_cr;
                // The byte that was before each one comes from this chunk, or from the last chunk.
                self.prev_was_cr = bytes.last().is_some_and(|&last| last == b'\r');
                let needs_convert = bytes.iter().enumerate().any(|(i, &b)| {
                    b == b'\n' && !if i == 0 { prev } else { bytes[i - 1] == b'\r' }
                });
                if !needs_convert {
                    return bytes;
                }
                self.buf.clear();
                self.buf.reserve(bytes.len() + 16);
                let mut was_cr = prev;
                for &b in bytes {
                    if b == b'\n' && !was_cr {
                        self.buf.push(b'\r');
                    }
                    self.buf.push(b);
                    was_cr = b == b'\r';
                }
                &self.buf
            }
            // AUTO and CR treat every CR, LF or CRLF as one line end and show a full CRLF. A CR
            // at the end of a chunk already became CRLF; its LF at the start of the next chunk
            // is skipped.
            ReceiveNewline::Auto | ReceiveNewline::Cr => {
                if !self.skip_lf && !bytes.contains(&b'\r') && !bytes.contains(&b'\n') {
                    return bytes;
                }
                let mut at = 0;
                if self.skip_lf && bytes[0] == b'\n' {
                    at = 1;
                }
                self.skip_lf = false;
                self.buf.clear();
                self.buf.reserve(bytes.len() + 16);
                while at < bytes.len() {
                    match bytes[at] {
                        b'\r' => {
                            at += 1;
                            if at < bytes.len() && bytes[at] == b'\n' {
                                at += 1;
                            } else if at == bytes.len() {
                                self.skip_lf = true;
                            }
                            self.buf.extend_from_slice(b"\r\n");
                        }
                        b'\n' => {
                            at += 1;
                            self.buf.extend_from_slice(b"\r\n");
                        }
                        byte => {
                            at += 1;
                            self.buf.push(byte);
                        }
                    }
                }
                &self.buf
            }
        }
    }
}

/// A single backspace stop recorded by local echo, using the terminal's actual cursor position
/// and exact cell count painted by that unit (`0` for tabs, which move without overwriting).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EchoStep {
    col: u16,
    row: u16,
    cells: u16,
}

/// Tracks what local echo has painted since the last line end or device output, using the real
/// terminal engine's cursor positions and exact cell spans so backspace erases only locally
/// echoed cells without touching device output to the right or breaking under origin mode.
#[derive(Debug, Default)]
struct EchoLine {
    steps: Vec<EchoStep>,
}

impl EchoLine {
    /// Caps tracked stops per line so huge single-line pastes cannot grow memory without bound.
    const MAX_STEPS: usize = 4096;

    /// Forgets the line, as a line end, device output, or terminal resize does.
    fn clear(&mut self) {
        self.steps.clear();
    }

    fn push_step(&mut self, step: EchoStep) {
        if self.steps.len() >= Self::MAX_STEPS {
            let drop_count = Self::MAX_STEPS / 2;
            self.steps.drain(..drop_count);
        }
        self.steps.push(step);
    }

    /// Writes one printable unit (ASCII char, UTF-8 scalar, or tab) to `terminal` and records its
    /// actual pre-write cell and painted cell width if it advanced the cursor.
    fn write_unit(&mut self, terminal: &mut Terminal, unit: &[u8]) {
        let (bx, by, bwrap) = terminal.cursor_pos();
        let btotal = terminal.total_rows();
        let (cols, rows) = terminal.size();
        terminal.write(unit);
        let (ax, ay, awrap) = terminal.cursor_pos();
        let atotal = terminal.total_rows();
        let scrolled = if atotal > btotal {
            (atotal - btotal).min(usize::from(u16::MAX)) as u16
        } else if ay == by && by + 1 >= rows && (ax < bx || (bwrap && ax <= bx)) {
            1
        } else {
            0
        };
        if scrolled > 0 {
            self.steps.retain_mut(|step| {
                if step.row < scrolled {
                    false
                } else {
                    step.row -= scrolled;
                    true
                }
            });
        }
        let by_now = by.saturating_sub(scrolled);
        if (ax, ay, awrap) == (bx, by_now, bwrap) {
            // Zero-width codepoint (combining mark, variation selector, ZWJ): belongs to the
            // previous grapheme rather than creating a separate backspace stop.
            return;
        }
        let step = if unit == b"\t" {
            // A tab moves the cursor across cells without overwriting them, so backspacing it
            // only moves back and leaves any underlying device text intact.
            EchoStep {
                col: bx,
                row: by_now,
                cells: 0,
            }
        } else if ay > by_now || scrolled > 0 {
            // Wrapped to column 0 of the next row (either via pending wrap or a 2-cell glyph that
            // did not fit in the final column).
            let cells = if awrap { cols } else { ax };
            EchoStep {
                col: 0,
                row: ay,
                cells,
            }
        } else {
            let cells = if awrap {
                cols.saturating_sub(bx)
            } else {
                ax.saturating_sub(bx)
            };
            EchoStep {
                col: bx,
                row: by_now,
                cells,
            }
        };
        self.push_step(step);
    }

    fn erase_last(&mut self, terminal: &mut Terminal) {
        let Some(step) = self.steps.pop() else {
            return;
        };
        let (_, cur_row, cur_wrap) = terminal.cursor_pos();
        if cur_wrap {
            // Clear pending-wrap state cleanly before relative horizontal positioning.
            terminal.write(b"\r");
        }
        if cur_row > step.row {
            let up = cur_row - step.row;
            let seq = format!("\x1b[{up}A");
            terminal.write(seq.as_bytes());
        }
        let (now_col, now_row, _) = terminal.cursor_pos();
        if now_row != step.row {
            // Terminal margins or modes prevented reaching the recorded row: abandon local-echo
            // editing rather than erasing the wrong line.
            self.clear();
            return;
        }
        if now_col > step.col {
            let left = now_col - step.col;
            let seq = format!("\x1b[{left}D");
            terminal.write(seq.as_bytes());
        } else if now_col < step.col {
            let right = step.col - now_col;
            let seq = format!("\x1b[{right}C");
            terminal.write(seq.as_bytes());
        }
        if terminal.cursor_pos().0 == step.col && step.cells > 0 {
            // ECH erases exactly the cells painted by this local step without touching any device
            // characters to the right of the cursor.
            let seq = format!("\x1b[{}X", step.cells);
            terminal.write(seq.as_bytes());
        }
    }

    /// Applies local echo for `bytes` directly to `terminal`, filtering escape and control
    /// sequences so pasted text can never act on the terminal.
    fn apply(&mut self, terminal: &mut Terminal, bytes: &[u8], is_key: bool) {
        // A special key (arrows, Alt+key, function keys) arrives as an ESC sequence: echo nothing.
        if is_key && bytes.first() == Some(&0x1b) {
            return;
        }
        let mut at = 0;
        while at < bytes.len() {
            match bytes[at] {
                b'\r' => {
                    at += 1;
                    if bytes.get(at) == Some(&b'\n') {
                        at += 1;
                    }
                    terminal.write(b"\r\n");
                    self.clear();
                }
                b'\n' => {
                    at += 1;
                    terminal.write(b"\r\n");
                    self.clear();
                }
                b'\t' => {
                    at += 1;
                    self.write_unit(terminal, b"\t");
                }
                0x08 | 0x7f => {
                    at += 1;
                    self.erase_last(terminal);
                }
                0x03 | 0x04 | 0x15 => {
                    at += 1;
                    self.clear();
                }
                0x1b => {
                    // Skip a terminal escape sequence so pasted text can never act on the terminal.
                    at += 1;
                    match bytes.get(at).copied() {
                        Some(b'[') => {
                            at += 1;
                            while at < bytes.len() && !(0x40..=0x7e).contains(&bytes[at]) {
                                at += 1;
                            }
                            at += usize::from(at < bytes.len());
                        }
                        Some(b']' | b'P' | b'X' | b'^' | b'_') => {
                            at += 1;
                            while at < bytes.len() {
                                if bytes[at] == 0x07 {
                                    at += 1;
                                    break;
                                }
                                if bytes[at] == 0x1b && bytes.get(at + 1) == Some(&b'\\') {
                                    at += 2;
                                    break;
                                }
                                if bytes[at] == 0xc2 && bytes.get(at + 1) == Some(&0x9c) {
                                    at += 2;
                                    break;
                                }
                                at += 1;
                            }
                        }
                        Some(_) => at += 1,
                        None => {}
                    }
                }
                0x20..=0x7e => {
                    self.write_unit(terminal, &bytes[at..at + 1]);
                    at += 1;
                }
                byte @ 0x80..=0xff => {
                    let len = utf8_len(byte);
                    if at + len <= bytes.len()
                        && let Ok(text) = std::str::from_utf8(&bytes[at..at + len])
                        && let Some(ch) = text.chars().next()
                    {
                        at += len;
                        match ch {
                            // 8-bit C1 CSI: skip until the final byte, just like ESC [.
                            '\u{009b}' => {
                                while at < bytes.len() && !(0x40..=0x7e).contains(&bytes[at]) {
                                    at += 1;
                                }
                                at += usize::from(at < bytes.len());
                            }
                            // 8-bit C1 OSC / DCS / SOS / PM / APC: skip until BEL or ST.
                            '\u{009d}' | '\u{0090}' | '\u{0098}' | '\u{009e}' | '\u{009f}' => {
                                while at < bytes.len() {
                                    if bytes[at] == 0x07 {
                                        at += 1;
                                        break;
                                    }
                                    if bytes[at] == 0x1b && bytes.get(at + 1) == Some(&b'\\') {
                                        at += 2;
                                        break;
                                    }
                                    if bytes[at] == 0xc2 && bytes.get(at + 1) == Some(&0x9c) {
                                        at += 2;
                                        break;
                                    }
                                    at += 1;
                                }
                            }
                            ch if ch.is_control() => {}
                            _ => {
                                self.write_unit(terminal, &bytes[at - len..at]);
                            }
                        }
                    } else if (0x80..=0x9f).contains(&byte) {
                        at += 1;
                    } else {
                        self.write_unit(terminal, &bytes[at..at + 1]);
                        at += 1;
                    }
                }
                _ => at += 1,
            }
        }
    }
}

/// How many bytes the UTF-8 character starting with `first` takes, when it can be one.
fn utf8_len(first: u8) -> usize {
    match first {
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => 1,
    }
}

/// Changes every line end in what is sent to a serial device to the chosen one.
fn sent_line_ends(bytes: &[u8], newline: SendNewline) -> Vec<u8> {
    let ending: &[u8] = match newline {
        SendNewline::Cr => b"\r",
        SendNewline::CrLf => b"\r\n",
        SendNewline::Lf => b"\n",
    };
    let mut out = Vec::with_capacity(bytes.len() + 1);
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'\r' => {
                at += 1;
                if bytes.get(at) == Some(&b'\n') {
                    at += 1;
                }
                out.extend_from_slice(ending);
            }
            b'\n' => {
                at += 1;
                out.extend_from_slice(ending);
            }
            byte => {
                at += 1;
                out.push(byte);
            }
        }
    }
    out
}

/// How long output is fed to the terminal before the screen is offered again. It keeps a flood
/// from starving the display.
const BATCH: Duration = Duration::from_millis(6);
/// How long a program is quiet once it is taken to wait for input, and how long it is waited for
/// that at most.
const QUIET: Duration = Duration::from_millis(400);
const PATIENCE: Duration = Duration::from_secs(3);

/// Minimum interval between repeated TX backpressure notices.
const TX_NOTICE_COOLDOWN: Duration = Duration::from_secs(2);
/// Upper bound on UI-to-worker pending text/paste bytes when driving a bounded (serial) wire.
const MAX_PENDING_SERIAL_INPUT: usize = SERIAL_TX_LIMIT * 2;
/// Upper bound on UI-to-worker pending input commands when driving a bounded (serial) wire.
const MAX_PENDING_SERIAL_COMMANDS: usize = SERIAL_TX_QUEUE * 2;
/// Extra upstream command/byte headroom for tiny control sequences (e.g. Ctrl+C, XON).
const URGENT_PENDING_BYTES: usize = 256;
const URGENT_PENDING_COMMANDS: usize = 16;
/// Maximum queued `Command::CopyOrOverflow` fallbacks across distinct selection boundaries.
const MAX_PENDING_COPY_FALLBACKS: u64 = 16;

/// Something for whoever shows the session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Update {
    /// [`Session::take_screen`] has a newer screen.
    Screen,
    Program(Event),
    /// The text asked for by [`Session::copy`].
    Copied(String),
    /// Pasting this would run commands: it has several lines and the program does not frame
    /// pastes. Send it with [`Session::paste`] and `sure` set.
    RiskyPaste(String),
    Ended(End),
    /// The log could not be written any more, and why.
    LogEnded(String),
    /// A short non-fatal notice for the user (for example, transmit backpressure).
    Notice(String),
}

struct PendingBytes {
    shared: Arc<Shared>,
    bytes: usize,
}

impl Drop for PendingBytes {
    fn drop(&mut self) {
        self.shared.release_pending(self.bytes);
    }
}

struct PendingCopyFallback(Arc<Shared>);

impl Drop for PendingCopyFallback {
    fn drop(&mut self) {
        self.0.release_copy_fallback();
    }
}

enum Command {
    Key {
        press: KeyPress,
        _pending: Option<PendingBytes>,
    },
    Mouse(MouseEvent),
    Paste {
        text: String,
        sure: bool,
        _pending: Option<PendingBytes>,
    },
    CopyOrPaste {
        text: String,
        sure: bool,
        _pending: Option<PendingBytes>,
    },
    CopyOrKey {
        press: KeyPress,
        _pending: Option<PendingBytes>,
    },
    /// Coalesced fallback when `copy_or_paste` / `copy_or_key` exceeded the upstream TX budget:
    /// still copies any active selection, and notifies TX overflow only if nothing was selected.
    CopyOrOverflow(PendingCopyFallback),
    Log(Option<Log>),
    Bytes {
        bytes: Vec<u8>,
        _pending: Option<PendingBytes>,
    },
    TxOverflow,
    WhenReady {
        bytes: Vec<u8>,
        _pending: Option<PendingBytes>,
    },
    Focus(bool),
    Resize(Size),
    Scroll(Scroll),
    Select(Select),
    Copy,
    Search(String),
    SearchStep {
        up: bool,
    },
    Theme(Box<Theme>),
    Again(Wire, Option<Options>, Tell),
}

type Tell = Box<dyn Fn(Update) + Send>;

/// Ends a sequence that the last program was cut off in.
const CUT_OFF: &[u8] = b"\x18\x1b\\";
/// Aborts an unfinished chunked Kitty graphics upload (`m=1`) without committing it or deleting
/// any stored image (ID 0 never matches a stored image, and `a=d` drops in-flight loading state).
const KITTY_ABORT: &[u8] = b"\x1b_Ga=d,d=i,i=0,q=2\x1b\\";
/// Briefly visits the alternate screen via mode 47 (preserving primary text, cursor and images)
/// to abort any unfinished Kitty upload left behind before the old program returned to primary.
const ALT_KITTY_ABORT: &[u8] = b"\x1b[?47h\x1b_Ga=d,d=i,i=0,q=2\x1b\\\x1b[?47l";
/// Leaves the screen of a full-screen program. On the usual one it would move the cursor up into
/// what was printed.
const FULL_SCREEN_OFF: &[u8] = b"\x1b[?1049l";
/// Ends whatever else the last program left on, such as the mouse or a colour. What it printed stays.
const LEFT_ON: &[u8] = b"\x1b[!p\x1b[?9l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1004l\
    \x1b[?1006l\x1b[?2004l\x1b[?2048l\x1b[<99u\x1b[>4m\x1b[?25h\x1b[0m\x1b(B\x0f";

#[derive(Default)]
struct Shared {
    screen: Mutex<Option<Screen>>,
    /// The last screen was taken.
    taken: Notify,
    /// Synchronous close hook taken from the active [`Wire`].
    close_guard: Mutex<Option<DropGuard>>,
    /// Whether the active wire enforces a serial transmit byte budget.
    bounded_tx: AtomicBool,
    /// Bytes currently queued in `Session::commands` on a bounded wire.
    pending_input: AtomicUsize,
    /// Input commands currently queued in `Session::commands` on a bounded wire.
    pending_cmds: AtomicUsize,
    /// Coalesces repeated `Command::TxOverflow` notices to at most one queued command at a time.
    overflow_pending: AtomicBool,
    /// Packed state for `Command::CopyOrOverflow`:
    /// - bit 0: a fallback is already queued since the latest selection change
    /// - bits 1..: number of queued `Command::CopyOrOverflow` commands (capped at
    ///   `MAX_PENDING_COPY_FALLBACKS`)
    copy_fallback_state: AtomicU64,
}

impl Shared {
    fn replace_close_guard(&self, next: Option<DropGuard>) {
        let old = {
            let mut slot = self
                .close_guard
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            std::mem::replace(&mut *slot, next)
        };
        drop(old);
    }

    fn try_reserve_pending(
        self: &Arc<Self>,
        bytes: usize,
        urgent: bool,
    ) -> Option<Option<PendingBytes>> {
        if !self.bounded_tx.load(Ordering::Acquire) {
            return Some(None);
        }
        let is_urgent = urgent && bytes <= 4;
        let cmd_cap = if is_urgent {
            MAX_PENDING_SERIAL_COMMANDS + URGENT_PENDING_COMMANDS
        } else {
            MAX_PENDING_SERIAL_COMMANDS
        };
        let byte_cap = if is_urgent {
            MAX_PENDING_SERIAL_INPUT + URGENT_PENDING_BYTES
        } else {
            MAX_PENDING_SERIAL_INPUT
        };
        let mut cmds = self.pending_cmds.load(Ordering::Acquire);
        loop {
            let next_cmds = cmds.checked_add(1)?;
            if next_cmds > cmd_cap {
                return None;
            }
            match self.pending_cmds.compare_exchange_weak(
                cmds,
                next_cmds,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(actual) => cmds = actual,
            }
        }
        let mut current = self.pending_input.load(Ordering::Acquire);
        loop {
            let Some(next) = current.checked_add(bytes) else {
                self.release_pending_cmd();
                return None;
            };
            if next > byte_cap {
                self.release_pending_cmd();
                return None;
            }
            match self.pending_input.compare_exchange_weak(
                current,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    return Some(Some(PendingBytes {
                        shared: self.clone(),
                        bytes,
                    }));
                }
                Err(actual) => current = actual,
            }
        }
    }

    fn release_pending_cmd(&self) {
        let mut current = self.pending_cmds.load(Ordering::Acquire);
        loop {
            let next = current.saturating_sub(1);
            match self.pending_cmds.compare_exchange_weak(
                current,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return,
                Err(actual) => current = actual,
            }
        }
    }

    fn release_pending(&self, bytes: usize) {
        if bytes > 0 {
            let mut current = self.pending_input.load(Ordering::Acquire);
            loop {
                let next = current.saturating_sub(bytes);
                match self.pending_input.compare_exchange_weak(
                    current,
                    next,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                ) {
                    Ok(_) => break,
                    Err(actual) => current = actual,
                }
            }
        }
        self.release_pending_cmd();
    }

    fn clear_copy_fallback_coalesce(&self) {
        self.copy_fallback_state.fetch_and(!1, Ordering::AcqRel);
    }

    fn try_reserve_copy_fallback(self: &Arc<Self>) -> Option<PendingCopyFallback> {
        let mut state = self.copy_fallback_state.load(Ordering::Acquire);
        loop {
            if state & 1 != 0 {
                return None;
            }
            let count = state >> 1;
            if count >= MAX_PENDING_COPY_FALLBACKS {
                return None;
            }
            let next = ((count + 1) << 1) | 1;
            match self.copy_fallback_state.compare_exchange_weak(
                state,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Some(PendingCopyFallback(self.clone())),
                Err(actual) => state = actual,
            }
        }
    }

    fn release_copy_fallback(&self) {
        let mut state = self.copy_fallback_state.load(Ordering::Acquire);
        loop {
            let next_count = (state >> 1).saturating_sub(1);
            let next = if next_count == 0 {
                0
            } else {
                (next_count << 1) | (state & 1)
            };
            match self.copy_fallback_state.compare_exchange_weak(
                state,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return,
                Err(actual) => state = actual,
            }
        }
    }
}

fn is_urgent_bytes(bytes: &[u8]) -> bool {
    !bytes.is_empty() && bytes.len() <= 4 && bytes.iter().all(|&b| b < 0x20 || b == 0x7f)
}

fn is_urgent_key(press: &KeyPress) -> bool {
    press.mods.ctrl
        || matches!(
            press.key,
            tty_ghostty::Key::Escape | tty_ghostty::Key::Backspace | tty_ghostty::Key::Enter
        )
}

/// A terminal and the program in it. Dropping it ends both.
pub struct Session {
    commands: mpsc::UnboundedSender<Command>,
    shared: Arc<Shared>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.shared.replace_close_guard(None);
    }
}

impl Session {
    /// `scrollback` is in bytes. `notify` is called on the session's thread, and must not block.
    pub fn start(
        wire: Wire,
        size: Size,
        theme: &Theme,
        scrollback: usize,
        notify: impl Fn(Update) + Send + 'static,
    ) -> io::Result<Session> {
        Session::start_with_options(wire, size, theme, scrollback, Options::default(), notify)
    }

    /// The same, with what the program's output needs done to it.
    pub fn start_with_options(
        mut wire: Wire,
        size: Size,
        theme: &Theme,
        scrollback: usize,
        options: Options,
        notify: impl Fn(Update) + Send + 'static,
    ) -> io::Result<Session> {
        let (commands, commands_rx) = mpsc::unbounded_channel();
        let shared = Arc::new(Shared::default());
        shared
            .bounded_tx
            .store(wire.input.is_bounded(), Ordering::Release);
        shared.replace_close_guard(wire.close_guard.take());
        let (slot, theme) = (shared.clone(), theme.clone());
        thread::Builder::new()
            .name("terminal".into())
            .spawn(move || {
                let Some(mut terminal) = Terminal::new(size.cols, size.rows, &theme) else {
                    notify(Update::Ended(End::Lost(
                        t("The terminal could not start").into(),
                    )));
                    return;
                };
                terminal.set_scrollback(scrollback);
                let (width, height) = (size.cell_width.into(), size.cell_height.into());
                terminal.resize(size.cols, size.rows, width, height);
                let worker = Worker {
                    terminal,
                    wire,
                    notify: Box::new(notify),
                    shared: slot,
                    size,
                    log: None,
                    heard: None,
                    waiting: None,
                    receive: options.receive_newline.map(ReceiveEnds::new),
                    local_echo: options.local_echo,
                    send_newline: options.send_newline,
                    echo: EchoLine::default(),
                    last_tx_notice: None,
                };
                match tokio::runtime::Builder::new_current_thread()
                    .enable_time()
                    .build()
                {
                    Ok(runtime) => runtime.block_on(worker.run(commands_rx)),
                    Err(e) => (worker.notify)(Update::Ended(End::Lost(e.to_string()))),
                }
            })?;
        Ok(Session { commands, shared })
    }

    /// False when there is no terminal to use any more.
    pub fn is_there(&self) -> bool {
        !self.commands.is_closed()
    }

    /// Runs another program in the same terminal, below what the last one printed. News comes to
    /// the new `notify`.
    pub fn again(&self, wire: Wire, notify: impl Fn(Update) + Send + 'static) {
        self.shared.clear_copy_fallback_coalesce();
        self.send(Command::Again(wire, None, Box::new(notify)));
    }

    /// The same, replacing the session's line-ending and local-echo options.
    pub fn again_with_options(
        &self,
        wire: Wire,
        options: Options,
        notify: impl Fn(Update) + Send + 'static,
    ) {
        self.shared.clear_copy_fallback_coalesce();
        self.send(Command::Again(wire, Some(options), Box::new(notify)));
    }

    /// The newest screen, if it was not taken yet.
    pub fn take_screen(&self) -> Option<Screen> {
        let screen = self
            .shared
            .screen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if screen.is_some() {
            self.shared.taken.notify_one();
        }
        screen
    }

    /// After the program ends the terminal stays, so its output can be read and copied.
    fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }

    fn send_tx_overflow(&self) {
        if !self.shared.overflow_pending.swap(true, Ordering::AcqRel) {
            self.send(Command::TxOverflow);
        }
    }

    fn send_copy_or_overflow(&self) {
        if let Some(permit) = self.shared.try_reserve_copy_fallback() {
            self.send(Command::CopyOrOverflow(permit));
        }
    }

    pub fn key(&self, press: KeyPress) {
        let urgent = is_urgent_key(&press);
        let bytes = press.text.as_deref().map_or(1, str::len).max(1);
        let Some(pending) = self.shared.try_reserve_pending(bytes, urgent) else {
            self.send_tx_overflow();
            return;
        };
        self.send(Command::Key {
            press,
            _pending: pending,
        });
    }

    pub fn mouse(&self, event: MouseEvent) {
        self.send(Command::Mouse(event));
    }

    pub fn paste(&self, text: String, sure: bool) {
        let Some(pending) = self.shared.try_reserve_pending(text.len(), false) else {
            self.send_tx_overflow();
            return;
        };
        self.send(Command::Paste {
            text,
            sure,
            _pending: pending,
        });
    }

    /// Copies the selected text and ends the selection. Without one, pastes `text`.
    pub fn copy_or_paste(&self, text: String, sure: bool) {
        match self.shared.try_reserve_pending(text.len(), false) {
            Some(pending) => self.send(Command::CopyOrPaste {
                text,
                sure,
                _pending: pending,
            }),
            None => self.send_copy_or_overflow(),
        }
    }

    /// The same, but without a selection the program gets the key.
    pub fn copy_or_key(&self, press: KeyPress) {
        let urgent = is_urgent_key(&press);
        let bytes = press.text.as_deref().map_or(1, str::len).max(1);
        match self.shared.try_reserve_pending(bytes, urgent) {
            Some(pending) => self.send(Command::CopyOrKey {
                press,
                _pending: pending,
            }),
            None => self.send_copy_or_overflow(),
        }
    }

    /// Writes what the program prints from now on, or stops that.
    pub fn log(&self, log: Option<Log>) {
        self.send(Command::Log(log));
    }

    /// Text as typed, such as from an input method.
    pub fn text(&self, text: String) {
        let bytes = text.into_bytes();
        let urgent = is_urgent_bytes(&bytes);
        let Some(pending) = self.shared.try_reserve_pending(bytes.len(), urgent) else {
            self.send_tx_overflow();
            return;
        };
        self.send(Command::Bytes {
            bytes,
            _pending: pending,
        });
    }

    /// Types once the program has printed something, such as a prompt, and then been quiet. What
    /// is sent before may be thrown away: `lxc-attach` empties its input as it starts. Dropped
    /// if the user types first.
    pub fn text_when_ready(&self, text: String) {
        let bytes = text.into_bytes();
        let Some(pending) = self.shared.try_reserve_pending(bytes.len(), false) else {
            self.send_tx_overflow();
            return;
        };
        self.send(Command::WhenReady {
            bytes,
            _pending: pending,
        });
    }

    pub fn focus(&self, focused: bool) {
        self.send(Command::Focus(focused));
    }

    pub fn resize(&self, size: Size) {
        self.send(Command::Resize(size));
    }

    pub fn scroll(&self, scroll: Scroll) {
        self.send(Command::Scroll(scroll));
    }

    pub fn select(&self, select: Select) {
        self.shared.clear_copy_fallback_coalesce();
        self.send(Command::Select(select));
    }

    /// Asks for the selected text, which comes as [`Update::Copied`].
    pub fn copy(&self) {
        self.send(Command::Copy);
    }

    /// Looks for text in the output, and shows the newest match. How it goes is in the screens
    /// that follow. An empty text ends it.
    pub fn search(&self, text: String) {
        self.send(Command::Search(text));
    }

    /// Goes to the next match, up or down.
    pub fn search_step(&self, up: bool) {
        self.send(Command::SearchStep { up });
    }

    pub fn set_theme(&self, theme: Theme) {
        self.send(Command::Theme(Box::new(theme)));
    }
}

struct Worker {
    terminal: Terminal,
    wire: Wire,
    notify: Tell,
    shared: Arc<Shared>,
    size: Size,
    log: Option<Log>,
    /// When the program first printed, and when it last did.
    heard: Option<(Instant, Instant)>,
    /// Typed once it is ready for it.
    waiting: Option<Vec<u8>>,
    /// Line ends of a serial device are made whole.
    receive: Option<ReceiveEnds>,
    /// Typed keys are shown on the screen, when the program does not echo them.
    local_echo: bool,
    /// What Enter sends on a serial line, or `None` to leave input as encoded.
    send_newline: Option<SendNewline>,
    /// What local echo has shown on the line so far.
    echo: EchoLine,
    /// When the user was last warned about a full transmit buffer.
    last_tx_notice: Option<Instant>,
}

impl Worker {
    async fn run(mut self, mut commands: mpsc::UnboundedReceiver<Command>) {
        let shared = self.shared.clone();
        let mut running = true;
        let mut stale = true;
        // There is output that was not searched yet.
        let mut search = false;
        // Counts consecutive command turns so a command flood never starves RX/End indefinitely.
        let mut cmd_streak: u8 = 0;
        loop {
            if stale && self.offer_screen() {
                stale = false;
            }
            if running && cmd_streak >= 16 {
                cmd_streak = 0;
                match self.wire.output.try_recv() {
                    Ok(output) => {
                        stale = true;
                        search = true;
                        running = self.output(Some(output));
                        continue;
                    }
                    Err(mpsc::error::TryRecvError::Disconnected) => {
                        stale = true;
                        search = true;
                        running = self.output(None);
                        continue;
                    }
                    Err(mpsc::error::TryRecvError::Empty) => {}
                }
            }
            let due = match (&self.waiting, self.heard) {
                (Some(_), Some((first, last))) => Some((last + QUIET).min(first + PATIENCE)),
                _ => None,
            };
            tokio::select! {
                // Typing goes before output, so Ctrl+C gets through a flood.
                biased;
                command = commands.recv() => match command {
                    Some(Command::Again(wire, options, notify)) => {
                        self.again(wire, options, notify);
                        (running, stale) = (true, true);
                        cmd_streak = 0;
                    }
                    Some(command) => {
                        search |= matches!(command, Command::Search(_));
                        stale |= self.command(command);
                        cmd_streak = cmd_streak.saturating_add(1);
                    }
                    None => {
                        self.shared.replace_close_guard(None);
                        return;
                    }
                },
                // Before output, which may never stop.
                () = tokio::time::sleep_until(due.unwrap_or_else(Instant::now).into()), if due.is_some() => {
                    let bytes = self.waiting.take().unwrap_or_default();
                    self.reply(bytes);
                }
                output = self.wire.output.recv(), if running => {
                    stale = true;
                    search = true;
                    cmd_streak = 0;
                    running = self.output(output);
                }
                () = shared.taken.notified(), if stale => {}
                // Last, so that a long search holds nothing up.
                () = std::future::ready(()), if search => {
                    let start = Instant::now();
                    while search && start.elapsed() < BATCH {
                        search = self.terminal.search_on();
                        stale = true;
                    }
                }
            }
        }
    }

    fn again(&mut self, mut wire: Wire, options: Option<Options>, notify: Tell) {
        self.shared
            .bounded_tx
            .store(wire.input.is_bounded(), Ordering::Release);
        self.shared.replace_close_guard(wire.close_guard.take());
        self.wire = wire;
        self.notify = notify;
        self.log = None;
        (self.heard, self.waiting) = (None, None);
        match options {
            Some(options) => {
                self.receive = options.receive_newline.map(ReceiveEnds::new);
                self.local_echo = options.local_echo;
                self.send_newline = options.send_newline;
            }
            None => {
                if let Some(receive) = &mut self.receive {
                    receive.reset();
                }
            }
        }
        self.echo.clear();
        self.last_tx_notice = None;
        self.terminal.search("");
        self.terminal.scroll(Scroll::Bottom);
        self.terminal.select(Select::Clear);
        self.terminal.write(CUT_OFF);
        self.terminal.write(KITTY_ABORT);
        if self.terminal.is_alternate() {
            self.terminal.write(FULL_SCREEN_OFF);
            self.terminal.write(KITTY_ABORT);
        } else {
            self.terminal.write(ALT_KITTY_ABORT);
        }
        self.terminal.write(LEFT_ON);
        self.terminal
            .write(b"\r\n\x1b[2m\xe2\x94\x80\xe2\x94\x80 started again \xe2\x94\x80\xe2\x94\x80\x1b[0m\r\n");
        // Answers and news of the old program are nothing to the new one.
        let _ = self.terminal.take_replies();
        let _ = self.terminal.take_events();
        // The window may have another size than when the program was asked for.
        self.wire.input.send_resize(self.size);
        // One that nobody was told of any more would keep the next from coming.
        let screen = self.shared.screen.lock();
        *screen.unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// Feeds what has arrived, for up to [`BATCH`]. False when the program ended.
    fn output(&mut self, first: Option<FromProgram>) -> bool {
        let start = Instant::now();
        let mut next = first.unwrap_or(FromProgram::Ended(End::Lost(t("Disconnected").into())));
        loop {
            match next {
                FromProgram::Output(bytes) => {
                    let now = Instant::now();
                    self.heard = Some((self.heard.map_or(now, |(first, _)| first), now));
                    if !bytes.is_empty() {
                        // Device output may move the cursor or write a prompt; never let a later
                        // local-echo backspace erase across what the device printed.
                        self.echo.clear();
                    }
                    let bytes = match &mut self.receive {
                        Some(receive) => receive.convert(&bytes),
                        None => bytes.as_slice(),
                    };
                    self.terminal.write(bytes);
                    if let Some(log) = &mut self.log
                        && let Err(e) = log.write(bytes)
                    {
                        self.log = None;
                        (self.notify)(Update::LogEnded(e.to_string()));
                    }
                    let replies = self.terminal.take_replies();
                    self.reply(replies);
                    for event in self.terminal.take_events() {
                        (self.notify)(Update::Program(event));
                    }
                }
                FromProgram::Ended(end) => {
                    self.waiting = None;
                    // Let go of the program now, so an SSH connection does not wait for the tab.
                    self.wire.input = WireInput::closed();
                    self.shared.replace_close_guard(None);
                    (self.notify)(Update::Ended(end));
                    return false;
                }
            }
            if start.elapsed() > BATCH {
                return true;
            }
            match self.wire.output.try_recv() {
                Ok(more) => next = more,
                Err(_) => return true,
            }
        }
    }

    fn notify_tx_full(&mut self) {
        let due = self
            .last_tx_notice
            .is_none_or(|at| at.elapsed() >= TX_NOTICE_COOLDOWN);
        if due {
            self.last_tx_notice = Some(Instant::now());
            (self.notify)(Update::Notice(
                t("Serial output buffer is full. Flow control may have paused sending").into(),
            ));
        }
    }

    fn send_tx(&mut self, bytes: Vec<u8>, urgent: bool, notify_full: bool) -> bool {
        if bytes.is_empty() {
            return true;
        }
        match self.wire.input.send_input(bytes, urgent) {
            Ok(()) => true,
            Err(SendError::Full) => {
                if notify_full {
                    self.notify_tx_full();
                }
                false
            }
            Err(SendError::Closed) => false,
        }
    }

    fn reply(&mut self, bytes: Vec<u8>) {
        let _ = self.send_tx(bytes, false, false);
    }

    /// Sends what the user typed, showing it locally only once accepted into the transmit queue.
    fn typed(&mut self, mut bytes: Vec<u8>, echo_source: Option<&[u8]>, is_key: bool) {
        if bytes.is_empty() {
            return;
        }
        // Small control sequences (e.g. Ctrl+C, XON) may use the urgent headroom above the normal
        // TX byte budget so the user can still interrupt or unpause a stalled device.
        let urgent = bytes.len() <= 4 && bytes.iter().all(|&b| b < 0x20 || b == 0x7f);
        let original = if echo_source.is_none() && self.local_echo {
            Some(bytes.clone())
        } else {
            None
        };
        if let Some(newline) = self.send_newline {
            bytes = sent_line_ends(&bytes, newline);
        }
        if !self.send_tx(bytes, urgent, true) {
            return;
        }
        // The user was first. Typing into the middle of their line would be worse than not.
        self.waiting = None;
        self.terminal.scroll(Scroll::Bottom);
        self.terminal.select(Select::Clear);
        if self.local_echo {
            let src = echo_source.or(original.as_deref()).unwrap_or(&[]);
            self.echo.apply(&mut self.terminal, src, is_key);
        }
    }

    /// Copies what is selected, if anything is, and ends the selection.
    fn copied(&mut self) -> bool {
        let Some(text) = self.terminal.selected_text() else {
            return false;
        };
        (self.notify)(Update::Copied(text));
        self.terminal.select(Select::Clear);
        true
    }

    /// Does what was asked. True when the screen may have changed.
    fn command(&mut self, command: Command) -> bool {
        match command {
            Command::Key { press, .. } => {
                let bytes = self.terminal.encode_key(&press);
                self.typed(bytes, None, true);
            }
            Command::Bytes { bytes, .. } => {
                self.typed(bytes, None, false);
            }
            Command::TxOverflow => {
                self.shared.overflow_pending.store(false, Ordering::Release);
                self.notify_tx_full();
                return false;
            }
            Command::WhenReady { bytes, .. } => {
                self.waiting = Some(bytes);
                return false;
            }
            Command::CopyOrPaste { text, sure, .. } => {
                if self.copied() {
                    return true;
                }
                return self.command(Command::Paste {
                    text,
                    sure,
                    _pending: None,
                });
            }
            Command::CopyOrKey { press, .. } => {
                if self.copied() {
                    return true;
                }
                return self.command(Command::Key {
                    press,
                    _pending: None,
                });
            }
            Command::CopyOrOverflow(permit) => {
                drop(permit);
                if self.copied() {
                    return true;
                }
                self.notify_tx_full();
                return false;
            }
            Command::Log(log) => {
                self.log = log;
                return false;
            }
            Command::Paste { text, sure, .. } => {
                let mut text = text.as_str();
                if !sure && !self.terminal.brackets_paste() {
                    // A line copied with its line end should wait for Enter, not run.
                    text = text.trim_end_matches(['\r', '\n']);
                    if text.contains(['\r', '\n']) {
                        (self.notify)(Update::RiskyPaste(text.to_owned()));
                        return false;
                    }
                }
                let bytes = self.terminal.encode_paste(text);
                self.typed(bytes, Some(text.as_bytes()), false);
            }
            Command::Mouse(event) => {
                let bytes = self.terminal.encode_mouse(event);
                self.reply(bytes);
                return false;
            }
            Command::Focus(focused) => {
                let bytes = self.terminal.encode_focus(focused);
                self.reply(bytes);
                return false;
            }
            Command::Resize(size) => {
                if size == self.size {
                    return false;
                }
                self.size = size;
                self.echo.clear();
                let (width, height) = (size.cell_width.into(), size.cell_height.into());
                self.terminal.resize(size.cols, size.rows, width, height);
                // Resizing under mode 2048 produces an in-band size report; send it to the
                // program immediately instead of waiting for the next output.
                let replies = self.terminal.take_replies();
                self.reply(replies);
                self.wire.input.send_resize(size);
            }
            Command::Scroll(scroll) => self.terminal.scroll(scroll),
            Command::Select(select) => self.terminal.select(select),
            Command::Copy => {
                if let Some(text) = self.terminal.selected_text() {
                    (self.notify)(Update::Copied(text));
                }
                return false;
            }
            Command::Search(text) => self.terminal.search(&text),
            Command::SearchStep { up } => self.terminal.search_step(up),
            Command::Theme(theme) => self.terminal.set_theme(&theme),
            // Taken by `run`, which has to know.
            Command::Again(..) => return false,
        }
        true
    }

    /// Puts the screen out if the last one was taken.
    fn offer_screen(&mut self) -> bool {
        let slot = || {
            self.shared
                .screen
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
        };
        if slot().is_some() {
            return false;
        }
        let screen = self.terminal.screen();
        *slot() = Some(screen);
        (self.notify)(Update::Screen);
        true
    }
}

#[cfg(test)]
mod tests {
    use tty_ghostty::{Rgb, Terminal, Theme};

    use super::{EchoLine, ReceiveEnds, ReceiveNewline, SendNewline, sent_line_ends};
    use crate::{SendError, Size, WireInput};

    fn test_terminal(cols: u16, rows: u16) -> Terminal {
        let black = Rgb(0, 0, 0);
        let white = Rgb(255, 255, 255);
        let theme = Theme {
            fg: white,
            bg: black,
            cursor: white,
            ansi: [black; 16],
        };
        Terminal::new(cols, rows, &theme).unwrap()
    }

    fn rows_text(term: &mut Terminal) -> Vec<String> {
        term.screen()
            .rows
            .iter()
            .map(|r| r.text.trim_end().to_owned())
            .collect()
    }

    fn converted(mode: ReceiveNewline, chunks: &[&[u8]]) -> Vec<Vec<u8>> {
        let mut state = ReceiveEnds::new(mode);
        chunks
            .iter()
            .map(|chunk| state.convert(chunk).to_vec())
            .collect()
    }

    #[test]
    fn bare_line_ends_get_a_carriage_return() {
        assert_eq!(
            converted(ReceiveNewline::Auto, &[b"hello\nworld\n"]),
            vec![b"hello\r\nworld\r\n".to_vec()]
        );
        assert_eq!(
            converted(ReceiveNewline::Auto, &[b"\n\n"]),
            vec![b"\r\n\r\n".to_vec()]
        );
    }

    #[test]
    fn lf_mode_also_makes_bare_line_feeds_whole() {
        assert_eq!(
            converted(ReceiveNewline::Lf, &[b"hello\nworld\r\n"]),
            vec![b"hello\r\nworld\r\n".to_vec()]
        );
    }

    #[test]
    fn line_ends_that_are_already_whole_are_untouched() {
        assert_eq!(
            converted(ReceiveNewline::Auto, &[b"hello\r\nworld\r\n"]),
            vec![b"hello\r\nworld\r\n".to_vec()]
        );
    }

    #[test]
    fn a_carriage_return_and_a_line_feed_across_chunks_stay_one_line_end() {
        // AUTO sends the line end as soon as it sees the CR, then drops the LF that follows.
        assert_eq!(
            converted(ReceiveNewline::Auto, &[b"hello\r", b"\nworld"]),
            vec![b"hello\r\n".to_vec(), b"world".to_vec()]
        );
    }

    #[test]
    fn a_bare_line_feed_across_chunks_is_made_whole() {
        let mut state = ReceiveEnds::new(ReceiveNewline::Auto);
        assert_eq!(state.convert(b"hello"), b"hello");
        assert_eq!(state.convert(b"\n"), b"\r\n");
        assert_eq!(state.convert(b"next\r"), b"next\r\n");
        assert_eq!(state.convert(b"\n"), b"");
        // An empty chunk leaves the state where it was.
        assert_eq!(state.convert(b""), b"");
        assert_eq!(state.convert(b"\n"), b"\r\n");
    }

    #[test]
    fn auto_mode_starts_a_new_line_at_a_lone_carriage_return() {
        assert_eq!(
            converted(ReceiveNewline::Auto, &[b"one\rtwo\r\nthree\n"]),
            vec![b"one\r\ntwo\r\nthree\r\n".to_vec()]
        );
        assert_eq!(
            converted(ReceiveNewline::Auto, &[b"one\r", b"\ntwo"]),
            vec![b"one\r\n".to_vec(), b"two".to_vec()]
        );
        let mut state = ReceiveEnds::new(ReceiveNewline::Auto);
        assert_eq!(state.convert(b"a\r"), b"a\r\n");
        assert_eq!(state.convert(b""), b"");
        assert_eq!(state.convert(b"\nb"), b"b");
    }

    #[test]
    fn lf_mode_leaves_a_lone_carriage_return_alone() {
        assert_eq!(
            converted(ReceiveNewline::Lf, &[b"one\rtwo\n"]),
            vec![b"one\rtwo\r\n".to_vec()]
        );
    }

    #[test]
    fn carriage_return_line_ends_are_made_whole() {
        assert_eq!(
            converted(ReceiveNewline::Cr, &[b"one\rtwo\r\nthree\n"]),
            vec![b"one\r\ntwo\r\nthree\r\n".to_vec()]
        );
        // A CR at the end of a chunk followed by LF is one line end, not two.
        assert_eq!(
            converted(ReceiveNewline::Cr, &[b"one\r", b"\ntwo"]),
            vec![b"one\r\n".to_vec(), b"two".to_vec()]
        );
        let mut state = ReceiveEnds::new(ReceiveNewline::Cr);
        assert_eq!(state.convert(b"a\r"), b"a\r\n");
        assert_eq!(state.convert(b""), b"");
        assert_eq!(state.convert(b"\nb"), b"b");
    }

    #[test]
    fn nothing_changes_in_crlf_mode() {
        assert_eq!(
            converted(
                ReceiveNewline::CrLf,
                &[b"hello\nworld\n", b"again\r", b"\n"]
            ),
            vec![
                b"hello\nworld\n".to_vec(),
                b"again\r".to_vec(),
                b"\n".to_vec()
            ]
        );
    }

    #[test]
    fn local_echo_strips_escapes_and_protects_device_prompts() {
        let mut term = test_terminal(40, 8);
        let mut echo = EchoLine::default();
        term.write(b"esp32> ");
        // Escape sequences (both 7-bit ESC and 8-bit C1) and special keys never act on the screen.
        echo.apply(
            &mut term,
            "red\x1b[31m!\x1b]0;title\x07\x1b_Ga=T\x1b\\\u{009b}31m\u{009d}0;x\u{009c}".as_bytes(),
            false,
        );
        echo.apply(&mut term, b"\x1b[A", true);
        assert_eq!(rows_text(&mut term)[0], "esp32> red!");

        // Backspacing more times than typed never erases the device's prompt.
        echo.apply(&mut term, b"\x7f\x7f\x7f\x7f\x7f\x7f", false);
        assert_eq!(rows_text(&mut term)[0], "esp32>");
        assert_eq!(term.cursor_pos().0, 7);

        // Ctrl+C clears tracked stops so a later backspace cannot touch what was printed before.
        echo.apply(&mut term, "ok\x03\x7f".as_bytes(), false);
        assert_eq!(rows_text(&mut term)[0], "esp32> ok");
    }

    #[test]
    fn local_echo_backspace_handles_wide_chars_combining_marks_tabs_and_wrap() {
        // Wide CJK, combining accents, and tabs erase exact rendered cells.
        let mut term = test_terminal(40, 8);
        let mut echo = EchoLine::default();
        term.write(b"> ");
        echo.apply(&mut term, "a\t\u{4f60}e\u{0301}".as_bytes(), false);
        // After 'a' (col 3), '\t' jumps to col 8, '你' to col 10, 'e' + combining acute to col 11.
        assert_eq!(term.cursor_pos().0, 11);
        // Erase combining grapheme 'é' in one backspace -> col 10.
        echo.apply(&mut term, b"\x7f", false);
        assert_eq!(term.cursor_pos().0, 10);
        // Erase wide '你' -> col 8.
        echo.apply(&mut term, b"\x7f", false);
        assert_eq!(term.cursor_pos().0, 8);
        // Erase tab -> back to col 3 (right after "> a").
        echo.apply(&mut term, b"\x7f", false);
        assert_eq!(term.cursor_pos().0, 3);
        assert_eq!(rows_text(&mut term)[0], "> a");

        // Soft wrap across a narrow 5-column terminal erases back onto the previous row cleanly.
        let mut narrow = test_terminal(5, 4);
        let mut echo = EchoLine::default();
        echo.apply(&mut narrow, b"abcdef", false);
        assert_eq!(rows_text(&mut narrow)[0], "abcde");
        assert_eq!(rows_text(&mut narrow)[1], "f");
        echo.apply(&mut narrow, b"\x7f", false);
        assert_eq!(rows_text(&mut narrow)[0], "abcde");
        assert_eq!(rows_text(&mut narrow)[1], "");
        echo.apply(&mut narrow, b"\x7f", false);
        assert_eq!(rows_text(&mut narrow)[0], "abcd");
        assert_eq!(narrow.cursor_pos(), (4, 0, false));
    }

    #[test]
    fn local_echo_backspace_preserves_device_text_to_the_right_and_handles_origin_mode() {
        // Exact B-P2-02 repro: device writes `abcDEF\r`, user types `X`, then backspaces.
        // Only the locally echoed cell is erased; `bcDEF` to the right stays untouched.
        let mut term = test_terminal(20, 6);
        let mut echo = EchoLine::default();
        term.write(b"abcDEF\r");
        echo.apply(&mut term, b"X", false);
        assert_eq!(rows_text(&mut term)[0], "XbcDEF");
        echo.apply(&mut term, b"\x7f", false);
        assert_eq!(rows_text(&mut term)[0], " bcDEF");
        assert_eq!(term.cursor_pos(), (0, 0, false));

        // Tab jumps across device text without overwriting it; backspacing the tab must not erase
        // the underlying device characters.
        let mut tab_term = test_terminal(20, 6);
        let mut tab_echo = EchoLine::default();
        tab_term.write(b"abcDEFGH\r");
        tab_echo.apply(&mut tab_term, b"a\t\x7f", false);
        assert_eq!(rows_text(&mut tab_term)[0], "abcDEFGH");
        assert_eq!(tab_term.cursor_pos(), (1, 0, false));

        // Under DEC origin mode + scroll region (rows 3..=6), relative movement erases the right
        // row instead of jumping outside the scroll region.
        let mut decom = test_terminal(20, 8);
        let mut decom_echo = EchoLine::default();
        decom.write(b"\x1b[3;6r\x1b[?6h> ");
        decom_echo.apply(&mut decom, b"ab\x7f", false);
        assert_eq!(rows_text(&mut decom)[2], "> a");
        assert_eq!(decom.cursor_pos().1, 2);
    }

    #[test]
    fn bounded_wire_input_enforces_budget_and_ignores_resize() {
        let (input, mut rx) = WireInput::bounded(16, 16);
        let budget = input.tx_budget().expect("bounded wire has budget");

        // Oversized direct send is rejected atomically without altering queued bytes.
        assert_eq!(
            input.send_input(vec![b'X'; 1_048_576], false),
            Err(SendError::Full)
        );
        assert_eq!(budget.queued(), 0);

        // Resizes are dropped and never touch the channel or budget.
        for _ in 0..100 {
            input.send_resize(Size {
                cols: 80,
                rows: 24,
                cell_width: 8,
                cell_height: 16,
            });
        }
        assert!(rx.try_recv().is_err());

        assert_eq!(input.send_input(vec![b'A'; 16], false), Ok(()));
        assert_eq!(budget.queued(), 16);
        assert_eq!(input.send_input(vec![b'B'], false), Err(SendError::Full));
        // Tiny urgent control bytes (e.g. Ctrl+C) can still use the reserved FIFO headroom.
        assert_eq!(input.send_input(vec![0x03], true), Ok(()));
        assert_eq!(budget.queued(), 17);

        // Dropping received chunks automatically returns their byte and slot reservations.
        let mut first = rx.try_recv().unwrap();
        first.release(6);
        assert_eq!(budget.queued(), 11);
        drop(first);
        assert_eq!(budget.queued(), 1);
        drop(rx);
        assert_eq!(budget.queued(), 0);

        // Exhausting all 512 normal message slots with 1-byte sends still leaves reserved urgent
        // slots for tiny control bytes (exact C-P2-02 repro).
        let (slot_input, mut slot_rx) = WireInput::bounded(262_144, 512);
        for _ in 0..512 {
            assert_eq!(slot_input.send_input(vec![b'a'], false), Ok(()));
        }
        assert_eq!(slot_input.tx_budget().unwrap().queued(), 512);
        assert_eq!(
            slot_input.send_input(vec![b'b'], false),
            Err(SendError::Full)
        );
        assert_eq!(slot_input.send_input(vec![0x03], true), Ok(()));
        assert_eq!(slot_input.tx_budget().unwrap().queued(), 513);
        while slot_rx.try_recv().is_ok() {}
        assert_eq!(slot_input.tx_budget().unwrap().queued(), 0);
        assert_eq!(slot_input.send_input(vec![b'c'], false), Ok(()));
    }

    #[test]
    fn enter_can_be_sent_as_cr_crlf_or_lf() {
        assert_eq!(sent_line_ends(b"a\r", SendNewline::Cr), b"a\r");
        assert_eq!(sent_line_ends(b"a\r", SendNewline::CrLf), b"a\r\n");
        assert_eq!(sent_line_ends(b"a\r", SendNewline::Lf), b"a\n");
        assert_eq!(sent_line_ends(b"a\nb\r\nc", SendNewline::Cr), b"a\rb\rc");
        assert_eq!(
            sent_line_ends(b"a\nb\r\nc", SendNewline::CrLf),
            b"a\r\nb\r\nc"
        );
        assert_eq!(sent_line_ends(b"a\nb\r\nc", SendNewline::Lf), b"a\nb\nc");
        assert_eq!(sent_line_ends(b"\x1b[A", SendNewline::CrLf), b"\x1b[A");
    }

    #[test]
    fn reset_forgets_the_byte_of_the_old_program() {
        let mut state = ReceiveEnds::new(ReceiveNewline::Auto);
        assert_eq!(state.convert(b"end\r"), b"end\r\n");
        state.reset();
        assert_eq!(state.convert(b"\nnew"), b"\r\nnew");
        let mut lf = ReceiveEnds::new(ReceiveNewline::Lf);
        assert_eq!(lf.convert(b"end\r"), b"end\r");
        lf.reset();
        assert_eq!(lf.convert(b"\nnew"), b"\r\nnew");
    }
}
