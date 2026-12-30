//! Remote desktops: in a tab, shown by a process of their own, or in Windows' own Remote Desktop.
//! That one asks for the password itself, or takes the one of the host's identity, which is lent
//! to Windows until the connection had time to start.

use std::cell::Cell;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;
use tty_lang::{later, t, tf};

use rune::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use rune::{AppHandle, Color, El, ImageFilter, NativeView, NativeViewId, Pixels, Tx, el, row};
use tokio::sync::{mpsc, oneshot};
use tty_core::Host;
use tty_rdp::{ARGUMENT, Connect, Desktop, End, News, Order, codes};
use tty_ssh::{Ask, Field, SAVED_WRONG, Saved, Whose, Zeroizing};

use crate::dialogs::Dialog;
use crate::icons;
use crate::layout::PaneId;
use crate::look::Look;
use crate::state::{Pane, Run, Window, explain};
use crate::view::icon_toggle;

/// How often a password may be wrong. Windows locks accounts after a few.
const TRIES: usize = 3;

/// What a pane keeps of a desktop that is shown in it.
pub struct Remote {
    /// The place in Lux's window that the other process puts its own window in.
    view: NativeView,
    pub link: Option<Desktop>,
    /// The picture is scaled to the pane, and the desktop keeps its size.
    pub scaled: bool,
    /// What it showed when it was covered. Lies under the desktop, which hides meanwhile.
    still: Option<Pixels>,
}

/// How long a still stays under a desktop that is back, which has to draw first.
const BACK: Duration = Duration::from_millis(300);
/// A window that isn't drawn tells nothing, and what covers the desktops can't wait for it.
const DRAWN: Duration = Duration::from_millis(150);

/// Where the desktops are on the way between themselves and their stills. The window can't draw over
/// a desktop, so it hides under menus and dialogs. Those wait until the still is on the screen, or
/// the pane would flash.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Phase {
    #[default]
    Live,
    /// The stills are not on the screen yet.
    Asked,
    /// Something may cover the desktops.
    Covered,
    /// The desktops are back.
    Back,
}

#[derive(Default)]
pub struct Stills {
    phase: Cell<Phase>,
    /// Counts the changes, so that what was meant for an earlier one does nothing.
    count: Cell<u64>,
}

impl Stills {
    pub fn are_shown(&self) -> bool {
        self.phase.get() == Phase::Covered
    }

    fn turn(&self, phase: Phase) -> u64 {
        self.phase.set(phase);
        self.count.set(self.count.get() + 1);
        self.count.get()
    }

    fn is(&self, phase: Phase, count: u64) -> bool {
        self.phase.get() == phase && self.count.get() == count
    }
}

/// Holds on to a desktop's place in the window until the last process that uses it is gone, also
/// when the pane is not there any more. Taking the place away earlier would have Lux wait for that
/// process.
struct Hold {
    app: AppHandle<Window>,
    view: NativeViewId,
}

impl Drop for Hold {
    fn drop(&mut self) {
        let view = self.view;
        self.app
            .update(move |s, _| s.places.retain(|p| p.id() != view));
    }
}

/// Why there is no desktop.
enum Fault {
    Cancelled,
    NoStart(std::io::Error),
    Ended(End),
}

impl Fault {
    fn explain(self) -> (String, String) {
        match self {
            Fault::Cancelled => explain(&tty_ssh::Error::Cancelled),
            Fault::NoStart(e) => (t("Remote Desktop did not start").into(), tf!("{e}.", e)),
            Fault::Ended(end) if codes::WRONG.contains(&end.code) => {
                (t("Not signed in").into(), reason(end))
            }
            Fault::Ended(end) => (t("No desktop").into(), reason(end)),
        }
    }
}

/// What Windows says about the end, or something plain.
fn reason(end: End) -> String {
    match end.words.trim() {
        _ if codes::USUAL.contains(&end.code) => t("Disconnected").into(),
        "" => tf!("Remote Desktop ended with code {code}", code = end.code),
        words => words.to_owned(),
    }
}

/// Everything that is needed to connect, away from the window.
struct Call<A> {
    host: Host,
    /// All but the user and the password.
    to: Connect,
    hold: Arc<Hold>,
    ask: A,
}

type Told = mpsc::UnboundedReceiver<News>;

impl<A: Fn(Ask) + Clone + Send + Sync + 'static> Call<A> {
    async fn connect(self) -> Result<(Desktop, Told), Fault> {
        let (mut note, mut user) = (String::new(), self.host.user.clone());
        for tried in 1.. {
            let (saved, given) = self.sign_in(note, user, tried == 1).await?;
            user = given.user.clone();
            let to = Connect {
                user: given.user,
                password: given.password,
                ..self.to.clone()
            };
            let (tell, mut told) = mpsc::unbounded_channel();
            let hold = self.hold.clone();
            let news = move |new| {
                let _until_the_end = &hold;
                let _ = tell.send(new);
            };
            let program = std::env::current_exe().map_err(Fault::NoStart)?;
            let mut command = Command::new(program);
            command.arg(ARGUMENT);
            command.env(tty_lang::VARIABLE, tty_lang::language().tag());
            let desktop = Desktop::start(command, to, news).map_err(Fault::NoStart)?;
            let end = loop {
                match told.recv().await {
                    Some(News::Connected) => return Ok((desktop, told)),
                    Some(News::Ended(end)) => break end,
                    Some(News::Gone) | None => break End::default(),
                    Some(_) => {}
                }
            };
            // The next one gets the same place, so this one leaves it first.
            drop(desktop);
            while told.recv().await.is_some() {}
            if !codes::WRONG.contains(&end.code) || tried == TRIES {
                return Err(Fault::Ended(end));
            }
            note = match saved {
                true => t(SAVED_WRONG).into(),
                false => t("The user or the password is wrong.").into(),
            };
        }
        Err(Fault::Cancelled)
    }

    /// The host's identity, or what is typed. True when it is from the safe.
    async fn sign_in(
        &self,
        note: String,
        user: String,
        first: bool,
    ) -> Result<(bool, Saved), Fault> {
        if first {
            let (answer, saved) = oneshot::channel();
            (self.ask)(Ask::Account {
                host: Box::new(self.host.clone()),
                answer,
            });
            if let Some(saved) = saved.await.map_err(|_| Fault::Cancelled)? {
                return Ok((!saved.typed, saved));
            }
        }
        let title = tf!("Sign in to {host}", host = self.host.title());
        // The window asks for the user along with it.
        let field = Field {
            label: t("Password").into(),
            visible: false,
        };
        let whose = Box::new(Whose {
            host: self.host.clone(),
            user: user.clone(),
        });
        let password = self.typed(&title, note, field, Some(whose)).await?;
        let typed = Saved {
            user,
            password,
            typed: true,
            sent: Arc::default(),
        };
        Ok((false, typed))
    }

    async fn typed(
        &self,
        title: &str,
        note: String,
        field: Field,
        account: Option<Box<Whose>>,
    ) -> Result<Zeroizing<String>, Fault> {
        let (answer, typed) = oneshot::channel();
        (self.ask)(Ask::Secrets {
            title: title.to_owned(),
            note,
            said: None,
            fields: vec![field],
            account,
            answer,
        });
        let typed = typed.await.ok().and_then(|typed| typed.into_iter().next());
        typed.ok_or(Fault::Cancelled)
    }
}

impl Window {
    /// Shows a remote desktop in a pane.
    pub fn connect_remote(&mut self, id: PaneId, mut host: Host) {
        // The switch may have been turned since the pane was opened.
        if let Some(now) = self.library.host(host.id).filter(|h| h.same_place(&host)) {
            (host.own_clipboard, host.scaled) = (now.own_clipboard, now.scaled);
        }
        if let Err(reason) = host.check() {
            return self.fail(id, t("Can't connect").into(), reason.into());
        }
        let view = NativeView::new();
        let Some(parent) = window_of(&view) else {
            let why = t("No window available.");
            return self.fail(id, t("Remote Desktop did not start").into(), why.into());
        };
        let (scale, back) = (self.scale, bytes(self.look().pane));
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        if let Some(shown) = pane.desktop_host() {
            (shown.own_clipboard, shown.scaled) = (host.own_clipboard, host.scaled);
        }
        let start = pane.start_count();
        let [width, height] = pane.pointer.area.unwrap_or([1024.0, 768.0]);
        pane.remote = Some(Box::new(Remote {
            view: view.clone(),
            link: None,
            scaled: host.scaled,
            still: None,
        }));
        let hold = Arc::new(Hold {
            app: self.link.app.clone(),
            view: view.id(),
        });
        self.places.push(view);
        let call = Call {
            to: Connect {
                parent,
                width: (width * scale) as u32,
                height: (height * scale) as u32,
                scale: (scale * 100.0).round() as u32,
                back,
                address: host.address.clone(),
                port: host.port(),
                title: host.title().to_owned(),
                clipboard: !host.own_clipboard,
                scaled: host.scaled,
                ..Connect::default()
            },
            host,
            hold,
            ask: self.asker(id, start),
        };
        self.run_connecting(id, call.connect(), move |s, result, _| match result {
            Ok((desktop, mut told)) => {
                let Some(pane) = s.panes.get_mut(&id) else {
                    return;
                };
                pane.run = Run::Live;
                if let Some(remote) = &mut pane.remote {
                    remote.link = Some(desktop);
                }
                let app = s.link.app.clone();
                s.link.runtime.spawn(async move {
                    while let Some(new) = told.recv().await {
                        app.update_if(move |s, tx| {
                            let current =
                                s.panes.get(&id).is_some_and(|p| p.start_count() == start);
                            current && s.remote_news(id, new, tx)
                        });
                    }
                });
            }
            Err(fault) => {
                let away = matches!(&fault, Fault::Ended(end) if codes::AWAY.contains(&end.code));
                let (title, detail) = fault.explain();
                s.fail(id, title, detail);
                if away {
                    s.not_reached(id);
                }
            }
        });
    }

    /// True when the window should be drawn again.
    fn remote_news(&mut self, id: PaneId, new: News, tx: &mut Tx) -> bool {
        match new {
            // Windows has given it the keyboard already. Lux has to know, too.
            News::Clicked if self.typing != Some(id) && self.is_shown(id) => {
                self.focus_pane(id, tx);
            }
            News::Released if self.focused() == Some(id) => self.leave_remote(id, tx),
            News::Fixed => {
                let Some(remote) = self.panes.get_mut(&id).and_then(|p| p.remote.as_mut()) else {
                    return false;
                };
                remote.scaled = true;
                if self.is_shown(id) {
                    self.say(
                        t("Resize needs a reconnect here, so the picture is scaled. Toggle in the pane header"),
                    );
                }
            }
            // The server keeps the old size, however often it is asked in the same connection.
            News::Stuck => self.start(id, tx),
            News::Ended(end) => {
                let Some(pane) = self.panes.get_mut(&id) else {
                    return false;
                };
                pane.remote = None;
                pane.run = Run::Ended(reason(end));
                if self.focused() == Some(id) {
                    self.refocus(tx);
                }
            }
            _ => return false,
        }
        true
    }

    /// Takes the keyboard out of a desktop. Its button is next to it, and from there Tab leads on.
    fn leave_remote(&mut self, id: PaneId, tx: &mut Tx) {
        tx.focus(crate::pane::keys_button(id), true);
        if let Some(link) = self.panes.get(&id).and_then(Pane::remote_link) {
            link.tell(Order::Release);
        }
    }

    /// A press on the header of a pane. On that of the desktop in use, it takes the keyboard out.
    pub fn press_header(&mut self, id: PaneId, tx: &mut Tx) {
        let remote = self
            .panes
            .get(&id)
            .is_some_and(|p| p.remote_link().is_some());
        match remote && self.focused() == Some(id) {
            true => self.leave_remote(id, tx),
            false => self.focus_pane(id, tx),
        }
    }

    /// Whether something is about to be drawn over the desktops.
    fn covers_desktops(&self) -> bool {
        self.menu.is_some()
            || self.palette.is_some()
            || self.dialog.is_some()
            || !self.questions.is_empty()
            || self.carry.is_some()
    }

    /// Whether what covers the desktops has to wait for their stills. Asked each time the window is
    /// drawn.
    pub fn waits_for_stills(&self) -> bool {
        let stills = &self.stills;
        match (stills.phase.get(), self.covers_desktops()) {
            // Nothing to wait for, also when a desktop comes up under a dialog that is there
            // already. One that is just back may not have drawn yet, and its still is there.
            (Phase::Live | Phase::Back, true) if !self.lacks_stills() => {
                stills.turn(Phase::Covered);
                false
            }
            (Phase::Live | Phase::Back, true) => {
                let count = stills.turn(Phase::Asked);
                self.link.app.update(move |s, tx| s.take_stills(count, tx));
                self.turn_later(DRAWN, Phase::Asked, count, Window::cover);
                true
            }
            (Phase::Asked, true) => true,
            (Phase::Asked | Phase::Covered, false) => {
                let count = stills.turn(Phase::Back);
                self.turn_later(BACK, Phase::Back, count, |s, _| {
                    let remotes = s.panes.values_mut().filter_map(|p| p.remote.as_mut());
                    remotes.for_each(|r| r.still = None);
                    s.stills.turn(Phase::Live);
                });
                false
            }
            _ => false,
        }
    }

    /// Does something after a while, if nothing changed until then.
    fn turn_later(
        &self,
        wait: Duration,
        phase: Phase,
        count: u64,
        then: impl FnOnce(&mut Window, &mut Tx) + Send + 'static,
    ) {
        let app = self.link.app.clone();
        self.link.runtime.spawn(async move {
            tokio::time::sleep(wait).await;
            app.update_if(move |s, tx| {
                let is_due = s.stills.is(phase, count);
                if is_due {
                    then(s, tx);
                }
                is_due
            });
        });
    }

    fn desktops_in_sight(&self) -> impl Iterator<Item = PaneId> {
        let shown = self
            .panes
            .iter()
            .filter(|(id, p)| p.is_live() && p.remote_link().is_some() && self.is_shown(**id));
        shown.map(|(id, _)| *id)
    }

    fn lacks_stills(&self) -> bool {
        let mut remotes = self
            .desktops_in_sight()
            .filter_map(|id| self.panes.get(&id)?.remote.as_ref());
        remotes.any(|r| r.still.is_none())
    }

    /// Lets the menu or dialog in that waited, and gives it the keyboard. A key pressed meanwhile
    /// has cancelled what it asked for itself.
    fn cover(&mut self, tx: &mut Tx) {
        self.stills.turn(Phase::Covered);
        if self.dialog.is_some() || !self.questions.is_empty() {
            tx.focus_when_shown(self.first(), false);
        } else if self.palette.is_some() {
            tx.focus_when_shown(crate::palette::FIELD, false);
        }
    }

    fn take_stills(&mut self, count: u64, tx: &mut Tx) {
        if !self.stills.is(Phase::Asked, count) {
            return;
        }
        for id in self.desktops_in_sight().collect::<Vec<_>>() {
            if let Some(remote) = self.panes.get_mut(&id).and_then(|p| p.remote.as_mut()) {
                let still = window_of(&remote.view).and_then(tty_rdp::still);
                remote.still = still.map(|s| Pixels::from_rgba(s.width, s.height, s.rgba));
            }
        }
        // What is typed now is not meant for the pane. A menu returns the keyboard by itself and has
        // to find it there.
        if self.dialog.is_some() || !self.questions.is_empty() || self.palette.is_some() {
            tx.blur();
        }
        tx.after_presented(move |s: &mut Window, _, tx| {
            if s.stills.is(Phase::Asked, count) {
                s.cover(tx);
            }
        });
    }

    /// Tells the desktop in use something.
    pub fn tell_remote(&self, order: Order) {
        if let Some(link) = self.focused_pane().and_then(Pane::remote_link) {
            link.tell(order);
        }
    }

    /// Gives the desktop the size of the pane now, whatever it takes.
    fn fit_remote(&mut self, id: PaneId, tx: &mut Tx) {
        self.focus_pane(id, tx);
        if let Some(remote) = self.panes.get_mut(&id).and_then(|p| p.remote.as_mut()) {
            remote.scaled = false;
            if let Some(link) = &remote.link {
                link.tell(Order::Fit);
            }
        }
        self.set_for_host(id, |host| host.scaled = false);
    }

    /// Dynamic resolution off (`scaled`) or on, for its host from now on.
    fn size_remote(&mut self, id: PaneId, scaled: bool, tx: &mut Tx) {
        self.focus_pane(id, tx);
        let Some(remote) = self.panes.get_mut(&id).and_then(|p| p.remote.as_mut()) else {
            return;
        };
        remote.scaled = scaled;
        if let Some(link) = &remote.link {
            link.tell(match scaled {
                true => Order::Scale,
                false => Order::Match,
            });
        }
        self.set_for_host(id, |host| host.scaled = scaled);
    }

    /// Whether what is copied now can be read by a remote desktop.
    pub fn shares_clipboard(&self) -> bool {
        let mut panes = self.panes.values().filter(|p| p.remote_link().is_some());
        panes.any(|p| p.host().is_some_and(|h| !h.own_clipboard))
    }

    /// Shares the clipboard of a desktop or stops that, for its host from now on. Windows only looks
    /// at it while connecting, so this connects again.
    pub fn switch_clipboard(&mut self, id: PaneId, tx: &mut Tx) {
        let Some(host) = self.panes.get(&id).and_then(Pane::host).cloned() else {
            return;
        };
        let own = !host.own_clipboard;
        if self.set_for_host(id, |host| host.own_clipboard = own) {
            self.start(id, tx);
        }
    }

    /// Changes the host of a desktop, also in the list if it is there. False when that can't be saved.
    fn set_for_host(&mut self, id: PaneId, change: impl Fn(&mut Host)) -> bool {
        let Some(host) = self.panes.get(&id).and_then(Pane::host).cloned() else {
            return false;
        };
        self.look_at_hosts();
        if let Some(now) = self.library.host(host.id).filter(|h| h.same_place(&host)) {
            let mut changed = now.clone();
            change(&mut changed);
            let before = self.library.clone();
            self.library.put(changed.clone());
            if !self.save_library() {
                if self.library.host(changed.id) == Some(&changed) {
                    self.library = before;
                }
                return false;
            }
        }
        if let Some(host) = self.panes.get_mut(&id).and_then(Pane::desktop_host) {
            change(host);
        }
        true
    }

    /// The clipboard of such a desktop is Windows' business, if it is shared at all.
    pub fn say_clipboard(&mut self) {
        let shared = self.focused_pane().and_then(Pane::host);
        self.say(match shared.is_some_and(|h| !h.own_clipboard) {
            true => t("Clipboard shared. Copy and paste inside the desktop"),
            false => t("Clipboard not shared. Change in the pane header"),
        });
    }
}

/// Windows' number for a place in the window.
fn window_of(view: &NativeView) -> Option<i64> {
    match view.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(window) => Some(window.hwnd.get() as i64),
        _ => None,
    }
}

/// Red, green and blue.
fn bytes(color: Color) -> [u8; 3] {
    let code = color.hex();
    let part = |at: usize| {
        code.get(at..at + 2)
            .and_then(|n| u8::from_str_radix(n, 16).ok())
    };
    [1, 3, 5].map(|at| part(at).unwrap_or_default())
}

/// Has the keyboard while a desktop is shown. Not the pane's usual one, so that moving there from
/// it hands the keyboard over.
pub fn key(id: PaneId) -> String {
    format!("remote-{}", id.0)
}

/// `covered` while something is drawn over the panes, which the desktop would hide. Its still shows
/// then.
pub fn view(id: PaneId, pane: &Pane, remote: &Remote, covered: bool) -> El {
    let room = el()
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .clip_rounded(0.0)
        .on_layout_tx(move |s: &mut Window, [_, _, w, h], tx| s.fit(id, w, h, tx));
    let desktop = match covered && pane.is_live() {
        true => el(),
        false => el().native_view(&remote.view),
    };
    if pane.is_live() {
        let still = remote.still.as_ref().map(|still| {
            el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .pixels(still)
                .image_filter(ImageFilter::Nearest)
                .inert()
        });
        return room.children(still).child(
            desktop
                .key(key(id))
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .focusable(true)
                .no_focus_ring()
                .on_focus_change(move |s: &mut Window, on, _| s.term_focus(id, on)),
        );
    }
    // Windows may ask something before there is a picture. It asks over this window, so it is in
    // the middle.
    let middle = row()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .center()
        .child(desktop.size(1.0, 1.0));
    room.key(crate::pane::term_key(id))
        .focusable(true)
        .no_focus_ring()
        .on_focus_change(move |s: &mut Window, on, _| s.term_focus(id, on))
        .on_key(move |s: &mut Window, event, tx| s.term_key(id, event, tx))
        .child(middle)
}

/// What the pane's header has for a desktop: its clipboard, its size, and full screen.
pub fn buttons(l: &'static Look, id: PaneId, pane: &Pane) -> Option<[El; 4]> {
    let remote = pane.remote.as_ref().filter(|r| r.link.is_some())?;
    let shared = pane.host().is_some_and(|h| !h.own_clipboard);
    let button = |name: &str, symbol, on: bool, help: &str| {
        icon_toggle(l, format!("{name}-{}", id.0), symbol, help, on).size(26.0, 26.0)
    };
    let (symbol, help) = match shared {
        true => (&icons::CLIPBOARD_CHECK, t("Clipboard is shared")),
        false => (&icons::CLIPBOARD_X, t("Clipboard is not shared")),
    };
    let clipboard =
        button("clipboard", symbol, shared, help).on_press(move |s: &mut Window, tx: &mut Tx| {
            s.focus_pane(id, tx);
            let host = s.panes.get(&id).and_then(Pane::host);
            if let Some(dialog) = host.map(|h| Dialog::switch_clipboard(id, h)) {
                s.show(dialog, tx);
            }
        });
    // One switch: the desktop takes the pane's size, or the picture is only scaled to it.
    let scaled = remote.scaled;
    let dynamic = match scaled {
        true => t("Dynamic resolution: off"),
        false => t("Dynamic resolution: on"),
    };
    let dynamic = button("dynamic", &icons::SCALING, !scaled, dynamic)
        .on_press(move |s: &mut Window, tx: &mut Tx| s.size_remote(id, !scaled, tx));
    let fit = t("Resize now");
    let fit = button("fit", &icons::REFRESH_CW, false, fit)
        .on_press(move |s: &mut Window, tx: &mut Tx| s.fit_remote(id, tx));
    let full = t("Full screen (exit via the top bar)");
    let full =
        button("full", &icons::EXPAND, false, full).on_press(move |s: &mut Window, tx: &mut Tx| {
            s.focus_pane(id, tx);
            s.tell_remote(tty_rdp::Order::FullScreen);
        });
    Some([clipboard, dynamic, fit, full])
}

/// What the host's dialog says about the clipboard.
pub const CLIPBOARD: &str =
    later("The remote computer can read the local clipboard, including passwords.");

#[cfg_attr(not(windows), allow(dead_code))]
fn address(host: &Host) -> String {
    let v6 = host.address.contains(':');
    let address = if v6 {
        format!("[{}]", host.address)
    } else {
        host.address.clone()
    };
    format!("/v:{address}:{}", host.port())
}

#[cfg(windows)]
/// Opens Windows' own program. Says what there is to know when it worked.
pub fn open(host: &Host, saved: Option<Saved>) -> Result<Option<String>, String> {
    use std::path::PathBuf;
    use std::time::{Duration, Instant};
    /// For looking up the name and for a slow network. After it, a reconnect asks for the password.
    const LENT: Duration = Duration::from_secs(30);
    host.check()?;
    // By its full path, so nothing else called mstsc can start in its place.
    let system = std::env::var_os("SystemRoot").map_or_else(|| "C:\\Windows".into(), PathBuf::from);
    let program = system.join("System32").join("mstsc.exe");
    let (mut note, mut lent) = (None, None);
    if let Some(Saved { user, password, .. }) = saved {
        lent = tty_safe::lend(&host.address, &user, &password).map_err(|e| e.to_string())?;
        if lent.is_none() {
            note = Some(tf!(
                "Windows uses its own stored password for {host}",
                host = host.title()
            ));
        }
    }
    let started = std::process::Command::new(program)
        .arg(address(host))
        .spawn();
    let mut desktop = started.map_err(|e| tf!("Remote Desktop did not start. {e}", e))?;
    if let Some(lent) = lent {
        std::thread::spawn(move || {
            let begin = Instant::now();
            while begin.elapsed() < LENT && matches!(desktop.try_wait(), Ok(None)) {
                std::thread::sleep(Duration::from_millis(250));
            }
            drop(lent);
        });
    }
    Ok(note)
}

#[cfg(not(windows))]
pub fn open(_: &Host, _: Option<Saved>) -> Result<Option<String>, String> {
    Err(t("Remote Desktop requires Windows").into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_desktop_says_why_it_ended() {
        let end = |code, words: &str| {
            reason(End {
                code,
                words: words.into(),
            })
        };
        assert_eq!(end(2, "Something odd"), "Disconnected");
        assert_eq!(end(516, " It is off. "), "It is off.");
        assert_eq!(end(9, ""), "Remote Desktop ended with code 9");
    }

    #[test]
    fn a_colour_is_red_green_and_blue() {
        assert_eq!(bytes(Color::srgb_u8(18, 52, 255)), [18, 52, 255]);
    }

    #[test]
    fn the_address_carries_its_port() {
        let host = |address: &str, port| Host {
            address: address.into(),
            port,
            protocol: tty_core::Protocol::Rdp,
            ..Host::default()
        };
        assert_eq!(address(&host("win.example", 0)), "/v:win.example:3389");
        assert_eq!(address(&host("2001:db8::1", 3390)), "/v:[2001:db8::1]:3390");
    }
}

/// What waits for the still of a desktop, without a real one: its process does nothing, and there is
/// no picture to take.
#[cfg(all(test, unix, feature = "demo"))]
mod waiting {
    use std::time::Instant;

    use rune::{App, AppSpec, Env, Key, KeyEvent, Mods, Runtime};
    use tty_core::NAME;

    use super::*;
    use crate::layout::Layout;
    use crate::palette::{FIELD, Palette};
    use crate::state::{Link, Source};

    struct Desk {
        run: Runtime<Window>,
        id: PaneId,
        _threads: tokio::runtime::Runtime,
    }

    impl Desk {
        /// With a pane that is still connecting.
        fn new() -> Desk {
            let size = (1180.0, 760.0);
            let threads = tokio::runtime::Runtime::new().unwrap();
            let app = App::new(AppSpec::without_init(NAME, size, crate::view::view));
            let link = Link {
                app: app.handle(),
                runtime: threads.handle().clone(),
            };
            let mut s = Window::new(link, None);
            let id = s.add_pane(Source::Desktop(Box::default()));
            s.panes.get_mut(&id).unwrap().run = Run::Connecting;
            let tab = s.new_tab(Layout::Pane(id), id);
            s.tabs.push(tab);
            let mut desk = Desk {
                run: app.with_state(s).headless_runtime(size, Env::default()),
                id,
                _threads: threads,
            };
            desk.run.frame(0.02);
            desk
        }

        fn act(&mut self, act: impl FnOnce(&mut Window, &mut Tx) + Send + 'static) {
            self.run.update(act);
            self.run.frame(0.02);
        }

        fn connect(&mut self) {
            let id = self.id;
            self.act(move |s, _| {
                let mut command = Command::new("sleep");
                command.arg("60");
                let link = Desktop::start(command, Connect::default(), |_| {}).unwrap();
                let pane = s.panes.get_mut(&id).unwrap();
                pane.run = Run::Live;
                pane.remote = Some(Box::new(Remote {
                    view: NativeView::new(),
                    link: Some(link),
                    scaled: false,
                    still: None,
                }));
            });
        }

        fn until(&mut self, what: &str, is: impl Fn(&Runtime<Window>) -> bool) {
            let begin = Instant::now();
            while !is(&self.run) {
                assert!(begin.elapsed() < Duration::from_secs(10), "no {what}");
                std::thread::sleep(Duration::from_millis(5));
                self.run.frame(0.02);
            }
        }

        fn types(&mut self, words: &str) {
            for c in words.chars() {
                let key = Key::Text(c.to_string());
                let mods = Mods::NONE;
                self.run.key(KeyEvent { key, mods });
                self.run.frame(0.02);
            }
        }
    }

    fn open(s: &mut Window, tx: &mut Tx) {
        s.palette = Some(Palette::default());
        tx.focus_when_shown(FIELD, false);
    }

    fn query(run: &Runtime<Window>) -> &str {
        &run.state.palette.as_ref().unwrap().query.text
    }

    #[test]
    fn what_is_open_stays_when_a_desktop_connects() {
        let mut desk = Desk::new();
        desk.act(open);
        desk.types("a");
        desk.connect();
        assert!(desk.run.presented(FIELD).is_some());
        desk.types("b");
        assert_eq!(query(&desk.run), "ab");
    }

    #[test]
    fn what_waited_has_the_keyboard() {
        let mut desk = Desk::new();
        desk.connect();
        desk.act(open);
        assert!(desk.run.presented(FIELD).is_none());
        // Cancels what the palette asked for.
        desk.types("x");
        desk.until("palette", |run| run.presented(FIELD).is_some());
        desk.run.frame(0.02);
        desk.types("ab");
        assert!(query(&desk.run).ends_with("ab"));
    }

    #[test]
    fn closing_too_early_does_not_leave_it_blank() {
        let mut desk = Desk::new();
        desk.connect();
        desk.act(open);
        desk.act(Window::close_palette);
        assert_eq!(desk.run.state.stills.phase.get(), Phase::Back);
        // There is no still yet, so this waits for one again.
        desk.act(open);
        assert!(desk.run.presented(FIELD).is_none());
        desk.until("palette", |run| run.presented(FIELD).is_some());
        desk.act(Window::close_palette);
        desk.until("end", |run| run.state.stills.phase.get() == Phase::Live);
    }
}
