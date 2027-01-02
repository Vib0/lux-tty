//! Who signs in to a server that has no identity yet, and the offer to save it as one.
//!
//! Nothing is saved before the server has taken it, and nothing without a press.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tty_lang::{later, t, tf};

use rune::{Cursor, El, TextEdit, Tx, col, icon, row, text};
use rune_kit::{Button, ButtonVariant, TextInput};
use tty_core::{Host, Protocol};
use tty_safe::{Account, AccountId};
use tty_ssh::{Ask, Saved, Whose, Zeroizing};

use crate::dialogs::{Act, Dialog, buttons, cancel, labelled, paragraph, primary};
use crate::icons;
use crate::layout::PaneId;
use crate::look::{BODY, Look, SMALL};
use crate::safe::{Then, alert, called, place};
use crate::signin::Question;
use crate::state::{Window, field};

pub const TAKEN: &str = later("Name already in use");
const OR_TYPE: &str = later("Or enter a user name");
/// The key of the password's field, when the user is asked for above it.
const PASSWORD: &str = "sign-in-password";

/// What a pane signs in with, until the server has taken it or not.
pub struct Given {
    pub pane: PaneId,
    whose: Whose,
    password: Zeroizing<String>,
    /// The identity it is from. None: it was typed.
    from: Option<AccountId>,
    /// The identity whose password was refused before it.
    refused: Option<AccountId>,
    /// Waits for the connection, which was started again, to ask for it.
    ready: bool,
    /// A server was sent it. Signing in with a key says nothing about a password.
    sent: Arc<AtomicBool>,
}

/// A user name and password that worked, and are not in the safe.
pub struct Offer {
    whose: Whose,
    password: Zeroizing<String>,
    refused: Option<AccountId>,
    kind: Kind,
    name: TextEdit,
    error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    New,
    /// The password of this identity is an older one.
    Change(AccountId),
    /// It is this identity, which the host does not have yet.
    Use(AccountId),
}

/// The user to show with a question for a password. VNC has none, and other questions are not
/// about one.
pub fn user_to_ask(ask: &Ask) -> Option<&str> {
    match ask {
        Ask::Secrets {
            fields,
            account: Some(whose),
            ..
        } if whose.host.protocol != Protocol::Vnc && fields.iter().all(|f| !f.visible) => {
            Some(&whose.user)
        }
        _ => None,
    }
}

impl Offer {
    pub fn host(&self) -> &Host {
        &self.whose.host
    }
}

impl crate::safe::Keeper {
    pub fn forget_typed(&mut self, pane: PaneId) {
        self.typed.retain(|g| g.pane != pane);
    }

    fn given(&self, pane: PaneId, host: &Host) -> Option<&Given> {
        let mut mine = self.typed.iter().filter(|g| g.pane == pane);
        mine.find(|g| place(&g.whose.host) == place(host))
    }
}

impl Window {
    // Signing in

    /// Whether the first question has what it needs. It says so if not.
    pub fn may_answer(&mut self) -> bool {
        let Some(question) = self.questions.front_mut() else {
            return false;
        };
        let nobody = |user: &TextEdit| user.text.trim().is_empty();
        if question.user.as_ref().is_some_and(nobody) {
            question.error = t("Enter a user name").into();
            return false;
        }
        true
    }

    /// The key of the password's field. What the dialog begins with has a key of its own.
    fn password_field(&self) -> String {
        let whose = self.questions.front().and_then(|q| whose_of(&q.ask));
        match whose.is_some_and(|w| w.user.is_empty()) {
            true => PASSWORD.into(),
            false => self.first(),
        }
    }

    /// Remembers what was typed until the connection shows that it is right.
    pub fn note_typed(&mut self, pane: PaneId, whose: Whose, password: Zeroizing<String>) {
        self.give(pane, whose, password, None);
        // It goes when the safe would lock, also if there is no safe yet.
        self.safe.touch();
        self.watch_safe();
    }

    fn give(
        &mut self,
        pane: PaneId,
        whose: Whose,
        password: Zeroizing<String>,
        from: Option<AccountId>,
    ) {
        let before = self.safe.given(pane, &whose.host);
        let refused = before.and_then(|g| g.from.or(g.refused));
        let at = place(&whose.host);
        let old = |g: &Given| g.pane == pane && place(&g.whose.host) == at;
        self.safe.typed.retain(|g| !old(g));
        self.safe.typed.push(Given {
            pane,
            whose,
            password,
            from,
            refused,
            ready: false,
            sent: Arc::new(AtomicBool::new(true)),
        });
    }

    /// Starts a connection again with what was given for it so far.
    pub fn sign_in_again(&mut self, pane: PaneId, tx: &mut Tx) {
        let all = std::mem::take(&mut self.safe.typed);
        self.questions.retain(|q| q.pane != pane);
        self.note_capture_change();
        self.start(pane, tx);
        self.safe.typed = all;
        for given in self.safe.typed.iter_mut().filter(|g| g.pane == pane) {
            given.ready = true;
        }
        if !self.panes.contains_key(&pane) && !self.visits.asks(pane) {
            self.safe.forget_typed(pane);
        }
    }

    /// Answers a connection with what was given for it just now. The question comes back if that
    /// is not what it asks for.
    pub fn answer_ready(&mut self, pane: PaneId, ask: Ask) -> Option<Ask> {
        let Ask::Account { host, answer } = ask else {
            return Some(ask);
        };
        let at = place(&host);
        let mut all = self.safe.typed.iter_mut();
        let ours = |g: &&mut Given| g.pane == pane && g.ready && place(&g.whose.host) == at;
        let Some(given) = all.find(ours) else {
            return Some(Ask::Account { host, answer });
        };
        given.ready = false;
        // Without keys in the way, it is always sent.
        given.sent = Arc::new(AtomicBool::new(host.protocol != Protocol::Ssh));
        let _ = answer.send(Some(Saved {
            user: given.whose.user.clone(),
            password: given.password.clone(),
            typed: given.from.is_none(),
            sent: given.sent.clone(),
        }));
        None
    }

    /// Signs in with an identity. The host keeps it if that works.
    fn sign_in_as(&mut self, id: AccountId, tx: &mut Tx) {
        let Some(question) = self.questions.front() else {
            return;
        };
        let (pane, Some(mut whose)) = (question.pane, whose_of(&question.ask).cloned()) else {
            return;
        };
        self.safe.touch();
        let Some(safe) = self.safe.opened_safe() else {
            return;
        };
        let password = match (safe.password(id), safe.account(id)) {
            (Ok(password), Some(account)) => {
                whose.user.clone_from(&account.user);
                password
            }
            (Err(e), _) => return self.say(e.to_string()),
            _ => return,
        };
        self.give(pane, whose, password, Some(id));
        self.sign_in_again(pane, tx);
        self.next_question(tx);
    }

    /// The connection of a pane is there, or it failed.
    pub fn settle_typed(&mut self, pane: PaneId, worked: bool, tx: &mut Tx) {
        // Nobody waits at a visit, so its offer waits too.
        let holds = self.visits.asks(pane);
        let all = std::mem::take(&mut self.safe.typed);
        let (mine, rest): (Vec<_>, Vec<_>) = all.into_iter().partition(|g| g.pane == pane);
        self.safe.typed = rest;
        // One that was never asked for has not shown that it is right.
        // Nor has one that was not sent, because a key opened the door.
        let right = |g: &Given| worked && !g.ready && g.sent.load(Ordering::Relaxed);
        for given in mine.into_iter().filter(right) {
            match given.from {
                Some(id) => {
                    self.keep_identity(&given.whose.host, id);
                }
                None => self.offer(given.whose, given.password, given.refused, holds, tx),
            }
        }
    }

    /// Whether the host of this number is another one by now, or somewhere else. What worked at the
    /// old address says nothing about that.
    fn has_moved(&self, host: &Host) -> bool {
        let listed = self.library.host(host.id);
        listed.is_some_and(|now| place(now) != place(host))
    }

    /// The host signs in with this identity from now on. False when that could not be saved.
    fn keep_identity(&mut self, host: &Host, id: AccountId) -> bool {
        if self.has_moved(host) {
            return false;
        }
        if !self.assign_places(&[place(host)], Some(id)) {
            return false;
        }
        let account = self.safe.opened_safe().and_then(|s| s.account(id));
        let Some((name, user)) = account.map(|a| (a.name.clone(), a.user.clone())) else {
            return false;
        };
        if host.protocol != Protocol::Vnc
            && !user.is_empty()
            && let Some(listed) = self.library.host_mut(host.id)
        {
            // As the host's own dialog does.
            let before = listed.clone();
            listed.user = user;
            if listed.user != before.user {
                self.finds.follow(&before, listed);
                self.save_finds();
            }
        }
        self.mark(&[host.id], true);
        self.save_library();
        self.say(tf!(
            "{host} now uses identity “{name}”",
            host = host.title(),
            name
        ));
        true
    }

    // The offer

    /// Offers to save what has just worked.
    pub fn offer(
        &mut self,
        whose: Whose,
        password: Zeroizing<String>,
        refused: Option<AccountId>,
        holds: bool,
        tx: &mut Tx,
    ) {
        // As it is set now. Its dialog may have been open meanwhile.
        let listed = self.library.host(whose.host.id);
        let never = listed.is_some_and(|h| h.never_save && !h.safe);
        if never || self.has_moved(&whose.host) || password.is_empty() || !self.safe.has_place() {
            return;
        }
        let mut offer = Offer {
            name: field(&self.free_name(&whose)),
            whose,
            password,
            refused,
            kind: Kind::New,
            error: None,
        };
        match self.kind_of(&offer) {
            Some(kind) => offer.kind = kind,
            None => return,
        }
        self.safe.touch();
        self.watch_safe();
        match holds {
            true => self.visits.offers.push_back(Box::new(offer)),
            false => self.show_in_turn(Dialog::Offer(Box::new(offer)), tx),
        }
    }

    /// What to do with it, as far as the safe can tell. None: it has it already.
    fn kind_of(&self, offer: &Offer) -> Option<Kind> {
        let Some(safe) = self.safe.opened_safe() else {
            return Some(Kind::New);
        };
        let user = &offer.whose.user;
        let now = safe.account_at(&place(&offer.whose.host));
        if let Ok(Some(same)) = safe.same(user, &offer.password) {
            let has = now.is_some_and(|a| a.id == same);
            return (!has).then_some(Kind::Use(same));
        }
        let refused = offer.refused.and_then(|id| safe.account(id));
        let older = refused.or(now).filter(|a| a.user == *user);
        Some(older.map_or(Kind::New, |a| Kind::Change(a.id)))
    }

    /// Whether another identity has this name. One that keeps its name is left alone.
    pub fn is_taken(&self, name: &str, id: Option<AccountId>) -> bool {
        let Some(safe) = self.safe.opened_safe() else {
            return false;
        };
        let keeps = id.and_then(|id| safe.account(id));
        keeps.is_none_or(|a| a.name != name) && safe.accounts().iter().any(|a| a.name == name)
    }

    /// The user's name, and where it is from if there is one of that name.
    fn free_name(&self, whose: &Whose) -> String {
        let (user, host) = (whose.user.as_str(), whose.host.title());
        // VNC has passwords, but no users.
        let plain = if user.is_empty() { host } else { user };
        if !self.is_taken(plain, None) {
            return plain.to_owned();
        }
        let long = format!("{plain} ({host})");
        let more = (2..).map(|n| format!("{long} {n}"));
        let mut names = std::iter::once(long.clone()).chain(more);
        let free = names.find(|name| !self.is_taken(name, None));
        free.unwrap_or(long)
    }

    fn offered(&mut self) -> Option<&mut Offer> {
        match &mut self.dialog {
            Some(Dialog::Offer(offer)) => Some(offer),
            _ => None,
        }
    }

    fn accept_offer(&mut self, tx: &mut Tx) {
        let Some(offer) = self.offered() else { return };
        if offer.kind == Kind::New && offer.name.text.trim().is_empty() {
            offer.error = Some(t("Name required").into());
            return;
        }
        let taken = self.dialog.take();
        self.note_capture_change();
        if let Some(Dialog::Offer(offer)) = taken {
            match self.safe.is_open() {
                true => self.keep_offer(*offer, tx),
                false => self.open_safe_to(Then::Keep(offer), tx),
            }
        }
    }

    /// Saves it in the open safe, or asks again if the safe knows better.
    pub fn keep_offer(&mut self, mut offer: Offer, tx: &mut Tx) {
        self.dialog = None;
        self.note_capture_change();
        if self.has_moved(&offer.whose.host) {
            self.say(tf!(
                "Not saved: address of {host} changed",
                host = offer.whose.host.title()
            ));
            return self.close_dialog(tx);
        }
        let Some(kind) = self.kind_of(&offer) else {
            return self.close_dialog(tx);
        };
        // A new identity beside the one with the older password is what was chosen.
        let beside = offer.kind == Kind::New && matches!(kind, Kind::Change(_));
        if kind != offer.kind && !beside {
            offer.kind = kind;
            offer.error = None;
            self.dialog = Some(Dialog::Offer(Box::new(offer)));
            self.note_capture_change();
            return self.focus_dialog(tx);
        }
        let name = offer.name.text.trim().to_owned();
        if offer.kind == Kind::New && self.is_taken(&name, None) {
            offer.error = Some(t(TAKEN).into());
            self.dialog = Some(Dialog::Offer(Box::new(offer)));
            self.note_capture_change();
            return self.focus_dialog(tx);
        }
        let (user, password) = (offer.whose.user.clone(), &offer.password);
        let id = match offer.kind {
            Kind::New => self.change_safe(|safe| safe.add(&name, &user, password)),
            Kind::Use(id) => Some(id),
            Kind::Change(id) => {
                let done = self.change_safe(|safe| {
                    let account = safe.account(id).ok_or(tty_safe::Error::NoSuchAccount)?;
                    let name = account.name.clone();
                    safe.edit(id, &name, &user, Some(password))
                });
                if done.is_some() {
                    self.trust_password(id);
                }
                done.map(|()| id)
            }
        };
        let host = &offer.whose.host;
        if id.is_some_and(|id| self.keep_identity(host, id)) {
            // Another tab to the same server may have asked the same.
            self.later.retain(|d| match d {
                Dialog::Offer(other) => place(&other.whose.host) != place(host),
                _ => true,
            });
        }
        self.close_dialog(tx);
    }

    fn save_as_new(&mut self, tx: &mut Tx) {
        if let Some(offer) = self.offered() {
            offer.kind = Kind::New;
            self.focus_dialog(tx);
        }
    }

    fn never_offer(&mut self, tx: &mut Tx) {
        let Some(host) = self.offered().map(|o| o.whose.host.clone()) else {
            return;
        };
        if !self.has_moved(&host)
            && let Some(host) = self.library.host_mut(host.id)
        {
            host.never_save = true;
            self.save_library();
        }
        self.close_dialog(tx);
    }

    /// Passwords that wait to be saved don't outlast the open safe.
    pub fn drop_offers(&mut self, tx: &mut Tx) {
        let holds = |d: &Dialog| match d {
            Dialog::Offer(_) => true,
            Dialog::Safe(form) => form.keeps(),
            _ => false,
        };
        self.later.retain(|d| !holds(d));
        self.visits.offers.clear();
        if self.dialog.as_ref().is_some_and(holds) {
            self.close_dialog(tx);
        }
    }
}

fn whose_of(ask: &Ask) -> Option<&Whose> {
    match ask {
        Ask::Secrets { account, .. } => account.as_deref(),
        _ => None,
    }
}

// Views

/// A line to press in a list.
pub fn pressable(l: &Look, key: String, on: bool) -> El {
    let line = row()
        .key(key)
        .w_full()
        .h(40.0)
        .px(10.0)
        .gap(11.0)
        .items_center()
        .radius(7.0)
        .cursor(Cursor::Default)
        .role("button");
    match on {
        true => line.fill(l.active),
        false => line.hover_fill(l.hover),
    }
}

/// An identity in a list.
pub fn person(l: &Look, account: &Account, about: String, on: bool) -> El {
    let name = text(account.name.as_str()).font(BODY).color(l.text);
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .child(name.truncate())
        .child(text(about).font(SMALL).color(l.faint).truncate());
    pressable(l, format!("account-{}", account.id.number()), on)
        .child(icon(&icons::KEY, 15.0).color(l.faint))
        .child(words)
}

/// The user of an identity and where it is used, to tell those of the same user apart.
fn about(s: &Window, account: &Account) -> String {
    let mut words = Vec::new();
    if !account.user.is_empty() && account.user != account.name {
        words.push(account.user.clone());
    }
    match account.places.as_slice() {
        [] if words.is_empty() => words.push(t("Not in use").into()),
        [] => {}
        [one] => words.push(called(s, one)),
        [one, more @ ..] => words.push(tf!(
            "{one} and {n} more",
            one = called(s, one),
            n = more.len()
        )),
    }
    words.join(t(", "))
}

/// The identities to sign in with. Those of the same user come first.
fn identities(s: &Window, l: &'static Look, user: &str) -> Option<El> {
    let Some(safe) = s.safe.opened_safe() else {
        return s.safe.exists().then(|| {
            pressable(l, "unlock".into(), false)
                .child(icon(&icons::LOCK, 15.0).color(l.faint))
                .child(
                    text(t("Unlock the safe to choose"))
                        .font(BODY)
                        .color(l.text),
                )
                .on_press(|s: &mut Window, tx: &mut Tx| s.open_safe_to(Then::Question, tx))
        });
    };
    let mut accounts: Vec<&Account> = safe.accounts().iter().collect();
    accounts.sort_by_key(|a| a.user != user);
    let lines = accounts.into_iter().map(|account| {
        let id = account.id;
        person(l, account, about(s, account), false)
            .on_press(move |s: &mut Window, tx: &mut Tx| s.sign_in_as(id, tx))
    });
    let list = col().key("identities").w_full().max_h(164.0).gap(1.0);
    let list = list.children(lines).scroll(rune::ScrollSpec::default());
    (!safe.accounts().is_empty()).then_some(list)
}

/// A question of a connection: a password, a passphrase, a one-time code.
pub fn ask(s: &Window, l: &'static Look, question: &Question, layer: &mut Vec<El>) {
    let Ask::Secrets {
        title,
        note,
        fields,
        account,
        ..
    } = &question.ask
    else {
        return;
    };
    let no: Act = |s, tx| s.answer(false, tx);
    let yes: Act = |s, tx| s.answer(true, tx);
    let mut body = col().w_full().gap(14.0);
    body = body.children(crate::visits::reason(s, l, question));
    if !note.trim().is_empty() {
        body = body.child(paragraph(l, note.trim()));
    }
    body = body.children(crate::signin::said(l, question));
    let known = account
        .as_ref()
        .and_then(|whose| identities(s, l, &whose.user));
    let or = known.is_some();
    if let Some(known) = known {
        body = body.child(labelled(l, t("Use an identity"), known));
    }
    let nobody = account.as_ref().is_some_and(|a| a.user.is_empty());
    if let Some(user) = &question.user {
        let input = TextInput::new(user)
            .label(t("User name"))
            .on_edit_opt(|s: &mut Window| s.questions.front_mut()?.user.as_mut())
            .on_submit(|s: &mut Window, tx: &mut Tx| tx.focus(s.password_field(), false))
            .build(&l.kit);
        let input = if nobody { input.key(s.first()) } else { input };
        let label = if or { t(OR_TYPE) } else { t("User name") };
        body = body.child(labelled(l, label, input));
    }
    for (at, (field, edit)) in fields.iter().zip(&question.fields).enumerate() {
        let input = TextInput::new(edit)
            .label(field.label.as_str())
            .on_edit_opt(move |s: &mut Window| s.questions.front_mut()?.fields.get_mut(at))
            .on_submit(yes);
        let input = if field.visible { input } else { input.secure() }.build(&l.kit);
        let input = match (at, question.user.is_some() && nobody) {
            (0, false) => input.key(s.first()),
            (0, true) => input.key(PASSWORD),
            _ => input,
        };
        // The user is right above the password.
        let label = match question.user {
            Some(_) => t("Password"),
            None if or && field.visible => t(OR_TYPE),
            None => &field.label,
        };
        body = body.child(labelled(l, label, input));
    }
    if !question.error.is_empty() {
        body = body.child(alert(l, &question.error));
    }
    s.frame(title, 400.0, no)
        .child(body)
        .footer(buttons(vec![
            cancel(l, no),
            primary(l, t("Continue"), false, yes),
        ]))
        .build(&l.kit, layer);
}

pub fn view(s: &Window, l: &'static Look, offer: &Offer, layer: &mut Vec<El>) {
    let host = offer.whose.host.title();
    let user = offer.whose.user.as_str();
    let account = |id| s.safe.opened_safe().and_then(|safe| safe.account(id));
    let name = |id| account(id).map_or(t("the identity"), |a| a.name.as_str());
    let quiet = |label: &str, act: Act| {
        Button::new(label)
            .variant(ButtonVariant::Ghost)
            .on_press(act)
            .build(&l.kit)
    };
    let mut body = col().w_full().gap(14.0);
    let mut footer = Vec::new();
    let (title, yes) = match offer.kind {
        Kind::New => {
            let next = t("for next time.");
            let words = match (offer.whose.host.protocol, user) {
                // A picture can also be the server's own page to sign in, and nothing tells.
                (Protocol::Rdp, _) => {
                    tf!(
                        "If the {user} desktop on {host} appeared, save it {next}",
                        user,
                        host,
                        next
                    )
                }
                (_, "") => tf!("Password for {host} accepted. Save it {next}", host, next),
                _ => tf!(
                    "{user} signed in to {host}. Save it {next}",
                    user,
                    host,
                    next
                ),
            };
            let input = TextInput::new(&offer.name)
                .label(t("Name"))
                .on_edit_opt(|s: &mut Window| s.offered().map(|o| &mut o.name))
                .on_submit(Window::accept_offer)
                .build(&l.kit);
            body = body.child(paragraph(l, &words)).child(labelled(
                l,
                t("Name of the identity"),
                input,
            ));
            let first = match (s.safe.is_open(), s.safe.exists()) {
                (true, _) => None,
                (_, true) => Some(t("The password safe is unlocked next.").into()),
                _ => Some(
                    t("Identities are stored in a local encrypted safe, which is set up next.")
                        .to_string(),
                ),
            };
            body = body.children(first.map(|words: String| paragraph(l, &words)));
            (t("Save this as an identity?").to_owned(), t("Save"))
        }
        Kind::Change(id) => {
            let others = account(id).map_or(0, |a| {
                let here = place(&offer.whose.host);
                a.places.iter().filter(|p| **p != here).count()
            });
            let others = match others {
                0 => String::new(),
                1 => t(" Used by 1 other server.").into(),
                n => tf!(" Used by {n} other servers.", n),
            };
            let saved = name(id);
            let words = match offer.whose.host.protocol {
                Protocol::Rdp => tf!(
                    "If the desktop appeared, the entered password differs from “{saved}”.{others}",
                    saved,
                    others
                ),
                _ => tf!(
                    "{host} accepted a password that differs from “{saved}”.{others}",
                    host,
                    saved,
                    others
                ),
            };
            body = body.child(paragraph(l, &words));
            footer.push(quiet(t("Save as a new one…"), Window::save_as_new));
            (
                tf!("Change the password of “{id}”?", id = name(id)),
                t("Change"),
            )
        }
        Kind::Use(id) => {
            let words = tf!(
                "Matches identity “{id}”. Assign it to {host}?",
                id = name(id),
                host
            );
            body = body.child(paragraph(l, &words));
            (
                tf!("Use “{id}” for {host}?", id = name(id), host),
                t("Use it"),
            )
        }
    };
    if let Some(error) = &offer.error {
        body = body.child(alert(l, error));
    }
    let listed = s.library.host(offer.whose.host.id);
    if footer.is_empty() && listed.is_some_and(|h| !h.safe) {
        footer.push(quiet(t("Never for this server"), Window::never_offer));
    }
    footer.push(rune::el().grow(1.0));
    // It comes up by itself, maybe while someone types. Enter must not save anything then.
    footer.push(quiet(t("Not now"), Window::close_dialog).key(s.first()));
    footer.push(primary(l, yes, false, Window::accept_offer));
    s.frame(&title, 440.0, Window::close_dialog)
        .child(body)
        .footer(buttons(footer))
        .build(&l.kit, layer);
}

/// An offer for a picture.
#[cfg(feature = "demo")]
pub fn example(s: &mut Window, user: &str, password: &str) {
    let Some(host) = s.library.by_title("web-01").cloned() else {
        return;
    };
    let whose = Whose {
        host,
        user: user.into(),
    };
    let known = s.safe.opened_safe().map_or(&[][..], |safe| safe.accounts());
    let refused = known.iter().find(|a| a.user == user).map(|a| a.id);
    let mut offer = Offer {
        name: field(&s.free_name(&whose)),
        whose,
        password: Zeroizing::new(password.into()),
        refused,
        kind: Kind::New,
        error: None,
    };
    offer.kind = s.kind_of(&offer).unwrap_or(Kind::New);
    s.dialog = Some(Dialog::Offer(Box::new(offer)));
}

#[cfg(test)]
pub mod tests {
    use std::cell::RefCell;

    use rune::{App, AppSpec, Env, Runtime, el};
    use tokio::sync::oneshot;
    use tty_core::{HostId, Library, Paths};
    use tty_safe::Safe;

    use super::*;
    use crate::state::Link;
    use tty_core::NAME;

    pub const MASTER: &str = "correct horse battery staple 9";
    const PANE: PaneId = PaneId(1);

    type Work = Box<dyn FnOnce(&mut Window, &mut Tx)>;
    thread_local!(static WORK: RefCell<Option<Work>> = const { RefCell::new(None) });

    /// A window without its view: only what it does.
    pub struct Desk {
        pub run: Runtime<Window>,
        _threads: tokio::runtime::Runtime,
        _dir: tempfile::TempDir,
    }

    impl Desk {
        pub fn new(with_safe: bool) -> Desk {
            let dir = tempfile::tempdir().unwrap();
            let threads = tokio::runtime::Runtime::new().unwrap();
            let size = (400.0, 300.0);
            let app = App::new(AppSpec::without_init(NAME, size, crate::view::view));
            let link = Link {
                app: app.handle(),
                runtime: threads.handle().clone(),
            };
            let paths = Paths::in_dir(dir.path());
            let mut window = Window::new(link, Some(paths.clone()));
            window.library = Library::default();
            for name in ["one", "two"] {
                window.library.put(Host {
                    name: name.into(),
                    address: format!("{name}.example"),
                    user: "userx".into(),
                    ..Host::default()
                });
            }
            if with_safe {
                window
                    .safe
                    .open_for_test(Safe::create(&paths.safe, MASTER).unwrap());
            }
            let view = |_: &Window, _: &mut rune::Cx<Window>| {
                el().key("go")
                    .size(400.0, 300.0)
                    .on_press(|s: &mut Window, tx: &mut Tx| {
                        if let Some(work) = WORK.take() {
                            work(s, tx);
                        }
                    })
            };
            Desk {
                run: Runtime::new(window, view, size, Env::default()),
                _threads: threads,
                _dir: dir,
            }
        }

        pub fn act(&mut self, work: impl FnOnce(&mut Window, &mut Tx) + 'static) {
            WORK.set(Some(Box::new(work)));
            self.run.frame(0.016);
            self.run.pointer_move(200.0, 150.0);
            self.run.pointer_down(200.0, 150.0);
            self.run.pointer_up(200.0, 150.0);
            self.run.frame(0.016);
            assert!(WORK.take().is_none(), "it was not pressed");
        }

        pub fn host(&self, name: &str) -> Host {
            self.run.state.library.by_title(name).unwrap().clone()
        }

        /// A password was typed, and the server took it or not.
        fn typed(&mut self, host: &str, password: &'static str, worked: bool) {
            let whose = Whose {
                host: self.host(host),
                user: "userx".into(),
            };
            self.act(move |s, tx| {
                s.note_typed(PANE, whose, Zeroizing::new(password.into()));
                s.settle_typed(PANE, worked, tx);
            });
        }

        fn kind(&self) -> Option<Kind> {
            match &self.run.state.dialog {
                Some(Dialog::Offer(offer)) => Some(offer.kind),
                _ => None,
            }
        }

        fn safe(&self) -> &Safe {
            self.run.state.safe.opened_safe().unwrap()
        }

        fn password_at(&self, host: &str) -> Option<String> {
            let id = self.safe().account_at(&place(&self.host(host)))?.id;
            Some(self.safe().password(id).unwrap().to_string())
        }
    }

    #[test]
    fn only_what_worked_is_offered_and_only_a_press_saves_it() {
        let mut desk = Desk::new(true);
        desk.typed("one", "wrong", false);
        assert_eq!(desk.kind(), None);
        desk.typed("one", "right", true);
        assert_eq!(desk.kind(), Some(Kind::New));
        assert!(desk.safe().accounts().is_empty());
        desk.act(Window::close_dialog);
        assert!(desk.safe().accounts().is_empty() && !desk.host("one").safe);

        desk.typed("one", "right", true);
        desk.act(Window::accept_offer);
        assert!(desk.kind().is_none() && desk.host("one").safe);
        assert_eq!(desk.password_at("one").as_deref(), Some("right"));
        assert_eq!(desk.password_at("two"), None);
        // The next time it worked, there is nothing to say.
        desk.typed("one", "right", true);
        assert_eq!(desk.kind(), None);
    }

    #[test]
    fn one_user_can_have_several_passwords() {
        let mut desk = Desk::new(true);
        desk.typed("one", "first", true);
        desk.act(Window::accept_offer);
        desk.typed("two", "second", true);
        assert_eq!(desk.kind(), Some(Kind::New));
        // A name that is taken is not taken twice.
        desk.act(|s, _| s.offered().unwrap().name = field("userx"));
        desk.act(Window::accept_offer);
        assert_eq!(desk.kind(), Some(Kind::New));
        assert_eq!(desk.safe().accounts().len(), 1);
        desk.act(|s, _| s.offered().unwrap().name = field("userx (two)"));
        desk.act(Window::accept_offer);
        assert_eq!(desk.password_at("one").as_deref(), Some("first"));
        assert_eq!(desk.password_at("two").as_deref(), Some("second"));

        // The other one's password turns out to be right here: that identity, and not a third one.
        desk.typed("two", "first", true);
        assert!(matches!(desk.kind(), Some(Kind::Use(_))));
        desk.act(Window::accept_offer);
        assert_eq!(desk.password_at("two").as_deref(), Some("first"));
        assert_eq!(desk.safe().accounts().len(), 2);
    }

    #[test]
    fn a_new_password_can_go_into_the_identity_or_beside_it() {
        let mut desk = Desk::new(true);
        desk.typed("one", "old", true);
        desk.act(Window::accept_offer);
        desk.typed("one", "new", true);
        assert!(matches!(desk.kind(), Some(Kind::Change(_))));
        desk.act(Window::accept_offer);
        assert_eq!(desk.password_at("one").as_deref(), Some("new"));
        assert_eq!(desk.safe().accounts().len(), 1);

        desk.typed("one", "newer", true);
        desk.act(Window::save_as_new);
        desk.act(Window::accept_offer);
        assert_eq!(desk.password_at("one").as_deref(), Some("newer"));
        assert_eq!(desk.safe().accounts().len(), 2);
    }

    #[test]
    fn desktops_are_offered_too() {
        let mut desk = Desk::new(true);
        for (name, protocol, user) in [
            ("desktop", Protocol::Rdp, "userx"),
            ("screen", Protocol::Vnc, ""),
        ] {
            let host = Host {
                name: name.into(),
                address: format!("{name}.example"),
                protocol,
                user: "gate".into(),
                ..Host::default()
            };
            desk.act(move |s, tx| {
                let id = s.library.put(host.clone());
                let whose = Whose {
                    host: Host { id, ..host },
                    user: user.into(),
                };
                s.note_typed(PANE, whose, Zeroizing::new("right".into()));
                s.settle_typed(PANE, true, tx);
            });
            assert_eq!(desk.kind(), Some(Kind::New), "{name}");
            desk.act(Window::accept_offer);
            assert_eq!(desk.password_at(name).as_deref(), Some("right"));
            assert!(desk.host(name).safe);
        }
        // The user of a VNC host is for SSH.
        assert_eq!(desk.host("desktop").user, "userx");
        assert_eq!(desk.host("screen").user, "gate");
    }

    #[test]
    fn a_server_can_be_left_out() {
        let mut desk = Desk::new(true);
        desk.typed("one", "right", true);
        desk.act(Window::never_offer);
        desk.typed("one", "right", true);
        assert_eq!(desk.kind(), None);
        desk.typed("two", "right", true);
        assert_eq!(desk.kind(), Some(Kind::New));
    }

    #[test]
    fn without_a_safe_the_first_one_comes_with_the_offer() {
        let mut desk = Desk::new(false);
        desk.typed("one", "right", true);
        assert_eq!(desk.kind(), Some(Kind::New));
        desk.act(Window::accept_offer);
        let keeps = |s: &Window| matches!(&s.dialog, Some(Dialog::Safe(form)) if form.keeps());
        assert!(keeps(&desk.run.state));
        // What the lock of the computer does: the typed password goes, though no safe is open.
        desk.act(Window::lock_safe);
        assert!(desk.run.state.dialog.is_none());
    }

    #[test]
    fn a_locked_safe_drops_what_waits() {
        let mut desk = Desk::new(true);
        desk.typed("one", "a", true);
        desk.typed("two", "b", true);
        assert_eq!(desk.run.state.later.len(), 1);
        desk.act(Window::lock_safe);
        let s = &desk.run.state;
        assert!(s.dialog.is_none() && s.later.is_empty() && s.safe.typed.is_empty());
    }

    #[test]
    fn what_waits_goes_with_the_lock_also_without_a_safe() {
        let mut desk = Desk::new(false);
        let whose = Whose {
            host: desk.host("one"),
            user: "userx".into(),
        };
        desk.act(move |s, tx| {
            s.note_typed(PANE, whose, Zeroizing::new("typed".into()));
            assert_eq!(s.safe.typed.len(), 1);
            s.lock_safe(tx);
            assert!(s.safe.typed.is_empty());
        });
    }

    #[test]
    fn a_chosen_identity_stays_only_if_its_password_was_sent() {
        for sent in [false, true] {
            let mut desk = Desk::new(true);
            let whose = Whose {
                host: desk.host("one"),
                user: "userx".into(),
            };
            desk.act(move |s, tx| {
                let id = s.change_safe(|safe| safe.add("userx", "userx", "right"));
                s.give(PANE, whose, Zeroizing::new("right".into()), id);
                s.safe.typed[0].sent.store(sent, Ordering::Relaxed);
                s.settle_typed(PANE, true, tx);
            });
            assert_eq!(desk.host("one").safe, sent);
            assert_eq!(desk.password_at("one").is_some(), sent);
        }
    }

    #[test]
    fn a_host_that_moved_meanwhile_gets_nothing() {
        let mut desk = Desk::new(true);
        desk.typed("one", "right", true);
        let id = desk.host("one").id;
        desk.act(move |s, _| {
            let host = s.library.host_mut(id).unwrap();
            (host.address, host.user) = ("other.example".into(), "someone".into());
        });
        desk.act(Window::accept_offer);
        let one = desk.host("one");
        assert!(desk.kind().is_none() && !one.safe && one.user == "someone");
        assert!(desk.safe().accounts().is_empty());
    }

    /// What was given for one server is never handed to another one, to another pane, or twice.
    #[test]
    fn a_password_goes_once_to_the_place_it_was_given_for() {
        let mut desk = Desk::new(true);
        let (one, two) = (desk.host("one"), desk.host("two"));
        desk.act(move |s, _| {
            let whose = Whose {
                host: one.clone(),
                user: "other".into(),
            };
            s.note_typed(PANE, whose, Zeroizing::new("typed".into()));
            let ask = |s: &mut Window, pane: PaneId, host: &Host| {
                let (answer, mut saved) = oneshot::channel();
                let host = Box::new(host.clone());
                let left = s.answer_ready(pane, Ask::Account { host, answer });
                let given = saved.try_recv().ok().flatten();
                assert_ne!(left.is_some(), given.is_some());
                given
            };
            assert!(ask(s, PANE, &one).is_none(), "it was sent already");
            s.safe.typed[0].ready = true;
            assert!(ask(s, PANE, &two).is_none());
            assert!(ask(s, PaneId(2), &one).is_none());
            let moved = Host {
                address: "evil.example".into(),
                ..one.clone()
            };
            assert!(ask(s, PANE, &moved).is_none());
            let given = ask(s, PANE, &one).unwrap();
            assert_eq!(
                (given.user.as_str(), given.password.as_str()),
                ("other", "typed")
            );
            assert!(given.typed);
            assert!(!given.sent.load(Ordering::Relaxed));
            assert!(ask(s, PANE, &one).is_none());
        });
        assert_eq!(desk.host("one").id, HostId(1));
        // It worked with a key, so nobody knows whether the password is right.
        desk.act(|s, tx| s.settle_typed(PANE, true, tx));
        assert_eq!(desk.kind(), None);
    }
}
