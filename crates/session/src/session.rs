use std::collections::VecDeque;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};
use tty_lang::{t, tf};

use tokio::sync::{Notify, mpsc};
use tty_ghostty::{Event, Key, KeyPress, MouseEvent, Screen, Scroll, Select, Terminal, Theme};
use tty_zmodem::host::Event as ZmodemEvent;
use tty_zmodem::{
    AbortReason, DEFAULT_IDLE_TIMEOUT, Detector, Direction, DiskIo, Host, IoRequest, IoResponse,
    ModemKind, Stage, TransferProgress, TransferSummary, Trigger, XymodemHost,
};

/// Bounded request queue between the terminal worker and the dedicated ZMODEM disk I/O thread.
const ZMODEM_IO_QUEUE: usize = 32;

use crate::log::Log;
use crate::{End, FromProgram, Size, ToProgram, Wire};

/// How long output is fed to the terminal before the screen is offered again. It keeps a flood
/// from starving the display.
const BATCH: Duration = Duration::from_millis(6);
/// How long a program is quiet once it is taken to wait for input, and how long it is waited for
/// that at most.
const QUIET: Duration = Duration::from_millis(400);
const PATIENCE: Duration = Duration::from_secs(3);
/// How long the detector holds bytes that could be the start of a ZMODEM frame.
const DETECTOR_WAIT: Duration = Duration::from_secs(1);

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
    Zmodem(ZmodemUpdate),
}

/// Something to show or ask about a ZMODEM transfer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ZmodemUpdate {
    /// Remote started sending (`sz` or YMODEM `sb`): ask the UI for a download folder.
    PickDownloadDir { token: u64 },
    /// Remote sends a single XMODEM file: ask the UI for a save path.
    PickDownloadFile { token: u64 },
    /// Remote is ready to receive (`rz`/`rb`/`rx`): ask the UI for files to upload.
    PickUploadFiles { token: u64 },
    /// Progress, at most every 100 ms or when the file changes.
    Progress(TransferProgress),
    /// The transfer completed normally.
    Finished(TransferSummary),
    /// The transfer was cancelled, failed, or hit the idle timeout.
    Aborted {
        protocol: ModemKind,
        direction: Direction,
        reason: AbortReason,
    },
}

/// How ZMODEM is handled for a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ZmodemOptions {
    pub enabled: bool,
    pub idle_timeout: Duration,
}

impl Default for ZmodemOptions {
    fn default() -> Self {
        ZmodemOptions {
            enabled: true,
            idle_timeout: DEFAULT_IDLE_TIMEOUT,
        }
    }
}

enum Command {
    Key(KeyPress),
    Mouse(MouseEvent),
    Paste {
        text: String,
        sure: bool,
    },
    CopyOrPaste {
        text: String,
        sure: bool,
    },
    CopyOrKey(KeyPress),
    Log(Option<Log>),
    Bytes(Vec<u8>),
    WhenReady(Vec<u8>),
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
    ZmodemOptions(ZmodemOptions),
    ZmodemStart {
        protocol: ModemKind,
        direction: Direction,
    },
    ZmodemDownloadDir {
        token: u64,
        dir: Option<PathBuf>,
    },
    ZmodemDownloadFile {
        token: u64,
        file: Option<PathBuf>,
    },
    ZmodemUploadFiles {
        token: u64,
        files: Option<Vec<PathBuf>>,
    },
    ZmodemCancel {
        token: Option<u64>,
    },
    ZmodemFail {
        token: u64,
        why: String,
    },
    Again(Wire, Tell),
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
}

/// A terminal and the program in it. Dropping it ends both.
pub struct Session {
    commands: mpsc::UnboundedSender<Command>,
    shared: Arc<Shared>,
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
        Session::start_with_options(
            wire,
            size,
            theme,
            scrollback,
            ZmodemOptions::default(),
            notify,
        )
    }

    /// The same, with options for ZMODEM.
    pub fn start_with_options(
        wire: Wire,
        size: Size,
        theme: &Theme,
        scrollback: usize,
        zmodem: ZmodemOptions,
        notify: impl Fn(Update) + Send + 'static,
    ) -> io::Result<Session> {
        let (commands, commands_rx) = mpsc::unbounded_channel();
        let shared = Arc::new(Shared::default());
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
                    zmodem_options: zmodem,
                    detector: Detector::new(),
                    zmodem: None,
                    zmodem_io: None,
                    next_zmodem_token: 0,
                    zmodem_progress_at: Instant::now(),
                    zmodem_progress_pending: false,
                    zmodem_ui_due: None,
                    zmodem_last: (0, String::new()),
                    detector_flush: None,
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
        self.send(Command::Again(wire, Box::new(notify)));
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

    pub fn key(&self, press: KeyPress) {
        self.send(Command::Key(press));
    }

    pub fn mouse(&self, event: MouseEvent) {
        self.send(Command::Mouse(event));
    }

    pub fn paste(&self, text: String, sure: bool) {
        self.send(Command::Paste { text, sure });
    }

    /// Copies the selected text and ends the selection. Without one, pastes `text`.
    pub fn copy_or_paste(&self, text: String, sure: bool) {
        self.send(Command::CopyOrPaste { text, sure });
    }

    /// The same, but without a selection the program gets the key.
    pub fn copy_or_key(&self, press: KeyPress) {
        self.send(Command::CopyOrKey(press));
    }

    /// Writes what the program prints from now on, or stops that.
    pub fn log(&self, log: Option<Log>) {
        self.send(Command::Log(log));
    }

    /// Text as typed, such as from an input method.
    pub fn text(&self, text: String) {
        self.send(Command::Bytes(text.into_bytes()));
    }

    /// Types once the program has printed something, such as a prompt, and then been quiet. What
    /// is sent before may be thrown away: `lxc-attach` empties its input as it starts. Dropped
    /// if the user types first.
    pub fn text_when_ready(&self, text: String) {
        self.send(Command::WhenReady(text.into_bytes()));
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

    /// Updates whether ZMODEM is enabled and its idle timeout for subsequent transfers.
    pub fn set_zmodem_options(&self, options: ZmodemOptions) {
        self.send(Command::ZmodemOptions(options));
    }

    /// Starts an XMODEM/YMODEM transfer that the user asked for from the menu.
    pub fn zmodem_start(&self, protocol: ModemKind, direction: Direction) {
        self.send(Command::ZmodemStart {
            protocol,
            direction,
        });
    }

    /// Returns the chosen download folder, or `None` when the user cancelled the dialog.
    pub fn zmodem_download_dir(&self, token: u64, dir: Option<PathBuf>) {
        self.send(Command::ZmodemDownloadDir { token, dir });
    }

    /// Returns the chosen save path for an XMODEM download, or `None` when cancelled.
    pub fn zmodem_download_file(&self, token: u64, file: Option<PathBuf>) {
        self.send(Command::ZmodemDownloadFile { token, file });
    }

    /// Returns the chosen upload files, or `None`/empty when the user cancelled the dialog.
    pub fn zmodem_upload_files(&self, token: u64, files: Option<Vec<PathBuf>>) {
        self.send(Command::ZmodemUploadFiles { token, files });
    }

    /// Cancels the active ZMODEM transfer (for example from the cancel button or Ctrl+C).
    pub fn zmodem_cancel(&self, token: Option<u64>) {
        self.send(Command::ZmodemCancel { token });
    }

    /// Reports a file dialog failure, aborting a waiting transfer with `DialogFailed`.
    pub fn zmodem_fail(&self, token: u64, why: String) {
        self.send(Command::ZmodemFail { token, why });
    }
}

/// Dedicated OS thread executing blocking ZMODEM file I/O behind a bounded request queue.
/// Dropping it closes the request channel so the thread cleans up any `.part` file and exits.
struct ZmodemIo {
    req_tx: mpsc::Sender<IoRequest>,
    resp_rx: mpsc::UnboundedReceiver<IoResponse>,
    pending: VecDeque<IoRequest>,
}

impl ZmodemIo {
    fn start(cancelled: Arc<AtomicBool>) -> io::Result<ZmodemIo> {
        let (req_tx, mut req_rx) = mpsc::channel::<IoRequest>(ZMODEM_IO_QUEUE);
        let (resp_tx, resp_rx) = mpsc::unbounded_channel::<IoResponse>();
        thread::Builder::new()
            .name("zmodem-io".into())
            .spawn(move || {
                let mut disk = DiskIo::with_cancel(cancelled);
                while let Some(req) = req_rx.blocking_recv() {
                    if let Some(resp) = disk.execute(req)
                        && resp_tx.send(resp).is_err()
                    {
                        break;
                    }
                }
            })?;
        Ok(ZmodemIo {
            req_tx,
            resp_rx,
            pending: VecDeque::new(),
        })
    }

    fn enqueue(&mut self, reqs: Vec<IoRequest>) {
        self.pending.extend(reqs);
        self.flush_nonblocking();
    }

    fn flush_nonblocking(&mut self) {
        while let Some(req) = self.pending.pop_front() {
            match self.req_tx.try_send(req) {
                Ok(()) => {}
                Err(mpsc::error::TrySendError::Full(req)) => {
                    self.pending.push_front(req);
                    break;
                }
                Err(mpsc::error::TrySendError::Closed(_)) => {
                    self.pending.clear();
                    break;
                }
            }
        }
    }
}

/// One active file transfer, whichever protocol took over the terminal stream.
enum Modem {
    Zmodem(Host),
    Xymodem(XymodemHost),
}

impl Modem {
    fn protocol(&self) -> ModemKind {
        match self {
            Modem::Zmodem(_) => ModemKind::Zmodem,
            Modem::Xymodem(host) => host.protocol(),
        }
    }

    fn token(&self) -> u64 {
        match self {
            Modem::Zmodem(host) => host.token(),
            Modem::Xymodem(host) => host.token(),
        }
    }

    fn take_restore_input(&mut self) -> Vec<u8> {
        match self {
            Modem::Zmodem(_) => Vec::new(),
            Modem::Xymodem(host) => host.take_restore_input(),
        }
    }

    /// Bytes left over after a normal finish (for example a shell prompt in the
    /// same packet as XMODEM EOT). Never returns unparsed protocol data after aborts.
    fn take_finished_input(&mut self) -> Vec<u8> {
        match self {
            Modem::Zmodem(_) => Vec::new(),
            Modem::Xymodem(host) => match host.finished_normally() {
                true => host.take_pending_input(),
                false => Vec::new(),
            },
        }
    }

    fn stage(&self) -> Stage {
        match self {
            Modem::Zmodem(host) => host.stage(),
            Modem::Xymodem(host) => host.stage(),
        }
    }

    fn is_done(&self) -> bool {
        match self {
            Modem::Zmodem(host) => host.is_done(),
            Modem::Xymodem(host) => host.is_done(),
        }
    }

    /// A manually started upload lets the terminal be used to start the remote receiver.
    fn accepts_terminal_input(&self) -> bool {
        match self {
            Modem::Zmodem(_) => false,
            Modem::Xymodem(host) => host.accepts_terminal_input(),
        }
    }

    fn take_output(&mut self) -> Vec<u8> {
        match self {
            Modem::Zmodem(host) => host.take_output(),
            Modem::Xymodem(host) => host.take_output(),
        }
    }

    fn take_io_requests(&mut self) -> Vec<IoRequest> {
        match self {
            Modem::Zmodem(host) => host.take_io_requests(),
            Modem::Xymodem(host) => host.take_io_requests(),
        }
    }

    fn take_events(&mut self) -> Vec<ZmodemEvent> {
        match self {
            Modem::Zmodem(host) => host.take_events(),
            Modem::Xymodem(host) => host.take_events(),
        }
    }

    fn take_progress_dirty(&mut self) -> bool {
        match self {
            Modem::Zmodem(host) => host.take_progress_dirty(),
            Modem::Xymodem(host) => host.take_progress_dirty(),
        }
    }

    fn snapshot(&self, now: Instant) -> TransferProgress {
        match self {
            Modem::Zmodem(host) => host.snapshot(now),
            Modem::Xymodem(host) => host.snapshot(now),
        }
    }

    fn next_deadline(&self, now: Instant) -> Option<Instant> {
        match self {
            Modem::Zmodem(host) => host.next_deadline(now),
            Modem::Xymodem(host) => host.next_deadline(now),
        }
    }

    fn tick(&mut self, now: Instant) {
        match self {
            Modem::Zmodem(host) => host.tick(now),
            Modem::Xymodem(host) => host.tick(now),
        }
    }

    fn pump(&mut self, now: Instant, budget: usize) {
        match self {
            Modem::Zmodem(host) => host.pump(now, budget),
            Modem::Xymodem(host) => host.pump(now, budget),
        }
    }

    fn pump_budget(&self) -> usize {
        match self {
            Modem::Zmodem(host) => host.pump_budget(),
            Modem::Xymodem(host) => host.pump_budget(),
        }
    }

    fn receive(&mut self, bytes: &[u8], now: Instant) -> Vec<u8> {
        match self {
            Modem::Zmodem(host) => host.receive(bytes, now),
            Modem::Xymodem(host) => host.receive(bytes, now),
        }
    }

    fn choose_download_dir(&mut self, token: u64, dir: Option<PathBuf>, now: Instant) {
        match self {
            Modem::Zmodem(host) => host.choose_download_dir(token, dir, now),
            Modem::Xymodem(host) => {
                host.choose_download_dir(token, dir, now);
            }
        }
    }

    fn choose_download_file(&mut self, token: u64, file: Option<PathBuf>, now: Instant) {
        match self {
            Modem::Zmodem(_) => {}
            Modem::Xymodem(host) => {
                host.choose_download_file(token, file, now);
            }
        }
    }

    fn choose_upload_files(&mut self, token: u64, files: Option<Vec<PathBuf>>, now: Instant) {
        match self {
            Modem::Zmodem(host) => host.choose_upload_files(token, files, now),
            Modem::Xymodem(host) => {
                host.choose_upload_files(token, files, now);
            }
        }
    }

    fn cancel(&mut self, token: Option<u64>, now: Instant) {
        match self {
            Modem::Zmodem(host) => host.cancel(token, now),
            Modem::Xymodem(host) => {
                host.cancel(token, now);
            }
        }
    }

    fn fail(&mut self, token: u64, why: String, now: Instant) {
        match self {
            Modem::Zmodem(host) => host.fail(token, why, now),
            Modem::Xymodem(host) => {
                host.fail(token, why, now);
            }
        }
    }

    fn disconnect(&mut self) {
        match self {
            Modem::Zmodem(host) => host.disconnect(),
            Modem::Xymodem(host) => host.disconnect(),
        }
    }

    fn handle_io_response(&mut self, resp: IoResponse, now: Instant) {
        match self {
            Modem::Zmodem(host) => host.handle_io_response(resp, now),
            Modem::Xymodem(host) => host.handle_io_response(resp, now),
        }
    }

    fn io_backpressured(&self) -> bool {
        match self {
            Modem::Zmodem(host) => host.io_backpressured(),
            Modem::Xymodem(host) => host.io_backpressured(),
        }
    }

    fn cancel_flag(&self) -> Arc<AtomicBool> {
        match self {
            Modem::Zmodem(host) => host.cancel_flag(),
            Modem::Xymodem(host) => host.cancel_flag(),
        }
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
    zmodem_options: ZmodemOptions,
    detector: Detector,
    zmodem: Option<Modem>,
    zmodem_io: Option<ZmodemIo>,
    next_zmodem_token: u64,
    zmodem_progress_at: Instant,
    zmodem_progress_pending: bool,
    zmodem_ui_due: Option<Instant>,
    zmodem_last: (usize, String),
    /// When held-back detector bytes should go to the terminal anyway.
    detector_flush: Option<Instant>,
}

impl Worker {
    async fn run(mut self, mut commands: mpsc::UnboundedReceiver<Command>) {
        let shared = self.shared.clone();
        let mut running = true;
        let mut stale = true;
        // There is output that was not searched yet.
        let mut search = false;
        loop {
            if stale && self.offer_screen() {
                stale = false;
            }
            let due = match (&self.waiting, self.heard, &self.zmodem) {
                (Some(_), Some((first, last)), None) => Some((last + QUIET).min(first + PATIENCE)),
                _ => None,
            };
            let zmodem_due = self.next_zmodem_due(Instant::now());
            let has_zmodem_io = self.zmodem_io.is_some();
            let pending_io_tx = self
                .zmodem_io
                .as_ref()
                .filter(|io| !io.pending.is_empty())
                .map(|io| io.req_tx.clone());
            let has_pending_io = pending_io_tx.is_some();
            let backpressured = self.is_zmodem_backpressured();
            tokio::select! {
                // Typing goes before output, so Ctrl+C gets through a flood.
                biased;
                command = commands.recv() => match command {
                    Some(Command::Again(wire, notify)) => {
                        self.again(wire, notify);
                        (running, stale) = (true, true);
                    }
                    Some(command) => {
                        search |= matches!(command, Command::Search(_));
                        stale |= self.command(command, running);
                    }
                    None => return,
                },
                // ZMODEM timers: idle timeout, retries, drain, and progress ticks.
                () = tokio::time::sleep_until(zmodem_due.unwrap_or_else(Instant::now).into()), if zmodem_due.is_some() => {
                    let now = Instant::now();
                    let mut changed = false;
                    if self.zmodem.is_some() {
                        changed |= self.tick_zmodem(now);
                    }
                    if self.zmodem.is_none() {
                        changed |= self.flush_detector(now);
                    }
                    stale |= changed;
                }
                // Completed filesystem operations from the dedicated ZMODEM I/O thread.
                resp = async {
                    match &mut self.zmodem_io {
                        Some(io) => io.resp_rx.recv().await,
                        None => std::future::pending().await,
                    }
                }, if has_zmodem_io => {
                    let now = Instant::now();
                    match resp {
                        Some(resp) => {
                            if let Some(host) = &mut self.zmodem {
                                host.handle_io_response(resp, now);
                                host.pump(now, host.pump_budget());
                            }
                            stale |= self.sync_zmodem(now);
                        }
                        None => {
                            self.zmodem_io = None;
                        }
                    }
                }
                // Push queued ZMODEM I/O requests when the bounded channel has space.
                permit = async {
                    match pending_io_tx {
                        Some(tx) => tx.reserve_owned().await,
                        None => std::future::pending().await,
                    }
                }, if has_pending_io => {
                    if let Some(io) = &mut self.zmodem_io {
                        match permit {
                            Ok(permit) => {
                                if let Some(req) = io.pending.pop_front() {
                                    permit.send(req);
                                }
                                io.flush_nonblocking();
                            }
                            Err(_) => {
                                io.pending.clear();
                                self.zmodem_io = None;
                            }
                        }
                    }
                }
                // Before output, which may never stop.
                () = tokio::time::sleep_until(due.unwrap_or_else(Instant::now).into()), if due.is_some() => {
                    let bytes = self.waiting.take().unwrap_or_default();
                    self.reply(bytes);
                }
                output = self.wire.output.recv(), if running && !backpressured => {
                    stale = true;
                    search = true;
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

    fn again(&mut self, wire: Wire, notify: Tell) {
        if let Some(mut host) = self.zmodem.take() {
            host.disconnect();
        }
        self.zmodem_io = None;
        self.zmodem_progress_pending = false;
        self.zmodem_ui_due = None;
        self.detector.clear();
        self.detector_flush = None;
        self.wire = wire;
        self.notify = notify;
        self.log = None;
        (self.heard, self.waiting) = (None, None);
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
        let _ = self.wire.input.send(ToProgram::Resize(self.size));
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
                    if self.zmodem.is_some() {
                        self.feed_zmodem(&bytes, now);
                    } else {
                        self.feed_plain_output(&bytes, now);
                    }
                }
                FromProgram::Ended(end) => {
                    if self.zmodem.is_some() {
                        self.abort_zmodem_disconnected();
                    }
                    let mut rest = Vec::new();
                    self.detector.flush(&mut rest);
                    self.detector.clear();
                    self.detector_flush = None;
                    if !rest.is_empty() {
                        self.write_output(&rest);
                    }
                    self.waiting = None;
                    // Let go of the program now, so an SSH connection does not wait for the tab.
                    self.wire.input = mpsc::unbounded_channel().0;
                    (self.notify)(Update::Ended(end));
                    return false;
                }
            }
            if start.elapsed() > BATCH || self.is_zmodem_backpressured() {
                return true;
            }
            match self.wire.output.try_recv() {
                Ok(more) => next = more,
                Err(_) => return true,
            }
        }
    }

    /// Feeds output that is not in a transfer, taking over if ZMODEM starts.
    fn feed_plain_output(&mut self, bytes: &[u8], now: Instant) {
        if !self.zmodem_options.enabled {
            self.write_output(bytes);
            return;
        }
        let mut pass = Vec::new();
        let trigger = self.detector.feed(bytes, &mut pass);
        if !pass.is_empty() {
            self.write_output(&pass);
        }
        if let Some(trigger) = trigger {
            self.start_zmodem(trigger, now);
        } else if self.detector.pending() {
            self.detector_flush = Some(now + DETECTOR_WAIT);
        } else {
            self.detector_flush = None;
        }
    }

    /// Writes ordinary program output to the terminal and the log, as before ZMODEM.
    fn write_output(&mut self, bytes: &[u8]) {
        let now = Instant::now();
        self.heard = Some((self.heard.map_or(now, |(first, _)| first), now));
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

    // ----- ZMODEM -----

    fn is_zmodem_backpressured(&self) -> bool {
        // Never backpressure during cancel draining or after completion so in-flight
        // binary protocol frames are drained instead of spilling onto the terminal.
        if self
            .zmodem
            .as_ref()
            .is_some_and(|host| matches!(host.stage(), Stage::Cancelling | Stage::Done))
        {
            return false;
        }
        self.zmodem.as_ref().is_some_and(Modem::io_backpressured)
            || self
                .zmodem_io
                .as_ref()
                .is_some_and(|io| !io.pending.is_empty())
    }

    fn next_zmodem_due(&self, now: Instant) -> Option<Instant> {
        let mut next = self.zmodem.as_ref().and_then(|z| z.next_deadline(now));
        if let Some(host) = &self.zmodem {
            let stage = host.stage();
            if matches!(stage, Stage::Receiving | Stage::Sending) {
                if self.zmodem_progress_pending {
                    let due = self.zmodem_progress_at + Duration::from_millis(100);
                    next = Some(next.map_or(due, |n| n.min(due)));
                }
                if let Some(ui) = self.zmodem_ui_due {
                    next = Some(next.map_or(ui, |n| n.min(ui)));
                }
            }
        } else if let Some(due) = self.detector_flush {
            next = Some(next.map_or(due, |n| n.min(due)));
        }
        next
    }

    fn start_zmodem(&mut self, trigger: Trigger, now: Instant) {
        self.detector.clear();
        self.detector_flush = None;
        self.waiting = None;
        self.next_zmodem_token = self.next_zmodem_token.wrapping_add(1).max(1);
        let token = self.next_zmodem_token;
        let mut host = Host::start(
            trigger.direction,
            token,
            self.zmodem_options.idle_timeout,
            now,
        );
        let rest = host.receive(&trigger.bytes, now);
        self.note_log(match trigger.direction {
            Direction::Download => "[ZMODEM] download started",
            Direction::Upload => "[ZMODEM] upload started",
        });
        self.zmodem = Some(Modem::Zmodem(host));
        self.zmodem_io = None;
        self.zmodem_last = (0, String::new());
        self.zmodem_progress_pending = false;
        self.zmodem_ui_due = None;
        self.zmodem_progress_at = now;
        self.sync_zmodem(now);
        if !rest.is_empty() {
            self.handle_zmodem_pass(&rest, now);
        }
    }

    /// Starts an XMODEM/YMODEM host requested from the menu or command palette.
    fn open_xymodem(&mut self, protocol: ModemKind, direction: Direction, now: Instant) {
        let token = self.next_zmodem_token;
        let mut host = XymodemHost::start(
            protocol,
            direction,
            token,
            self.zmodem_options.idle_timeout,
            now,
        );
        let _ = host.take_events();
        match direction {
            Direction::Upload => host.note_manual_upload(),
            Direction::Download => host.note_manual_download(),
        }
        host.confirm(token, true, now);
        host.announce_download(now);
        self.note_log(&match direction {
            Direction::Download => format!("[{}] manual download", protocol.label()),
            Direction::Upload => format!("[{}] manual upload", protocol.label()),
        });
        self.zmodem = Some(Modem::Xymodem(host));
        self.zmodem_io = None;
        self.zmodem_last = (0, String::new());
        self.zmodem_progress_pending = false;
        self.zmodem_ui_due = None;
        self.zmodem_progress_at = now;
        self.sync_zmodem(now);
    }

    fn feed_zmodem(&mut self, bytes: &[u8], now: Instant) {
        let mut rest = Vec::new();
        if let Some(host) = &mut self.zmodem {
            rest = host.receive(bytes, now);
            host.pump(now, host.pump_budget());
        }
        self.sync_zmodem(now);
        if !rest.is_empty() {
            self.handle_zmodem_pass(&rest, now);
        }
    }

    /// Bytes that came with the end of a ZMODEM stream still belong on the terminal.
    fn handle_zmodem_pass(&mut self, bytes: &[u8], now: Instant) {
        if self.zmodem.is_some() {
            // Still draining a cancel: show the prompt or error right away.
            self.write_output(bytes);
        } else {
            self.feed_plain_output(bytes, now);
        }
    }

    fn tick_zmodem(&mut self, now: Instant) -> bool {
        if let Some(host) = &mut self.zmodem {
            host.tick(now);
            host.pump(now, host.pump_budget());
        }
        self.sync_zmodem(now)
    }

    /// Moves output, I/O requests and news from the ZMODEM host to the wire, I/O worker and app.
    fn sync_zmodem(&mut self, now: Instant) -> bool {
        let (out, io_reqs, events, done, dirty) = match &mut self.zmodem {
            Some(host) => (
                host.take_output(),
                host.take_io_requests(),
                host.take_events(),
                host.is_done(),
                host.take_progress_dirty(),
            ),
            None => (Vec::new(), Vec::new(), Vec::new(), false, false),
        };
        let mut changed = false;
        let mut extra_events = Vec::new();
        let mut io_failed = false;
        if self
            .zmodem
            .as_ref()
            .is_some_and(|h| matches!(h.stage(), Stage::Cancelling | Stage::Done))
        {
            // Host already set the shared cancel flag; drop the I/O worker channel immediately
            // so the thread cleans up `.part` and exits without blocking the cancel drain.
            self.zmodem_io = None;
        } else if !io_reqs.is_empty() {
            if self.zmodem_io.is_none() {
                let cancel = self
                    .zmodem
                    .as_ref()
                    .map(Modem::cancel_flag)
                    .unwrap_or_else(|| Arc::new(AtomicBool::new(false)));
                match ZmodemIo::start(cancel) {
                    Ok(io) => self.zmodem_io = Some(io),
                    Err(e) => {
                        if let Some(host) = &mut self.zmodem {
                            host.disconnect();
                            extra_events = host.take_events();
                        }
                        let label = self
                            .zmodem
                            .as_ref()
                            .map_or(ModemKind::Zmodem, Modem::protocol)
                            .label();
                        self.note_log(&format!("[{label}] failed to start I/O worker: {e}"));
                        io_failed = true;
                    }
                }
            }
            if let Some(io) = &mut self.zmodem_io {
                io.enqueue(io_reqs);
            }
        }
        if !out.is_empty() {
            self.reply(out);
            changed = true;
        }
        for event in events.into_iter().chain(extra_events) {
            self.zmodem_event(event, now);
            changed = true;
        }
        if dirty {
            self.zmodem_progress_pending = true;
        }
        if done || io_failed {
            let restored = if done && !io_failed {
                self.zmodem
                    .as_mut()
                    .map(Modem::take_finished_input)
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            self.zmodem = None;
            self.zmodem_io = None;
            self.zmodem_progress_pending = false;
            self.zmodem_ui_due = None;
            self.detector.clear();
            self.detector_flush = None;
            if !restored.is_empty() {
                self.write_output(&restored);
                changed = true;
            }
        }
        let Some(host) = &self.zmodem else {
            return changed;
        };
        let stage = host.stage();
        if !matches!(stage, Stage::Receiving | Stage::Sending) {
            self.zmodem_progress_pending = false;
            self.zmodem_ui_due = None;
            return changed;
        }
        let snap = host.snapshot(now);
        let file_changed =
            snap.file_index != self.zmodem_last.0 || snap.file_name != self.zmodem_last.1;
        let due = now >= self.zmodem_progress_at + Duration::from_millis(100);
        let ui_due = self.zmodem_ui_due.is_none_or(|d| now >= d);
        let emit = (self.zmodem_progress_pending && (file_changed || due)) || ui_due;
        if emit {
            self.zmodem_last = (snap.file_index, snap.file_name.clone());
            self.zmodem_progress_pending = false;
            self.zmodem_progress_at = now;
            self.zmodem_ui_due = Some(now + Duration::from_secs(1));
            (self.notify)(Update::Zmodem(ZmodemUpdate::Progress(snap)));
            changed = true;
        }
        changed
    }

    fn zmodem_event(&mut self, event: ZmodemEvent, now: Instant) {
        match event {
            ZmodemEvent::PickDownloadDir { token } => {
                (self.notify)(Update::Zmodem(ZmodemUpdate::PickDownloadDir { token }));
            }
            ZmodemEvent::PickDownloadFile { token } => {
                (self.notify)(Update::Zmodem(ZmodemUpdate::PickDownloadFile { token }));
            }
            ZmodemEvent::PickUploadFiles { token } => {
                (self.notify)(Update::Zmodem(ZmodemUpdate::PickUploadFiles { token }));
            }
            // XMODEM/YMODEM start only from the menu, which confirms in open_xymodem.
            ZmodemEvent::ConfirmXymodem { .. } => {}
            ZmodemEvent::Finished(summary) => {
                let protocol = summary.protocol;
                self.note_log(&format!(
                    "[{}] finished: {} completed, {} skipped, {} bytes",
                    protocol.label(),
                    summary.completed,
                    summary.skipped,
                    summary.total_bytes
                ));
                (self.notify)(Update::Zmodem(ZmodemUpdate::Finished(summary)));
            }
            ZmodemEvent::Aborted { direction, reason } => {
                let protocol = self
                    .zmodem
                    .as_ref()
                    .map_or(ModemKind::Zmodem, Modem::protocol);
                let restored = self
                    .zmodem
                    .as_mut()
                    .map(Modem::take_restore_input)
                    .unwrap_or_default();
                if !restored.is_empty() {
                    self.write_output(&restored);
                }
                if matches!(reason, AbortReason::IdleTimeout) {
                    self.inject_timeout_message(protocol, now);
                }
                self.note_log(&format!("[{}] aborted: {reason:?}", protocol.label()));
                (self.notify)(Update::Zmodem(ZmodemUpdate::Aborted {
                    protocol,
                    direction,
                    reason,
                }));
            }
        }
    }

    fn inject_timeout_message(&mut self, protocol: ModemKind, _now: Instant) {
        let protocol = protocol.label();
        let secs = self.zmodem_options.idle_timeout.as_secs().max(1);
        let message = if secs.is_multiple_of(60) {
            let minutes = secs / 60;
            tf!(
                "[Lux] {protocol} transfer timed out ({minutes} minutes without a protocol response); it was stopped.",
                protocol,
                minutes
            )
        } else {
            tf!(
                "[Lux] {protocol} transfer timed out ({secs} seconds without a protocol response); it was stopped.",
                protocol,
                secs
            )
        };
        self.terminal.write(b"\r\n\x1b[33m");
        self.terminal.write(message.as_bytes());
        self.terminal.write(b"\x1b[0m\r\n");
        let _ = self.terminal.take_replies();
        for event in self.terminal.take_events() {
            (self.notify)(Update::Program(event));
        }
    }

    fn abort_zmodem_disconnected(&mut self) {
        let now = Instant::now();
        let events = match &mut self.zmodem {
            Some(host) => {
                host.disconnect();
                host.take_events()
            }
            None => Vec::new(),
        };
        for event in events {
            self.zmodem_event(event, now);
        }
        self.zmodem = None;
        self.zmodem_io = None;
        self.zmodem_progress_pending = false;
        self.zmodem_ui_due = None;
        self.detector.clear();
        self.detector_flush = None;
    }

    fn flush_detector(&mut self, now: Instant) -> bool {
        let Some(due) = self.detector_flush else {
            return false;
        };
        if now < due || self.zmodem.is_some() {
            return false;
        }
        self.detector_flush = None;
        let mut pass = Vec::new();
        self.detector.flush(&mut pass);
        if pass.is_empty() {
            return false;
        }
        self.write_output(&pass);
        true
    }

    fn cancel_zmodem_user(&mut self) -> bool {
        let now = Instant::now();
        if let Some(host) = &mut self.zmodem {
            let token = host.token();
            host.cancel(Some(token), now);
            host.pump(now, host.pump_budget());
        }
        self.sync_zmodem(now)
    }

    fn note_log(&mut self, line: &str) {
        if let Some(log) = &mut self.log
            && let Err(e) = log.note(line)
        {
            self.log = None;
            (self.notify)(Update::LogEnded(e.to_string()));
        }
    }

    fn reply(&self, bytes: Vec<u8>) {
        if !bytes.is_empty() {
            let _ = self.wire.input.send(ToProgram::Input(bytes));
        }
    }

    /// Sends what the user typed, and goes back to where the typing shows.
    fn typed(&mut self, bytes: Vec<u8>) {
        if !bytes.is_empty() {
            // The user was first. Typing into the middle of their line would be worse than not.
            self.waiting = None;
            self.terminal.scroll(Scroll::Bottom);
            self.terminal.select(Select::Clear);
            self.reply(bytes);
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

    /// True while the transfer still lets the user type at the remote shell.
    fn zmodem_accepts_input(&self) -> bool {
        self.zmodem
            .as_ref()
            .is_some_and(Modem::accepts_terminal_input)
    }

    /// Does what was asked. True when the screen may have changed.
    fn command(&mut self, command: Command, running: bool) -> bool {
        match command {
            Command::ZmodemStart {
                protocol,
                direction,
            } => {
                if running
                    && self.zmodem.is_none()
                    && self.zmodem_options.enabled
                    && matches!(protocol, ModemKind::Xmodem | ModemKind::Ymodem)
                {
                    let now = Instant::now();
                    if self.detector.pending() {
                        let mut pass = Vec::new();
                        self.detector.flush(&mut pass);
                        if !pass.is_empty() {
                            self.write_output(&pass);
                        }
                    }
                    self.detector.clear();
                    self.detector_flush = None;
                    self.waiting = None;
                    self.next_zmodem_token = self.next_zmodem_token.wrapping_add(1).max(1);
                    self.open_xymodem(protocol, direction, now);
                    return true;
                }
                return false;
            }
            Command::ZmodemOptions(options) => {
                self.zmodem_options = options;
                if !options.enabled && self.zmodem.is_none() && self.detector.pending() {
                    self.detector_flush = None;
                    let mut pass = Vec::new();
                    self.detector.flush(&mut pass);
                    if !pass.is_empty() {
                        self.write_output(&pass);
                        return true;
                    }
                }
                return false;
            }
            Command::ZmodemDownloadDir { token, dir } => {
                let now = Instant::now();
                if let Some(host) = &mut self.zmodem {
                    host.choose_download_dir(token, dir, now);
                    host.pump(now, host.pump_budget());
                }
                return self.sync_zmodem(now);
            }
            Command::ZmodemDownloadFile { token, file } => {
                let now = Instant::now();
                if let Some(host) = &mut self.zmodem {
                    host.choose_download_file(token, file, now);
                    host.pump(now, host.pump_budget());
                }
                return self.sync_zmodem(now);
            }
            Command::ZmodemUploadFiles { token, files } => {
                let now = Instant::now();
                if let Some(host) = &mut self.zmodem {
                    host.choose_upload_files(token, files, now);
                    host.pump(now, host.pump_budget());
                }
                return self.sync_zmodem(now);
            }
            Command::ZmodemCancel { token } => {
                let now = Instant::now();
                if let Some(host) = &mut self.zmodem {
                    host.cancel(token, now);
                    host.pump(now, host.pump_budget());
                }
                return self.sync_zmodem(now);
            }
            Command::ZmodemFail { token, why } => {
                let now = Instant::now();
                if let Some(host) = &mut self.zmodem {
                    host.fail(token, why, now);
                    host.pump(now, host.pump_budget());
                }
                return self.sync_zmodem(now);
            }
            Command::Key(press) => {
                if self.zmodem.is_some() && !self.zmodem_accepts_input() {
                    if is_ctrl_c(&press) {
                        return self.cancel_zmodem_user();
                    }
                    return false;
                }
                let bytes = self.terminal.encode_key(&press);
                self.typed(bytes);
            }
            Command::Bytes(bytes) => {
                if self.zmodem.is_some() && !self.zmodem_accepts_input() {
                    if bytes == [0x03] {
                        return self.cancel_zmodem_user();
                    }
                    return false;
                }
                self.typed(bytes);
            }
            Command::WhenReady(bytes) => {
                if self.zmodem.is_some() {
                    return false;
                }
                self.waiting = Some(bytes);
                return false;
            }
            Command::CopyOrPaste { text, sure } => {
                if self.copied() {
                    return true;
                }
                if self.zmodem.is_some() && !self.zmodem_accepts_input() {
                    return false;
                }
                return self.command(Command::Paste { text, sure }, running);
            }
            Command::CopyOrKey(press) => {
                if self.copied() {
                    return true;
                }
                if self.zmodem.is_some() && !self.zmodem_accepts_input() {
                    if is_ctrl_c(&press) {
                        return self.cancel_zmodem_user();
                    }
                    return false;
                }
                return self.command(Command::Key(press), running);
            }
            Command::Log(log) => {
                self.log = log;
                return false;
            }
            Command::Paste { text, sure } => {
                if self.zmodem.is_some() && !self.zmodem_accepts_input() {
                    return false;
                }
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
                self.typed(bytes);
            }
            Command::Mouse(event) => {
                if self.zmodem.is_some() {
                    return false;
                }
                let bytes = self.terminal.encode_mouse(event);
                self.reply(bytes);
                return false;
            }
            Command::Focus(focused) => {
                if self.zmodem.is_some() {
                    return false;
                }
                let bytes = self.terminal.encode_focus(focused);
                self.reply(bytes);
                return false;
            }
            Command::Resize(size) => {
                if size == self.size {
                    return false;
                }
                self.size = size;
                let (width, height) = (size.cell_width.into(), size.cell_height.into());
                self.terminal.resize(size.cols, size.rows, width, height);
                // Resizing under mode 2048 produces an in-band size report; send it to the
                // program immediately instead of waiting for the next output.
                let replies = self.terminal.take_replies();
                self.reply(replies);
                let _ = self.wire.input.send(ToProgram::Resize(size));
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

/// True for a plain Ctrl+C without Shift, Alt or Logo modifiers.
fn is_ctrl_c(press: &KeyPress) -> bool {
    matches!(press.key, Key::Char('c' | 'C'))
        && press.mods.ctrl
        && !press.mods.shift
        && !press.mods.alt
        && !press.mods.logo
}
