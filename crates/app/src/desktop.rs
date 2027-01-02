//! Desktops over VNC. They always come through SSH, unless they are on this computer.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use tty_lang::{t, tf};

use rune::{
    Cursor, CursorImage, Drag, El, Key, KeyEvent, MagnifyEvent, Phase, Pixels, PointerButton,
    PointerEvent, SurfaceFit, SurfacePlace, Tx, WheelEvent, el,
};
use tokio::sync::oneshot;
use tty_core::{Host, Protocol, Tunnel};
use tty_ssh::{Ask, Connection, Display, Field, Whose};
use tty_vnc::{MOST_TYPED, Mods, News, Shape, buttons, keys};

use crate::layout::PaneId;
use crate::state::{Pane, Run, Window, explain};

/// How often a password may be wrong. Servers shut out whoever tries more.
const TRIES: usize = 3;
/// Points of a trackpad's scrolling that make one notch of a wheel.
const NOTCH: f32 = 40.0;
/// Notches at once. More would still be scrolling long after the fingers stopped.
const MOST_NOTCHES: f32 = 10.0;

/// Text that takes virtual machines more than a few seconds.
const LONG_TEXT: usize = 300;

/// What a pane keeps of a desktop.
#[derive(Default)]
pub struct Desktop {
    pub link: Option<tty_vnc::Desktop>,
    pub pixels: Pixels,
    pub cursor: Cursor,
    buttons: u8,
    /// Less than a notch of scrolling, kept for later.
    wheel: [f32; 2],
    /// What was copied there last. It only gets to the clipboard here when it is asked for.
    copied: Latest<String>,
}

/// The latest of something that a connection hands over. It waits here, and not in the window's
/// queue, so it can't pile up while the window is busy.
struct Latest<T>(Arc<Mutex<Option<T>>>);

impl<T> Default for Latest<T> {
    fn default() -> Latest<T> {
        Latest(Arc::default())
    }
}

impl<T> Clone for Latest<T> {
    fn clone(&self) -> Latest<T> {
        Latest(self.0.clone())
    }
}

impl<T> Latest<T> {
    /// True when nothing was waiting.
    fn put(&self, new: T) -> bool {
        let mut slot = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        slot.replace(new).is_none()
    }

    fn get(&self) -> Option<T>
    where
        T: Clone,
    {
        let slot = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        slot.clone()
    }

    fn take(&self) -> Option<T> {
        let mut slot = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        slot.take()
    }
}

/// Why there is no desktop.
enum Fault {
    Ssh(tty_ssh::Error),
    Here(u16, std::io::Error),
    Vnc(tty_vnc::Error),
}

impl From<tty_ssh::Error> for Fault {
    fn from(e: tty_ssh::Error) -> Fault {
        Fault::Ssh(e)
    }
}

impl From<tty_vnc::Error> for Fault {
    fn from(e: tty_vnc::Error) -> Fault {
        Fault::Vnc(e)
    }
}

impl Fault {
    fn explain(&self) -> (String, String) {
        match self {
            Fault::Ssh(e) => explain(e),
            Fault::Here(port, e) => (
                t("Can't connect").into(),
                tf!(
                    "Port {port} of this computer: {e}.",
                    port,
                    e = tty_ssh::unreached(e)
                ),
            ),
            Fault::Vnc(tty_vnc::Error::Cancelled) => explain(&tty_ssh::Error::Cancelled),
            Fault::Vnc(e @ tty_vnc::Error::Password(_)) => {
                (t("Not signed in").into(), sentence(e.to_string()))
            }
            Fault::Vnc(e) => (t("No desktop").into(), sentence(e.to_string())),
        }
    }
}

fn sentence(words: String) -> String {
    match words.ends_with(['.', '!', '?', '。', '！', '？']) {
        true => words,
        false => tf!("{words}.", words),
    }
}

/// Everything that is needed to connect, away from the window.
struct Call<A> {
    host: Host,
    tunnel: Tunnel,
    /// Open already, to the last host on the way.
    shared: Option<Arc<Connection>>,
    known_hosts: PathBuf,
    /// For the terminals that share the connection later.
    display: Option<Display>,
    ask: A,
}

impl<A: Fn(Ask) + Clone + Send + Sync + 'static> Call<A> {
    async fn connect<N: FnMut(News<'_>) + Send + 'static>(
        mut self,
        news: impl Fn() -> N,
    ) -> Result<(tty_vnc::Desktop, Option<Arc<Connection>>), Fault> {
        let mut note = String::new();
        for tried in 1.. {
            let password = self.password(note);
            let (opened, connection) = match &self.tunnel {
                Tunnel::Here { port } => {
                    let stream = tty_vnc::connect_here(*port).await;
                    let stream = stream.map_err(|e| Fault::Here(*port, e))?;
                    (tty_vnc::open(stream, password, news()).await, None)
                }
                Tunnel::Ssh { address, port, .. } => {
                    let (address, port) = (address.clone(), *port);
                    let connection = self.connection().await?;
                    let stream = connection.tunnel(&address, port).await?;
                    let opened = tty_vnc::open(stream, password, news()).await;
                    (opened, Some(connection))
                }
            };
            note = match opened {
                Ok(desktop) => return Ok((desktop, connection)),
                Err(e @ tty_vnc::Error::Password(_)) if tried < TRIES => sentence(e.to_string()),
                Err(e) => return Err(e.into()),
            };
        }
        Err(tty_vnc::Error::Cancelled.into())
    }

    /// The connection to the last host on the way, which lasts for the next try as well.
    async fn connection(&mut self) -> Result<Arc<Connection>, Fault> {
        if let Some(open) = self.shared.as_ref().filter(|c| !c.is_closed()) {
            return Ok(open.clone());
        }
        let route = match &self.tunnel {
            Tunnel::Ssh { route, .. } => route.clone(),
            Tunnel::Here { .. } => Vec::new(),
        };
        let (known_hosts, display) = (self.known_hosts.clone(), self.display.clone());
        let opened = Connection::open(route, known_hosts, display, self.ask.clone()).await?;
        Ok(self.shared.insert(Arc::new(opened)).clone())
    }

    /// The password of the host's identity, or one that is asked for. `note` says what was wrong
    /// with the last one.
    fn password(&self, note: String) -> impl Future<Output = Option<String>> + Send + 'static {
        let (ask, host) = (self.ask.clone(), self.host.clone());
        async move {
            if note.is_empty() {
                let (answer, saved) = oneshot::channel();
                ask(Ask::Account {
                    host: Box::new(host.clone()),
                    answer,
                });
                if let Some(saved) = saved.await.ok()? {
                    return Some(saved.password.to_string());
                }
            }
            let (answer, typed) = oneshot::channel();
            let field = Field {
                label: t("VNC password").into(),
                visible: false,
            };
            ask(Ask::Secrets {
                title: tf!("Sign in to {host}", host = host.title()),
                note,
                said: None,
                fields: vec![field],
                account: Some(Box::new(Whose {
                    host,
                    user: String::new(),
                })),
                answer,
            });
            let typed = typed.await.ok()?;
            typed.first().map(|password| password.to_string())
        }
    }
}

impl Window {
    /// Connects a pane to a desktop, through the hosts on the way.
    pub fn connect_desktop(&mut self, id: PaneId, host: Host) {
        let tunnel = match self.library.tunnel(&host) {
            Ok(tunnel) => tunnel,
            Err(reason) => return self.fail(id, t("Can't connect").into(), reason),
        };
        let Some(known_hosts) = self.known_hosts(id) else {
            return;
        };
        let gate = match &tunnel {
            Tunnel::Ssh { route, .. } => route.last().cloned(),
            Tunnel::Here { .. } => None,
        };
        let shared = gate.as_ref().and_then(|gate| self.shared_connection(gate));
        let display = gate.as_ref().and_then(|gate| self.display(gate));
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        let start = pane.start_count();
        let pixels = Pixels::new();
        let (cursor, copied) = (Latest::default(), Latest::default());
        pane.desktop = Some(Box::new(Desktop {
            pixels: pixels.clone(),
            copied: copied.clone(),
            ..Desktop::default()
        }));
        pane.gate = gate;
        let call = Call {
            host,
            tunnel,
            shared,
            known_hosts,
            display,
            ask: self.asker(id, start),
        };
        let app = self.link.app.clone();
        let news = move || {
            let (app, pixels) = (app.clone(), pixels.clone());
            let (cursor, copied) = (cursor.clone(), copied.clone());
            move |news: News<'_>| {
                let news = match news {
                    // Wakes the window by itself.
                    News::Picture {
                        width,
                        height,
                        rgba,
                        changed,
                    } => return pixels.update_rects(width, height, rgba, changed),
                    // One that waits is on its way to the window already.
                    News::Cursor(shape) => match cursor.put(shape) {
                        true => Told::Cursor(cursor.clone()),
                        false => return,
                    },
                    News::Bell => Told::Bell,
                    News::Copied(text) => {
                        copied.put(text);
                        return;
                    }
                    News::Ended(why) => Told::Ended(why),
                };
                app.update_if(move |s, _| {
                    let current = s.panes.get(&id).is_some_and(|p| p.start_count() == start);
                    current && s.desktop_news(id, news)
                });
            }
        };
        self.run_connecting(id, call.connect(news), move |s, result, _| match result {
            Ok((desktop, connection)) => {
                desktop.show(s.is_shown(id));
                // One that is over already has said so.
                let pane = s.panes.get_mut(&id);
                let Some(pane) = pane.filter(|p| p.run == Run::Connecting) else {
                    return;
                };
                pane.connection = connection;
                pane.run = Run::Live;
                if let Some(shown) = &mut pane.desktop {
                    shown.link = Some(desktop);
                }
            }
            Err(Fault::Ssh(e)) => s.refused(id, &e),
            Err(e) => {
                let (title, detail) = e.explain();
                s.fail(id, title, detail);
                if let Fault::Here(..) | Fault::Vnc(tty_vnc::Error::Silent) = e {
                    s.not_reached(id);
                }
            }
        });
    }

    /// True when the window should be drawn again.
    fn desktop_news(&mut self, id: PaneId, news: Told) -> bool {
        let scale = self.scale;
        let Some(pane) = self.panes.get_mut(&id) else {
            return false;
        };
        let Some(desktop) = &mut pane.desktop else {
            return false;
        };
        match news {
            Told::Cursor(latest) => match latest.take() {
                Some(shape) => desktop.cursor = cursor(&shape, scale),
                None => return false,
            },
            Told::Bell => return self.ring(id),
            Told::Ended(why) => {
                desktop.link = None;
                desktop.cursor = Cursor::Default;
                pane.connection = None;
                pane.run = Run::Ended(why);
            }
        }
        true
    }

    /// Tells the desktops which of them are looked at.
    pub fn show_desktops(&self) {
        for (id, pane) in &self.panes {
            if let Some(link) = pane.desktop_link() {
                link.show(self.is_shown(*id));
            }
        }
    }

    /// Whether the desktop in use should get this shortcut, which means something there, too.
    pub fn is_for_desktop(&self, event: &KeyEvent) -> bool {
        let typing = self.typing.and_then(|id| self.panes.get(&id));
        let types = matches!(event.key, Key::Command(_) | Key::Text(_));
        types && typing.is_some_and(|p| p.desktop_link().is_some())
    }

    pub fn desktop_key(&self, id: PaneId, event: &KeyEvent, base: Option<char>) -> bool {
        let Some(link) = self.panes.get(&id).and_then(Pane::desktop_link) else {
            return false;
        };
        let Some(event) = &crate::keys::for_program(event) else {
            return false;
        };
        if let Key::Text(text) = &event.key
            && text.chars().count() > 1
        {
            link.type_text(text.clone());
            return true;
        }
        let Some((mods, key)) = stroke(event, base) else {
            return false;
        };
        link.press(mods, key);
        true
    }

    pub fn send_delete(&mut self) {
        let pane = self.focused_pane();
        if let Some(link) = pane.and_then(Pane::desktop_link) {
            link.press(Mods::CTRL_ALT, keys::DELETE);
        } else if pane.and_then(Pane::remote_link).is_some() {
            self.tell_remote(tty_rdp::Order::Delete);
        } else {
            self.say(t("Only for remote desktops"));
        }
    }

    /// Puts what was copied in a desktop into the clipboard here.
    pub fn copy_from_desktop(&mut self, tx: &mut Tx) {
        let desktop = self.focused_pane().and_then(|p| p.desktop.as_ref());
        let copied = desktop.and_then(|d| d.copied.get());
        let Some(copied) = copied.filter(|text| !text.is_empty()) else {
            return self.say(t("Remote clipboard is empty"));
        };
        tx.copy(copied);
        self.say(t("Remote clipboard copied"));
    }

    /// Text goes in key by key. A desktop's clipboard only knows Western letters.
    pub fn type_into_desktop(&mut self, id: PaneId, text: &str) {
        let Some(link) = self.panes.get(&id).and_then(Pane::desktop_link) else {
            return;
        };
        if text.chars().count() > MOST_TYPED {
            return self.say(tf!(
                "Text too long to type. Maximum {MOST_TYPED} characters",
                MOST_TYPED
            ));
        }
        link.type_text(text.replace("\r\n", "\n"));
        if text.len() > LONG_TEXT {
            self.say(t("Typing… Escape stops"));
        }
    }

    fn desktop_point(&mut self, id: PaneId, at: [f32; 2], mods: rune::Mods) {
        let scale = self.scale;
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        if let (Some(desktop), Some(link)) = (&pane.desktop, pane.desktop_link())
            && let Some([x, y]) = pixel(pane, at, scale)
        {
            link.point(x, y, desktop.buttons, held(mods));
        }
    }

    fn desktop_drag(&mut self, id: PaneId, drag: &Drag, tx: &mut Tx) {
        let bit = match tx.button() {
            PointerButton::Secondary => buttons::RIGHT,
            PointerButton::Middle => buttons::MIDDLE,
            _ => buttons::LEFT,
        };
        if drag.phase == Phase::Down {
            self.focus_pane(id, tx);
        }
        let desktop = self.panes.get_mut(&id).and_then(|p| p.desktop.as_mut());
        let Some(desktop) = desktop else { return };
        match drag.phase {
            Phase::Down => desktop.buttons |= bit,
            Phase::Move => {}
            Phase::Up => desktop.buttons &= !bit,
        }
        self.desktop_point(id, [drag.x, drag.y], tx.mods());
    }

    /// Turns the wheel by notches, right and down.
    fn desktop_scroll(&mut self, id: PaneId, by: [f32; 2], at: [f32; 2], mods: rune::Mods) -> bool {
        let scale = self.scale;
        let Some(pane) = self.panes.get_mut(&id) else {
            return false;
        };
        let Some(desktop) = pane.desktop.as_mut().filter(|d| d.link.is_some()) else {
            return false;
        };
        let turns = turns(&mut desktop.wheel, by);
        let down = desktop.buttons;
        if let (Some([x, y]), Some(link)) = (pixel(pane, at, scale), pane.desktop_link()) {
            for bit in turns {
                link.point(x, y, down | bit, held(mods));
                link.point(x, y, down, held(mods));
            }
        }
        true
    }

    fn desktop_wheel(&mut self, id: PaneId, event: WheelEvent) -> bool {
        // Rune says how far the content moves, which is against the wheel.
        let notches = |d: f32| match event.precise {
            true => -d / NOTCH,
            false if d == 0.0 => 0.0,
            false => -d.signum(),
        };
        let by = [notches(event.dx), notches(event.dy)];
        // Shift has already turned it sideways.
        let mods = rune::Mods {
            shift: false,
            ..event.mods
        };
        self.desktop_scroll(id, by, [event.x, event.y], mods)
    }

    /// Ctrl and the wheel mean something to programs there.
    fn desktop_zoom(&mut self, id: PaneId, event: MagnifyEvent) -> bool {
        let notches = event.ticks.unwrap_or(event.delta * 5.0);
        let ctrl = rune::Mods {
            ctrl: true,
            ..rune::Mods::default()
        };
        self.desktop_scroll(id, [0.0, -notches], [event.x, event.y], ctrl)
    }
}

/// [`News`] for the window's own thread.
enum Told {
    Cursor(Latest<Shape>),
    Bell,
    Ended(String),
}

/// The pixel of the desktop at a place in the pane.
pub fn pixel(pane: &Pane, at: [f32; 2], scale: f32) -> Option<[u32; 2]> {
    let (area, size) = (pane.pointer.area?, pane.desktop.as_ref()?.pixels.size());
    let fit = SurfaceFit::Fit;
    let point = fit.source_point_clamped_scaled(SurfacePlace::CENTRED, area, size, at, scale)?;
    Some(point.map(|v| v.max(0.0) as u32))
}

/// The buttons to press for turning a wheel, with what is less than a notch kept in `rest`.
fn turns(rest: &mut [f32; 2], by: [f32; 2]) -> Vec<u8> {
    let ways = [
        (buttons::WHEEL_LEFT, buttons::WHEEL_RIGHT),
        (buttons::WHEEL_UP, buttons::WHEEL_DOWN),
    ];
    let mut out = Vec::new();
    for ((rest, by), (back, on)) in rest.iter_mut().zip(by).zip(ways) {
        *rest += by;
        let whole = rest.trunc();
        *rest -= whole;
        let bit = if whole < 0.0 { back } else { on };
        let count = whole.abs().min(MOST_NOTCHES) as usize;
        out.extend(std::iter::repeat_n(bit, count));
    }
    out
}

fn cursor(shape: &Shape, scale: f32) -> Cursor {
    // Some servers hide theirs, or send an empty one when they draw it themselves.
    let hidden = shape.rgba.iter().skip(3).step_by(4).all(|a| *a == 0);
    let image = CursorImage::rgba(shape.width, shape.height, &shape.rgba, shape.hot, scale);
    match image {
        Some(image) if !hidden => Cursor::Image(image),
        _ => Cursor::Default,
    }
}

fn held(m: rune::Mods) -> Mods {
    Mods {
        shift: m.shift,
        ctrl: m.ctrl,
        alt: m.alt,
        logo: m.logo,
    }
}

/// The key to press in a desktop. `base` is the character the key types on its own.
fn stroke(event: &KeyEvent, base: Option<char>) -> Option<(Mods, u32)> {
    let mut mods = held(event.mods);
    let key = match &event.key {
        Key::Text(text) => {
            let c = text.chars().next()?;
            // AltGr is reported as Ctrl and Alt, but the text it typed is all there is to it.
            if mods.ctrl && mods.alt {
                (mods.ctrl, mods.alt) = (false, false);
            }
            // The desktop may have another keyboard, so what counts is the character.
            if c.is_ascii() {
                mods.shift = keys::is_shifted(c);
            }
            keys::typing(c)?
        }
        Key::Command(c) => {
            let c = base.filter(char::is_ascii).unwrap_or(*c);
            keys::typing(match mods.shift {
                true => c.to_ascii_uppercase(),
                false => c.to_ascii_lowercase(),
            })?
        }
        Key::Enter => keys::ENTER,
        Key::Tab => keys::TAB,
        Key::Backspace => keys::BACKSPACE,
        Key::Escape => keys::ESCAPE,
        Key::Delete => keys::DELETE,
        Key::Insert => keys::INSERT,
        Key::Home => keys::HOME,
        Key::End => keys::END,
        Key::PageUp => keys::PAGE_UP,
        Key::PageDown => keys::PAGE_DOWN,
        Key::Up => keys::UP,
        Key::Down => keys::DOWN,
        Key::Left => keys::LEFT,
        Key::Right => keys::RIGHT,
        Key::PrintScreen => keys::PRINT,
        Key::Pause => keys::PAUSE,
        Key::ContextMenu => keys::MENU,
        Key::Function(n) => keys::function(*n)?,
        _ => return None,
    };
    Some((mods, key))
}

/// The picture, with the keyboard and the mouse in it.
pub fn view(id: PaneId, pane: &Pane, desktop: &Desktop) -> El {
    let mut view = el()
        .key(crate::pane::term_key(id))
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .clip_rounded(0.0)
        .focusable(true)
        .no_focus_ring()
        .on_layout_tx(move |s: &mut Window, [_, _, w, h], tx| s.fit(id, w, h, tx))
        .on_focus_change(move |s: &mut Window, on, _| s.term_focus(id, on))
        .on_key(move |s: &mut Window, event, tx| s.term_key(id, event, tx));
    if pane.desktop_link().is_none() {
        return match &pane.run {
            // The last picture stays, as the text of a terminal does.
            Run::Ended(_) => view.child(picture(desktop).opacity(0.5)),
            // Example pictures are live without a connection.
            Run::Live => view.child(picture(desktop)),
            _ => view,
        };
    }
    view = view
        .cursor(desktop.cursor)
        .pointer_buttons([PointerButton::Middle, PointerButton::Secondary])
        .on_drag(move |s: &mut Window, drag, tx| s.desktop_drag(id, drag, tx))
        .on_pointer_move_local(move |s: &mut Window, at: PointerEvent, tx| {
            s.desktop_point(id, [at.x, at.y], tx.mods());
            tx.live_only();
        })
        .on_wheel(move |s: &mut Window, event, _| s.desktop_wheel(id, event))
        .on_magnify(move |s: &mut Window, event, _| s.desktop_zoom(id, event));
    view.child(picture(desktop))
}

fn picture(desktop: &Desktop) -> El {
    el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .inert()
        .pixels_fit(&desktop.pixels, SurfaceFit::Fit)
}

/// Where a desktop is, and what keeps it private on the way there.
pub fn describe(host: &Host) -> String {
    if host.protocol == Protocol::Rdp {
        return host.target();
    }
    match host.jump.as_str() {
        "" if tty_core::is_here(&host.address) => {
            tf!("{target}, on this computer", target = host.target())
        }
        "" => tf!("{target}, through SSH", target = host.target()),
        jump => tf!("{target}, through {jump}", target = host.target(), jump),
    }
}

/// What the host's dialog says about VNC.
pub fn advice() -> String {
    t("VNC is unencrypted and only connects through SSH (the host itself or a jump host). The server can recover the first 8 password characters: do not reuse it.").to_string()
}

#[cfg(feature = "demo")]
impl Desktop {
    pub fn picture(width: u32, height: u32, rgba: Vec<u8>) -> Desktop {
        Desktop {
            pixels: Pixels::from_rgba(width, height, rgba),
            ..Desktop::default()
        }
    }
}

#[cfg(test)]
impl Desktop {
    /// Has a link that leads nowhere, for tests that need a connected pane.
    pub fn detached_for_test() -> Desktop {
        Desktop {
            link: Some(tty_vnc::Desktop::detached_for_test()),
            ..Desktop::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(key: Key, mods: rune::Mods, base: Option<char>) -> Option<(Mods, u32)> {
        stroke(&KeyEvent { key, mods }, base)
    }

    #[test]
    fn what_was_typed_counts_and_not_the_keys_it_took() {
        let none = rune::Mods::default();
        let shift = rune::Mods {
            shift: true,
            ..none
        };
        let altgr = rune::Mods {
            ctrl: true,
            alt: true,
            ..none
        };
        let text = |t: &str| Key::Text(t.into());
        assert_eq!(press(text("a"), none, None), Some((Mods::NONE, 0x61)));
        assert_eq!(press(text("A"), shift, None), Some((Mods::SHIFT, 0x41)));
        // A German keyboard has / on Shift and 7, and @ on AltGr and Q.
        assert_eq!(press(text("/"), shift, None), Some((Mods::NONE, 0x2f)));
        assert_eq!(press(text("@"), altgr, None), Some((Mods::SHIFT, 0x40)));
        let ctrl = rune::Mods { ctrl: true, ..none };
        let held = Mods {
            ctrl: true,
            ..Mods::NONE
        };
        let command = press(Key::Command('c'), ctrl, Some('c'));
        assert_eq!(command, Some((held, 0x63)));
        // Ctrl works from a Russian keyboard as well.
        let command = press(Key::Command('c'), ctrl, Some('с'));
        assert_eq!(command, Some((held, 0x63)));
        assert_eq!(
            press(Key::Function(5), none, None),
            Some((Mods::NONE, 0xffc2))
        );
        assert_eq!(press(Key::CapsLock, none, None), None);
    }

    #[test]
    fn a_wheel_turns_in_whole_notches() {
        let mut rest = [0.0; 2];
        assert_eq!(turns(&mut rest, [0.0, 1.0]), [buttons::WHEEL_DOWN]);
        assert!(turns(&mut rest, [0.0, -0.6]).is_empty());
        assert_eq!(turns(&mut rest, [0.0, -0.6]), [buttons::WHEEL_UP]);
        assert_eq!(turns(&mut rest, [1.0, 0.0]), [buttons::WHEEL_RIGHT]);
        assert_eq!(turns(&mut rest, [0.0, 5000.0]).len(), 10);
    }

    #[test]
    fn a_cursor_that_shows_nothing_is_the_usual_one() {
        let shape = |rgba: &[u8]| Shape {
            width: 1,
            height: 1,
            hot: [0, 0],
            rgba: rgba.to_vec(),
        };
        let is_image = |s: &Shape| matches!(cursor(s, 1.0), Cursor::Image(_));
        assert!(is_image(&shape(&[1, 2, 3, 255])));
        assert!(!is_image(&shape(&[1, 2, 3, 0])));
        assert!(!is_image(&Shape::default()));
        assert!(!is_image(&shape(&[1])));
    }
}
