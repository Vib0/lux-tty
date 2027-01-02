//! Signing in to a host without a terminal, to see what runs there: after it was added, or when the
//! user asks. It asks what a terminal would ask, in the same dialogs, one host after the other.
//!
//! The user may be typing elsewhere by then, such as a password for sudo. So a question only shows
//! in a card at first, which takes no keys, and becomes a dialog when that is pressed.

use std::collections::VecDeque;
use std::sync::Arc;

use rune::{El, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant};
use tokio::sync::watch;
use tokio::task::AbortHandle;
use tty_core::{Host, HostId, Protocol};
use tty_lang::{t, tf};
use tty_ssh::{Connection, Error};

use crate::dialogs::{Dialog, paragraph, primary};
use crate::layout::PaneId;
use crate::look::{BODY, Look};
use crate::offer::Offer;
use crate::signin::Question;
use crate::state::{Run, Window};

struct Visit {
    /// Whose questions they are. No pane has this number.
    asks: PaneId,
    /// Counts sign-ins, to tell the news of one from those of the last.
    start: u64,
    host: Host,
    /// The user asked for it, so the result is said.
    loud: bool,
    /// Closed once signing in is over, as with a pane.
    signs_in: Option<watch::Receiver<()>>,
    /// Kept until the look is over.
    connection: Option<Arc<Connection>>,
    task: Option<AbortHandle>,
}

impl Drop for Visit {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

#[derive(Default)]
pub struct Visits {
    now: Option<Visit>,
    /// The next ones, and whether the user asked for them.
    waiting: VecDeque<(Host, bool)>,
    /// What the one under way asks, until the user turns to it.
    pub held: VecDeque<Question>,
    /// Passwords that worked, to be saved if the user wants. They go when the safe locks.
    pub offers: VecDeque<Box<Offer>>,
    /// What kept the last one out. It holds for a pane that waited for it too.
    failed: Option<(PaneId, Error)>,
}

impl Visits {
    /// Whether it is under way at a host, or about to be.
    pub fn is_at(&self, id: HostId) -> bool {
        self.now.as_ref().is_some_and(|v| v.host.id == id)
            || self.waiting.iter().any(|(waits, _)| waits.id == id)
    }

    /// Questions for the safe, which is open now.
    pub fn take_accounts(&mut self) -> Vec<Question> {
        let held = std::mem::take(&mut self.held).into_iter();
        let (accounts, rest): (Vec<_>, Vec<_>) = held.partition(Question::is_account);
        self.held = rest.into();
        accounts
    }

    /// Whether these questions are from here.
    pub fn asks(&self, id: PaneId) -> bool {
        self.now.as_ref().is_some_and(|v| v.asks == id)
    }

    /// The same, for one sign-in.
    pub fn asks_in(&self, id: PaneId, start: u64) -> bool {
        let mut now = self.now.iter();
        now.any(|v| v.asks == id && v.start == start)
    }

    /// The one that is signed in to this host.
    pub fn connected_to(&self, id: HostId) -> Option<PaneId> {
        let now = self.now.as_ref().filter(|v| v.host.id == id)?;
        now.connection.as_ref().map(|_| now.asks)
    }

    /// The connection and the host it is signed in to.
    pub fn connected(&self) -> Option<(&Host, &Arc<Connection>)> {
        let now = self.now.as_ref()?;
        Some((&now.host, now.connection.as_ref()?))
    }

    /// The host that is being signed in to, and what closes when that is over.
    pub fn signing_in(&self) -> Option<(PaneId, &Host, watch::Receiver<()>)> {
        let now = self.now.as_ref()?;
        let over = now.signs_in.clone().filter(|o| o.has_changed().is_ok())?;
        Some((now.asks, &now.host, over))
    }
}

impl Window {
    /// Looks at a host that was just added or leads somewhere else now.
    pub fn visit_new(&mut self, id: HostId) {
        self.stop_visit(id);
        if self.looks_at_new() {
            self.visit_host(id, false);
        }
    }

    fn looks_at_new(&self) -> bool {
        self.settings.look_for_guests && self.settings.look_at_new_hosts
    }

    pub fn visit_host(&mut self, id: HostId, loud: bool) {
        if let Some(now) = self.visits.now.as_mut().filter(|v| v.host.id == id) {
            now.loud |= loud;
            if now.loud {
                self.look_loud = Some(id.into());
            }
            return;
        }
        let Some(host) = self.library.host(id).filter(|h| !h.undetected).cloned() else {
            return;
        };
        let mut waiting = self.visits.waiting.iter_mut();
        match waiting.find(|(waits, _)| waits.id == id) {
            Some((_, was)) => *was |= loud,
            None => self.visits.waiting.push_back((host, loud)),
        }
        self.next_visit();
    }

    fn next_visit(&mut self) {
        while self.visits.now.is_none()
            && let Some((queued, loud)) = self.visits.waiting.pop_front()
        {
            // Its number can be another host's by now, which nobody asked about.
            let host = self.library.host(queued.id).cloned();
            let host = host.filter(|h| h.protocol == Protocol::Ssh && !h.undetected);
            let host = host.filter(|h| is_same(h, &queued));
            let Some(host) = host.filter(|_| loud || self.looks_at_new()) else {
                continue;
            };
            let id = host.id;
            if loud {
                self.look_loud = Some(id.into());
            }
            self.visits.now = Some(Visit {
                asks: PaneId(self.id()),
                start: 0,
                host,
                loud,
                signs_in: None,
                connection: None,
                task: None,
            });
            self.checks.leave_out(id);
            self.begin_visit(false);
        }
    }

    /// Signs in, or starts that again. `waited` is for a pane that signed in to the same host.
    pub fn begin_visit(&mut self, waited: bool) {
        let Some(visit) = &mut self.visits.now else {
            return;
        };
        if let Some(task) = visit.task.take() {
            task.abort();
        }
        visit.start += 1;
        (visit.signs_in, visit.connection) = (None, None);
        let (id, start) = (visit.asks, visit.start);
        // An identity may have been set for it meanwhile.
        if let Some(host) = self.library.host(visit.host.id) {
            visit.host.clone_from(host);
        }
        self.visits.held.clear();
        let host = visit.host.clone();
        self.safe.forget_typed(id);
        if self.shared_connection(&host).is_some() {
            self.end_visit(Some(id));
            if !waited {
                self.look_now(host.id);
            }
            return;
        }
        if let Some((first, mut over)) = self.signing_in_to(&host, id) {
            let work = async move { _ = over.changed().await };
            let task = self.link.run(work, move |s, (), _| {
                if !s.visits.asks_in(id, start) {
                    return;
                }
                let first = s.panes.get(&first).filter(|p| !p.unattended);
                match first.is_some_and(|p| matches!(p.run, Run::Failed { .. })) {
                    // It says why.
                    true => s.stop_visit(host.id),
                    false => s.begin_visit(true),
                }
            });
            return self.keep_visit_task(task, None);
        }
        let route = self.library.route(&host).map_err(Error::Files);
        let known_hosts = self.known_hosts_file.clone();
        let (display, ask) = (self.display(&host), self.asker(id, start));
        let (turn, over) = watch::channel(());
        let work = async move {
            let known_hosts = known_hosts.ok_or_else(crate::state::no_home)?;
            Connection::open(route?, known_hosts, display, ask).await
        };
        let task = self.link.run(work, move |s, result, tx| {
            // A pane that waits goes on after this.
            let _turn = turn;
            if !s.visits.asks_in(id, start) {
                return;
            }
            // The keyboard stays where it is, unless it was in a dialog of this.
            let first = s.questions.front().filter(|_| s.dialog.is_none());
            let had_keys = first.is_some_and(|q| q.pane == id);
            s.visits.held.clear();
            s.questions.retain(|q| q.pane != id);
            s.note_capture_change();
            s.settle_typed(id, result.is_ok(), tx);
            s.heard_from(&host, result.as_ref().map(|_| ()));
            match result {
                Ok(connection) => s.look_on_visit(id, connection),
                Err(e) => s.fail_visit(id, e),
            }
            if had_keys {
                s.next_question(tx);
            }
        });
        self.keep_visit_task(task, Some(over));
    }

    fn keep_visit_task(&mut self, task: AbortHandle, signs_in: Option<watch::Receiver<()>>) {
        match &mut self.visits.now {
            Some(visit) => (visit.task, visit.signs_in) = (Some(task), signs_in),
            None => task.abort(),
        }
    }

    fn look_on_visit(&mut self, id: PaneId, connection: Connection) {
        // Saving an identity can bring news of the host list, and end it.
        let Some(visit) = self.visits.now.as_ref().filter(|v| v.asks == id) else {
            return;
        };
        let (loud, host) = (
            visit.loud,
            self.signed_in_as(&visit.host, connection.user()),
        );
        let at = host.id;
        if !loud && !self.looks_at_new() {
            return self.stop_visit(at);
        }
        if let Some(visit) = &mut self.visits.now {
            (visit.host, visit.connection) = (host, Some(Arc::new(connection)));
        }
        if loud {
            self.look_loud = Some(at.into());
        }
        self.look_now(at);
    }

    fn fail_visit(&mut self, id: PaneId, error: Error) {
        let Some(visit) = self.visits.now.as_ref().filter(|v| v.asks == id) else {
            return;
        };
        let (at, title) = (visit.host.id, visit.host.title());
        let news = tf!("Check of {title} failed. {e}", title, e = error);
        if !matches!(error, Error::Cancelled) {
            self.say(news);
        }
        self.visits.failed = Some((id, error));
        self.stop_visit(at);
    }

    /// Fails a pane that waited for a visit, if that did not get in.
    pub fn fail_like_visit(&mut self, visit: PaneId, pane: PaneId) -> bool {
        let Some(failed) = self.visits.failed.take_if(|(id, _)| *id == visit) else {
            return false;
        };
        self.refused(pane, &failed.1);
        // Others may wait too.
        self.visits.failed = Some(failed);
        true
    }

    /// The look of this visit is over, or there is nothing to look through.
    pub fn end_visit(&mut self, id: Option<PaneId>) {
        if self.visits.now.take_if(|v| Some(v.asks) == id).is_some() {
            self.next_visit();
        }
    }

    /// Ends it without a result, also one that has not begun.
    fn stop_visit(&mut self, id: HostId) {
        self.visits.waiting.retain(|(waits, _)| waits.id != id);
        let Some(visit) = self.visits.now.take_if(|v| v.host.id == id) else {
            return;
        };
        self.visits.held.clear();
        self.questions.retain(|q| q.pane != visit.asks);
        self.note_capture_change();
        self.safe.forget_typed(visit.asks);
        self.look_loud.take_if(|loud| *loud == id.into());
        self.next_visit();
    }

    /// Ends it if its host was deleted, is somewhere else now, or is not to be looked at any more.
    pub fn stop_stray_visit(&mut self) {
        let now = |h: &Host| self.library.host(h.id).filter(|now| !now.undetected);
        let listed = |h: &Host| now(h).is_some_and(|now| is_same(now, h));
        self.visits.waiting.retain(|(h, _)| listed(h));
        let Some(visit) = &self.visits.now else {
            return;
        };
        let was = &visit.host;
        if !now(was).is_some_and(|now| now.leads_like(was)) {
            self.stop_visit(was.id);
        }
    }

    /// After a setting changed: ends what nobody asked for, if that is off now.
    pub fn settle_visits(&mut self) {
        if self.looks_at_new() {
            return;
        }
        self.visits.waiting.retain(|(_, loud)| *loud);
        if let Some(visit) = self.visits.now.as_ref().filter(|v| !v.loud) {
            self.stop_visit(visit.host.id);
        }
    }

    /// The user turns to what waits in the card, and the keyboard with it.
    fn open_held(&mut self, tx: &mut Tx) {
        if self.dialog.is_some() || !self.questions.is_empty() {
            return;
        }
        if let Some(question) = self.visits.held.pop_front() {
            self.questions.push_back(question);
            self.note_capture_change();
            self.focus_dialog(tx);
        } else if let Some(offer) = self.visits.offers.pop_front() {
            self.show(Dialog::Offer(offer), tx);
        }
    }

    /// Letting go of a question ends the visit.
    fn drop_held(&mut self) {
        if self.visits.held.pop_front().is_none() {
            self.visits.offers.pop_front();
        }
    }

    /// `host` as it is in the list now, if that is the same but for the user, and `user` is who
    /// signed in: an identity that was chosen or saved can set another one.
    pub fn signed_in_as(&self, host: &Host, user: &str) -> Host {
        let now = self.library.host(host.id);
        let now = now.filter(|now| now.user == user && now.leads_like(host));
        now.unwrap_or(host).clone()
    }
}

fn is_same(a: &Host, b: &Host) -> bool {
    a.leads_like(b) && a.user == b.user
}

/// Says in a dialog what a question is for, as no terminal waits for it.
pub fn reason(s: &Window, l: &Look, question: &Question) -> Option<El> {
    let visit = s.visits.now.as_ref().filter(|v| v.asks == question.pane)?;
    let (host, target) = (visit.host.title(), visit.host.target());
    let words = tf!(
        "To detect containers and VMs on {host} ({target})",
        host,
        target
    );
    Some(paragraph(l, &words))
}

/// What waits for the user. It takes no keys, so nothing typed elsewhere gets into it.
pub fn card(s: &Window, l: &'static Look) -> Option<El> {
    let words = match (
        s.visits.held.front(),
        &s.visits.now,
        s.visits.offers.front(),
    ) {
        (Some(_), Some(visit), _) => {
            tf!("{host} is waiting for sign-in", host = visit.host.title())
        }
        (None, _, Some(offer)) => tf!("Save the password for {host}?", host = offer.host().title()),
        _ => return None,
    };
    let no = Button::new(t("Cancel"))
        .variant(ButtonVariant::Ghost)
        .on_press(|s: &mut Window| s.drop_held())
        .build(&l.kit);
    let yes = primary(l, t("Continue"), false, Window::open_held).key("visit-continue");
    Some(corner(l, "visit-card", &words, [no, yes]))
}

/// A card in the corner that says something and has two buttons.
pub fn corner(l: &'static Look, key: impl Into<String>, words: &str, buttons: [El; 2]) -> El {
    col()
        .key(key.into())
        .pin(None, None, Some(16.0), Some(16.0))
        .w(320.0)
        .px(14.0)
        .py(14.0)
        .gap(12.0)
        .radius(10.0)
        .fill(l.card)
        .border(1.0, l.line)
        .shadow(6.0, 20.0, rune::Color::BLACK.alpha(0.3))
        .role("status")
        .child(
            text(words)
                .font(BODY)
                .color(l.text)
                .wrap_anywhere()
                .w_full(),
        )
        .child(row().w_full().gap(8.0).justify_end().children(buttons))
}

/// Against a real server, with a `docker` that prints what it is told.
#[cfg(all(test, unix, feature = "demo"))]
mod tests {
    use std::time::{Duration, Instant};

    use rune::{App, AppSpec, Env, Key, KeyEvent, Mods, Runtime};
    use tty_core::{Library, NAME, Shared};
    use tty_ssh::Ask;

    use super::*;
    use crate::guests::tests::{Server, has, serve, until};
    use crate::sidebar::host_key;
    use crate::state::Link;

    const SIZE: (f32, f32) = (1180.0, 760.0);

    struct Desk {
        run: Runtime<Window>,
        host: Host,
        dir: tempfile::TempDir,
        _server: Server,
        _threads: tokio::runtime::Runtime,
    }

    impl Desk {
        fn new() -> Option<Desk> {
            if !has("/usr/sbin/sshd", "-V") {
                eprintln!("skipped: no sshd");
                return None;
            }
            let dir = tempfile::tempdir().unwrap();
            let (server, host) = serve(dir.path());
            let threads = tokio::runtime::Runtime::new().unwrap();
            let app = App::new(AppSpec::without_init(NAME, SIZE, crate::view::view));
            let link = Link {
                app: app.handle(),
                runtime: threads.handle().clone(),
            };
            let mut s = Window::new(link, None);
            s.known_hosts_file = Some(dir.path().join("known_hosts"));
            Some(Desk {
                run: app.with_state(s).headless_runtime(SIZE, Env::default()),
                host,
                dir,
                _server: server,
                _threads: threads,
            })
        }

        fn act(&mut self, act: impl FnOnce(&mut Window, &mut Tx) + Send + 'static) {
            self.run.update(act);
            self.run.frame(0.02);
        }

        /// Saves it in the dialog, as a new host if it has no number.
        fn save(&mut self, host: Host) {
            self.act(move |s, tx| {
                let listed = s.library.host(host.id).cloned();
                s.dialog = Some(Dialog::for_host(host));
                if let (Some(listed), Some(form)) = (listed, s.host_form()) {
                    form.opened = listed;
                }
                s.save_host(tx);
                assert!(s.dialog.is_none());
            });
        }

        fn until(&mut self, what: &str, is: impl Fn(&Window) -> bool) {
            until(&mut self.run, what, 15, is);
        }

        fn until_asked(&mut self) {
            self.until("question", |s| {
                !s.questions.is_empty() || !s.visits.held.is_empty()
            });
            self.act(Window::open_held);
            let ask = &self.run.state.questions[0].ask;
            assert!(matches!(ask, Ask::NewHost { .. }));
        }

        fn wait(&mut self, millis: u64) {
            let begin = Instant::now();
            let long = Duration::from_millis(millis);
            self.until("time", |_| begin.elapsed() > long);
        }

        fn calls(&self) -> usize {
            let calls = std::fs::read_to_string(self.dir.path().join("calls"));
            calls.unwrap().len()
        }

        fn is_idle(&self) -> bool {
            let s = &self.run.state;
            s.visits.now.is_none()
                && s.visits.waiting.is_empty()
                && s.questions.is_empty()
                && s.visits.held.is_empty()
        }
    }

    fn listed(s: &Window, name: &str) -> bool {
        let found = s.library.by_title(name).and_then(|h| s.finds.of(h));
        found.is_some_and(|f| f.guests.len() == 1)
    }

    fn asks_password(s: &Window) -> bool {
        s.visits.held.front().is_some_and(|q| q.user.is_some())
    }

    fn id_of(s: &Window, name: &str) -> HostId {
        s.library.by_title(name).unwrap().id
    }

    #[test]
    fn a_new_host_shows_its_containers_without_a_terminal() {
        let Some(mut desk) = Desk::new() else { return };
        let host = Host {
            folder: "lab".into(),
            ..desk.host.clone()
        };
        desk.save(host);
        desk.until_asked();
        let id = id_of(&desk.run.state, "one");
        assert!(desk.run.state.visits.is_at(id));
        assert!(desk.run.presented(&host_key(id)).is_some());
        desk.act(|s, tx| s.answer(true, tx));
        desk.until("container", |s| listed(s, "one"));
        desk.until("end", |s| s.visits.now.is_none());
        let s = &desk.run.state;
        assert!(s.panes.is_empty() && s.tabs.is_empty() && s.notice.is_none());
        assert!(s.shared_connection(&desk.host).is_none());
        assert!(desk.is_idle());

        // Saved again, only another way there is a reason to look.
        let mut host = s.library.host(id).unwrap().clone();
        host.name = "two".into();
        desk.save(host.clone());
        assert!(desk.is_idle());
        host.address = "localhost".into();
        desk.save(host);
        desk.until_asked();
        desk.act(|s, tx| s.answer(true, tx));
        desk.until("container", |s| listed(s, "two"));
        desk.until("end", |s| s.visits.now.is_none());

        // From the menu, with the key on record.
        desk.act(move |s, _| s.ask_look(id));
        desk.until("result", |s| s.notice.is_some());
        let notice = desk.run.state.notice.as_deref();
        assert_eq!(notice, Some("Found 1 container or VM on two"));
        assert!(desk.is_idle() && desk.run.state.panes.is_empty());
        assert_eq!(desk.calls(), 3);
    }

    #[test]
    fn cancelled_it_ends_quietly_and_the_host_stays() {
        let Some(mut desk) = Desk::new() else { return };
        desk.save(desk.host.clone());
        desk.until_asked();
        desk.act(|s, tx| s.answer(false, tx));
        desk.until("end", |s| s.visits.now.is_none());
        assert!(desk.is_idle() && desk.run.state.notice.is_none());
        assert!(desk.run.state.library.by_title("one").is_some());
        assert_eq!(desk.calls(), 0);
    }

    #[test]
    fn switched_off_nothing_is_signed_in_to() {
        for all in [true, false] {
            let Some(mut desk) = Desk::new() else { return };
            desk.act(move |s, _| match all {
                true => s.settings.look_for_guests = false,
                false => s.settings.look_at_new_hosts = false,
            });
            desk.save(desk.host.clone());
            assert!(desk.is_idle());
            // Chosen in the menu, it still runs once.
            desk.act(|s, _| s.ask_look(id_of(s, "one")));
            desk.until_asked();
            desk.act(|s, tx| s.answer(true, tx));
            desk.until("container", |s| listed(s, "one"));
        }
    }

    #[test]
    fn an_unreachable_host_gives_one_notice() {
        let Some(mut desk) = Desk::new() else { return };
        let free = std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr());
        let host = Host {
            port: free.unwrap().port(),
            ..desk.host.clone()
        };
        desk.save(host);
        desk.until("notice", |s| s.notice.is_some());
        let notice = desk.run.state.notice.clone().unwrap();
        assert!(notice.starts_with("Check of one failed. "), "{notice}");
        assert!(desk.is_idle() && desk.run.state.dialog.is_none());
    }

    #[test]
    fn a_terminal_opened_meanwhile_does_not_ask_too() {
        for yes in [true, false] {
            let Some(mut desk) = Desk::new() else { return };
            desk.save(desk.host.clone());
            desk.until_asked();
            desk.act(|s, tx| s.open_host(id_of(s, "one"), tx));
            desk.until("wait", |s| {
                s.panes.values().any(|p| p.run == Run::Connecting)
            });
            desk.wait(300);
            assert_eq!(desk.run.state.questions.len(), 1);
            desk.act(move |s, tx| s.answer(yes, tx));
            if yes {
                desk.until("terminal", |s| s.panes.values().all(|p| p.is_live()));
                desk.until("container", |s| listed(s, "one"));
            } else {
                let failed = |s: &Window| {
                    s.panes
                        .values()
                        .all(|p| matches!(p.run, Run::Failed { .. }))
                };
                desk.until("end", failed);
            }
            desk.until("end", |s| s.visits.now.is_none());
            assert!(desk.is_idle());
            assert_eq!(desk.run.state.panes.len(), 1);
        }
    }

    #[test]
    fn it_waits_for_a_terminal_that_signs_in() {
        for yes in [true, false] {
            let Some(mut desk) = Desk::new() else { return };
            let host = desk.host.clone();
            desk.act(move |s, tx| {
                s.library.put(host);
                s.open_host(id_of(s, "one"), tx);
            });
            desk.until_asked();
            desk.act(|s, _| s.ask_look(id_of(s, "one")));
            desk.wait(300);
            assert_eq!(desk.run.state.questions.len(), 1);
            assert!(desk.run.state.visits.now.is_some());
            desk.act(move |s, tx| s.answer(yes, tx));
            desk.until("end", |s| s.visits.now.is_none());
            if yes {
                desk.until("container", |s| listed(s, "one"));
            }
            desk.wait(300);
            assert!(desk.is_idle());
            assert_eq!(desk.calls(), usize::from(yes));
        }
    }

    #[test]
    fn a_deleted_host_is_left_alone() {
        let Some(mut desk) = Desk::new() else { return };
        desk.save(desk.host.clone());
        desk.until_asked();
        desk.act(|s, tx| {
            let batch = s.sidebar.picks.batch();
            assert_eq!(batch.len(), 1);
            s.delete_batch(&batch, tx);
        });
        assert!(desk.is_idle());
        desk.wait(300);
        assert!(desk.is_idle() && desk.run.state.finds.is_empty());
        assert_eq!(desk.calls(), 0);
    }

    #[test]
    fn two_hosts_are_looked_at_one_after_the_other() {
        let Some(mut desk) = Desk::new() else { return };
        let two = Host {
            name: "two".into(),
            address: "localhost".into(),
            ..desk.host.clone()
        };
        desk.save(desk.host.clone());
        desk.save(two);
        desk.until_asked();
        desk.wait(300);
        assert_eq!(desk.run.state.questions.len(), 1);
        assert_eq!(desk.run.state.visits.waiting.len(), 1);
        desk.act(|s, tx| s.answer(true, tx));
        desk.until("first container", |s| listed(s, "one"));
        desk.until_asked();
        desk.act(|s, tx| s.answer(true, tx));
        desk.until("second container", |s| listed(s, "two"));
        desk.until("end", |s| s.visits.now.is_none());
        assert!(desk.is_idle() && desk.run.state.panes.is_empty());
    }

    /// Another user than the host has takes another connection. Here a key lets that one in.
    #[test]
    fn a_password_typed_for_another_user_signs_in_again() {
        let Some(mut desk) = Desk::new() else { return };
        let user = desk.host.user.clone();
        let host = Host {
            user: "no-such-user".into(),
            ..desk.host.clone()
        };
        desk.save(host);
        desk.until_asked();
        desk.act(|s, tx| s.answer(true, tx));
        desk.until("password question", asks_password);
        desk.act(Window::open_held);
        desk.act(move |s, tx| {
            let question = s.questions.front_mut().unwrap();
            question.user = Some(crate::state::field(&user));
            question.fields[0].text = "typed".into();
            s.answer(true, tx);
            assert_eq!(s.visits.now.as_ref().map(|v| v.start), Some(2));
            assert_eq!(s.safe.typed.len(), 1);
        });
        desk.until("container", |s| listed(s, "one"));
        desk.until("end", |s| s.visits.now.is_none());
        let s = &desk.run.state;
        assert!(s.notice.is_none() && s.panes.is_empty() && s.safe.typed.is_empty());
        assert!(desk.is_idle());

        // Its user is saved with an identity later, and what was found stays.
        desk.act(|s, _| {
            let before = s.library.by_title("one").unwrap().clone();
            let host = s.library.host_mut(before.id).unwrap();
            host.user = "other".into();
            let host = host.clone();
            assert!(!listed(s, "one"));
            s.finds.follow(&before, &host);
            assert!(listed(s, "one"));
        });
    }

    /// An old reason to look at a host ends nothing while it is being signed in to.
    #[test]
    fn a_look_without_a_connection_does_not_end_it() {
        let Some(mut desk) = Desk::new() else { return };
        desk.save(desk.host.clone());
        desk.until_asked();
        desk.act(|s, _| s.look_now(id_of(s, "one")));
        assert_eq!(desk.run.state.questions.len(), 1);
        desk.act(|s, tx| s.answer(true, tx));
        desk.until("container", |s| listed(s, "one"));
        desk.until("end", |s| s.visits.now.is_none());
    }

    impl Desk {
        fn key(&mut self, key: Key) {
            let mods = Mods::NONE;
            self.run.key(KeyEvent { key, mods });
            self.run.frame(0.02);
        }

        fn types(&mut self, words: &str) {
            for c in words.chars() {
                self.key(Key::Text(c.to_string()));
            }
        }

        fn press(&mut self, key: &str) {
            let place = self.run.presented(key).unwrap().0;
            let [x, y, w, h] = place;
            let (x, y) = (x + w / 2.0, y + h / 2.0);
            self.run.pointer_move(x, y);
            self.run.pointer_down(x, y);
            self.run.pointer_up(x, y);
            self.run.frame(0.02);
            self.run.frame(0.02);
        }

        /// Whether the terminal in front has the keyboard.
        fn in_terminal(&self) -> bool {
            let s = &self.run.state;
            s.typing.is_some() && s.typing == s.focused()
        }

        /// Low in the list of hosts, where there is no line.
        fn click_in_the_list(&mut self) {
            let all = self.run.elements();
            let list = all
                .iter()
                .find(|e| e.key.as_deref() == Some(crate::sidebar::LIST));
            let [x, y, w, h] = list.unwrap().rect;
            self.run.pointer_down(x + w / 2.0, y + h - 20.0);
            self.run.pointer_up(x + w / 2.0, y + h - 20.0);
            self.wait(100);
        }

        fn click_a_host(&mut self) {
            let line = format!("host-{}", id_of(&self.run.state, "one").0);
            self.run.click(&line);
            self.wait(700);
        }

        /// One with a terminal on the first host, which has the keyboard.
        fn with_terminal() -> Option<Desk> {
            let mut desk = Desk::new()?;
            let first = desk.host.clone();
            desk.act(move |s, tx| {
                s.library.put(first);
                s.open_host(id_of(s, "one"), tx);
            });
            desk.until_asked();
            desk.act(|s, tx| s.answer(true, tx));
            desk.until("terminal", |s| {
                s.typing.is_some() && s.panes.values().all(|p| p.is_live())
            });
            desk.until("container", |s| listed(s, "one"));
            Some(desk)
        }
    }

    #[test]
    fn keys_for_a_terminal_never_get_into_a_question() {
        let Some(mut desk) = Desk::with_terminal() else {
            return;
        };
        let two = Host {
            name: "two".into(),
            user: "no-such-user".into(),
            ..desk.host.clone()
        };
        desk.save(two);
        desk.until("password question", asks_password);
        desk.wait(100);
        desk.types("sudopw");
        desk.key(Key::Enter);
        let s = &desk.run.state;
        assert!(s.questions.is_empty() && s.safe.typed.is_empty());
        let held = &s.visits.held[0];
        assert!(held.fields[0].text.is_empty());
        assert_eq!(held.user.as_ref().unwrap().text, "no-such-user");
        desk.until("keys in the terminal", |s| {
            let screen = s.panes.values().find_map(|p| p.screen.as_ref());
            screen.is_some_and(|s| s.rows.iter().any(|r| r.text.contains("sudopw")))
        });

        // Pressed, it is a dialog like any other.
        desk.press("visit-continue");
        desk.types("typed");
        let question = desk.run.state.questions.front().unwrap();
        assert_eq!(question.fields[0].text, "typed");
        desk.act(|s, tx| s.answer(false, tx));
        desk.until("end", |s| s.visits.now.is_none());
        assert!(desk.is_idle() && desk.run.state.notice.is_none());
    }

    #[test]
    fn a_host_deleted_in_another_window_gives_the_keyboard_back() {
        let Some(mut desk) = Desk::with_terminal() else {
            return;
        };
        let two = Host {
            name: "two".into(),
            user: "no-such-user".into(),
            ..desk.host.clone()
        };
        let file = desk.dir.path().join("hosts.toml");
        let mut here = Shared::new(file.clone());
        let mut there = Shared::new(file);
        here.load::<Library>().unwrap();
        desk.act(move |s, _| s.hosts_file = Some(here));
        desk.save(two);
        desk.until("password question", asks_password);
        desk.press("visit-continue");
        desk.types("a");
        let mut library = there.load::<Library>().unwrap().unwrap();
        library.remove_all(&[id_of(&desk.run.state, "two")], &[]);
        there.save(&library).unwrap();
        desk.act(Window::look_at_files);
        assert!(desk.is_idle());
        desk.wait(100);
        desk.types("typed");
        desk.until("keys in the terminal", |s| {
            let screen = s.panes.values().find_map(|p| p.screen.as_ref());
            screen.is_some_and(|s| s.rows.iter().any(|r| r.text.contains("typed")))
        });
    }

    #[test]
    fn coming_back_to_the_window_gives_the_terminal_the_keyboard() {
        let Some(mut desk) = Desk::with_terminal() else {
            return;
        };
        desk.run.window_focus(true);
        // Left with the keyboard in the list of hosts.
        desk.run.click("show-Hosts");
        desk.wait(100);
        desk.act(|_, tx| tx.focus(crate::sidebar::LIST, false));
        desk.wait(100);
        assert!(!desk.in_terminal());
        desk.run.window_focus(false);
        desk.run.window_focus(true);
        desk.wait(100);
        assert!(desk.in_terminal());
        // In front all along, a click beside the lines and one beside everything leave it there.
        desk.click_in_the_list();
        assert!(desk.in_terminal());
        // And by a click on a host, the one that takes the keyboard when the window is in front.
        desk.run.window_focus(false);
        desk.run.window_focus(true);
        desk.click_a_host();
        assert!(desk.in_terminal());
        desk.click_a_host();
        assert!(!desk.in_terminal());
        assert!(desk.run.state.sidebar.keyed);
        // A click beside the lines is not a reason to leave the terminal.
        desk.click_in_the_list();
        assert!(desk.in_terminal());
        assert!(!desk.run.state.sidebar.keyed);
        // A text field keeps it.
        desk.act(|_, tx| tx.focus(crate::sidebar::FIELD, false));
        desk.wait(100);
        desk.run.window_focus(false);
        desk.run.window_focus(true);
        desk.wait(100);
        assert!(!desk.in_terminal());
    }

    #[test]
    fn the_end_of_it_leaves_the_keyboard_where_it_is() {
        let Some(mut desk) = Desk::with_terminal() else {
            return;
        };
        let two = Host {
            name: "two".into(),
            jump: "one".into(),
            ..desk.host.clone()
        };
        desk.save(two);
        desk.act(|_, tx| tx.focus(crate::sidebar::FIELD, false));
        desk.types("a");
        assert!(desk.run.state.visits.now.is_some());
        desk.until("end", |s| s.visits.now.is_none());
        desk.wait(200);
        desk.types("b");
        assert_eq!(desk.run.state.sidebar.filter.text, "ab");
    }

    #[test]
    fn a_number_used_again_is_not_the_host_that_waited() {
        let Some(mut desk) = Desk::new() else { return };
        let two = Host {
            name: "two".into(),
            address: "localhost".into(),
            ..desk.host.clone()
        };
        desk.save(desk.host.clone());
        desk.save(two);
        desk.until_asked();
        let other = Host {
            name: "imported".into(),
            address: "127.0.0.2".into(),
            ..desk.host.clone()
        };
        desk.act(move |s, tx| {
            let old = id_of(s, "two");
            s.library.remove_all(&[old], &[]);
            assert_eq!(s.library.put(other), old);
            s.answer(false, tx);
        });
        desk.until("end", |s| s.visits.now.is_none());
        desk.wait(300);
        assert!(desk.is_idle() && desk.run.state.notice.is_none());
    }

    impl Desk {
        /// Has the server write down each question for sessions and containers, and what the shell
        /// of root beside its files is sent. The `sudo` made here just goes on.
        fn writes_down(&self) {
            use std::os::unix::fs::PermissionsExt;
            let d = self.dir.path().display();
            let noted = format!("#!/bin/sh\necho \"${{0##*/}} $*\" >> {d}/asked\n");
            let docker = format!("{noted}[ \"$1\" = ps ] && cat {d}/containers\nexit 0\n");
            let sudo = format!(
                "#!/bin/sh\nwhile [ \"$1\" != -- ]; do shift; done\n\
                 run=$(printf %s \"$4\" | sed 's#/usr/bin/env#/usr/bin/tee -a {d}/asked | &#')\n\
                 exec /bin/sh -c \"$run\"\n"
            );
            for (name, script) in [("tmux", &noted), ("docker", &docker), ("sudo", &sudo)] {
                let path = self.dir.path().join("bin").join(name);
                std::fs::write(&path, script).unwrap();
                let mode = std::fs::Permissions::from_mode(0o755);
                std::fs::set_permissions(path, mode).unwrap();
            }
            self.forget_asked();
        }

        fn asked(&self) -> String {
            std::fs::read_to_string(self.dir.path().join("asked")).unwrap()
        }

        fn forget_asked(&self) {
            std::fs::write(self.dir.path().join("asked"), "").unwrap();
        }

        /// Everything that is a reason to look at a connected host.
        fn gives_reasons(&mut self) {
            self.act(|s, tx| {
                let id = id_of(s, "one");
                let pane = *s.panes.keys().next().unwrap();
                let host = s.library.host(id).unwrap().clone();
                let enter = KeyEvent {
                    key: Key::Enter,
                    mods: Mods::NONE,
                };
                assert!(s.term_key(pane, &enter, tx));
                s.look_after_sign_in(&host);
                s.look_in_sight();
                s.look_with_root(pane);
                s.ask_look(id);
                s.look_now(id);
            });
        }

        fn detects(&mut self, on: bool) {
            let mut host = self.run.state.library.by_title("one").unwrap().clone();
            host.undetected = !on;
            self.save(host);
        }
    }

    fn files(s: &Window) -> Option<&crate::files::FilesPanel> {
        s.panes.values().next()?.files.as_ref()
    }

    #[test]
    fn a_host_with_it_off_is_never_asked_what_runs_there() {
        let Some(mut desk) = Desk::new() else { return };
        desk.writes_down();
        let start = tty_core::ContainerStart {
            kind: tty_core::GuestKind::Docker,
            guest: "db".into(),
            start: "psql".into(),
        };
        // Added, and asked for: it is not even signed in to.
        desk.save(Host {
            undetected: true,
            containers: vec![start.clone()],
            ..desk.host.clone()
        });
        assert!(desk.is_idle());
        desk.act(|s, _| s.ask_look(id_of(s, "one")));
        assert!(desk.is_idle() && desk.run.state.look_loud.is_none());

        // Connected to, with the files open as root.
        desk.act(|s, tx| s.open_host(id_of(s, "one"), tx));
        desk.until_asked();
        desk.act(|s, tx| s.answer(true, tx));
        desk.until("files", |s| files(s).is_some_and(|f| f.opened().is_some()));
        desk.act(|s, _| {
            let pane = *s.panes.keys().next().unwrap();
            s.files_with_sudo(pane, crate::root::Sudo::Pressed);
        });
        desk.until("root's files", |s| files(s).is_some_and(|f| f.is_root()));
        desk.gives_reasons();
        desk.wait(3000);
        assert_eq!(desk.asked(), "");
        assert!(desk.run.state.finds.is_empty() && desk.run.state.paces.is_empty());

        // On again, the same is asked at once.
        desk.detects(true);
        desk.until("container", |s| listed(s, "one"));
        let is_fresh = |s: &Window| {
            let found = s.library.by_title("one").and_then(|h| s.finds.of(h));
            found.is_some_and(|f| f.fresh_root)
        };
        desk.until("answer of root", is_fresh);
        let asked = desk.asked();
        for part in ["tmux -u list-sessions", "docker ps -a", "==look 1"] {
            assert!(asked.contains(part), "{part}: {asked}");
        }

        // Off again, what was found goes, and what the user set up stays.
        desk.detects(false);
        assert!(desk.run.state.finds.is_empty());
        assert_eq!(
            desk.run.state.library.by_title("one").unwrap().containers,
            [start]
        );
        desk.wait(500);
        desk.forget_asked();
        desk.gives_reasons();
        desk.wait(3000);
        desk.act(|s, tx| {
            let pane = *s.panes.keys().next().unwrap();
            s.drop_pane(pane, tx);
        });
        desk.wait(1000);
        assert_eq!(desk.asked(), "");
        assert!(desk.run.state.finds.is_empty() && desk.is_idle());
    }

    /// What is under way brings nothing, and its question goes.
    #[test]
    fn switched_off_for_one_host_the_visit_ends() {
        let Some(mut desk) = Desk::new() else { return };
        desk.save(desk.host.clone());
        desk.until_asked();
        desk.act(|s, _| s.ask_look(id_of(s, "one")));
        desk.act(|s, _| {
            let id = id_of(s, "one");
            s.change_hosts(|l| l.host_mut(id).unwrap().undetected = true);
        });
        assert!(desk.is_idle() && desk.run.state.look_loud.is_none());
        desk.wait(300);
        assert_eq!(desk.calls(), 0);
    }

    #[test]
    fn switching_it_off_ends_what_nobody_asked_for() {
        for loud in [false, true] {
            let Some(mut desk) = Desk::new() else { return };
            desk.save(desk.host.clone());
            desk.until("question", |s| !s.visits.held.is_empty());
            desk.act(move |s, _| {
                if loud {
                    s.ask_look(id_of(s, "one"));
                }
                s.settings.look_at_new_hosts = false;
                s.settle_visits();
            });
            assert_eq!(desk.is_idle(), !loud);
        }
    }
}
