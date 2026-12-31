use std::io;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};
use tty_lang::t;

use tokio::sync::{Notify, mpsc};
use tty_ghostty::{Event, KeyPress, MouseEvent, Screen, Scroll, Select, Terminal, Theme};

use crate::log::Log;
use crate::{End, FromProgram, Size, ToProgram, Wire};

/// How long output is fed to the terminal before the screen is offered again. It keeps a flood
/// from starving the display.
const BATCH: Duration = Duration::from_millis(6);
/// How long a program is quiet once it is taken to wait for input, and how long it is waited for
/// that at most.
const QUIET: Duration = Duration::from_millis(400);
const PATIENCE: Duration = Duration::from_secs(3);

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
}

enum Command {
    Key(KeyPress),
    Mouse(MouseEvent),
    Paste { text: String, sure: bool },
    CopyOrPaste { text: String, sure: bool },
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
    SearchStep { up: bool },
    Theme(Box<Theme>),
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
            let due = match (&self.waiting, self.heard) {
                (Some(_), Some((first, last))) => Some((last + QUIET).min(first + PATIENCE)),
                _ => None,
            };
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
                        stale |= self.command(command);
                    }
                    None => return,
                },
                // Before output, which may never stop.
                () = tokio::time::sleep_until(due.unwrap_or_else(Instant::now).into()), if due.is_some() => {
                    let bytes = self.waiting.take().unwrap_or_default();
                    self.reply(bytes);
                }
                output = self.wire.output.recv(), if running => {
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
                    self.heard = Some((self.heard.map_or(now, |(first, _)| first), now));
                    self.terminal.write(&bytes);
                    if let Some(log) = &mut self.log
                        && let Err(e) = log.write(&bytes)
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
                    self.wire.input = mpsc::unbounded_channel().0;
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

    /// Does what was asked. True when the screen may have changed.
    fn command(&mut self, command: Command) -> bool {
        match command {
            Command::Key(press) => {
                let bytes = self.terminal.encode_key(&press);
                self.typed(bytes);
            }
            Command::Bytes(bytes) => self.typed(bytes),
            Command::WhenReady(bytes) => {
                self.waiting = Some(bytes);
                return false;
            }
            Command::CopyOrPaste { text, sure } => {
                return self.copied() || self.command(Command::Paste { text, sure });
            }
            Command::CopyOrKey(press) => {
                return self.copied() || self.command(Command::Key(press));
            }
            Command::Log(log) => {
                self.log = log;
                return false;
            }
            Command::Paste { text, sure } => {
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
