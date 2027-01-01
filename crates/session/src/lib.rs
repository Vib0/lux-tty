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
pub use session::{Options, ReceiveEnds, ReceiveNewline, SendNewline, Session, Update};
pub use tty_ghostty as terminal;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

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

/// Maximum unsent bytes buffered for a serial transmit path before backpressure rejects new input.
pub const SERIAL_TX_LIMIT: usize = 256 * 1024;
/// Maximum queued normal transmit chunks for a serial transmit channel (bounds tiny writes too).
pub const SERIAL_TX_QUEUE: usize = 512;
/// Maximum bytes per queued transmit chunk on a bounded wire.
const TX_CHUNK: usize = 4096;
/// Extra FIFO byte headroom reserved for small control sequences (such as Ctrl+C or XON) when the
/// normal TX byte budget is saturated. Note: this allows enqueuing into the FIFO, not jumping
/// ahead of bytes already held by hardware or software flow control.
const URGENT_TX_RESERVE: usize = 256;
/// Extra FIFO message slots reserved exclusively for small urgent control sequences when normal
/// single-byte writes have exhausted `SERIAL_TX_QUEUE`.
const URGENT_SLOT_RESERVE: usize = 16;

/// Why [`WireInput::send_input`] could not enqueue bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendError {
    /// The transmit byte or chunk budget is full (for example, serial flow control paused output).
    Full,
    /// The backend is no longer accepting input.
    Closed,
}

/// Tracks unsent bytes and queued chunks on a bounded [`WireInput`] channel so a stalled peer
/// (for example, serial flow control holding off writes) cannot grow memory without bound.
#[derive(Debug)]
pub struct TxBudget {
    queued: AtomicUsize,
    limit: usize,
    queued_msgs: AtomicUsize,
    max_msgs: usize,
}

impl TxBudget {
    pub(crate) fn new(limit: usize, max_msgs: usize) -> Arc<TxBudget> {
        Arc::new(TxBudget {
            queued: AtomicUsize::new(0),
            limit,
            queued_msgs: AtomicUsize::new(0),
            max_msgs,
        })
    }

    /// Reserves `slots` message slots. Normal messages stay within `max_msgs`; single-chunk urgent
    /// control messages may also use `URGENT_SLOT_RESERVE`.
    pub(crate) fn try_reserve_slots(&self, slots: usize, urgent: bool) -> bool {
        if slots == 0 {
            return true;
        }
        let cap = match urgent && slots == 1 {
            true => self.max_msgs.saturating_add(URGENT_SLOT_RESERVE),
            false => self.max_msgs,
        };
        let mut current = self.queued_msgs.load(Ordering::Acquire);
        loop {
            let Some(next) = current.checked_add(slots) else {
                return false;
            };
            if next > cap {
                return false;
            }
            match self.queued_msgs.compare_exchange_weak(
                current,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return true,
                Err(actual) => current = actual,
            }
        }
    }

    pub(crate) fn release_slots(&self, slots: usize) {
        if slots == 0 {
            return;
        }
        let mut current = self.queued_msgs.load(Ordering::Acquire);
        loop {
            let next = current.saturating_sub(slots);
            match self.queued_msgs.compare_exchange_weak(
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

    /// Attempts to reserve `bytes` in the transmit queue. `urgent` allows tiny control bytes
    /// (<= 4 bytes) to use a small FIFO reserve above `limit`.
    pub(crate) fn try_reserve(&self, bytes: usize, urgent: bool) -> bool {
        if bytes == 0 {
            return true;
        }
        let cap = match urgent && bytes <= 4 {
            true => self.limit.saturating_add(URGENT_TX_RESERVE),
            false => self.limit,
        };
        let mut current = self.queued.load(Ordering::Acquire);
        loop {
            let Some(next) = current.checked_add(bytes) else {
                return false;
            };
            if next > cap {
                return false;
            }
            match self.queued.compare_exchange_weak(
                current,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return true,
                Err(actual) => current = actual,
            }
        }
    }

    /// Releases `bytes` once the backend has written them or dropped the permit.
    pub(crate) fn release(&self, bytes: usize) {
        if bytes == 0 {
            return;
        }
        let mut current = self.queued.load(Ordering::Acquire);
        loop {
            let next = current.saturating_sub(bytes);
            match self.queued.compare_exchange_weak(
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

    /// Current unsent byte count accounted for in the queue.
    pub fn queued(&self) -> usize {
        self.queued.load(Ordering::Acquire)
    }

    pub fn limit(&self) -> usize {
        self.limit
    }
}

/// RAII byte and slot reservation attached to a single [`TxChunk`].
///
/// The backend releases written bytes incrementally via [`TxChunk::release`]; any remaining bytes
/// and the message slot are returned to the [`TxBudget`] automatically when the chunk is dropped.
struct TxPermit {
    budget: Arc<TxBudget>,
    remaining: usize,
}

impl TxPermit {
    fn release(&mut self, bytes: usize) {
        let taken = bytes.min(self.remaining);
        if taken > 0 {
            self.remaining -= taken;
            self.budget.release(taken);
        }
    }
}

impl Drop for TxPermit {
    fn drop(&mut self) {
        if self.remaining > 0 {
            self.budget.release(self.remaining);
            self.remaining = 0;
        }
        self.budget.release_slots(1);
    }
}

/// One accounted chunk of bytes sent over a bounded [`WireInput`].
pub struct TxChunk {
    bytes: Vec<u8>,
    permit: TxPermit,
}

impl TxChunk {
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Releases `written` bytes from this chunk's budget as they are accepted by the OS device.
    pub fn release(&mut self, written: usize) {
        self.permit.release(written);
    }
}

enum InputSink {
    Unbounded(mpsc::UnboundedSender<ToProgram>),
    Bounded {
        sender: mpsc::Sender<TxChunk>,
        budget: Arc<TxBudget>,
    },
}

/// Encapsulated transmit handle of a [`Wire`].
///
/// For serial ports, every send goes through the byte budget and bounded chunk queue so callers
/// cannot bypass backpressure or cause mismatched accounting; resizes are dropped immediately.
pub struct WireInput(InputSink);

impl WireInput {
    pub fn unbounded(sender: mpsc::UnboundedSender<ToProgram>) -> WireInput {
        WireInput(InputSink::Unbounded(sender))
    }

    /// Creates a byte- and chunk-bounded transmit queue for backends such as serial ports.
    pub fn bounded(limit: usize, max_messages: usize) -> (WireInput, mpsc::Receiver<TxChunk>) {
        let max_messages = max_messages.max(1);
        let (sender, rx) = mpsc::channel(max_messages.saturating_add(URGENT_SLOT_RESERVE));
        let budget = TxBudget::new(limit, max_messages);
        (WireInput(InputSink::Bounded { sender, budget }), rx)
    }

    /// A closed sink that discards further writes.
    pub fn closed() -> WireInput {
        WireInput(InputSink::Unbounded(mpsc::unbounded_channel().0))
    }

    /// Enqueues `bytes` to the backend. On bounded wires, fails atomically with [`SendError::Full`]
    /// if the entire payload does not fit in the remaining byte/chunk budget.
    pub fn send_input(&self, bytes: Vec<u8>, urgent: bool) -> Result<(), SendError> {
        if bytes.is_empty() {
            return Ok(());
        }
        match &self.0 {
            InputSink::Unbounded(sender) => sender
                .send(ToProgram::Input(bytes))
                .map_err(|_| SendError::Closed),
            InputSink::Bounded { sender, budget } => {
                if sender.is_closed() {
                    return Err(SendError::Closed);
                }
                let chunks_needed = bytes.len().div_ceil(TX_CHUNK);
                let is_urgent = urgent && bytes.len() <= 4 && chunks_needed == 1;
                if !budget.try_reserve_slots(chunks_needed, is_urgent) {
                    return Err(SendError::Full);
                }
                if !budget.try_reserve(bytes.len(), is_urgent) {
                    budget.release_slots(chunks_needed);
                    return Err(SendError::Full);
                }
                let mut permits = Vec::with_capacity(chunks_needed);
                for _ in 0..chunks_needed {
                    match sender.try_reserve() {
                        Ok(permit) => permits.push(permit),
                        Err(err) => {
                            budget.release(bytes.len());
                            budget.release_slots(chunks_needed);
                            return Err(match err {
                                mpsc::error::TrySendError::Full(()) => SendError::Full,
                                mpsc::error::TrySendError::Closed(()) => SendError::Closed,
                            });
                        }
                    }
                }
                for (permit, chunk) in permits.into_iter().zip(bytes.chunks(TX_CHUNK)) {
                    permit.send(TxChunk {
                        bytes: chunk.to_vec(),
                        permit: TxPermit {
                            budget: budget.clone(),
                            remaining: chunk.len(),
                        },
                    });
                }
                Ok(())
            }
        }
    }

    /// Reports a terminal resize to backends that understand window sizes. Ignored on bounded
    /// serial wires so resizes never consume transmit queue capacity.
    pub fn send_resize(&self, size: Size) {
        if let InputSink::Unbounded(sender) = &self.0 {
            let _ = sender.send(ToProgram::Resize(size));
        }
    }

    pub fn is_bounded(&self) -> bool {
        matches!(self.0, InputSink::Bounded { .. })
    }

    /// Read-only view of the byte budget on a bounded wire.
    pub fn tx_budget(&self) -> Option<&Arc<TxBudget>> {
        match &self.0 {
            InputSink::Bounded { budget, .. } => Some(budget),
            InputSink::Unbounded(_) => None,
        }
    }
}

/// Runs a cleanup callback once when dropped (for example, signalling a serial backend to close
/// its port as soon as the [`Wire`] or [`Session`] is let go).
pub struct DropGuard(Option<Box<dyn FnOnce() + Send>>);

impl DropGuard {
    pub fn new(on_drop: impl FnOnce() + Send + 'static) -> DropGuard {
        DropGuard(Some(Box::new(on_drop)))
    }
}

impl Drop for DropGuard {
    fn drop(&mut self) {
        if let Some(on_drop) = self.0.take() {
            on_drop();
        }
    }
}

/// A running program, as a pair of queues. Dropping the wire ends the program.
pub struct Wire {
    pub output: mpsc::Receiver<FromProgram>,
    pub input: WireInput,
    /// Its number, if it runs on this computer.
    pub process: Option<u32>,
    /// Optional synchronous hook run as soon as the wire or its owning [`Session`] is dropped.
    pub close_guard: Option<DropGuard>,
}
