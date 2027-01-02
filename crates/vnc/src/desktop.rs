//! A connection to a desktop: what it shows comes in, keys and the mouse go out.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tty_lang::{t, tf};

use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio::task::AbortHandle;
use tokio::time::{Instant, sleep, sleep_until};
use vnc::{PixelFormat, VncClient, VncConnector, VncEncoding, VncError, VncEvent, X11Event};

use crate::frame::Frame;
use crate::keys::{self, Mods};
use crate::stream::Alone;
use crate::{Error, MOST_TYPED, News, Shape, printable};

/// How long a server may take to let us in, without the time the password takes to be typed.
const PATIENCE: u32 = 20;
/// The least time from one look at the desktop to the next, which is 60 a second. The pointer's
/// picture, the bell and copied text are not told more often either.
const SHORTEST: Duration = Duration::from_millis(16);
/// How long to wait before asking again. A server answers once there is something new, so this
/// is only for one that forgot.
const LONGEST: Duration = Duration::from_secs(1);
/// Pixels a side. A larger pointer is no pointer.
const LARGEST_CURSOR: u32 = 256;
/// Virtual machines (QEMU, so Proxmox as well) take a hundred key events a second. What waits
/// takes three places each in a queue of 1,024, and what doesn't fit is lost. So this many go at
/// once, and more as there is room again.
const KEYS_AT_ONCE: usize = 300;
const SLOW_KEY: Duration = Duration::from_millis(12);
/// Elsewhere it is only for not sending more than anybody could follow.
const QUICK_KEY: Duration = Duration::from_millis(2);

#[derive(Debug)]
enum Input {
    Press(Mods, u32),
    AltTabStep(bool),
    AltTabEnd,
    Pointer(Point),
    Type(String),
    Shown(bool),
}

#[derive(Clone, Copy, Debug, Default)]
struct Point {
    x: u32,
    y: u32,
    buttons: u8,
    mods: Mods,
}

/// A paced key or a pointer that must wait for preceding switcher keys.
#[derive(Clone, Copy, Debug)]
enum Pending {
    Key(u32, bool),
    Pointer(Point),
    SwitchEnd,
}

/// An open desktop. Dropping it closes the connection.
pub struct Desktop {
    input: UnboundedSender<Input>,
    pump: Option<AbortHandle>,
}

impl Drop for Desktop {
    fn drop(&mut self) {
        // Closing the channel is not enough: it may be waiting for a server that doesn't read.
        if let Some(pump) = self.pump.take() {
            pump.abort();
        }
    }
}

impl Desktop {
    /// A desktop that leads nowhere, for tests that need a connected one.
    #[cfg(any(test, feature = "demo"))]
    pub fn detached_for_test() -> Desktop {
        let (input, _) = mpsc::unbounded_channel();
        Desktop { input, pump: None }
    }

    fn send(&self, input: Input) {
        // Once it is over nobody listens, and [`News::Ended`] says so.
        let _ = self.input.send(input);
    }

    /// Presses a key of [`crate::keys`] and lets go of it.
    pub fn press(&self, mods: Mods, key: u32) {
        self.send(Input::Press(mods, key));
    }

    /// Advances the task switcher, keeping Alt held until the session ends.
    pub fn alt_tab_step(&self, backward: bool) {
        self.send(Input::AltTabStep(backward));
    }

    /// Releases the Alt held by a task-switcher session.
    pub fn alt_tab_end(&self) {
        self.send(Input::AltTabEnd);
    }

    /// Types text key by key, up to [`MOST_TYPED`] characters. Escape stops it.
    pub fn type_text(&self, text: String) {
        self.send(Input::Type(text));
    }

    /// Moves the pointer to a pixel, with these [`crate::buttons`] down.
    pub fn point(&self, x: u32, y: u32, buttons: u8, mods: Mods) {
        self.send(Input::Pointer(Point {
            x,
            y,
            buttons,
            mods,
        }));
    }

    /// Whether anybody looks. The server is not asked for pictures while nobody does.
    pub fn show(&self, on: bool) {
        self.send(Input::Shown(on));
    }
}

/// Signs in to the desktop at the other end of `stream`, which has to be safe already.
///
/// `password` is only waited for when the server asks for one, and `None` gives up. `news` is
/// called from the connection's own task, so it should not take long.
pub async fn open(
    stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    password: impl Future<Output = Option<String>> + Send + 'static,
    news: impl FnMut(News<'_>) + Send + 'static,
) -> Result<Desktop, Error> {
    let asked = Arc::new(AtomicBool::new(false));
    let typing = Arc::new(AtomicBool::new(false));
    let password = {
        let (asked, typing) = (asked.clone(), typing.clone());
        Alone::new(Box::pin(async move {
            asked.store(true, Ordering::Relaxed);
            typing.store(true, Ordering::Relaxed);
            let password = password.await;
            typing.store(false, Ordering::Relaxed);
            password.ok_or(VncError::NoPassword)
        }))
    };
    let encodings = [
        VncEncoding::Zrle,
        VncEncoding::CopyRect,
        VncEncoding::Raw,
        VncEncoding::CursorPseudo,
        VncEncoding::DesktopSizePseudo,
        VncEncoding::ExtendedDesktopSizePseudo,
        VncEncoding::LastRectPseudo,
    ];
    let connector = VncConnector::new(Alone::new(stream))
        .set_auth_method(password)
        .set_pixel_format(PixelFormat::rgba())
        .allow_shared(true);
    let connector = encodings
        .into_iter()
        .fold(connector, VncConnector::add_encoding);
    let explain = |e| explain(e, asked.load(Ordering::Relaxed));
    let mut signing_in = connector.build().map_err(explain)?.try_start();

    let mut waited = 0;
    let client = loop {
        tokio::select! {
            done = &mut signing_in => {
                break done.and_then(vnc::client::connector::VncState::finish).map_err(explain)?;
            }
            () = sleep(Duration::from_secs(1)) => {
                waited += u32::from(!typing.load(Ordering::Relaxed));
                if waited >= PATIENCE {
                    return Err(Error::Silent);
                }
            }
        }
    };
    let pace = match client.server_name().starts_with("QEMU") {
        true => SLOW_KEY,
        false => QUICK_KEY,
    };
    let (input, inputs) = mpsc::unbounded_channel();
    let pump = Pump {
        client,
        news,
        frame: Frame::default(),
        shown: true,
        fresh: false,
        whole: false,
        asked: Instant::now(),
        point: Point::default(),
        held: Mods::NONE,
        alt_tab: false,
        ordered: 0,
        keys: VecDeque::new(),
        room: Room::new(pace),
        extras: Extras::default(),
        told: Instant::now(),
    };
    let pump = tokio::spawn(pump.run(inputs)).abort_handle();
    Ok(Desktop {
        input,
        pump: Some(pump),
    })
}

fn explain(e: VncError, asked: bool) -> Error {
    match e {
        VncError::NoPassword => Error::Cancelled,
        VncError::WrongPassword => Error::Password(String::new()),
        // The library's own words, for want of a kind of error.
        VncError::General(said) if said.starts_with("Security type apart") => Error::SignIn,
        VncError::General(said) if asked => Error::Password(printable(&said)),
        VncError::General(said) => Error::Refused(printable(&said)),
        // Many servers just hang up on a wrong password.
        VncError::IoError(_) if asked => Error::Password(String::new()),
        VncError::InvalidSecurityTyep(_) => Error::SignIn,
        _ => Error::NotVnc,
    }
}

/// How many key events the server has room for.
struct Room {
    left: usize,
    since: Instant,
    /// How long it takes for one of them.
    pace: Duration,
}

impl Room {
    fn new(pace: Duration) -> Room {
        Room {
            left: KEYS_AT_ONCE,
            since: Instant::now(),
            pace,
        }
    }

    /// Takes room for one event, or says when there is some.
    fn take(&mut self) -> Result<(), Instant> {
        let done = self.since.elapsed().as_millis() / self.pace.as_millis();
        let done = usize::try_from(done).unwrap_or(KEYS_AT_ONCE);
        if self.left + done >= KEYS_AT_ONCE {
            *self = Room::new(self.pace);
        } else {
            self.left += done;
            self.since += self.pace * done as u32;
        }
        if self.left == 0 {
            return Err(self.since + self.pace);
        }
        self.left -= 1;
        Ok(())
    }
}

/// News besides the picture, until it is time to tell. Only the latest of each counts, so a server
/// can't flood whoever listens.
#[derive(Default)]
struct Extras {
    cursor: Option<Shape>,
    bell: bool,
    copied: Option<String>,
}

impl Extras {
    fn is_empty(&self) -> bool {
        self.cursor.is_none() && !self.bell && self.copied.is_none()
    }
}

/// Runs a connection.
struct Pump<N> {
    client: VncClient,
    news: N,
    frame: Frame,
    shown: bool,
    /// Something arrived since the server was last asked.
    fresh: bool,
    /// The next question is for the whole picture.
    whole: bool,
    /// When the server was last asked for what is new.
    asked: Instant,
    point: Point,
    /// The modifiers that are down there.
    held: Mods,
    /// Alt is held across task-switcher steps.
    alt_tab: bool,
    /// Switch-end barriers and deferred pointers still in the queue. Until these are sent,
    /// another pointer must not overtake them.
    ordered: usize,
    /// Wire events that wait for preceding paced keys.
    keys: VecDeque<Pending>,
    room: Room,
    extras: Extras,
    /// When extras were last told.
    told: Instant,
}

impl<N: FnMut(News<'_>) + Send> Pump<N> {
    async fn run(mut self, mut inputs: UnboundedReceiver<Input>) {
        let ended = loop {
            let (next_look, next_key) = (self.next_look(), self.next_key());
            let next_extras = (!self.extras.is_empty()).then(|| self.told + SHORTEST);
            let step = tokio::select! {
                event = self.client.recv_event() => match event {
                    Ok(event) => self.event(event),
                    Err(_) => Some(t("The connection was closed").to_owned()),
                },
                input = inputs.recv() => {
                    let Some(input) = input else { return };
                    self.input(input, &mut inputs).await.err().map(|e| self.lost(&e))
                }
                () = until(next_key) => self.type_keys().await.err().map(|e| self.lost(&e)),
                () = until(next_extras) => {
                    self.tell_extras();
                    None
                }
                () = until(next_look) => self.look().await.err().map(|e| self.lost(&e)),
            };
            if let Some(reason) = step {
                break reason;
            }
        };
        self.paint();
        self.tell_extras();
        (self.news)(News::Ended(ended));
    }

    fn lost(&self, e: &VncError) -> String {
        match e {
            // The task that reads knows more, and it closes the connection as well.
            VncError::ClientNotRunning => t("The connection was closed").into(),
            VncError::General(said) if said == "Channel closed" => {
                t("The connection was closed").into()
            }
            _ => tf!(
                "The connection was lost: {e}",
                e = printable(&e.to_string())
            ),
        }
    }

    /// When to ask the server for what is new.
    fn next_look(&self) -> Option<Instant> {
        let wait = if self.fresh { SHORTEST } else { LONGEST };
        self.shown.then(|| self.asked + wait)
    }

    async fn look(&mut self) -> Result<(), VncError> {
        self.paint();
        let whole = std::mem::take(&mut self.whole);
        self.fresh = false;
        self.asked = Instant::now();
        let ask = match whole {
            true => X11Event::FullRefresh,
            false => X11Event::Refresh,
        };
        self.client.input(ask).await
    }

    fn paint(&mut self) {
        let changed = self.frame.take_changed();
        if !changed.is_empty() {
            (self.news)(News::Picture {
                width: self.frame.width,
                height: self.frame.height,
                rgba: &self.frame.rgba,
                changed: &changed,
            });
        }
    }

    fn tell_extras(&mut self) {
        self.told = Instant::now();
        let Extras {
            cursor,
            bell,
            copied,
        } = std::mem::take(&mut self.extras);
        let bell = bell.then_some(News::Bell);
        let news = [cursor.map(News::Cursor), bell, copied.map(News::Copied)];
        news.into_iter().flatten().for_each(&mut self.news);
    }

    /// Says why, if this ends the connection.
    fn event(&mut self, event: VncEvent) -> Option<String> {
        let part = |r: vnc::Rect| [r.x, r.y, r.width, r.height].map(u32::from);
        match event {
            VncEvent::SetResolution(size) => self.resize(size.width, size.height),
            VncEvent::DesktopUpdate(update) => {
                if let Some(layout) = update.layout {
                    self.resize(layout.width, layout.height);
                }
            }
            VncEvent::RawImage(rect, rgba) => self.frame.put(part(rect), &rgba),
            VncEvent::Copy(to, from) => self.frame.copy(part(to), [from.x.into(), from.y.into()]),
            VncEvent::SetCursor(rect, rgba) => {
                let [x, y, width, height] = part(rect);
                let shape = Shape {
                    width,
                    height,
                    hot: [x, y],
                    rgba,
                };
                let fits = width <= LARGEST_CURSOR && height <= LARGEST_CURSOR;
                self.extras.cursor = Some(if fits { shape } else { Shape::default() });
            }
            VncEvent::Bell => self.extras.bell = true,
            VncEvent::Text(text) => self.extras.copied = Some(text),
            VncEvent::Error(why) => {
                return Some(tf!("The connection was lost: {why}", why = printable(&why)));
            }
            _ => {}
        }
        self.fresh = true;
        None
    }

    fn resize(&mut self, width: u16, height: u16) {
        // The first size comes with a question for the whole picture already.
        let first = self.frame.width == 0;
        if self.frame.resize(width.into(), height.into()) && !first {
            self.whole = true;
        }
    }

    async fn input(
        &mut self,
        input: Input,
        more: &mut UnboundedReceiver<Input>,
    ) -> Result<(), VncError> {
        let mut next = Some(input);
        while let Some(input) = next.take() {
            match input {
                Input::Pointer(mut point) => {
                    // Only the newest place counts, unless a button changed on the way.
                    while let Ok(input) = more.try_recv() {
                        match input {
                            Input::Pointer(newer)
                                if newer.buttons == point.buttons && newer.mods == point.mods =>
                            {
                                point = newer;
                            }
                            other => {
                                next = Some(other);
                                break;
                            }
                        }
                    }
                    if point.buttons != 0 || self.point.buttons != 0 {
                        self.end_alt_tab();
                    }
                    self.move_to(point).await?;
                }
                Input::AltTabStep(backward) => self.step_alt_tab(backward),
                Input::AltTabEnd => self.end_alt_tab(),
                Input::Press(mods, key) => {
                    self.end_alt_tab();
                    if key == keys::ESCAPE {
                        self.drop_typing();
                    }
                    self.queue(mods, key);
                }
                Input::Type(text) => {
                    self.end_alt_tab();
                    for c in text.chars().take(MOST_TYPED) {
                        let mods = Mods {
                            shift: keys::is_shifted(c),
                            ..Mods::NONE
                        };
                        if let Some(key) = keys::typing(c) {
                            self.queue(mods, key);
                        }
                    }
                }
                Input::Shown(on) => {
                    if !on {
                        self.end_alt_tab();
                    }
                    self.shown = on;
                    // Now rather than in a while.
                    self.fresh = on;
                }
            }
        }
        self.type_keys().await
    }

    async fn move_to(&mut self, mut to: Point) -> Result<(), VncError> {
        to.x = to.x.min(self.frame.width.saturating_sub(1));
        to.y = to.y.min(self.frame.height.saturating_sub(1));
        if self.ordered != 0 {
            self.queue_point(to);
            return self.type_keys().await;
        }
        self.prepare_point(to);
        if to.buttons != 0 {
            self.type_keys().await?;
        }
        self.client.input(Self::pointer_event(to)).await?;
        self.release_point();
        Ok(())
    }

    fn pointer_event(to: Point) -> X11Event {
        X11Event::PointerEvent((to.x as u16, to.y as u16, to.buttons).into())
    }

    /// Queue a pointer after the switcher's release. Unlike an immediate pointer, its
    /// modifiers must also be ordered with the keys before and after it.
    fn queue_point(&mut self, to: Point) {
        self.prepare_point(to);
        // Collapse only adjacent positions with identical button and modifier state.
        if let Some(Pending::Pointer(last)) = self.keys.back_mut()
            && last.buttons == to.buttons
            && last.mods == to.mods
        {
            *last = to;
        } else {
            self.keys.push_back(Pending::Pointer(to));
            self.ordered += 1;
        }
        self.release_point();
    }

    fn prepare_point(&mut self, to: Point) {
        self.point = to;
        if to.buttons != 0 {
            self.hold(to.mods);
        }
    }

    fn release_point(&mut self) {
        if self.point.buttons == 0 && !self.alt_tab {
            self.hold(Mods::NONE);
        }
    }

    fn drag_mods(&self) -> Mods {
        if self.point.buttons == 0 {
            Mods::NONE
        } else {
            self.point.mods
        }
    }

    /// Has exactly these modifiers down once all waiting keys are typed.
    fn hold(&mut self, mods: Mods) {
        for ((key, on), (_, was)) in mods.keys().into_iter().zip(self.held.keys()) {
            if on != was {
                self.keys.push_back(Pending::Key(key, on));
            }
        }
        self.held = mods;
    }

    /// Alt stays held between Tab taps. Shift belongs only to a backward tap.
    fn step_alt_tab(&mut self, backward: bool) {
        self.alt_tab = true;
        let alt = Mods {
            alt: true,
            ..Mods::NONE
        };
        self.tap(
            Mods {
                shift: backward,
                ..alt
            },
            keys::TAB,
            alt,
        );
    }

    fn end_alt_tab(&mut self) {
        if std::mem::take(&mut self.alt_tab) {
            self.hold(self.drag_mods());
            // A queued Alt-up is not an Alt-up the server has received yet.
            self.keys.push_back(Pending::SwitchEnd);
            self.ordered += 1;
        }
    }

    /// Lets go of everything after a key, so nothing stays down if the connection breaks.
    fn queue(&mut self, mods: Mods, key: u32) {
        self.tap(mods, key, self.drag_mods());
    }

    /// Both ordinary key taps and switcher steps restore their caller's modifiers.
    fn tap(&mut self, mods: Mods, key: u32, after: Mods) {
        self.hold(mods);
        self.keys
            .extend([Pending::Key(key, true), Pending::Key(key, false)]);
        self.hold(after);
    }

    /// Forgets the keys that wait, but lets go of those that may be down.
    fn drop_typing(&mut self) {
        let waiting = std::mem::take(&mut self.keys);
        if waiting.is_empty() {
            return;
        }
        let half = waiting
            .front()
            .copied()
            .filter(|event| matches!(event, Pending::Key(_, false)));
        let mods = Mods::NONE.keys().map(|(key, _)| Pending::Key(key, false));
        self.keys.extend(half.into_iter().chain(mods));
        self.held = Mods::NONE;
        let had_ordered = std::mem::take(&mut self.ordered) != 0;
        // Escape cancels typing, not already queued mouse button transitions. Rebuild their
        // modifier state after the forced releases instead of discarding a button-up.
        if had_ordered {
            self.keys.push_back(Pending::SwitchEnd);
            self.ordered += 1;
        }
        for event in waiting {
            if let Pending::Pointer(point) = event {
                self.queue_point(point);
            }
        }
    }

    /// Sends the waiting keys there is room for.
    async fn type_keys(&mut self) -> Result<(), VncError> {
        while let Some(event) = self.keys.front().copied() {
            match event {
                Pending::Key(key, down) => {
                    if self.room.take().is_err() {
                        break;
                    }
                    self.client
                        .input(X11Event::KeyEvent((key, down).into()))
                        .await?;
                }
                Pending::Pointer(point) => {
                    self.client.input(Self::pointer_event(point)).await?;
                    self.ordered -= 1;
                }
                Pending::SwitchEnd => self.ordered -= 1,
            }
            self.keys.pop_front();
        }
        Ok(())
    }

    /// When there is room for more keys, if some wait.
    fn next_key(&self) -> Option<Instant> {
        (!self.keys.is_empty()).then(|| self.room.since + self.room.pace)
    }
}

async fn until(when: Option<Instant>) {
    match when {
        Some(when) => sleep_until(when).await,
        None => std::future::pending().await,
    }
}
