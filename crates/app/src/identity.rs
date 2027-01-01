//! How a host signs in, chosen in its own dialog: with keys, or with an account of the safe.

use rune::{El, Tx, icon};
use rune_kit::{Select, SelectAppearance, SelectOption};
use tty_core::{Host, HostId, Protocol};
use tty_lang::{later, t};
use tty_safe::AccountId;

use crate::dialogs::Dialog;
use crate::hostform::HostForm;
use crate::icons;
use crate::look::Look;
use crate::safe::place;
use crate::setup::SetupForm;
use crate::state::Window;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SignIn {
    /// The agent and the usual keys, and then whatever the server asks for.
    Usual,
    KeyFile,
    Account(AccountId),
    /// An account, but which one only the locked safe knows.
    Locked,
}

impl SignIn {
    /// As far as the host list tells.
    pub fn of(host: &Host) -> SignIn {
        match () {
            () if host.safe => SignIn::Locked,
            () if !host.key_file.is_empty() => SignIn::KeyFile,
            () => SignIn::Usual,
        }
    }

    fn id(self) -> String {
        match self {
            SignIn::Usual => "usual".into(),
            SignIn::KeyFile => "file".into(),
            SignIn::Account(id) => format!("account-{}", id.number()),
            SignIn::Locked => "locked".into(),
        }
    }

    pub fn is_account(self) -> bool {
        matches!(self, SignIn::Account(_) | SignIn::Locked)
    }
}

/// As wide as the dialog has room for.
const FIELD: f32 = 428.0;

/// A dialog that lent its place to another one, and comes back when that one closes.
pub enum Waiting {
    Host(Box<HostForm>, Want),
    Setup(Box<SetupForm>),
    /// For the dialog of tags.
    Tags(Box<HostForm>),
    Settings,
}

/// Why the host dialog made room for the safe's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Want {
    /// To choose from the accounts that are there.
    Choose,
    New,
}

impl Window {
    pub fn host_form(&mut self) -> Option<&mut HostForm> {
        match &mut self.dialog {
            Some(Dialog::Host(form)) => Some(form),
            _ => None,
        }
    }

    /// Fills in which account a host has, if the safe is open to tell.
    fn resolve(&self, form: &mut HostForm) {
        if form.sign == SignIn::Locked
            && let Some(safe) = self.safe.opened_safe()
        {
            let account = safe.account_at(&place(&form.host));
            form.sign = account.map_or(SignIn::Usual, |a| SignIn::Account(a.id));
        }
    }

    pub fn show_host(&mut self, mut form: HostForm, tx: &mut Tx) {
        self.resolve(&mut form);
        self.show(Dialog::Host(Box::new(form)), tx);
    }

    fn choose_sign_in(&mut self, id: &str, tx: &mut Tx) {
        let accounts = self.safe.opened_safe().map_or(&[][..], |s| s.accounts());
        let account = accounts.iter().map(|a| SignIn::Account(a.id));
        let mut known = account.chain([SignIn::Usual, SignIn::KeyFile]);
        let found = known.find(|sign| sign.id() == id);
        match (id, found) {
            ("new", _) => self.lend_dialog(Want::New, tx),
            ("unlock", _) => self.lend_dialog(Want::Choose, tx),
            (_, Some(sign)) => {
                let Some(form) = self.host_form() else { return };
                form.sign = sign;
                if sign == SignIn::KeyFile && form.key_file.text.is_empty() {
                    crate::hostform::pick_key_file(self, tx);
                }
            }
            _ => {}
        }
    }

    /// Lets the safe have the dialog. The host's waits, and comes back when that one closes.
    fn lend_dialog(&mut self, want: Want, tx: &mut Tx) {
        match self.dialog.take() {
            Some(Dialog::Host(form)) => {
                let user = form.user.text.clone();
                self.waiting = Some(Waiting::Host(form, want));
                self.safe_for_form(want, &user, tx);
            }
            other => self.dialog = other,
        }
    }

    /// Back to the dialog that waits, if one does. True when it did.
    pub fn take_dialog_back(&mut self, new: Option<AccountId>, tx: &mut Tx) -> bool {
        let (mut form, want) = match self.waiting.take() {
            Some(Waiting::Host(form, want)) => (form, want),
            Some(Waiting::Setup(form)) => {
                self.show(Dialog::Setup(form), tx);
                self.look_at_setup();
                return true;
            }
            Some(Waiting::Tags(form)) => {
                self.show(Dialog::Host(form), tx);
                return true;
            }
            Some(Waiting::Settings) => {
                self.show(Dialog::Settings, tx);
                return true;
            }
            None => return false,
        };
        self.resolve(&mut form);
        if let Some(id) = new {
            form.sign = SignIn::Account(id);
        }
        // Unlocking was for a look at the accounts.
        form.choosing = want == Want::Choose && new.is_none() && self.safe.is_open();
        self.show(Dialog::Host(form), tx);
        true
    }

    /// Notes for a saved host which account it has. `sign` was chosen in its dialog.
    pub fn settle_sign_in(&mut self, host: &Host, sign: SignIn) {
        let at = place(host);
        let Some(safe) = self.safe.opened_safe() else {
            return;
        };
        let now = safe.account_at(&at).map(|a| a.id);
        let wanted = match sign {
            SignIn::Account(id) => Some(id),
            _ => None,
        };
        if now != wanted && !self.assign_places(&[at], wanted) {
            self.mark(&[host.id], false);
        }
    }

    /// Whether a host is meant to get an account. One that is not in the list has no say.
    pub fn may_have_account(&self, id: HostId) -> bool {
        self.library.host(id).is_none_or(|h| h.safe)
    }
}

/// The field to choose with.
pub fn field(s: &Window, l: &'static Look, form: &HostForm, layer: &mut Vec<El>) -> El {
    const SAFE: &str = later("Password safe");
    let ssh = form.host.protocol == Protocol::Ssh;
    let mut options = match form.host.protocol {
        Protocol::Ssh => vec![
            SelectOption::new("usual", t("SSH keys or prompt")),
            SelectOption::new("file", t("A key file…")),
        ],
        Protocol::Rdp if form.host.own_window || !tty_rdp::is_here() => {
            vec![SelectOption::new("usual", t("Windows prompt"))]
        }
        Protocol::Rdp => vec![SelectOption::new("usual", t("Prompt for password"))],
        Protocol::Vnc => vec![SelectOption::new("usual", t("Prompt for VNC password"))],
        // A serial port has no sign-in, so this field is not shown for one.
        Protocol::Serial => vec![SelectOption::new("usual", t("No sign-in"))],
    };
    match s.safe.opened_safe() {
        Some(safe) => {
            options.extend(safe.accounts().iter().map(|a| {
                let label = match a.user == a.name || a.user.is_empty() {
                    true => a.name.clone(),
                    false => format!("{} ({})", a.name, a.user),
                };
                SelectOption::new(SignIn::Account(a.id).id(), label).group(t(SAFE))
            }));
            options.push(SelectOption::new("new", t("New identity…")).group(t(SAFE)));
        }
        None if s.safe.exists() => {
            if form.sign.is_account() {
                options
                    .push(SelectOption::new("locked", t("Identity (safe locked)")).group(t(SAFE)));
            }
            options.push(SelectOption::new("unlock", t("Unlock safe…")).group(t(SAFE)));
        }
        None => options.push(SelectOption::new("new", t("New identity…")).group(t(SAFE))),
    }
    let current = match (form.sign, s.safe.is_open()) {
        // The safe locked itself while the dialog was open.
        (SignIn::Account(_), false) => SignIn::Locked,
        (SignIn::KeyFile, _) if !ssh => SignIn::Usual,
        (sign, _) => sign,
    };
    let ink = l.faint;
    Select::options("sign-in", &options)
        .label(t("Identity"))
        .current(Some(&current.id()))
        .appearance(SelectAppearance::Field)
        .width(FIELD)
        .menu_width(FIELD)
        .max_height(300.0)
        .open(form.choosing)
        .option_leading(move |option| {
            let symbol = match option.id {
                "usual" => &icons::TERMINAL,
                "file" => &icons::FILE,
                "new" => &icons::ADD,
                "unlock" | "locked" => &icons::LOCK,
                _ => &icons::KEY,
            };
            Some(icon(symbol, 14.0).color(ink))
        })
        .on_toggle(|s: &mut Window| {
            if let Some(form) = s.host_form() {
                form.choosing = !form.choosing;
            }
        })
        .on_close(|s: &mut Window| {
            if let Some(form) = s.host_form() {
                form.choosing = false;
            }
        })
        .on_choose(|s: &mut Window, id, tx| {
            if let Some(form) = s.host_form() {
                form.choosing = false;
            }
            s.choose_sign_in(id, tx);
        })
        .build(&l.kit, layer)
}
