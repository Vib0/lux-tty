//! What a connection asks: a server's key, passwords, and what the server writes meanwhile.

use std::ops::Range;
use tty_lang::{t, tf};

use rune::{El, TextEdit, Tx, col, text};
use tty_ssh::{Ask, Said, Zeroizing};

use crate::dialogs::{Act, buttons, cancel, labelled, paragraph, primary, quote_with, said_with};
use crate::layout::PaneId;
use crate::look::{Look, SMALL};
use crate::state::{Window, field};

/// Something a connection needs to know.
pub struct Question {
    pub pane: PaneId,
    pub ask: Ask,
    pub fields: Vec<TextEdit>,
    /// What went wrong with the last answer.
    pub error: String,
    /// Who signs in, when the password of a user is asked for.
    pub user: Option<TextEdit>,
    /// What the server wrote, and where web addresses are in it.
    pub said: Option<(Said, Vec<Range<usize>>)>,
}

fn with_links(said: Said) -> (Said, Vec<Range<usize>>) {
    let links = crate::links::in_text(&said.text);
    (said, links)
}

impl Question {
    pub fn new(pane: PaneId, ask: Ask) -> Question {
        let fields = match &ask {
            Ask::NewHost { .. } | Ask::Notice { .. } | Ask::NoticeNow(_) => Vec::new(),
            Ask::Account { .. } => vec![field("").secure()],
            Ask::Secrets { fields, .. } => {
                let edit = |f: &tty_ssh::Field| {
                    if f.visible {
                        field("")
                    } else {
                        field("").secure()
                    }
                };
                fields.iter().map(edit).collect()
            }
        };
        let user = crate::offer::user_to_ask(&ask).map(field);
        let said = match &ask {
            Ask::Notice { said, .. } => Some(said.clone()),
            Ask::Secrets { said, .. } => said.clone(),
            _ => None,
        };
        Question {
            pane,
            ask,
            fields,
            error: String::new(),
            user,
            said: said.map(with_links),
        }
    }

    pub fn is_account(&self) -> bool {
        matches!(self.ask, Ask::Account { .. })
    }
}

impl Window {
    /// Answers the first question: with what was typed, or by turning it down.
    pub fn answer(&mut self, yes: bool, tx: &mut Tx) {
        if yes && !self.may_answer() {
            return;
        }
        let Some(question) = self.questions.pop_front() else {
            return;
        };
        self.note_capture_change();
        if yes && let Some(pane) = self.panes.get_mut(&question.pane) {
            pane.unattended = false;
        }
        let hidden = matches!(&question.ask, Ask::Secrets { fields, .. } if fields.iter().all(|f| !f.visible));
        match question.ask {
            Ask::NewHost { answer, .. } => {
                let _ = answer.send(yes);
            }
            Ask::Secrets {
                answer, account, ..
            } if yes => {
                let take = |mut edit: TextEdit| Zeroizing::new(std::mem::take(&mut edit.text));
                let typed: Vec<_> = question.fields.into_iter().map(take).collect();
                if let (true, Some(mut whose), [password]) = (hidden, account, &typed[..]) {
                    let user = question.user.map(|u| u.text.trim().to_owned());
                    let other = user.filter(|user| *user != whose.user);
                    let pane = question.pane;
                    if let Some(user) = &other {
                        whose.user.clone_from(user);
                    }
                    self.note_typed(pane, *whose, password.clone());
                    if other.is_some() {
                        // A server takes one user for each connection.
                        self.sign_in_again(pane, tx);
                        return self.next_question(tx);
                    }
                }
                let _ = answer.send(typed);
            }
            // Without an answer, the connection is given up.
            _ => {}
        }
        self.next_question(tx);
    }

    /// Shows what the notice of a pane says now, or takes it away. One that the user has closed does
    /// not come back.
    pub fn renew_notice(&mut self, pane: PaneId, said: Option<Said>, tx: &mut Tx) {
        let notice = |q: &Question| q.pane == pane && matches!(q.ask, Ask::Notice { .. });
        if let Some(at) = self.visits.held.iter().position(notice) {
            match said {
                Some(said) => self.visits.held[at].said = Some(with_links(said)),
                None => _ = self.visits.held.remove(at),
            }
            return;
        }
        let Some(at) = self.questions.iter().position(notice) else {
            return;
        };
        if let Some(said) = said {
            self.questions[at].said = Some(with_links(said));
            return;
        }
        self.questions.remove(at);
        self.note_capture_change();
        if at == 0 && self.dialog.is_none() {
            self.next_question(tx);
        }
    }

    pub fn next_question(&mut self, tx: &mut Tx) {
        if self.questions.is_empty() {
            self.refocus(tx);
        } else {
            self.focus_dialog(tx);
        }
    }
}

pub fn view(s: &Window, l: &'static Look, question: &Question, layer: &mut Vec<El>) {
    let no: Act = |s, tx| s.answer(false, tx);
    let yes: Act = |s, tx| s.answer(true, tx);
    match &question.ask {
        Ask::NewHost {
            host,
            algorithm,
            fingerprint,
            ..
        } => {
            let words = tf!(
                "Unknown host key. Verify the fingerprint. ({algorithm})",
                algorithm
            );
            s.frame(&tf!("New host key: {host}", host), 460.0, no)
                .child(
                    col()
                        .w_full()
                        .gap(12.0)
                        .children(crate::visits::reason(s, l, question))
                        .child(said_with(l, &words, fingerprint)),
                )
                .footer(buttons(vec![
                    cancel(l, no).key(s.first()),
                    primary(l, t("Trust and connect"), false, yes),
                ]))
                .build(&l.kit, layer);
        }
        Ask::Account { host, .. } => crate::safe::ask_unlock(s, l, question, host, layer),
        Ask::Secrets { .. } => crate::offer::ask(s, l, question, layer),
        Ask::Notice { title, .. } => {
            let body = col()
                .w_full()
                .gap(14.0)
                .children(crate::visits::reason(s, l, question))
                .child(paragraph(l, t("Waiting for the server.")))
                .children(said(l, question));
            s.frame(title, 460.0, no)
                .child(body)
                .footer(buttons(vec![cancel(l, no).key(s.first())]))
                .build(&l.kit, layer);
        }
        Ask::NoticeNow(_) => {}
    }
}

/// What the server wrote, told apart from what the app says. It can show the true page of someone
/// else with a code of its own, which would let it in there.
pub fn said(l: &Look, question: &Question) -> Option<El> {
    let (said, links) = question.said.as_ref()?;
    let from = tf!("Message from {host}", host = said.host);
    let risky = matches!(question.ask, Ask::Notice { .. }) || said.text.contains('/');
    let warning = t(
        "Written by the server and not verified. Signing in on a page it names, or entering its code there, can give it access to that account.",
    );
    Some(
        col()
            .w_full()
            .gap(8.0)
            .child(labelled(l, &from, quote_with(l, &said.text, links)))
            .children(risky.then(|| text(warning).font(SMALL).color(l.muted).wrap().w_full())),
    )
}

#[cfg(test)]
mod tests {
    use rune::{App, AppSpec, Env, Runtime};
    use tokio::sync::oneshot::{self, Receiver, error::TryRecvError};

    use super::*;
    use crate::confirms::Sure;
    use crate::dialogs::Dialog;
    use crate::layout::Layout;
    use crate::state::{Link, Run, Source};
    use tty_core::{Host, NAME};

    const SIZE: (f32, f32) = (900.0, 700.0);
    const PAGE: &str = "https://login.example.com/device?code=AB-12";

    struct Desk {
        run: Runtime<Window>,
        /// Two panes that wait for their servers.
        panes: [PaneId; 2],
        _threads: tokio::runtime::Runtime,
    }

    fn notice(text: &str) -> (Ask, Receiver<()>) {
        let (answer, cancelled) = oneshot::channel();
        let title = "Sign in to one".into();
        let said = said_by(text);
        let ask = Ask::Notice {
            title,
            said,
            answer,
        };
        (ask, cancelled)
    }

    fn said_by(text: &str) -> Said {
        Said {
            host: "one.example".into(),
            text: text.into(),
        }
    }

    impl Desk {
        fn new() -> Desk {
            let threads = tokio::runtime::Runtime::new().unwrap();
            let app = App::new(AppSpec::without_init(NAME, SIZE, crate::view::view));
            let link = Link {
                app: app.handle(),
                runtime: threads.handle().clone(),
            };
            let mut s = Window::new(link, None);
            let panes = ["one", "two"].map(|name| {
                let host = Host {
                    address: format!("{name}.example"),
                    ..Host::default()
                };
                let id = s.add_pane(Source::Remote(Box::new(host)));
                let tab = s.new_tab(Layout::Pane(id), id);
                s.tabs.push(tab);
                // Neither window nor network: the test says what the server does.
                s.run_connecting(id, std::future::pending::<Result<(), ()>>(), |_, _, _| {});
                id
            });
            let run = app.with_state(s).headless_runtime(SIZE, Env::default());
            Desk {
                run,
                panes,
                _threads: threads,
            }
        }

        /// What the connection of a pane says or asks.
        fn ask(&mut self, pane: usize, ask: Ask) {
            let id = self.panes[pane];
            let s = &self.run.state;
            s.asker(id, s.panes[&id].start_count())(ask);
            self.wait();
        }

        fn wait(&mut self) {
            for _ in 0..30 {
                self.run.frame(0.016);
            }
        }

        fn click(&mut self, x: f32, y: f32) {
            self.run.pointer_move(x, y);
            self.run.pointer_down(x, y);
            self.run.pointer_up(x, y);
            self.run.frame(0.016);
        }

        /// Clicks all over what the server wrote, and says about which addresses it is asked.
        fn click_text(&mut self) -> Vec<String> {
            let ([left, top, w, h], _) = self.run.presented("quote").unwrap();
            let mut opened = Vec::new();
            for y in 0..(h / 6.0) as usize {
                for x in 0..(w / 12.0) as usize {
                    self.click(left + x as f32 * 12.0, top + y as f32 * 6.0);
                    assert_eq!(self.run.take_url_requests(), [""; 0]);
                    match self.run.state.dialog.take() {
                        Some(Dialog::Confirm(confirm)) => match confirm.sure {
                            Sure::Visit(url) => opened.push(url),
                            other => panic!("{other:?}"),
                        },
                        Some(_) => panic!("another dialog"),
                        None => continue,
                    }
                    self.run.invalidate();
                    self.wait();
                }
            }
            opened.sort();
            opened.dedup();
            opened
        }

        fn cancel(&mut self) {
            let key = self.run.state.first();
            let ([left, top, w, h], _) = self.run.presented(&key).unwrap();
            self.click(left + w / 2.0, top + h / 2.0);
            self.wait();
        }

        fn shows(&self) -> Option<&str> {
            let said = self.run.state.questions.front()?.said.as_ref()?;
            Some(&said.0.text)
        }
    }

    #[test]
    fn an_address_from_a_server_opens_on_a_click_and_as_it_is_shown() {
        let mut desk = Desk::new();
        let text = format!("Go to {PAGE}. Not file:///etc/passwd or https://a.example@b.example/");
        let (ask, mut cancelled) = notice(&text);
        desk.ask(0, ask);
        assert_eq!(desk.shows(), Some(text.as_str()));
        assert_eq!(desk.run.take_url_requests(), [""; 0]);
        assert_eq!(desk.click_text(), [PAGE]);
        let ([left, top, ..], _) = desk.run.presented("quote").unwrap();
        // The address is on the first line.
        desk.click(left + 100.0, top + 18.0);
        desk.wait();
        // Beside "Cancel".
        let key = desk.run.state.first();
        let ([left, top, w, h], _) = desk.run.presented(&key).unwrap();
        desk.click(left + w + 30.0, top + h / 2.0);
        assert_eq!(desk.run.take_url_requests(), [PAGE]);
        // It is still there afterwards, and nothing was cancelled.
        assert!(desk.shows().is_some());
        assert_eq!(cancelled.try_recv(), Err(TryRecvError::Empty));
    }

    #[test]
    fn a_question_has_what_the_server_wrote_with_it() {
        let mut desk = Desk::new();
        let (answer, _answers) = oneshot::channel();
        let field = tty_ssh::Field {
            label: "Press Enter when done".into(),
            visible: true,
        };
        let ask = Ask::Secrets {
            title: "Sign in to one".into(),
            note: String::new(),
            said: Some(said_by(PAGE)),
            fields: vec![field],
            account: None,
            answer,
        };
        desk.ask(0, ask);
        assert_eq!(desk.click_text(), [PAGE]);
    }

    #[test]
    fn a_cancelled_notice_does_not_come_back() {
        let mut desk = Desk::new();
        let (ask, mut cancelled) = notice(PAGE);
        desk.ask(0, ask);
        desk.ask(0, Ask::NoticeNow(Some(said_by("Still waiting"))));
        assert_eq!(desk.shows(), Some("Still waiting"));
        desk.cancel();
        assert_eq!(cancelled.try_recv(), Err(TryRecvError::Closed));
        desk.ask(0, Ask::NoticeNow(Some(said_by("Once more"))));
        assert!(desk.run.state.questions.is_empty());
    }

    #[test]
    fn a_notice_goes_when_it_is_over_and_only_its_own() {
        let mut desk = Desk::new();
        let ((one, _one), (two, mut two_cancelled)) = (notice("one"), notice("two"));
        desk.ask(0, one);
        desk.ask(1, two);
        assert_eq!(desk.shows(), Some("one"));
        desk.ask(0, Ask::NoticeNow(None));
        assert_eq!(desk.shows(), Some("two"));
        desk.ask(0, Ask::NoticeNow(None));
        assert_eq!(desk.shows(), Some("two"));
        assert_eq!(two_cancelled.try_recv(), Err(TryRecvError::Empty));
    }

    #[test]
    fn a_connection_that_began_by_itself_opens_no_notice() {
        let mut desk = Desk::new();
        let id = desk.panes[0];
        desk.run.state.panes.get_mut(&id).unwrap().unattended = true;
        let (ask, mut cancelled) = notice(PAGE);
        desk.ask(0, ask);
        assert!(desk.run.state.questions.is_empty());
        assert_eq!(cancelled.try_recv(), Err(TryRecvError::Closed));
        let run = &desk.run.state.panes[&id].run;
        assert!(matches!(run, Run::Failed { title, .. } if title == "Not reconnected"));
    }

    /// Without a text of the server, it asks for a password as ever.
    #[test]
    fn a_connection_that_began_by_itself_shows_no_text_with_a_question() {
        for (said, asks) in [(Some(said_by(PAGE)), 0), (None, 1)] {
            let mut desk = Desk::new();
            let id = desk.panes[0];
            desk.run.state.panes.get_mut(&id).unwrap().unattended = true;
            let (answer, _answers) = oneshot::channel();
            let ask = Ask::Secrets {
                title: "Sign in to one".into(),
                note: String::new(),
                said,
                fields: Vec::new(),
                account: None,
                answer,
            };
            desk.ask(0, ask);
            assert_eq!(desk.run.state.questions.len(), asks);
        }
    }
}
