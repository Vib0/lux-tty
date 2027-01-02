//! The password safe: unlocking it, the accounts in it, and handing one to a connection.

mod login;

use std::path::PathBuf;
use std::time::{Duration, Instant};
use tty_lang::{t, tf};

use rune::{
    El, FileDialogOptions, Key, Mods, SecretCopy, SecretState, TextEdit, Tx, col, el, row, text,
};
use rune_kit::{Button, ButtonVariant, TextInput};
use tokio::task::AbortHandle;
use tty_core::{Host, HostId};
use tty_safe::{AccountId, Error, Memory, Place, Safe};
use tty_ssh::{Ask, Saved, Zeroizing};

use crate::dialogs::{Act, Dialog, buttons, cancel, labelled, paragraph, primary};
use crate::icons;
use crate::identity::{Waiting, Want};
use crate::layout::PaneId;
use crate::look::{BODY, Look};
use crate::offer::{Given, Offer, TAKEN, person, pressable};
use crate::signin::Question;
use crate::state::{Window, field};

/// How long a copied password stays in the clipboard.
const COPIED: Duration = Duration::from_secs(20);
/// How often to see whether it is time to lock.
const WATCH: Duration = Duration::from_secs(3);

/// The safe as the window knows it.
#[derive(Default)]
pub struct Keeper {
    memory: Option<Memory>,
    /// Open is enough to connect. To see passwords, see [`SafeForm::proven`].
    open: Option<Safe>,
    /// A key is being made, which takes a moment.
    busy: bool,
    used: Option<Instant>,
    watch: Option<AbortHandle>,
    /// What sudo was given, until the password changes. Never the password itself.
    sent: Vec<Sent>,
    /// What panes sign in with, to be saved once it turns out to be right.
    pub typed: Vec<Given>,
}

/// A saved password that went to a server's sudo.
struct Sent {
    login: Login,
    refused: bool,
}

/// Whose password that is, and where.
#[derive(Clone, PartialEq)]
pub struct Login {
    address: String,
    port: u16,
    user: String,
    account: AccountId,
}

impl Keeper {
    pub fn at(memory: Option<Memory>) -> Keeper {
        Keeper {
            memory,
            ..Keeper::default()
        }
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    #[cfg(any(test, feature = "demo"))]
    pub fn open_for_test(&mut self, safe: Safe) {
        self.open = Some(safe);
    }

    pub fn opened_safe(&self) -> Option<&Safe> {
        self.open.as_ref()
    }

    /// Whether there can be one at all.
    pub fn has_place(&self) -> bool {
        self.memory.is_some()
    }

    fn path(&self) -> Option<PathBuf> {
        self.memory.as_ref().map(|m| m.safe().to_owned())
    }

    /// False when the key is still there.
    fn forget(&self) -> bool {
        self.memory.as_ref().is_none_or(Memory::forget)
    }

    /// Takes in what another window saved. If that was a new master password, the safe opens again
    /// with the key kept since, or is locked here.
    fn refresh(&mut self) {
        if let Some(safe) = &mut self.open
            && matches!(safe.refresh(), Err(Error::Sealed))
        {
            self.open = self.memory.as_ref().and_then(Memory::open);
        }
        self.forget_changed();
    }

    /// Another password may be tried again.
    fn forget_changed(&mut self) {
        let changed = self.open.as_mut().map(Safe::take_changed);
        let changed = changed.unwrap_or_default();
        self.sent.retain(|s| !changed.contains(&s.login.account));
    }

    /// `None` if sudo never got it, `Some(false)` while the answer is still to come.
    pub fn is_refused(&self, login: &Login) -> Option<bool> {
        let sent = self.sent.iter().find(|s| s.login == *login);
        sent.map(|s| s.refused)
    }

    pub fn sends(&mut self, login: &Login) {
        self.sent.push(Sent {
            login: login.clone(),
            refused: false,
        });
    }

    /// Sudo has answered, or was not asked.
    pub fn answered(&mut self, login: &Login, refused: bool) {
        self.sent.retain_mut(|s| {
            s.refused |= refused && s.login == *login;
            s.refused || s.login != *login
        });
    }

    pub fn exists(&self) -> bool {
        self.path().is_some_and(|path| Safe::exists(&path))
    }

    pub fn touch(&mut self) {
        self.used = Some(Instant::now());
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Page {
    Create,
    Unlock,
    List,
    /// An account, or a new one.
    Edit(Option<AccountId>),
    Delete(AccountId),
    Master,
}

/// Two fields for a new password that protects a file, or one that Lux generates.
pub struct Twice {
    first: TextEdit,
    again: TextEdit,
    /// What was generated. It counts as long as it is in the first field, and is never shown.
    generated: Zeroizing<String>,
    kept: Kept,
    /// Named in the file it is saved to, so one does not take the place of another.
    purpose: &'static str,
    error: Option<Wrong>,
}

/// Where a generated password is, so it is not lost with its dialog.
#[derive(Default)]
enum Kept {
    #[default]
    Nowhere,
    Copied(SecretCopy),
    /// Saved, or the user was told that the copy is gone and went on.
    Safely,
}

/// What is wrong with the two fields, and what was in them.
struct Wrong {
    why: String,
    typed: [Zeroizing<String>; 2],
}

impl Twice {
    pub fn new(purpose: &'static str) -> Twice {
        Twice {
            first: field("").secure(),
            again: field("").secure(),
            generated: Zeroizing::default(),
            kept: Kept::Nowhere,
            purpose,
            error: None,
        }
    }

    fn is_generated(&self) -> bool {
        !self.generated.is_empty() && *self.generated == self.first.text
    }

    /// The password, if it is good and was typed twice the same, or generated and kept somewhere.
    /// Otherwise the fields say why not.
    pub fn read(&mut self) -> Option<Zeroizing<String>> {
        let error = match tty_safe::weakness(&self.first.text) {
            _ if self.is_generated() && self.missing().is_some() => {
                self.missing().unwrap_or_default()
            }
            Some("") => t("Enter a password or generate one"),
            Some(weakness) => weakness,
            None if self.is_generated() => return self.good(),
            None if self.again.text.is_empty() => t("Repeat the password"),
            None if self.first.text != self.again.text => t("Passwords do not match"),
            None => return self.good(),
        };
        self.complain(error);
        // Whether it was pasted in time only the user knows.
        if let Kept::Copied(copy) = &self.kept
            && copy.state() == SecretState::Cleared
        {
            self.kept = Kept::Safely;
        }
        None
    }

    /// Why the generated password may be lost with this dialog.
    fn missing(&self) -> Option<&'static str> {
        match &self.kept {
            Kept::Nowhere => Some(t("Copy or save the password first")),
            Kept::Copied(copy) => said_of_copy(&copy.state()),
            Kept::Safely => None,
        }
    }

    fn good(&mut self) -> Option<Zeroizing<String>> {
        self.error = None;
        Some(Zeroizing::new(self.first.text.clone()))
    }

    fn typed(&self) -> [&str; 2] {
        [&self.first.text, &self.again.text]
    }

    fn complain(&mut self, why: impl Into<String>) {
        self.error = Some(Wrong {
            why: why.into(),
            typed: self.typed().map(|text| Zeroizing::new(text.to_owned())),
        });
    }

    /// What is wrong, until something else is typed.
    fn error(&self) -> Option<&str> {
        let error = self.error.as_ref()?;
        let same = error.typed.iter().zip(self.typed()).all(|(a, b)| **a == b);
        same.then_some(error.why.as_str())
    }

    fn generate(&mut self) {
        match tty_safe::suggest() {
            Ok(password) => {
                *self = Twice::new(self.purpose);
                self.first = field(&password).secure();
                self.generated = password;
            }
            Err(e) => self.complain(e.to_string()),
        }
    }

    /// The generated password is copied or in a file.
    fn keep(&mut self, kept: Kept) {
        // A copy is less than a file.
        if !matches!((&self.kept, &kept), (Kept::Safely, Kept::Copied(_))) {
            self.kept = kept;
        }
        self.error = None;
    }

    /// Whether this one was generated and is still about to be used.
    fn has(&self, password: &str) -> bool {
        self.is_generated() && *self.generated == password
    }

    /// `of` finds these fields in the window again. The first one gets the key `first`. While
    /// the password is being used (`busy`), there can't be another one.
    pub fn view(
        &self,
        l: &'static Look,
        label: &str,
        first: String,
        busy: bool,
        of: fn(&mut Window) -> Option<&mut Twice>,
        submit: Act,
    ) -> El {
        let input = |edit: &TextEdit, label: &str, part: fn(&mut Twice) -> &mut TextEdit| {
            TextInput::new(edit)
                .label(label)
                .on_edit_opt(move |s: &mut Window| of(s).map(part))
                .on_submit(submit)
                .secure()
                .build(&l.kit)
        };
        let button = |label: &str, variant| Button::new(label).variant(variant).disabled(busy);
        let generated = self.is_generated();
        let field = input(&self.first, label, |t| &mut t.first);
        // Not to "Generate" between them: a space there would replace what was just typed.
        let field = field.on_key_preview(move |_: &mut Window, event, tx| {
            let on = !generated && event.key == Key::Tab && event.mods == Mods::default();
            if on {
                tx.focus(AGAIN, true);
            }
            on
        });
        let generate = button(t("Generate"), ButtonVariant::Neutral)
            .on_press(move |s: &mut Window, tx: &mut Tx| {
                if let Some(twice) = of(s) {
                    twice.generate();
                    tx.focus_when_shown(COPY, false);
                }
            })
            .build(&l.kit);
        let line = row()
            .gap(8.0)
            .items_center()
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .child(field.key(first.clone()).w_full()),
            )
            .child(generate);
        let mut fields = col().w_full().gap(14.0).child(labelled(l, label, line));
        if generated {
            let copy = button(t("Copy"), ButtonVariant::Neutral)
                .on_press(move |s: &mut Window, tx: &mut Tx| s.copy_generated(of, tx))
                .build(&l.kit)
                .key(COPY);
            let save = button(t("Save as file…"), ButtonVariant::Neutral)
                .on_press(move |s: &mut Window, tx: &mut Tx| s.save_generated(of, tx))
                .build(&l.kit);
            let clear = button(t("Clear"), ButtonVariant::Ghost)
                .on_press(move |s: &mut Window, tx: &mut Tx| {
                    if let Some(twice) = of(s) {
                        *twice = Twice::new(twice.purpose);
                        tx.focus(first.clone(), false);
                    }
                })
                .build(&l.kit);
            let keep = row().gap(8.0).items_center().child(copy).child(save);
            fields = fields
                .child(keep.child(el().grow(1.0)).child(clear))
                .child(paragraph(
                    l,
                    t("Store it in a password manager or another safe place. It can't be shown later."),
                ));
        } else {
            let again = input(&self.again, t("Once more"), |t| &mut t.again).key(AGAIN);
            fields = fields.child(labelled(l, t("Once more"), again));
        }
        fields.children(self.error().map(|error| alert(l, error)))
    }
}

/// What to say about a copy that may not be there. Nothing if it is, or the user copied something
/// else since.
fn said_of_copy(state: &SecretState) -> Option<&'static str> {
    match state {
        SecretState::Pending => Some(t("Still copying. Try again")),
        SecretState::Failed(_) => Some(t(
            "The password could not be copied. Copy it again or save it",
        )),
        SecretState::Cleared => Some(t(
            "The copy was cleared from the clipboard. Continue only if the password is stored",
        )),
        _ => None,
    }
}

/// The key of the field for a new password that is not the first one of its dialog.
pub const NEW: &str = "safe-new";
/// The key of the button that copies a generated password.
const COPY: &str = "safe-copy";
/// The key of the field where a new password is typed once more.
const AGAIN: &str = "safe-again";

pub struct SafeForm {
    page: Page,
    /// The hosts an account is being chosen for.
    hosts: Vec<Host>,
    name: TextEdit,
    user: TextEdit,
    domain: TextEdit,
    /// The password of the page.
    password: TextEdit,
    /// A new master password.
    new: Twice,
    old: TextEdit,
    error: Option<String>,
    then: Then,
    /// The master password was typed in this dialog, so it may show, copy and change what is in the
    /// safe. It ends with the dialog.
    proven: bool,
}

/// What comes once the safe is open.
#[derive(Default)]
pub enum Then {
    #[default]
    List,
    /// The question of a connection, which waits below.
    Question,
    Keep(Box<Offer>),
}

impl SafeForm {
    /// What is in the two fields of a new password.
    #[cfg(all(test, feature = "demo"))]
    pub fn typed_new(&self) -> [&str; 2] {
        self.new.typed()
    }

    pub fn keeps(&self) -> bool {
        matches!(self.then, Then::Keep(_))
    }

    fn set_login(&mut self, login: &str) {
        let (domain, user) = login::split(login);
        self.domain = field(domain);
        self.user = field(user);
    }

    fn new(page: Page, hosts: Vec<Host>) -> SafeForm {
        SafeForm {
            page,
            hosts,
            name: field(""),
            user: field(""),
            domain: field(""),
            password: field("").secure(),
            new: Twice::new("master"),
            old: field("").secure(),
            error: None,
            then: Then::List,
            proven: false,
        }
    }
}

/// Setting up the first safe, for a picture.
#[cfg(feature = "demo")]
pub fn first_one() -> Dialog {
    Dialog::Safe(Box::new(SafeForm::new(Page::Create, Vec::new())))
}

/// The same with a generated password, which was not kept yet.
#[cfg(feature = "demo")]
pub fn generated_one() -> Dialog {
    let mut form = SafeForm::new(Page::Create, Vec::new());
    form.new.generate();
    Dialog::Safe(Box::new(form))
}

pub fn place(host: &Host) -> Place {
    Place {
        host: host.id.0,
        address: host.address.clone(),
        port: host.port(),
    }
}

/// Takes what was typed. The field wipes what it held.
fn take(edit: &mut TextEdit) -> Zeroizing<String> {
    Zeroizing::new(std::mem::take(&mut edit.text))
}

impl Window {
    fn form(&mut self) -> Option<&mut SafeForm> {
        match &mut self.dialog {
            Some(Dialog::Safe(form)) => Some(form),
            _ => None,
        }
    }

    /// Shows the safe, or what it takes to get into it. With hosts, to choose their account.
    pub fn show_safe(&mut self, hosts: Vec<Host>, tx: &mut Tx) {
        self.enter_safe(Page::List, hosts, tx);
    }

    /// Asks for the master password, or for a new one, and goes on with `then`.
    pub fn open_safe_to(&mut self, then: Then, tx: &mut Tx) {
        self.enter_safe(Page::List, Vec::new(), tx);
        if let Some(form) = self.form() {
            form.then = then;
        }
    }

    /// Shows what a host's dialog needs of the safe.
    pub fn safe_for_form(&mut self, want: Want, user: &str, tx: &mut Tx) {
        let page = match want {
            Want::New => Page::Edit(None),
            Want::Choose => Page::List,
        };
        self.enter_safe(page, Vec::new(), tx);
        if let Some(form) = self.form() {
            form.set_login(user);
        }
    }

    fn enter_safe(&mut self, open: Page, hosts: Vec<Host>, tx: &mut Tx) {
        if !self.safe.has_place() {
            self.say(t("No folder for the password safe"));
            self.take_dialog_back(None, tx);
            return;
        }
        self.safe.refresh();
        let page = match (self.safe.is_open(), self.safe.exists()) {
            (true, _) => open,
            (false, true) => Page::Unlock,
            (false, false) => Page::Create,
        };
        self.turn_to(page, hosts, tx);
    }

    fn turn_to(&mut self, page: Page, hosts: Vec<Host>, tx: &mut Tx) {
        let proven = self.form().is_some_and(|f| f.proven);
        // Choosing an identity shows names only. All else is for who knows the master password.
        let chooses = !hosts.is_empty() || matches!(self.waiting, Some(Waiting::Host(..)));
        let page = match page {
            Page::List if chooses => page,
            Page::List | Page::Edit(Some(_)) | Page::Delete(_) | Page::Master if !proven => {
                Page::Unlock
            }
            _ => page,
        };
        let mut form = SafeForm::new(page, hosts);
        form.proven = proven;
        if let Page::Edit(None) = page
            && let Some(host) = form.hosts.first()
        {
            let user = host.user.clone();
            form.set_login(&user);
        }
        if let (Page::Edit(Some(id)), Some(safe)) = (page, &self.safe.open)
            && let Some(account) = safe.account(id)
        {
            form.name = field(&account.name);
            form.set_login(&account.user);
        }
        self.safe.touch();
        self.show(Dialog::Safe(Box::new(form)), tx);
    }

    fn take_hosts(&mut self) -> Vec<Host> {
        self.form()
            .map_or(Vec::new(), |f| std::mem::take(&mut f.hosts))
    }

    /// Back to the list, for the same hosts, or to the dialog that needed the safe.
    fn show_list(&mut self, tx: &mut Tx) {
        if self.waiting.is_some() {
            return self.close_dialog(tx);
        }
        let hosts = self.take_hosts();
        self.turn_to(Page::List, hosts, tx);
    }

    fn complain(&mut self, error: impl Into<String>) {
        let error = error.into();
        match self.form() {
            Some(form) => form.error = Some(error),
            None => self.say(error),
        }
    }

    // Opening and locking

    /// Makes the key away from the window, which would stand still for a second otherwise.
    fn work_on_key(
        &mut self,
        work: impl FnOnce() -> Result<Safe, Error> + Send + 'static,
        then: impl FnOnce(&mut Window, Result<Safe, Error>, &mut Tx) + Send + 'static,
    ) {
        if std::mem::replace(&mut self.safe.busy, true) {
            return;
        }
        let work = async { tokio::task::spawn_blocking(work).await };
        self.link.run(work, move |s, result, tx| {
            s.safe.busy = false;
            let died = |_| Err(Error::System(t("The safe could not be opened").into()));
            then(s, result.unwrap_or_else(died), tx);
        });
    }

    fn create_safe(&mut self, tx: &mut Tx) {
        let Some(path) = self.safe.path() else {
            return;
        };
        let Some(master) = self.form().and_then(|f| f.new.read()) else {
            return;
        };
        tx.instant();
        self.work_on_key(
            move || Safe::create(&path, &master),
            |s, result, tx| match result {
                Ok(safe) => s.opened(safe, tx),
                Err(e) => s.complain(e.to_string()),
            },
        );
    }

    /// Puts the safe aside, for someone who can't open it any more, and starts another.
    pub fn replace_safe(&mut self, tx: &mut Tx) {
        let Some(path) = self.safe.path().filter(|_| !self.safe.busy) else {
            return;
        };
        let aside = |number| match number {
            1 => path.with_added_extension("old"),
            _ => path.with_added_extension(format!("old{number}")),
        };
        let free = (1..).map(aside).find(|p| !p.exists());
        let free = free.expect("numbers don't run out");
        match std::fs::rename(&path, &free) {
            Ok(()) => {
                self.safe.open = None;
                self.safe.forget();
                self.turn_to(Page::Create, Vec::new(), tx);
            }
            Err(e) => self.say(tf!("Could not move the old safe. {e}", e)),
        }
    }

    fn unlock_safe(&mut self, tx: &mut Tx) {
        if self.safe.busy {
            return;
        }
        if let Some(form) = self.form() {
            if form.password.text.is_empty() {
                form.error = Some(t("Type your master password").into());
                return;
            }
            let master = take(&mut form.password);
            form.password = field("").secure();
            form.error = None;
            self.unlock_with(master, tx);
        }
    }

    pub fn unlock_with(&mut self, master: Zeroizing<String>, tx: &mut Tx) {
        let Some(path) = self.safe.path() else {
            return;
        };
        tx.instant();
        self.work_on_key(
            move || Safe::open(&path, &master),
            |s, result, tx| match result {
                Ok(safe) => s.opened(safe, tx),
                Err(e) => {
                    let question = s.questions.front_mut().filter(|q| q.is_account());
                    match question.filter(|_| s.dialog.is_none()) {
                        Some(question) => question.error = e.to_string(),
                        None => s.complain(e.to_string()),
                    }
                    // The keyboard goes back to the field, to try again.
                    s.focus_dialog(tx);
                }
            },
        );
    }

    /// Opens the safe with the key that is kept on this computer, for connecting.
    pub fn open_remembered(&mut self) {
        if self.settings.ask_master {
            self.forget_safe_key();
        } else if self.safe.open.is_none() {
            self.safe.open = self.safe.memory.as_ref().and_then(Memory::open);
        }
    }

    /// Keeps the key of the open safe, unless the master password is wanted at every start.
    fn remember_key(&mut self) {
        if let (Some(memory), Some(safe)) = (&self.safe.memory, &self.safe.open)
            && !self.settings.ask_master
        {
            memory.keep(safe);
        }
    }

    /// After the setting changed. What is kept goes at once. Keeping it again takes the master
    /// password.
    pub fn settle_memory(&mut self) {
        if !self.settings.ask_master {
            return;
        }
        self.forget_safe_key();
        if self.safe.is_open() {
            self.safe.touch();
            self.watch_safe();
        }
    }

    /// The master password was typed, or a new one was set.
    fn opened(&mut self, safe: Safe, tx: &mut Tx) {
        let was_open = self.safe.open.replace(safe).is_some();
        self.remember_key();
        if let Some(form) = self.form() {
            form.proven = true;
        }
        if let Some(Waiting::Setup(form)) = &mut self.waiting {
            form.proven = true;
        }
        self.safe.touch();
        self.watch_safe();
        // Connections that waited for it.
        for question in self.visits.take_accounts() {
            self.hand_over(question.ask);
        }
        for question in std::mem::take(&mut self.questions) {
            if question.is_account() {
                self.hand_over(question.ask);
            } else {
                self.questions.push_back(question);
            }
        }
        self.note_capture_change();
        if !was_open {
            self.check_hosts();
        }
        match self.form().map(|f| std::mem::take(&mut f.then)) {
            Some(Then::Keep(offer)) => return self.keep_offer(*offer, tx),
            Some(Then::Question) => return self.close_dialog(tx),
            _ => {}
        }
        let user = match &self.waiting {
            Some(Waiting::Host(form, Want::New)) => Some(form.user.text.clone()),
            _ => None,
        };
        if let (Some(_), Some(user)) = (self.form(), user) {
            self.safe_for_form(Want::New, &user, tx);
        } else if self.form().is_some() {
            self.show_list(tx);
        } else if self.dialog.is_none() {
            match self.questions.is_empty() {
                true => self.refocus(tx),
                false => self.focus_dialog(tx),
            }
        }
    }

    /// Locks it until the master password is typed again, also for connecting.
    pub fn lock_safe(&mut self, tx: &mut Tx) {
        let forgotten = self.forget_safe_key();
        self.drop_offers(tx);
        self.safe.typed.clear();
        if let Some(watch) = self.safe.watch.take() {
            watch.abort();
        }
        if self.safe.open.take().is_none() {
            return;
        }
        tx.clear_secret_clipboard();
        if self.form().is_some() {
            self.close_dialog(tx);
        }
        if let Some(Dialog::Setup(_)) = self.dialog {
            self.look_at_setup();
        }
        if forgotten {
            self.say(t("The password safe is locked"));
        }
    }

    /// Says so when the key is still there, as the safe then opens by itself at the next start.
    fn forget_safe_key(&mut self) -> bool {
        let gone = self.safe.forget();
        if !gone {
            self.say(t("The stored key could not be removed. The password safe may open without a question"));
        }
        gone
    }

    /// The user is away. The safe stays open for connecting, but nothing more.
    fn rest_safe(&mut self, tx: &mut Tx) {
        self.drop_offers(tx);
        self.safe.typed.clear();
        if let Some(watch) = self.safe.watch.take() {
            watch.abort();
        }
        tx.clear_secret_clipboard();
        if self.form().is_some_and(|form| form.proven) {
            self.close_dialog(tx);
        }
        // After that, as it may have brought this one back.
        if let Some(Dialog::Setup(form)) = &mut self.dialog {
            form.proven = false;
        }
    }

    /// Locks it once it was not used for a while, or the computer is locked. If it doesn't ask for
    /// the master password at every start, only what shows passwords ends.
    pub fn watch_safe(&mut self) {
        let app = self.link.app.clone();
        let watch = self.link.runtime.spawn(async move {
            loop {
                tokio::time::sleep(WATCH).await;
                let away = tty_safe::session_locked();
                app.update_if(move |s, tx| {
                    let most = Duration::from_secs(60 * u64::from(s.settings.lock_after.max(1)));
                    let idle = s.safe.used.is_none_or(|used| used.elapsed() >= most);
                    match s.settings.ask_master {
                        _ if !(away || idle) => {}
                        true => s.lock_safe(tx),
                        false => s.rest_safe(tx),
                    }
                    away || idle
                });
            }
        });
        if let Some(old) = self.safe.watch.replace(watch.abort_handle()) {
            old.abort();
        }
    }

    fn set_master(&mut self, tx: &mut Tx) {
        let Some(new) = self.form().and_then(|f| f.new.read()) else {
            return;
        };
        let Some(old) = self.form().map(|f| take(&mut f.old)) else {
            return;
        };
        if self.safe.busy {
            return;
        }
        let Some(mut safe) = self.safe.open.take() else {
            return;
        };
        if let Some(form) = self.form() {
            form.old = field("").secure();
        }
        tx.instant();
        // The safe comes back whatever happens, so it is not lost by a wrong password.
        let result = std::sync::Arc::new(std::sync::Mutex::new(None));
        let failure = result.clone();
        self.work_on_key(
            move || {
                if let Err(e) = safe.set_master(&old, &new) {
                    *result.lock().unwrap_or_else(|e| e.into_inner()) = Some(e);
                }
                Ok(safe)
            },
            move |s, safe, tx| {
                let safe = match safe {
                    Ok(safe) => safe,
                    Err(e) => return s.complain(e.to_string()),
                };
                s.safe.open = Some(safe);
                // The watch ends if it was time to lock while the safe was away.
                s.safe.touch();
                s.watch_safe();
                match failure.lock().unwrap_or_else(|e| e.into_inner()).take() {
                    Some(Error::Sealed) => s.complain(t("Wrong current master password")),
                    Some(e) => s.complain(e.to_string()),
                    None => {
                        s.remember_key();
                        s.show_list(tx);
                        s.say(t("Master password changed"));
                    }
                }
            },
        );
    }

    // Accounts

    /// Adds the accounts of a file. See [`Safe::unpack`].
    pub fn unpack(
        &mut self,
        parcel: &tty_safe::Parcel,
        replace: bool,
        at: impl Fn(&Place) -> Option<Place>,
    ) -> Result<Vec<Place>, Error> {
        self.safe.touch();
        let done = match &mut self.safe.open {
            Some(safe) => safe.unpack(parcel, replace, at),
            None => Err(Error::System(t("The password safe is locked").into())),
        };
        self.safe.forget_changed();
        done
    }

    /// Runs a change to the open safe, and says so when it fails.
    pub fn change_safe<T>(&mut self, f: impl FnOnce(&mut Safe) -> Result<T, Error>) -> Option<T> {
        self.safe.touch();
        let result = f(self.safe.open.as_mut()?);
        self.safe.forget_changed();
        result.map_err(|e| self.complain(e.to_string())).ok()
    }

    fn save_account(&mut self, tx: &mut Tx) {
        let Some(form) = self.form() else { return };
        let Page::Edit(id) = form.page else { return };
        let Some(user) = login::join(&form.domain.text, &form.user.text) else {
            form.error =
                Some(t("Enter a domain and a plain user name, or leave Domain blank").into());
            return;
        };
        let name = match form.name.text.trim() {
            "" => user.clone(),
            name => name.to_owned(),
        };
        if name.is_empty() {
            form.error = Some(t("Name or user name required").into());
            return;
        }
        if self.is_taken(&name, id) {
            return self.complain(t(TAKEN));
        }
        let Some(form) = self.form() else { return };
        if id.is_none() && form.password.text.is_empty() {
            form.error = Some(t("Password required").into());
            return;
        }
        let password = Zeroizing::new(form.password.text.clone());
        let hosts = form.hosts.clone();
        let done = match id {
            Some(id) => {
                let password = (!password.is_empty()).then_some(password.as_str());
                self.change_safe(|safe| safe.edit(id, &name, &user, password).map(|()| id))
            }
            None => self.change_safe(|safe| safe.add(&name, &user, &password)),
        };
        let Some(done) = done else { return };
        if !password.is_empty() {
            self.trust_password(done);
        }
        if id.is_none() && self.take_dialog_back(Some(done), tx) {
            return;
        }
        match hosts.is_empty() {
            true => self.show_list(tx),
            false => self.assign(&hosts, Some(done), tx),
        }
    }

    fn delete_account(&mut self, tx: &mut Tx) {
        if let Some(Page::Delete(id)) = self.form().map(|f| f.page)
            && self.change_safe(|safe| safe.remove(id)).is_some()
        {
            self.show_list(tx);
        }
    }

    fn copy_password(&mut self, id: AccountId, tx: &mut Tx) {
        if !self.form().is_some_and(|form| form.proven) {
            return;
        }
        self.safe.touch();
        let Some(password) = self.safe.open.as_ref().map(|safe| safe.password(id)) else {
            return;
        };
        match password {
            Ok(password) => {
                self.copy_secret(&password, tx);
            }
            Err(e) => self.complain(e.to_string()),
        }
    }

    fn copy_secret(&mut self, password: &str, tx: &mut Tx) -> SecretCopy {
        let copy = tx.copy_secret(password, COPIED);
        let read = match self.shares_clipboard() {
            true => t(". Shared RDP clipboards can read it"),
            false => "",
        };
        self.say(tf!(
            "Copied, for {seconds} seconds{read}",
            seconds = COPIED.as_secs(),
            read
        ));
        copy
    }

    // A generated password

    fn copy_generated(&mut self, of: fn(&mut Window) -> Option<&mut Twice>, tx: &mut Tx) {
        let Some(password) = of(self).map(|twice| twice.generated.clone()) else {
            return;
        };
        let copy = self.copy_secret(&password, tx);
        if let Some(twice) = of(self) {
            twice.keep(Kept::Copied(copy));
        }
    }

    fn save_generated(&mut self, of: fn(&mut Window) -> Option<&mut Twice>, tx: &mut Tx) {
        let Some(twice) = of(self) else {
            return;
        };
        let password = twice.generated.clone();
        let (purpose, now) = (twice.purpose, crate::sessions::today());
        let options = FileDialogOptions {
            title: t("Save password").into(),
            file_name: Some(format!("lux-{purpose}-password-{now}.txt")),
            ..Default::default()
        };
        crate::picker::save_file(&self.link, tx, options, move |s: &mut Window, picked, _| {
            match picked {
                // The file may be in place of one with a password that is still in use.
                Ok(Some(_)) if !of(s).is_some_and(|twice| twice.has(&password)) => {
                    s.say(t("Not saved: the password is no longer in use"));
                }
                Ok(Some(path)) => match tty_core::write_secret(&path, password.as_bytes()) {
                    Ok(()) => {
                        if let Some(twice) = of(s) {
                            twice.keep(Kept::Safely);
                        }
                        let path = path.display();
                        s.say(tf!("Saved unencrypted as {path}", path));
                    }
                    Err(e) => s.say(e.to_string()),
                },
                Ok(None) => {}
                Err(e) => s.say(tf!("File dialog failed. {e}", e)),
            }
        });
    }

    /// Sets which account signs in at these places. False when that did not work.
    pub fn assign_places(&mut self, at: &[Place], id: Option<AccountId>) -> bool {
        self.change_safe(|safe| safe.assign(at, id)).is_some()
    }

    /// Sets which account signs in to these hosts, and goes on with what waited for it.
    fn assign(&mut self, hosts: &[Host], id: Option<AccountId>, tx: &mut Tx) {
        let at: Vec<Place> = hosts.iter().map(place).collect();
        if !self.assign_places(&at, id) {
            return;
        }
        let ids: Vec<HostId> = hosts.iter().map(|h| h.id).collect();
        self.mark(&ids, id.is_some());
        self.close_dialog(tx);
        if id.is_none() {
            return;
        }
        let waits = |q: &Question| match &q.ask {
            Ask::Secrets {
                account: Some(whose),
                ..
            } => at.contains(&place(&whose.host)),
            _ => false,
        };
        let panes: Vec<PaneId> = self
            .questions
            .iter()
            .chain(&self.visits.held)
            .filter(|q| waits(q))
            .map(|q| q.pane)
            .collect();
        self.questions.retain(|q| !panes.contains(&q.pane));
        self.note_capture_change();
        for pane in panes {
            self.start(pane, tx);
        }
    }

    /// Notes in the host list that the safe knows a host, so it is unlocked first.
    pub fn mark(&mut self, ids: &[HostId], on: bool) {
        let hosts = ids.iter().filter_map(|id| self.library.host(*id));
        let other: Vec<Host> = hosts.filter(|h| h.safe != on).cloned().collect();
        if other.is_empty() {
            return;
        }
        for mut host in other {
            host.safe = on;
            host.never_save &= !on;
            self.library.put(host);
        }
        self.save_library();
    }

    // Signing in

    /// A connection asks for its account. True when that needs the user.
    pub fn wants_account(&self, ask: &Ask) -> bool {
        match ask {
            Ask::Account { host, .. } => host.safe && !self.safe.is_open() && self.safe.exists(),
            _ => true,
        }
    }

    /// Answers a connection with its account, or that there is none.
    pub fn hand_over(&mut self, ask: Ask) {
        self.give_account(ask);
    }

    /// The same, and says whose password that was.
    pub fn give_account(&mut self, ask: Ask) -> Option<AccountId> {
        let Ask::Account { host, answer } = ask else {
            return None;
        };
        self.safe.refresh();
        let mut given = None;
        let mut saved = None;
        if self.may_have_account(host.id)
            && let Some(safe) = &self.safe.open
            && let Some(account) = safe.account_at(&place(&host))
        {
            match safe.password(account.id) {
                Ok(password) => {
                    let user = account.user.clone();
                    saved = Some(Saved {
                        user,
                        password,
                        typed: false,
                        sent: Default::default(),
                    });
                    given = Some(account.id);
                }
                Err(e) => self.say(e.to_string()),
            }
            self.safe.touch();
        }
        let _ = answer.send(saved);
        given
    }

    /// The account that a host would get now.
    pub fn account_of(&self, host: &Host) -> Option<AccountId> {
        let safe = self.safe.open.as_ref()?;
        let account = safe.account_at(&place(host))?;
        self.may_have_account(host.id).then_some(account.id)
    }

    /// Whose password the open safe has for `user` on a host, which is what sudo there wants too.
    pub fn sudo_login(&self, host: &Host, user: &str) -> Option<Login> {
        let safe = self.safe.open.as_ref()?;
        let account = safe.account_at(&place(host)).filter(|a| a.user == user)?;
        Some(Login {
            address: host.address.clone(),
            port: host.port(),
            user: user.to_owned(),
            account: account.id,
        })
    }

    pub fn password_of(&mut self, login: &Login) -> Option<Zeroizing<String>> {
        let password = self.safe.open.as_ref()?.password(login.account).ok()?;
        self.safe.touch();
        Some(password)
    }
}

// Views

pub fn alert(l: &Look, words: &str) -> El {
    text(words).font(BODY).color(l.prod).wrap().role("alert")
}

pub fn view(s: &Window, l: &'static Look, form: &SafeForm, layer: &mut Vec<El>) {
    let input = |edit: &TextEdit,
                 label: &str,
                 hint: &str,
                 of: fn(&mut SafeForm) -> &mut TextEdit,
                 submit: Act| {
        let input = TextInput::new(edit)
            .label(label)
            .placeholder(hint)
            .on_edit_opt(move |s: &mut Window| s.form().map(of))
            .on_submit(submit);
        let input = match edit.is_secure() {
            true => input.secure(),
            false => input,
        };
        input.build(&l.kit)
    };
    let mut body = col().w_full().gap(14.0);
    let close: Act = Window::close_dialog;
    let back: Act = Window::show_list;
    let hosts = form.hosts.as_slice();
    let (title, footer) = match form.page {
        Page::Create => {
            body = body
                .child(paragraph(
                    l,
                    t("One encrypted file on this computer. The master password is not stored and can't \
                     be reset."),
                ))
                .child(form.new.view(
                    l,
                    t("Master password"),
                    s.first(),
                    s.safe.busy,
                    new_master,
                    Window::create_safe,
                ));
            body = body.children(once(s, l));
            let make = if s.safe.busy {
                t("Creating…")
            } else {
                t("Create safe")
            };
            let footer = vec![
                cancel(l, close),
                primary(l, make, false, Window::create_safe),
            ];
            (t("New password safe").to_owned(), footer)
        }
        Page::Unlock => {
            let field = input(
                &form.password,
                t("Master password"),
                "",
                |f| &mut f.password,
                Window::unlock_safe,
            );
            body = body.child(labelled(l, t("Master password"), field.key(s.first())));
            body = body.children(once(s, l));
            let open = if s.safe.busy {
                t("Unlocking…")
            } else {
                t("Unlock")
            };
            // What waits for the safe is about the one that is there.
            let alone = s.waiting.is_none() && matches!(form.then, Then::List);
            let forgotten = (alone && !s.safe.busy).then(|| {
                Button::new(t("Forgotten?"))
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut Window, tx: &mut Tx| s.show(Dialog::new_safe(), tx))
                    .build(&l.kit)
            });
            let mut footer: Vec<El> = forgotten.into_iter().collect();
            footer.extend([
                el().grow(1.0),
                cancel(l, close),
                primary(l, open, false, Window::unlock_safe),
            ]);
            (t("Unlock the password safe").to_owned(), footer)
        }
        Page::List => {
            body = body.child(list(s, l, hosts));
            let mut footer = Vec::new();
            let quiet = |label: &str, act: Act| {
                Button::new(label)
                    .variant(ButtonVariant::Ghost)
                    .on_press(act)
                    .build(&l.kit)
            };
            if hosts.is_empty() {
                footer.push(quiet(t("Lock"), Window::lock_safe));
                footer.push(quiet(t("Master password…"), |s, tx| {
                    s.turn_to(Page::Master, Vec::new(), tx);
                }));
                footer.push(el().grow(1.0));
            }
            let new: Act = |s, tx| {
                let hosts = s.take_hosts();
                s.turn_to(Page::Edit(None), hosts, tx);
            };
            footer.push(primary(l, t("New identity…"), false, new).key(s.first()));
            let title = match hosts {
                [] => t("Password safe").into(),
                [host] => tf!("Identity for {host}", host = host.title()),
                hosts => tf!("Identity for {n} hosts", n = hosts.len()),
            };
            (title, footer)
        }
        Page::Edit(id) => {
            let save: Act = Window::save_account;
            let name = input(
                &form.name,
                t("Name"),
                t("Work admin"),
                |f| &mut f.name,
                save,
            );
            let user = input(&form.user, t("User name"), "", |f| &mut f.user, save);
            let domain = input(
                &form.domain,
                t("Domain (optional)"),
                t("CORP or corp.example.com"),
                |f| &mut f.domain,
                save,
            );
            let hint = if id.is_some() { t("Unchanged") } else { "" };
            let password = input(
                &form.password,
                t("Password"),
                hint,
                |f| &mut f.password,
                save,
            );
            body = body
                .child(labelled(l, t("Name"), name.key(s.first())))
                .child(labelled(l, t("User name"), user))
                .child(labelled(l, t("Domain (optional)"), domain))
                .child(labelled(l, t("Password"), password));
            let account = id.and_then(|id| s.safe.open.as_ref()?.account(id));
            if let Some(account) = account.filter(|a| !a.places.is_empty()) {
                let places: Vec<String> = account.places.iter().map(|p| called(s, p)).collect();
                let words = tf!("Signs in to {places}.", places = places.join(t(", ")));
                body = body.child(paragraph(l, &words));
            }
            let mut footer = Vec::new();
            if id.is_some() {
                let delete: Act = |s, tx| {
                    if let Some(Page::Edit(Some(id))) = s.form().map(|f| f.page) {
                        let hosts = s.take_hosts();
                        s.turn_to(Page::Delete(id), hosts, tx);
                    }
                };
                let button = Button::new(t("Delete…")).variant(ButtonVariant::Ghost);
                footer.push(button.on_press(delete).build(&l.kit));
                footer.push(el().grow(1.0));
            }
            footer.push(cancel(l, back));
            footer.push(primary(l, t("Save"), false, save));
            let title = if id.is_some() {
                t("Identity")
            } else {
                t("New identity")
            };
            (title.to_owned(), footer)
        }
        Page::Delete(id) => {
            let account = s.safe.open.as_ref().and_then(|safe| safe.account(id));
            let name = account.map_or(t("the identity"), |a| a.name.as_str());
            body = body.child(paragraph(
                l,
                t("Deletes the stored password. Hosts using it will prompt again."),
            ));
            let no = cancel(l, back).key(s.first());
            let yes = primary(l, t("Delete"), true, Window::delete_account);
            (tf!("Delete {name}?", name), vec![no, yes])
        }
        Page::Master => {
            let old = input(
                &form.old,
                t("Current master password"),
                "",
                |f| &mut f.old,
                Window::set_master,
            );
            body = body
                .child(labelled(
                    l,
                    t("Current master password"),
                    old.key(s.first()),
                ))
                .child(form.new.view(
                    l,
                    t("New master password"),
                    NEW.into(),
                    s.safe.busy,
                    new_master,
                    Window::set_master,
                ))
                .child(paragraph(
                    l,
                    t("Older copies of the safe still open with the old password."),
                ));
            let change = if s.safe.busy {
                t("Changing…")
            } else {
                t("Change")
            };
            let footer = vec![
                cancel(l, back),
                primary(l, change, false, Window::set_master),
            ];
            (t("Change the master password").to_owned(), footer)
        }
    };
    if let Some(error) = &form.error {
        body = body.child(alert(l, error));
    }
    s.frame(&title, 440.0, Window::close_dialog)
        .child(body)
        .footer(buttons(footer))
        .build(&l.kit, layer);
}

/// Said where the master password is typed to open the safe, if its key is kept then.
fn once(s: &Window, l: &'static Look) -> Option<El> {
    let kept = Memory::is_here() && !s.settings.ask_master && !s.safe.is_open();
    kept.then(|| {
        paragraph(
            l,
            t("Asked once on this computer, then only to view passwords. Settings can require it at \
             every start."),
        )
    })
}

fn new_master(s: &mut Window) -> Option<&mut Twice> {
    s.form().map(|form| &mut form.new)
}

/// What to call a place: the host's name, or its address when it changed or is not in the list.
pub fn called(s: &Window, at: &Place) -> String {
    let host = s.library.host(HostId(at.host));
    match host.filter(|h| place(h) == *at) {
        Some(host) => host.title().to_owned(),
        None => at.address.clone(),
    }
}

fn list(s: &Window, l: &'static Look, hosts: &[Host]) -> El {
    let Some(safe) = &s.safe.open else {
        return el();
    };
    // The account of all of them, if they have the same.
    let mut all = hosts
        .iter()
        .map(|h| safe.account_at(&place(h)).map(|a| a.id));
    let used = all.next().filter(|first| all.all(|other| other == *first));
    let mut rows = Vec::new();
    if !hosts.is_empty() {
        let ask = pressable(l, "no-account".into(), used == Some(None))
            .child(text(t("Ask each time")).font(BODY).color(l.muted))
            .on_press(|s: &mut Window, tx: &mut Tx| {
                let hosts = s.form().map_or(Vec::new(), |f| f.hosts.clone());
                s.assign(&hosts, None, tx);
            });
        rows.push(ask);
    }
    rows.extend(safe.accounts().iter().map(|account| {
        let id = account.id;
        let about = match (account.places.len(), &account.user) {
            (_, user) if !hosts.is_empty() => user.clone(),
            (0, user) => user.clone(),
            (1, user) => tf!("{user}, 1 host", user),
            (n, user) => tf!("{user}, {n} hosts", user, n),
        };
        let line = person(l, account, about, used == Some(Some(id)));
        if !hosts.is_empty() {
            return line.on_press(move |s: &mut Window, tx: &mut Tx| {
                let hosts = s.form().map_or(Vec::new(), |f| f.hosts.clone());
                s.assign(&hosts, Some(id), tx);
            });
        }
        let copy = crate::view::icon_button(
            l,
            format!("copy-{}", id.number()),
            &icons::COPY,
            t("Copy the password"),
        );
        line.child(copy.on_press(move |s: &mut Window, tx: &mut Tx| s.copy_password(id, tx)))
            .on_press(move |s: &mut Window, tx: &mut Tx| {
                s.turn_to(Page::Edit(Some(id)), Vec::new(), tx)
            })
    }));
    if safe.accounts().is_empty() {
        let words = t("No identities.");
        rows.push(col().py(6.0).child(paragraph(l, words)));
    }
    col()
        .key("accounts")
        .w_full()
        .max_h(340.0)
        .gap(1.0)
        .children(rows)
        .scroll(rune::ScrollSpec::default())
}

/// The question of a connection whose account is in the locked safe.
pub fn ask_unlock(
    s: &Window,
    l: &'static Look,
    question: &Question,
    host: &Host,
    layer: &mut Vec<El>,
) {
    let no: Act = |s, tx| s.answer(false, tx);
    let yes: Act = |s, tx| {
        let Some(question) = s.questions.front_mut() else {
            return;
        };
        if !question.fields[0].text.is_empty() && !s.safe.busy {
            let master = take(&mut question.fields[0]);
            question.fields[0] = field("").secure();
            question.error.clear();
            s.unlock_with(master, tx);
        }
    };
    let without: Act = |s, tx| {
        if let Some(question) = s.questions.pop_front() {
            s.note_capture_change();
            s.hand_over(question.ask);
        }
        s.next_question(tx);
    };
    let input = TextInput::new(&question.fields[0])
        .label(t("Master password"))
        .secure()
        .on_edit_opt(|s: &mut Window| s.questions.front_mut()?.fields.first_mut())
        .on_submit(yes)
        .build(&l.kit)
        .key(s.first());
    let words = tf!(
        "The identity for {host} is in the password safe.",
        host = host.title()
    );
    let mut body = col()
        .w_full()
        .gap(14.0)
        .child(paragraph(l, &words))
        .children(crate::visits::reason(s, l, question))
        .child(labelled(l, t("Master password"), input))
        .children(once(s, l));
    if !question.error.is_empty() {
        body = body.child(alert(l, &question.error));
    }
    let skip = Button::new(t("Continue without it"))
        .variant(ButtonVariant::Ghost)
        .on_press(without)
        .build(&l.kit);
    let open = if s.safe.busy {
        t("Unlocking…")
    } else {
        t("Unlock")
    };
    s.frame(t("Unlock the password safe"), 420.0, no)
        .child(body)
        .footer(buttons(vec![
            skip,
            el().grow(1.0),
            cancel(l, no),
            primary(l, open, false, yes),
        ]))
        .build(&l.kit, layer);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::offer::tests::{Desk, MASTER};

    fn page(desk: &Desk) -> Option<Page> {
        match &desk.run.state.dialog {
            Some(Dialog::Safe(form)) => Some(form.page),
            _ => None,
        }
    }

    /// The master password was typed, and is right.
    fn type_master(desk: &mut Desk) {
        desk.act(|s, tx| {
            let path = s.safe.path().unwrap();
            s.opened(Safe::open(&path, MASTER).unwrap(), tx);
        });
    }

    fn view(s: &mut Window, tx: &mut Tx) {
        s.show_safe(Vec::new(), tx);
    }

    #[test]
    fn a_session_gets_the_current_domain_of_its_identity() {
        let mut desk = Desk::new(true);
        desk.act(|s, tx| {
            let mut host = Host {
                name: "desktop".into(),
                address: "desktop.example.com".into(),
                protocol: tty_core::Protocol::Rdp,
                user: r"CORP\alice".into(),
                ..Host::default()
            };
            host.id = s.library.put(host.clone());
            s.turn_to(Page::Edit(None), vec![host], tx);
            let form = s.form().unwrap();
            assert_eq!(form.domain.text, "CORP");
            assert_eq!(form.user.text, "alice");
            form.name = field("Work");
            form.password = field("secret").secure();
            s.save_account(tx);
        });
        let check = |s: &mut Window, expected: &str| {
            let host = s.library.by_title("desktop").unwrap().clone();
            let (answer, mut saved) = tokio::sync::oneshot::channel();
            let id = s
                .give_account(Ask::Account {
                    host: Box::new(host),
                    answer,
                })
                .unwrap();
            let login = saved.try_recv().unwrap().unwrap();
            assert_eq!(login.user, expected);
            assert_eq!(login.password.as_str(), "secret");
            id
        };
        desk.act(view);
        type_master(&mut desk);
        desk.act(move |s, tx| {
            let id = check(s, r"CORP\alice");
            s.turn_to(Page::Edit(Some(id)), Vec::new(), tx);
            let form = s.form().unwrap();
            assert_eq!(form.domain.text, "CORP");
            form.domain = field("corp.example.com");
            s.save_account(tx);
            check(s, r"corp.example.com\alice");
        });
    }

    #[test]
    fn an_open_safe_still_asks_before_it_shows_anything() {
        let mut desk = Desk::new(true);
        desk.act(|s, _| {
            s.change_safe(|safe| safe.add("a", "userx", "secret"));
        });
        desk.act(view);
        assert_eq!(page(&desk), Some(Page::Unlock));
        // No way around it.
        desk.act(|s, tx| {
            let id = s.safe.open.as_ref().unwrap().accounts()[0].id;
            for page in [Page::List, Page::Edit(Some(id)), Page::Master] {
                s.turn_to(page, Vec::new(), tx);
                assert_eq!(s.form().unwrap().page, Page::Unlock);
            }
        });
        type_master(&mut desk);
        assert_eq!(page(&desk), Some(Page::List));
        // It lasts as long as the dialog.
        desk.act(|s, tx| s.turn_to(Page::Master, Vec::new(), tx));
        desk.act(Window::show_list);
        assert_eq!(page(&desk), Some(Page::List));
        desk.act(Window::close_dialog);
        desk.act(view);
        assert_eq!(page(&desk), Some(Page::Unlock));
        desk.act(Window::lock_safe);
    }

    #[test]
    fn a_generated_password_has_to_be_kept_and_can_be_replaced() {
        let mut new = Twice::new("master");
        new.generate();
        assert!(new.first.is_secure() && new.is_generated());
        assert!(new.read().is_none());
        assert_eq!(new.error(), Some(t("Copy or save the password first")));
        // A copy that did not get to the clipboard yet does not count.
        new.keep(Kept::Copied(SecretCopy::pending()));
        assert!(new.read().is_none());
        let password = new.generated.clone();
        new.keep(Kept::Safely);
        assert_eq!(new.read(), Some(password.clone()));
        // Neither does the file of one that was generated before.
        new.generate();
        assert!(!new.has(&password) && new.read().is_none());

        // One of the user's own takes its place, and has to be repeated.
        new.first = field("password1234").secure();
        assert!(!new.is_generated() && new.read().is_none());
        assert!(new.error().is_some());
        new.first = field(MASTER).secure();
        assert_eq!(new.error(), None);
        assert!(new.read().is_none());
        assert_eq!(new.error(), Some(t("Repeat the password")));
        new.again = field(MASTER).secure();
        assert_eq!(new.read().as_deref().map(String::as_str), Some(MASTER));
    }

    #[test]
    fn a_copy_that_is_gone_is_said_so() {
        assert!(said_of_copy(&SecretState::Failed("in use".into())).is_some());
        assert!(said_of_copy(&SecretState::Cleared).is_some());
        assert!(said_of_copy(&SecretState::Holding).is_none());
        assert!(said_of_copy(&SecretState::Replaced).is_none());
    }

    #[test]
    fn choosing_an_identity_does_not_ask() {
        let mut desk = Desk::new(true);
        let host = desk.host("one");
        desk.act(move |s, tx| s.show_safe(vec![host], tx));
        assert_eq!(page(&desk), Some(Page::List));
        desk.act(|s, tx| s.turn_to(Page::List, Vec::new(), tx));
        assert_eq!(page(&desk), Some(Page::Unlock));
    }

    #[test]
    fn away_ends_the_view_and_locks_only_if_it_asks_at_every_start() {
        let mut desk = Desk::new(true);
        desk.act(view);
        type_master(&mut desk);
        desk.act(Window::rest_safe);
        assert!(page(&desk).is_none() && desk.run.state.safe.is_open());
        desk.act(Window::lock_safe);
        assert!(!desk.run.state.safe.is_open());
    }

    #[test]
    fn the_key_is_kept_until_the_safe_is_locked_or_the_setting_says_so() {
        let mut desk = Desk::new(true);
        let starts_open = |desk: &mut Desk| {
            desk.act(|s, _| {
                s.safe.open = None;
                s.open_remembered();
            });
            desk.run.state.safe.is_open()
        };
        assert!(!starts_open(&mut desk));
        type_master(&mut desk);
        let kept = starts_open(&mut desk);
        // A Mac without an unlocked keychain has nowhere to keep it.
        assert!(kept || !cfg!(windows));
        if !kept {
            eprintln!("this system kept no key");
        }
        desk.act(Window::lock_safe);
        assert!(!starts_open(&mut desk));

        type_master(&mut desk);
        desk.act(|s, _| {
            s.settings.ask_master = true;
            s.settle_memory();
        });
        assert!(desk.run.state.safe.is_open(), "in use until it locks");
        assert!(!starts_open(&mut desk));
        type_master(&mut desk);
        assert!(!starts_open(&mut desk));
    }

    #[test]
    fn a_new_safe_takes_the_place_of_an_open_one() {
        let mut desk = Desk::new(true);
        desk.act(Window::replace_safe);
        assert_eq!(page(&desk), Some(Page::Create));
        assert!(!desk.run.state.safe.is_open() && !desk.run.state.safe.exists());
    }
}
