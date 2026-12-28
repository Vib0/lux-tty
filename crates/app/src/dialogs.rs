//! Questions to the user: the host editor, names, confirmations, server keys and passwords.

use std::ops::Range;
use tty_lang::{later, t, t_in, tf};

use rune::{
    Cursor, El, FileDialogOptions, Link as TextLink, Span, TextEdit, TextStyle, Tx, col, el, icon,
    rich, row, text,
};
use rune_kit::ScrollBar as _;
use rune_kit::{Button, ButtonVariant, Dialog as Frame, SegmentedControl, Switch, TextInput};
use tty_core::{
    Appearance, EditorKeys, Forward, Glass, Grays, Host, HostId, NAME, Protocol, import,
};
use tty_ssh::{Ask, Entry, Kind, RemotePath, Replace, Said, Zeroizing};

use crate::actions::Action;
use crate::cheatsheet::Sheet;
use crate::files::Copy;
use crate::guests::GuestId;
use crate::icons;
use crate::identity::{self, SignIn};
use crate::keys::MAC;
use crate::layout::PaneId;
use crate::look::{BODY, Look, SMALL, STRONG, Under};
use crate::offer::Offer;
use crate::picks::Batch;
use crate::ports::PortsForm;
use crate::root::Sudo;
use crate::safe::SafeForm;
use crate::setup::SetupForm;
use crate::state::{Window, field};
use crate::tags::TagsForm;
use crate::view::icon_button;

/// The field that has the keyboard after "More…".
const STARTUP: &str = "startup-command";
/// More than any session file, and little enough to read at once.
const LARGEST_IMPORT: u64 = 16 << 20;

pub enum Dialog {
    Message {
        title: String,
        words: String,
        /// Shown as it is, such as what a program said.
        quote: String,
    },
    Prompt(Box<Prompt>),
    Confirm(Box<Confirm>),
    Host(Box<HostForm>),
    Settings,
    Hotkeys(Box<Sheet>),
    Updates,
    /// The disks of a pane's machine.
    Disks(PaneId),
    /// Earlier versions of the file in this editor, or of all files.
    Versions(Option<PaneId>),
    /// The ports that lead through a pane's connection.
    Ports(Box<PortsForm>),
    Safe(Box<SafeForm>),
    Sudo(Box<SudoForm>),
    Setup(Box<SetupForm>),
    Tags(Box<TagsForm>),
    /// To save what was typed to sign in.
    Offer(Box<Offer>),
}

pub struct Prompt {
    title: String,
    label: String,
    button: &'static str,
    edit: TextEdit,
    then: Then,
}

/// What to do with a name that was asked for.
#[derive(Clone, Debug)]
pub enum Then {
    /// A folder of hosts, in this one.
    Folder(String),
    RenameFolder(String),
    RemoteFolder(PaneId),
    RenameFile(PaneId, RemotePath),
    Permissions(PaneId, Vec<RemotePath>),
    /// What to type in a new terminal of a container.
    ContainerStart(GuestId),
}

pub struct Confirm {
    title: String,
    words: String,
    /// Shown as it is, such as text about to be pasted.
    quote: String,
    button: String,
    danger: bool,
    /// Something to switch on or off with it.
    choice: Option<(&'static str, bool)>,
    sure: Sure,
}

#[derive(Clone, Debug)]
pub enum Sure {
    DeleteHosts(Batch),
    DeleteTheme(String),
    DeleteFiles(PaneId, Vec<Entry>),
    Replace(PaneId, Copy),
    Paste(Vec<PaneId>, String),
    Import(Vec<Host>),
    /// Close an editor and lose what was typed.
    Discard(PaneId),
    /// Close terminals with what runs in them.
    End(Vec<PaneId>),
    /// Save over what someone else did to the file.
    Overwrite(PaneId),
    CloseWindow,
    /// Open a web address in the browser.
    Visit(String),
    /// Take a server's old key off the record.
    ForgetKey(PaneId),
    /// Share the clipboard of a remote desktop, or stop that.
    Clipboard(PaneId),
    /// Put a safe aside that nobody can open any more.
    NewSafe,
}

/// The password sudo wants, to show a server's files as root.
pub struct SudoForm {
    pub pane: PaneId,
    words: String,
    edit: TextEdit,
    error: Option<String>,
}

pub struct HostForm {
    pub host: Host,
    /// The host as it was when the form opened.
    opened: Host,
    address: TextEdit,
    port: TextEdit,
    pub user: TextEdit,
    name: TextEdit,
    folder: TextEdit,
    pub key_file: TextEdit,
    jump: TextEdit,
    start: TextEdit,
    /// For a new host: whether it may be one of this computer's shells, and whether those show.
    is_new: bool,
    local: bool,
    /// The settings that few hosts need are unfolded.
    more: bool,
    pub sign: SignIn,
    /// The ways to sign in are unfolded.
    pub choosing: bool,
    error: Option<String>,
}

impl HostForm {
    pub fn new(host: Host) -> HostForm {
        let port = if host.port == 0 {
            String::new()
        } else {
            host.port.to_string()
        };
        HostForm {
            address: field(&host.address),
            port: field(&port),
            user: field(&host.user),
            name: field(&host.name),
            folder: field(&host.folder),
            key_file: field(&host.key_file),
            jump: field(&host.jump),
            start: field(&host.start),
            is_new: false,
            local: false,
            more: !host.start.is_empty() || host.outdated,
            sign: SignIn::of(&host),
            choosing: false,
            error: None,
            opened: host.clone(),
            host,
        }
    }

    fn read(&self) -> Result<Host, String> {
        let of = |edit: &TextEdit| edit.text.trim().to_owned();
        let port = match self.port.text.trim() {
            "" => 0,
            typed => match typed.parse() {
                Ok(port) if port != 0 => port,
                _ => return Err(t("The port is a number from 1 to 65535").into()),
            },
        };
        let mut host = Host {
            address: of(&self.address),
            port,
            user: of(&self.user),
            name: of(&self.name),
            folder: of(&self.folder),
            key_file: of(&self.key_file),
            jump: of(&self.jump),
            start: of(&self.start),
            ..self.host.clone()
        };
        // People paste whole targets here.
        if host.address.contains(['@', ':'])
            && let Some(target) = Host::parse_target(&host.address)
        {
            host.address = target.address;
            host.user = if host.user.is_empty() {
                target.user
            } else {
                host.user
            };
            host.port = if host.port == 0 {
                target.port
            } else {
                host.port
            };
        }
        host.check()?;
        Ok(host)
    }
}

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

impl Dialog {
    pub fn message(title: &str, words: String) -> Dialog {
        Dialog::Message {
            title: title.into(),
            words,
            quote: String::new(),
        }
    }

    pub fn with_quote(mut self, said: String) -> Dialog {
        if let Dialog::Message { quote, .. } = &mut self {
            *quote = said;
        }
        self
    }

    /// What of a copy or a delete did not work, by name. `did` is such as "copied".
    pub fn partly(did: &str, done: usize, failed: &[(String, String)], stopped: bool) -> Dialog {
        const SHOWN: usize = 6;
        let words = match (done, stopped) {
            (0, false) => String::new(),
            (0, true) => t("Stopped: too many errors.").into(),
            (1, false) => tf!("1 item {did}.", did),
            (n, false) => tf!("{n} items {did}.", n, did),
            (n, true) => tf!("{n} {did}. Stopped: too many errors.", n, did),
        };
        let lines = failed.iter().take(SHOWN);
        let mut lines: Vec<_> = lines.map(|(what, why)| format!("{what}: {why}")).collect();
        if failed.len() > SHOWN {
            lines.push(tf!("and {n} more", n = failed.len() - SHOWN));
        }
        let title = match failed.len() {
            1 => tf!("1 item not {did}", did),
            n => tf!("{n} items not {did}", n, did),
        };
        Dialog::message(&title, words).with_quote(lines.join("\n"))
    }

    pub fn prompt(
        title: &str,
        label: &str,
        value: &str,
        button: &'static str,
        then: Then,
    ) -> Dialog {
        let mut edit = field(value);
        edit.anchor = 0;
        edit.focus = value.len();
        Dialog::Prompt(Box::new(Prompt {
            title: title.into(),
            label: label.into(),
            button,
            edit,
            then,
        }))
    }

    pub fn new_host(folder: String) -> Dialog {
        let mut form = HostForm::new(Host {
            folder,
            ..Host::default()
        });
        form.is_new = true;
        Dialog::Host(Box::new(form))
    }

    /// The shells of this computer, as a kind of new host.
    pub fn local_shells() -> Dialog {
        let mut form = HostForm::new(Host::default());
        (form.is_new, form.local) = (true, true);
        Dialog::Host(Box::new(form))
    }

    pub fn for_host(host: Host) -> Dialog {
        Dialog::Host(Box::new(HostForm::new(host)))
    }

    pub fn new_folder(parent: String) -> Dialog {
        let label = match parent.as_str() {
            "" => t("Name").into(),
            _ => tf!("Name, in {parent}", parent),
        };
        Dialog::prompt(
            t("New folder"),
            &label,
            "",
            t("Create"),
            Then::Folder(parent),
        )
    }

    pub fn rename_folder(path: &str) -> Dialog {
        let then = Then::RenameFolder(path.to_owned());
        Dialog::prompt(
            t("Rename folder"),
            t("Name"),
            path.rsplit('/').next().unwrap_or(path),
            t("Rename"),
            then,
        )
    }

    fn confirm(title: String, words: &str, button: &str, danger: bool, sure: Sure) -> Dialog {
        let (words, button) = (words.into(), button.into());
        Dialog::Confirm(Box::new(Confirm {
            title,
            words,
            quote: String::new(),
            button,
            danger,
            choice: None,
            sure,
        }))
    }

    /// `behind`: the hosts that go through one of them.
    pub fn delete_hosts(name: &str, batch: Batch, behind: &[&Host]) -> Dialog {
        let words = match (batch.hosts.len(), batch.folders.len()) {
            (0, _) => t("Its hosts move up one level."),
            (1, 0) => t("Removed from the list only. The server is not changed."),
            (_, 0) => t("Removed from the list only. Servers are not changed."),
            _ => t("Selected hosts are removed from the list. Other hosts move up one level."),
        };
        let words = match behind {
            [] => words.to_owned(),
            [one] => tf!(
                "{words} {one} uses it as jump host and will not connect.",
                words,
                one = one.title()
            ),
            [one, rest @ ..] => tf!(
                "{words} {one} and {n} more use it as jump host and will not connect.",
                words,
                one = one.title(),
                n = rest.len()
            ),
        };
        let title = tf!("Delete {name}?", name);
        Dialog::confirm(title, &words, t("Delete"), true, Sure::DeleteHosts(batch))
    }

    pub fn delete_theme(name: &str) -> Dialog {
        let (title, sure) = (
            tf!("Delete the theme {name}?", name),
            Sure::DeleteTheme(name.into()),
        );
        Dialog::confirm(title, t("This cannot be undone."), t("Delete"), true, sure)
    }

    pub fn sudo(pane: PaneId, user: &str, host: &str, wrong: bool) -> Dialog {
        Dialog::Sudo(Box::new(SudoForm {
            pane,
            words: tf!(
                "sudo password for {user} on {host}. Not stored.",
                user,
                host
            ),
            edit: field("").secure(),
            error: wrong.then(|| t("Wrong sudo password").into()),
        }))
    }

    pub fn unsaved(id: PaneId, name: &str) -> Dialog {
        Dialog::confirm(
            tf!("Close {name} without saving?", name),
            t("Unsaved changes will be lost."),
            t("Close without saving"),
            true,
            Sure::Discard(id),
        )
    }

    /// Closing a server's tab closes its files too, and not all are saved.
    pub fn unsaved_files(server: &str, unsaved: &[String], busy: bool, all: Vec<PaneId>) -> Dialog {
        let title = match unsaved {
            [name] => tf!("Close {server} without saving {name}?", server, name),
            many => tf!(
                "Close {server} without saving {n} files?",
                server,
                n = many.len()
            ),
        };
        let mut words = match unsaved.len() {
            1 => String::new(),
            2..=6 => tf!("{files}. ", files = unsaved.join(t(", "))),
            n => tf!(
                "{files} and {n} more. ",
                files = unsaved[..5].join(t(", ")),
                n = n - 5
            ),
        };
        words += t("Unsaved changes will be lost.");
        if busy {
            words += t(" Running programs and copies stop.");
        }
        let sure = Sure::End(all);
        Dialog::confirm(title, &words, t("Close without saving"), true, sure)
    }

    pub fn copying(id: PaneId, name: &str, copies: usize) -> Dialog {
        let words = match copies {
            1 => t("Copy in progress. It will be incomplete."),
            _ => t("Copies in progress. They will be incomplete."),
        };
        let (title, sure) = (
            tf!("Close {name} and stop copying?", name),
            Sure::Discard(id),
        );
        Dialog::confirm(title, words, t("Close and stop"), true, sure)
    }

    /// Closing these terminals of a production host ends what runs in them.
    pub fn running(name: &str, panes: Vec<PaneId>) -> Dialog {
        let words = match panes.len() {
            1 => t("Production host. Running programs stop."),
            _ => t("Production hosts. Running programs stop."),
        };
        let title = match panes.len() {
            1 => tf!("Close {name}?", name),
            n => tf!("Close {n} terminals on production hosts?", n),
        };
        Dialog::confirm(title, words, t("Close"), true, Sure::End(panes))
    }

    pub fn new_safe() -> Dialog {
        Dialog::confirm(
            t("Start a new password safe?").into(),
            t(
                "The old safe cannot be opened without its master password. It is kept beside the new, empty one.",
            ),
            t("Create new safe"),
            true,
            Sure::NewSafe,
        )
    }

    pub fn changed(id: PaneId, name: &str, keeps: bool) -> Dialog {
        let mut dialog = Dialog::confirm(
            tf!("{name} changed on the server", name),
            t("Modified after it was opened. Saving overwrites those changes."),
            t("Save anyway"),
            true,
            Sure::Overwrite(id),
        );
        if let Dialog::Confirm(confirm) = &mut dialog {
            confirm.choice = Some((t("Keep server version as name.bak"), keeps));
        }
        dialog
    }

    /// `whole` is the copy of the file from before.
    pub fn broke(id: PaneId, name: &str, whole: Option<&RemotePath>) -> Dialog {
        let old = whole.map_or(String::new(), |copy| {
            tf!(" Previous content: {copy}.", copy = copy.name())
        });
        Dialog::confirm(
            tf!("Last save of {name} was interrupted", name),
            &tf!(
                "The file may be incomplete.{old} Saving overwrites it.",
                old
            ),
            t("Save"),
            true,
            Sure::Overwrite(id),
        )
    }

    pub fn hidden_link(url: &str) -> Dialog {
        Dialog::Confirm(Box::new(Confirm {
            title: t("Open this address?").into(),
            words: t("Link text and target differ.").into(),
            quote: url.into(),
            button: t("Open").into(),
            danger: true,
            choice: None,
            sure: Sure::Visit(url.into()),
        }))
    }

    /// Before an address opens that a server wrote.
    pub fn servers_link(url: &str) -> Dialog {
        Dialog::Confirm(Box::new(Confirm {
            title: t("Open this address?").into(),
            words: tf!(
                "From the server. Opens {url}",
                url = crate::links::host(url)
            ),
            quote: url.into(),
            button: t("Open").into(),
            danger: true,
            choice: None,
            sure: Sure::Visit(url.into()),
        }))
    }

    pub fn forget_key(id: PaneId, host: &str) -> Dialog {
        Dialog::confirm(
            tf!("Replace the key of {host}?", host),
            t(
                "Only if the change is expected, e.g. a reinstall. Otherwise the connection may be intercepted and the password exposed. The new key is shown before sign-in.",
            ),
            t("Replace the key"),
            true,
            Sure::ForgetKey(id),
        )
    }

    /// Says that it connects again before it does.
    pub fn switch_clipboard(id: PaneId, host: &Host) -> Dialog {
        const AGAIN: &str = later(
            "Reconnects the session and may prompt for the password. Remote programs usually stay open.",
        );
        let name = host.title();
        let sure = Sure::Clipboard(id);
        match !host.own_clipboard {
            true => Dialog::confirm(
                tf!("Stop sharing the clipboard with {name}?", name),
                t(AGAIN),
                t("Stop and reconnect"),
                false,
                sure,
            ),
            false => Dialog::confirm(
                tf!("Share the clipboard with {name}?", name),
                &tf!(
                    "{one} {two}",
                    one = t(crate::rdp::CLIPBOARD),
                    two = t(AGAIN)
                ),
                t("Share and reconnect"),
                false,
                sure,
            ),
        }
    }

    pub fn risky_paste(panes: Vec<PaneId>, pasted: String) -> Dialog {
        let lines = pasted.lines().count();
        Dialog::Confirm(Box::new(Confirm {
            title: match panes.len() {
                1 => tf!("Paste {lines} lines?", lines),
                n => tf!("Paste {lines} lines into {n} sessions?", lines, n),
            },
            words: match panes.len() {
                1 => t("Lines may execute immediately.").into(),
                _ => t("Lines may execute immediately in every session.").into(),
            },
            quote: pasted.chars().take(2000).collect(),
            button: t("Paste").into(),
            danger: false,
            choice: None,
            sure: Sure::Paste(panes, pasted),
        }))
    }

    pub fn replace(id: PaneId, copy: Copy, names: &[String], keeps: bool) -> Dialog {
        let title = match names {
            [one] => tf!("Replace {one}?", one),
            _ => tf!("Replace {n} items?", n = names.len()),
        };
        let upload = matches!(copy, Copy::Up { .. });
        let words = match upload {
            true => t("Existing files are overwritten. Owner and permissions are kept."),
            false => t("Existing files are overwritten."),
        };
        let mut dialog = Dialog::confirm(title, words, t("Replace"), true, Sure::Replace(id, copy));
        if let (true, Dialog::Confirm(confirm)) = (upload, &mut dialog) {
            confirm.choice = Some((t("Keep old files as name.bak"), keeps));
        }
        dialog
    }

    /// `place` is the folder and the host they are on.
    pub fn delete_files(id: PaneId, items: Vec<Entry>, place: &str, prod: bool) -> Dialog {
        let title = match items.as_slice() {
            [one] => tf!("Delete {one}?", one = one.name),
            _ => tf!("Delete {n} items?", n = items.len()),
        };
        let prod = if prod { t(", a production host") } else { "" };
        let folder = items.iter().any(|i| i.kind == Kind::Folder && !i.link);
        let inside = if folder {
            t(", with everything inside")
        } else {
            ""
        };
        let words = tf!(
            "From {place}{prod}{inside}. This cannot be undone.",
            place,
            prod,
            inside
        );
        Dialog::confirm(
            title,
            &words,
            t("Delete"),
            true,
            Sure::DeleteFiles(id, items),
        )
    }
}

impl Window {
    pub fn show(&mut self, dialog: Dialog, tx: &mut Tx) {
        self.dialog = Some(dialog);
        self.focus_dialog(tx);
    }

    /// Shows something that came up by itself, without taking the place of what the user is at.
    pub fn show_in_turn(&mut self, dialog: Dialog, tx: &mut Tx) {
        match self.dialog.is_some() || self.palette.is_some() {
            true => self.later.push_back(dialog),
            false => self.show(dialog, tx),
        }
    }

    /// Puts the keyboard in a dialog that just came up. Its keys are its own, so nothing of the
    /// one before it carries over.
    pub fn focus_dialog(&mut self, tx: &mut Tx) {
        self.asked += 1;
        tx.focus_when_shown(self.first(), false);
    }

    pub fn frame(&self, title: &str, width: f32, close: Act) -> Frame {
        Frame::new(format!("dialog-{}", self.asked), title)
            .open(true)
            .width(width)
            .fit()
            .body_padded(true)
            .on_close_tx(close)
    }

    /// The key of what has the keyboard first in the dialog.
    pub fn first(&self) -> String {
        format!("dialog-first-{}", self.asked)
    }

    pub fn close_dialog(&mut self, tx: &mut Tx) {
        self.dialog = None;
        if self.take_dialog_back(None, tx) {
            return;
        }
        if let Some(next) = self.later.pop_front() {
            return self.show(next, tx);
        }
        if self.questions.is_empty() {
            self.refocus(tx);
        } else {
            self.focus_dialog(tx);
        }
    }

    // Hosts

    pub fn edit_host(&mut self, id: HostId, tx: &mut Tx) {
        if let Some(host) = self.library.host(id).cloned() {
            self.show_host(HostForm::new(host), tx);
        }
    }

    pub fn duplicate_host(&mut self, id: HostId, tx: &mut Tx) {
        if let Some(host) = self.library.host(id) {
            let copy = Host {
                id: HostId(0),
                name: tf!("{host} copy", host = host.title()),
                safe: false,
                look_at_start: false,
                ..host.clone()
            };
            self.show(Dialog::for_host(copy), tx);
        }
    }

    fn save_host(&mut self, tx: &mut Tx) {
        let Some(Dialog::Host(form)) = &mut self.dialog else {
            return;
        };
        let (sign, ssh) = (form.sign, form.host.protocol == Protocol::Ssh);
        let mut host = match form.read() {
            Ok(host) => host,
            Err(reason) => {
                form.error = Some(reason);
                return;
            }
        };
        host.safe = sign.is_account();
        let vnc = host.protocol == Protocol::Vnc;
        // The dialog only asks for what a way needs.
        if vnc && !host.jump.is_empty() {
            host.user.clear();
        }
        if ssh && sign == SignIn::Usual {
            host.key_file.clear();
        }
        if let SignIn::Account(id) = sign {
            let safe = self.safe.opened_safe();
            let Some(account) = safe.and_then(|safe| safe.account(id)) else {
                if let Some(form) = self.host_form() {
                    form.error = Some(
                        t("Password safe is locked. Unlock it or change the sign-in method").into(),
                    );
                }
                return;
            };
            // The user of a VNC host is for SSH. VNC has only passwords.
            if !vnc {
                host.user.clone_from(&account.user);
            }
        }
        self.look_at_hosts();
        // Another window may have changed the host, or given its number to another one.
        let now = self.library.host(host.id).cloned();
        let Some(form) = self.host_form() else { return };
        if now.is_some_and(|now| now != form.opened) {
            form.error = Some(t("Host was changed in another window. Reopen this dialog").into());
            return;
        }
        let before = self.library.clone();
        host.id = self.library.put(host.clone());
        if !self.save_library() {
            if self.library.host(host.id) == Some(&host) {
                self.library = before;
            }
            if let Some(form) = self.host_form() {
                form.error = Some(t("Host is not saved").into());
            }
            return;
        }
        self.close_dialog(tx);
        self.show_in_list(host.id, tx);
        self.settle_sign_in(&host, sign);
    }

    // Import

    /// Any file with hosts in it, whoever wrote it.
    pub fn pick_import(&mut self, tx: &mut Tx) {
        let options = FileDialogOptions {
            title: t("Import from Lux, MobaXterm, PuTTY, mRemoteNG, Devolutions, CSV and more")
                .into(),
            ..Default::default()
        };
        tx.open_file(options, |s: &mut Window, picked, tx| {
            let path = match picked {
                Ok(Some(path)) => path,
                Ok(None) => return,
                Err(e) => return s.say(tf!("File dialog failed. {e}", e)),
            };
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let bytes = match read(&path) {
                Ok(bytes) => bytes,
                Err(e) => return s.say(format!("{name}: {e}")),
            };
            if crate::setup::is_one(&bytes) {
                return s.open_setup(&name, bytes, tx);
            }
            match import::any(&name, &bytes) {
                Ok(found) => s.offer_import(found, tx),
                Err(e) => s.say(format!("{name}: {e}")),
            }
        });
    }

    /// Reads PuTTY's sessions from where it keeps them on this PC.
    pub fn import_putty(&mut self, tx: &mut Tx) {
        #[cfg(windows)]
        match import::saved_putty() {
            Ok(found) => self.offer_import(found, tx),
            Err(e) => self.say(tf!("Reading PuTTY sessions failed. {e}", e)),
        }
        #[cfg(not(windows))]
        self.pick_import(tx);
    }

    /// What to add when the hosts were exported.
    pub fn not_exported(&self) -> String {
        match self.library.problems().len() {
            0 => String::new(),
            1 => t(", excluding 1 invalid").into(),
            n => tf!(", excluding {n} invalid", n),
        }
    }

    pub fn export_hosts(&mut self, tx: &mut Tx) {
        let options = FileDialogOptions {
            title: t("Export hosts").into(),
            file_name: Some("hosts.csv".into()),
            ..Default::default()
        };
        tx.save_file(options, |s: &mut Window, picked, _| match picked {
            Ok(Some(path)) => {
                // With the mark that tells Excel which letters these are.
                let table = format!("\u{feff}{}", import::export(&s.library));
                match std::fs::write(&path, table) {
                    Ok(()) => {
                        let missing = s.not_exported();
                        s.say(tf!(
                            "Hosts exported to {path}{missing}",
                            path = path.display(),
                            missing
                        ));
                    }
                    Err(e) => s.say(format!("{}: {e}", path.display())),
                }
            }
            Ok(None) => {}
            Err(e) => s.say(tf!("File dialog failed. {e}", e)),
        });
    }

    pub fn import_ssh_config(&mut self, tx: &mut Tx) {
        let Some(path) = std::env::home_dir().map(|h| h.join(".ssh").join("config")) else {
            return;
        };
        match import::ssh_config_file(&path) {
            Ok(found) => self.offer_import(found, tx),
            Err(e) => self.say(format!("{}: {e}", path.display())),
        }
    }

    pub fn offer_import(&mut self, found: import::Imported, tx: &mut Tx) {
        let known = |h: &Host| {
            let same =
                |o: &Host| (o.title(), o.target(), &o.folder) == (h.title(), h.target(), &h.folder);
            self.library.hosts().iter().any(same)
        };
        let all = found.hosts.len();
        let new = found.hosts.into_iter().filter(|h| !known(h));
        let (risky, new): (Vec<Host>, Vec<Host>) =
            new.partition(|h| self.library.takes_over(h.title()));
        let mut words = String::from(t("Passwords are not imported."));
        let here = all - new.len() - risky.len();
        if here > 0 {
            words.push_str(&tf!(" {here} already in the list.", here));
        }
        if !risky.is_empty() {
            let names: Vec<&str> = risky.iter().map(Host::title).collect();
            words.push_str(&tf!(
                " Skipped, existing hosts would route through them: {names}.",
                names = names.join(t(", "))
            ));
        }
        if !found.skipped.is_empty() {
            // A vault has many entries that are no hosts, more than a dialog can list.
            const NAMED: usize = 12;
            let mut names = found.skipped[..found.skipped.len().min(NAMED)].join(t(", "));
            if let Some(more) = found.skipped.len().checked_sub(NAMED + 1) {
                names.push_str(&tf!(" and {more} more", more = more + 1));
            }
            words.push_str(&tf!(" Skipped, unsupported: {names}.", names));
        }
        if found.keys_elsewhere > 0 {
            let which = match found.keys_elsewhere {
                1 => t("1 key file on a network path skipped").to_owned(),
                n => tf!("{n} key files on network paths skipped", n),
            };
            words.push_str(&tf!(
                " {which}: opening it could leak the Windows password.",
                which
            ));
        }
        if !found.ignored.is_empty() {
            let names: Vec<&str> = found.ignored.iter().copied().collect();
            words.push_str(&tf!(
                " Unsupported settings not imported: {names}.",
                names = names.join(t(", "))
            ));
        }
        let ports = new.iter().flat_map(|host| {
            let line = move |p: &Forward| match p.is_anywhere() {
                true => tf!(
                    "{host}: {port} leads anywhere (socks)",
                    host = host.title(),
                    port = p.here
                ),
                false => tf!(
                    "{host}: {port} leads to {target}",
                    host = host.title(),
                    port = p.here,
                    target = p.target()
                ),
            };
            host.ports.iter().map(line)
        });
        let ports = ports.collect::<Vec<_>>().join("\n");
        if !ports.is_empty() {
            words.push_str(t(" Local ports opened on connect:"));
        }
        if found.locked > 0 {
            words.push_str(&tf!(" {n} encrypted entries skipped.", n = found.locked));
        }
        let mut dialog = match new.len() {
            0 => Dialog::message(t("Nothing new to import"), words),
            1 => Dialog::confirm(
                t("Import 1 host?").into(),
                &words,
                t("Import"),
                false,
                Sure::Import(new),
            ),
            n => Dialog::confirm(
                tf!("Import {n} hosts?", n),
                &words,
                t("Import"),
                false,
                Sure::Import(new),
            ),
        };
        if let Dialog::Confirm(confirm) = &mut dialog {
            confirm.quote = ports;
        }
        self.show(dialog, tx);
    }

    // Answers

    fn answer_prompt(&mut self, tx: &mut Tx) {
        let Some(Dialog::Prompt(prompt)) = &self.dialog else {
            return;
        };
        let name = prompt.edit.text.trim().to_owned();
        // A command, which may have slashes in it, or nothing at all.
        if let Then::ContainerStart(id) = &prompt.then {
            if let Err(reason) = self.set_container_start(&id.clone(), &name) {
                return self.say(reason);
            }
            return self.close_dialog(tx);
        }
        // A slash would put it somewhere else.
        if name.is_empty() || name.contains('/') || name == "." || name == ".." {
            return;
        }
        match prompt.then.clone() {
            Then::Folder(parent) => {
                self.library.add_folder(&format!("{parent}/{name}"));
                self.save_library();
            }
            Then::RenameFolder(path) => {
                let parent = path.rsplit_once('/').map_or("", |(parent, _)| parent);
                self.library.move_folder(&path, &format!("{parent}/{name}"));
                self.sidebar.picks.clear();
                self.save_library();
            }
            Then::RemoteFolder(id) => self.create_remote_folder(id, &name),
            Then::RenameFile(id, path) => self.rename_remote(id, path, &name),
            Then::Permissions(id, paths) => match crate::files::mode_of(&name) {
                Some(mode) => self.set_permissions(id, paths, mode),
                None => {
                    return self.say(t("Octal mode, 3 or 4 digits (e.g. 644)"));
                }
            },
            // Done above.
            Then::ContainerStart(_) => {}
        }
        self.close_dialog(tx);
    }

    fn answer_sudo(&mut self, tx: &mut Tx) {
        let Some(Dialog::Sudo(form)) = &mut self.dialog else {
            return;
        };
        if form.edit.text.is_empty() {
            return;
        }
        let password = Zeroizing::new(std::mem::take(&mut form.edit.text));
        let pane = form.pane;
        self.close_dialog(tx);
        self.files_with_sudo(pane, Sudo::Typed(password));
    }

    fn answer_sure(&mut self, tx: &mut Tx) {
        let Some(Dialog::Confirm(confirm)) = self.dialog.take() else {
            return;
        };
        self.close_dialog(tx);
        match confirm.sure {
            Sure::DeleteHosts(batch) => self.delete_batch(&batch, tx),
            Sure::DeleteTheme(name) => self.delete_theme(&name),
            Sure::DeleteFiles(id, items) => self.delete_remote(id, items),
            Sure::Replace(id, copy) => {
                let how = match confirm.choice {
                    Some((_, true)) => Replace::Keep,
                    _ => Replace::Yes,
                };
                self.copy(id, copy, how);
            }
            Sure::Discard(id) => self.drop_pane(id, tx),
            Sure::End(panes) => panes.into_iter().for_each(|id| self.drop_pane(id, tx)),
            Sure::Overwrite(id) => {
                let keep = confirm.choice.is_some_and(|(_, on)| on);
                self.save_file(id, Some(keep));
            }
            Sure::Paste(panes, text) => self.paste_into(&panes, &text, true),
            Sure::Import(hosts) => {
                let count = hosts.len();
                self.look_at_hosts();
                for host in hosts {
                    self.library.bring(host);
                }
                if !self.save_library() {
                    return;
                }
                self.say(if count == 1 {
                    t("Imported 1 host").into()
                } else {
                    tf!("Imported {count} hosts", count)
                });
            }
            // Closing the last window would ask the same again there.
            Sure::CloseWindow if MAC => tx.quit(),
            Sure::CloseWindow => tx.close_window(),
            Sure::Visit(url) => self.visit(&url, tx),
            Sure::ForgetKey(id) => self.forget_key(id, tx),
            Sure::Clipboard(id) => self.switch_clipboard(id, tx),
            Sure::NewSafe => self.replace_safe(tx),
        }
    }

    /// Asks before the window closes on running sessions.
    pub fn may_close(&mut self, tx: &mut Tx) -> bool {
        let (live, unsaved) = (self.live_panes(), self.unsaved_panes());
        let copies = self.copies();
        let title = match (unsaved, live) {
            (0, _) if copies > 0 => tf!("Quit {NAME} and cancel copies?", NAME),
            (0, 0) => return true,
            (0, 1) => tf!("Quit {NAME} and end 1 session?", NAME),
            (0, n) => tf!("Quit {NAME} and end {n} sessions?", NAME, n),
            (1, _) => tf!("Quit {NAME} without saving 1 file?", NAME),
            (n, _) => tf!("Quit {NAME} without saving {n} files?", NAME, n),
        };
        let words = match unsaved {
            0 if copies > 0 => t("Copies will be incomplete."),
            0 => t("Running programs stop."),
            _ => t("Unsaved changes will be lost."),
        };
        self.show(
            Dialog::confirm(title, words, t("Close"), true, Sure::CloseWindow),
            tx,
        );
        false
    }

    /// Answers the first question: with what was typed, or by turning it down.
    pub fn answer(&mut self, yes: bool, tx: &mut Tx) {
        if yes && !self.may_answer() {
            return;
        }
        let Some(question) = self.questions.pop_front() else {
            return;
        };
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
        let Some(at) = self.questions.iter().position(notice) else {
            return;
        };
        if let Some(said) = said {
            self.questions[at].said = Some(with_links(said));
            return;
        }
        self.questions.remove(at);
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

fn read(path: &std::path::Path) -> std::io::Result<Vec<u8>> {
    if std::fs::metadata(path)?.len() > LARGEST_IMPORT {
        return Err(std::io::Error::other(t("file too large")));
    }
    std::fs::read(path)
}

// Views

pub type Act = fn(&mut Window, &mut Tx);

pub fn view(s: &Window, layer: &mut Vec<El>) {
    let l = s.look();
    match &s.dialog {
        Some(Dialog::Message {
            title,
            words,
            quote: said,
        }) => {
            s.frame(title, 460.0, Window::close_dialog)
                .child(said_with(l, words, said))
                .footer(buttons(vec![
                    primary(l, t("Close"), false, Window::close_dialog).key(s.first()),
                ]))
                .build(&l.kit, layer);
        }
        Some(Dialog::Prompt(prompt)) => {
            let input = TextInput::new(&prompt.edit)
                .label(prompt.label.as_str())
                .on_edit_opt(|s: &mut Window| match &mut s.dialog {
                    Some(Dialog::Prompt(p)) => Some(&mut p.edit),
                    _ => None,
                })
                .on_submit(Window::answer_prompt)
                .build(&l.kit)
                .key(s.first());
            s.frame(&prompt.title, 380.0, Window::close_dialog)
                .child(labelled(l, &prompt.label, input))
                .footer(buttons(vec![
                    cancel(l, Window::close_dialog),
                    primary(l, prompt.button, false, Window::answer_prompt),
                ]))
                .build(&l.kit, layer);
        }
        Some(Dialog::Confirm(confirm)) => {
            let mut dialog = s.frame(&confirm.title, 420.0, Window::close_dialog);
            dialog = dialog.child(said_with(l, &confirm.words, &confirm.quote));
            if let Some((words, on)) = confirm.choice {
                let switch = Switch::new(on)
                    .label(words)
                    .hide_label()
                    .on_toggle(|s: &mut Window| {
                        if let Some(Dialog::Confirm(confirm)) = &mut s.dialog
                            && let Some((_, on)) = &mut confirm.choice
                        {
                            *on = !*on;
                        }
                    })
                    .build(&l.kit);
                let words = text(words).font(BODY).color(l.text).grow(1.0);
                let line = row().w_full().pt(6.0).gap(12.0).items_center();
                dialog = dialog.child(line.child(words).child(switch));
            }
            let mut no = cancel(l, Window::close_dialog);
            let mut yes = primary(l, &confirm.button, confirm.danger, Window::answer_sure);
            // Enter is pressed without reading, so it never destroys anything.
            match confirm.danger {
                true => no = no.key(s.first()),
                false => yes = yes.key(s.first()),
            }
            dialog.footer(buttons(vec![no, yes])).build(&l.kit, layer);
        }
        Some(Dialog::Host(form)) => host_form(s, l, form, layer),
        Some(Dialog::Settings) => settings(s, l, layer),
        Some(Dialog::Hotkeys(sheet)) => crate::cheatsheet::view(s, l, sheet, layer),
        Some(Dialog::Updates) => crate::update::view(s, l, layer),
        Some(Dialog::Disks(id)) => crate::usage::disks(s, l, *id, layer),
        Some(Dialog::Versions(of)) => crate::versions::view(s, l, *of, layer),
        Some(Dialog::Ports(form)) => crate::ports::view(s, l, form, layer),
        Some(Dialog::Safe(form)) => crate::safe::view(s, l, form, layer),
        Some(Dialog::Setup(form)) => crate::setup::view(s, l, form, layer),
        Some(Dialog::Offer(offer)) => crate::offer::view(s, l, offer, layer),
        Some(Dialog::Tags(form)) => crate::tags::view(s, l, form, layer),
        Some(Dialog::Sudo(form)) => {
            let input = TextInput::new(&form.edit)
                .label(t("Password"))
                .on_edit_opt(|s: &mut Window| match &mut s.dialog {
                    Some(Dialog::Sudo(form)) => Some(&mut form.edit),
                    _ => None,
                })
                .on_submit(Window::answer_sudo)
                .secure()
                .build(&l.kit)
                .key(s.first());
            let mut body = col()
                .w_full()
                .gap(14.0)
                .child(paragraph(l, &form.words))
                .child(labelled(l, t("Password"), input));
            if let Some(error) = &form.error {
                let error = text(error.as_str()).font(BODY).color(l.prod).wrap();
                body = body.child(error.role("alert"));
            }
            s.frame(t("Open files with sudo"), 400.0, Window::close_dialog)
                .child(body)
                .footer(buttons(vec![
                    cancel(l, Window::close_dialog),
                    primary(l, t("Open"), false, Window::answer_sudo),
                ]))
                .build(&l.kit, layer);
        }
        None => {
            if let Some(question) = s.questions.front() {
                ask(s, l, question, layer);
            }
        }
    }
}

pub fn buttons(buttons: Vec<El>) -> El {
    row().w_full().gap(8.0).justify_end().children(buttons)
}

pub fn cancel(l: &Look, act: Act) -> El {
    Button::new(t("Cancel"))
        .variant(ButtonVariant::Ghost)
        .on_press(act)
        .build(&l.kit)
}

pub fn primary(l: &Look, label: &str, danger: bool, act: Act) -> El {
    let variant = if danger {
        ButtonVariant::Danger
    } else {
        ButtonVariant::Contrast
    };
    Button::new(label)
        .variant(variant)
        .on_press(act)
        .build(&l.kit)
}

pub fn paragraph(l: &Look, words: &str) -> El {
    let words = text(words).font(BODY).color(l.muted);
    // The name of a server can be longer than a line.
    words.wrap_anywhere().w_full()
}

/// Words, and below them something as it is. Either can be empty.
fn said_with(l: &Look, words: &str, said: &str) -> El {
    col()
        .w_full()
        .gap(12.0)
        .children((!words.is_empty()).then(|| paragraph(l, words)))
        .children((!said.is_empty()).then(|| quote(l, said)))
}

pub fn quote(l: &Look, words: &str) -> El {
    quote_with(l, words, &[])
}

/// The same, with web addresses in it to press.
pub fn quote_with(l: &Look, words: &str, links: &[Range<usize>]) -> El {
    let mono = TextStyle::new(12.0, 400.0).mono();
    let spans = links.iter().map(|at| {
        let span = Span::new(at.start, at.end);
        span.color(l.accent).underline(l.accent)
    });
    let mut said = rich(words, spans.collect())
        .font(mono)
        .color(l.text)
        .wrap_anywhere()
        .selectable(true);
    for at in links {
        said = said.link(TextLink::new(at.clone(), &words[at.clone()]));
    }
    col()
        .w_full()
        .max_h(180.0)
        .padding(10.0)
        .radius(7.0)
        .fill(l.hover)
        .child(said.on_link(|s: &mut Window, url: &str, tx| {
            s.show(Dialog::servers_link(url), tx);
        }))
        .key("quote")
        .scroll(rune::ScrollSpec::default())
        .scroll_bar(&l.kit)
}

pub fn labelled(l: &Look, label: &str, control: El) -> El {
    col()
        .w_full()
        .gap(5.0)
        .child(text(label).font(SMALL).color(l.muted))
        .child(control.w_full())
}

pub fn pick_key_file(tx: &mut Tx) {
    let directory = std::env::home_dir()
        .map(|h| h.join(".ssh"))
        .filter(|d| d.is_dir());
    let options = FileDialogOptions {
        title: t("Key file").into(),
        directory,
        ..Default::default()
    };
    tx.open_file(options, |s: &mut Window, picked, _| {
        if let (Ok(Some(path)), Some(form)) = (picked, s.host_form()) {
            form.key_file = field(&path.to_string_lossy());
        }
    });
}

fn host_form(s: &Window, l: &'static Look, form: &HostForm, layer: &mut Vec<El>) {
    const ALL: [Protocol; 3] = [Protocol::Ssh, Protocol::Rdp, Protocol::Vnc];
    const NAMES: [&str; 3] = ["SSH", "RDP", "VNC"];
    let is = |protocol: &Protocol| *protocol == form.host.protocol;
    // Nothing on a Mac shows a remote desktop yet. An imported one stays what it is.
    let (kinds, names) = match MAC && !is(&Protocol::Rdp) {
        true => (
            [Protocol::Ssh, Protocol::Vnc].as_slice(),
            ["SSH", "VNC"].as_slice(),
        ),
        false => (ALL.as_slice(), NAMES.as_slice()),
    };
    let (ssh, vnc) = (is(&Protocol::Ssh), is(&Protocol::Vnc));
    let input =
        |edit: &TextEdit, label: &str, hint: &str, of: fn(&mut HostForm) -> &mut TextEdit| {
            TextInput::new(edit)
                .label(label)
                .placeholder(hint)
                .on_edit_opt(move |s: &mut Window| match &mut s.dialog {
                    Some(Dialog::Host(form)) => Some(of(form)),
                    _ => None,
                })
                .on_submit(Window::save_host)
                .build(&l.kit)
        };
    let mut names = names.to_vec();
    names.extend(form.is_new.then_some(t("Local")));
    let kind = match form.local {
        true => Some(kinds.len()),
        false => kinds.iter().position(is),
    };
    let protocols = SegmentedControl::new(&names, kind)
        .label(t("Kind"))
        .fit()
        .on_pick(|s: &mut Window, at, _| {
            if let Some(Dialog::Host(form)) = &mut s.dialog {
                form.local = at == kinds.len();
                form.host.protocol = kinds.get(at).copied().unwrap_or(form.host.protocol);
            }
        })
        .build(&l.kit);
    if form.local {
        let body = col().w_full().gap(14.0).child(protocols);
        s.frame(t("New host"), 460.0, Window::close_dialog)
            .child(body.child(crate::shells::choice(s, l)))
            .footer(buttons(vec![
                primary(l, t("Done"), false, Window::close_dialog).key(s.first()),
            ]))
            .build(&l.kit, layer);
        return;
    }
    let chip = |key: String, label: &str, ink: rune::Color, on: bool| {
        let words = text(label)
            .font(SMALL)
            .color(if on { ink } else { l.muted });
        let chip = row()
            .key(key)
            .h(26.0)
            .px(10.0)
            .items_center()
            .radius(13.0)
            .focusable(true)
            .child(words.truncate().max_w(180.0));
        match on {
            true => chip.fill(ink.alpha(0.16)),
            false => chip.fill(l.hover).hover_fill(l.active),
        }
    };
    let tag = |key: String, label: &str, name: &str, ink: rune::Color| {
        let (on, name) = (form.host.tag == name, name.to_owned());
        chip(key, label, ink, on)
            .role("radio")
            .checked(on)
            .on_press(move |s: &mut Window| {
                if let Some(form) = s.host_form() {
                    form.host.tag.clone_from(&name);
                }
            })
    };
    let each = s.library.tags().iter().enumerate();
    let each = each.map(|(at, t)| tag(format!("tag-{at}"), &t.name, &t.name, l.tag(t.color)));
    let edit = chip("edit-tags".into(), t("Edit…"), l.muted, false)
        .role("button")
        .on_press(Window::show_tags);
    let tags = row()
        .flex_wrap()
        .gap(6.0)
        .child(tag("no-tag".into(), t("None"), "", l.muted))
        .children(each)
        .child(edit);
    let pair = |left: El, right: El| {
        let half = |e: El| col().flex_basis(0.0).grow(1.0).min_w(0.0).child(e);
        row()
            .w_full()
            .gap(12.0)
            .items_start()
            .child(half(left))
            .child(half(right))
    };
    let port = form.host.protocol.default_port().to_string();
    let mut body = col()
        .w_full()
        .gap(14.0)
        .child(protocols)
        .child(
            row()
                .w_full()
                .gap(12.0)
                .child(
                    col().grow(1.0).min_w(0.0).child(labelled(
                        l,
                        t("Address"),
                        input(&form.address, t("Address"), t("Hostname or IP"), |f| {
                            &mut f.address
                        })
                        .key(s.first()),
                    )),
                )
                .child(col().w(84.0).child(labelled(
                    l,
                    t("Port"),
                    input(&form.port, t("Port"), &port, |f| &mut f.port),
                ))),
        )
        .child(pair(
            labelled(
                l,
                t("Name"),
                input(&form.name, t("Name"), t("Same as address"), |f| &mut f.name),
            ),
            labelled(
                l,
                t("Folder"),
                input(&form.folder, t("Folder"), t("Work/Web servers"), |f| {
                    &mut f.folder
                }),
            ),
        ));
    let choice = identity::field(s, l, form, layer);
    body = body.child(labelled(l, t("Identity"), choice));
    // An account brings its own. VNC knows none, but the SSH connection to that computer does.
    if vnc {
        if form.jump.text.trim().is_empty() {
            let user = input(&form.user, t("SSH user"), t("Prompt"), |f| &mut f.user);
            body = body.child(labelled(l, t("SSH user"), user));
        }
    } else if !form.sign.is_account() {
        let user = input(&form.user, t("User"), t("Prompt"), |f| &mut f.user);
        body = body.child(labelled(l, t("User"), user));
    }
    if ssh && form.sign == SignIn::KeyFile {
        let pick = Button::new(t("Choose…"))
            .variant(ButtonVariant::Neutral)
            .on_press(|_: &mut Window, tx: &mut Tx| pick_key_file(tx))
            .build(&l.kit);
        let key = input(&form.key_file, t("Key file"), "", |f| &mut f.key_file);
        let line = row()
            .gap(8.0)
            .items_center()
            .child(col().grow(1.0).min_w(0.0).child(key.w_full()))
            .child(pick);
        body = body.child(labelled(l, t("Key file"), line));
    }
    if ssh || vnc {
        let hint = match vnc {
            true => t("This host, or another host's name"),
            false => t("Another host's name, or user@gateway"),
        };
        let jump = input(&form.jump, t("Jump host"), hint, |f| &mut f.jump);
        body = body.child(labelled(l, t("Jump host"), jump));
    }
    if vnc {
        body = body.child(paragraph(l, &crate::desktop::advice()));
    }
    body = body.child(labelled(l, t("Tag"), tags));
    // Example pictures are made on a system without.
    if ssh && (tty_x11::is_here() || cfg!(feature = "demo")) {
        const WORDS: &str = later("X11 forwarding");
        let switch = Switch::new(form.host.x11)
            .label(t(WORDS))
            .hide_label()
            .on_toggle(|s: &mut Window| {
                if let Some(form) = s.host_form() {
                    form.host.x11 = !form.host.x11;
                }
            })
            .build(&l.kit);
        let words = text(t(WORDS)).font(BODY).color(l.text).grow(1.0);
        let line = row().w_full().gap(12.0).items_center();
        body = body.child(line.child(words).child(switch));
    }
    // Example pictures are made on a system without.
    if is(&Protocol::Rdp) && (tty_rdp::is_here() || cfg!(feature = "demo")) {
        let own = Switch::new(form.host.own_window)
            .label(t("Open in separate window"))
            .hide_label()
            .on_toggle(|s: &mut Window| {
                if let Some(form) = s.host_form() {
                    form.host.own_window = !form.host.own_window;
                }
            })
            .build(&l.kit);
        if !form.host.own_window {
            let share = Switch::new(!form.host.own_clipboard)
                .label(t("Clipboard sharing"))
                .hide_label()
                .on_toggle(|s: &mut Window| {
                    if let Some(form) = s.host_form() {
                        form.host.own_clipboard = !form.host.own_clipboard;
                    }
                })
                .build(&l.kit);
            let about = t(crate::rdp::CLIPBOARD);
            body = body.child(setting(l, t("Clipboard sharing"), about, share));
        }
        let about = "";
        body = body.child(setting(l, t("Open in separate window"), about, own));
    }
    if ssh && !form.more {
        let more = Button::new(t("More…"))
            .variant(ButtonVariant::Ghost)
            .on_press(|s: &mut Window, tx: &mut Tx| {
                if let Some(Dialog::Host(form)) = &mut s.dialog {
                    form.more = true;
                    // The button goes away. Without this the keyboard is at the one that closes.
                    tx.focus_when_shown(STARTUP, false);
                }
            })
            .build(&l.kit);
        body = body.child(row().child(more));
    } else if ssh {
        let start = input(&form.start, t("Startup command"), "sudo -i", |f| {
            &mut f.start
        })
        .key(STARTUP);
        let outdated = Switch::new(form.host.outdated)
            .label(t("Allow outdated encryption"))
            .hide_label()
            .on_toggle(|s: &mut Window| {
                if let Some(Dialog::Host(form)) = &mut s.dialog {
                    form.host.outdated = !form.host.outdated;
                }
            })
            .build(&l.kit);
        let words = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(
                text(t("Allow outdated encryption"))
                    .font(BODY)
                    .color(l.text),
            )
            .child(
                text(t(
                    "Legacy devices only. Weak encryption can be intercepted.",
                ))
                .font(SMALL)
                .color(l.muted)
                .wrap(),
            );
        let line = row().w_full().gap(16.0).items_center();
        body = body
            .child(labelled(l, t("Startup command"), start))
            .child(line.child(words).child(outdated));
    }
    if let Some(error) = &form.error {
        body = body.child(
            text(error.as_str())
                .font(BODY)
                .color(l.prod)
                .wrap()
                .role("alert"),
        );
    }
    let title = if form.host.id == HostId(0) {
        t("New host")
    } else {
        t("Edit host")
    };
    s.frame(title, 460.0, Window::close_dialog)
        .child(body)
        .footer(buttons(vec![
            cancel(l, Window::close_dialog),
            primary(l, t("Save"), false, Window::save_host),
        ]))
        .build(&l.kit, layer);
}

fn ask(s: &Window, l: &'static Look, question: &Question, layer: &mut Vec<El>) {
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
                .child(said_with(l, &words, fingerprint))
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

/// A line with a name, what it is about, and what to set it with.
pub fn setting(l: &Look, label: &str, about: &str, control: El) -> El {
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(text(label).font(STRONG).color(l.text));
    let words = match about {
        "" => words,
        _ => words.child(text(about).font(SMALL).color(l.muted).wrap()),
    };
    row()
        .w_full()
        .min_h(36.0)
        .gap(16.0)
        .items_center()
        .child(words)
        .child(control)
}

/// What the settings are sorted into.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    Look,
    Terminal,
    Sessions,
    Hosts,
    Files,
    App,
}

impl Page {
    pub const ALL: [Page; 6] = [
        Page::Look,
        Page::Terminal,
        Page::Sessions,
        Page::Hosts,
        Page::Files,
        Page::App,
    ];

    fn name(self) -> &'static str {
        match self {
            Page::Look => t("Display"),
            Page::Terminal => t("Terminal"),
            Page::Sessions => t("Sessions"),
            Page::Hosts => t("Hosts"),
            Page::Files => t("Files"),
            Page::App => t("General"),
        }
    }
}

/// Room for the longest page.
const PAGE_HEIGHT: f32 = 354.0;

fn settings(s: &Window, l: &'static Look, layer: &mut Vec<El>) {
    let line = |label: &str, about: &str, control: El| setting(l, label, about, control);
    let looks = [Appearance::System, Appearance::Light, Appearance::Dark];
    let look_at = looks.iter().position(|a| *a == s.settings.appearance);
    let appearance = SegmentedControl::new(&[t("System"), t("Light"), t("Dark")], look_at)
        .label(t("Mode"))
        .fit()
        .on_pick(move |s: &mut Window, at, tx| s.set_appearance(looks[at], tx))
        .build(&l.kit);
    let theme = row()
        .key("theme")
        .h(28.0)
        .px(6.0)
        .gap(8.0)
        .items_center()
        .radius(14.0)
        .fill(l.hover)
        .hover_fill(l.active)
        .role("button")
        .label(t("Choose a theme"))
        .child(crate::themes::sample(l, s.theme()))
        .child(
            text(s.theme().name.as_str())
                .font(BODY)
                .color(l.text)
                .truncate()
                .max_w(180.0),
        )
        .child(icon(&icons::CHEVRON_RIGHT, 13.0).color(l.muted))
        .on_press(|s: &mut Window, tx: &mut Tx| s.act(Action::Theme, tx));
    let edit = icon_button(l, "theme-edit", &icons::PENCIL, t("Edit theme"))
        .on_press(|s: &mut Window, tx: &mut Tx| s.act(Action::EditTheme, tx));
    let theme = row().gap(4.0).items_center().child(edit).child(theme);
    let at = Grays::ALL.iter().position(|g| *g == s.settings.grays);
    let grays = crate::look::is_default(s.theme()).then(|| {
        SegmentedControl::new(&[t("Neutral"), t("Green"), t("Cool"), t("Warm")], at)
            .label(t("Tone"))
            .fit()
            .on_pick(move |s: &mut Window, at, _| s.set_grays(Grays::ALL[at]))
            .build(&l.kit)
    });
    let glasses = [Glass::Off, Glass::Light, Glass::Strong];
    let glass_at = glasses.iter().position(|g| *g == s.settings.glass);
    let glass = SegmentedControl::new(
        &[t("Off"), t_in("strength", "Light"), t("Strong")],
        glass_at,
    )
    .label(t("Transparency"))
    .fit()
    .on_pick(move |s: &mut Window, at, tx| s.set_glass(glasses[at], tx))
    .build(&l.kit);
    let step = |key: &'static str, label: &str, by: f32| {
        el().key(key)
            .size(26.0, 26.0)
            .center()
            .radius(13.0)
            .fill(l.hover)
            .hover_fill(l.active)
            .role("button")
            .label(if by > 0.0 { t("Larger") } else { t("Smaller") })
            .child(text(label).font(STRONG).color(l.text))
            .on_press(move |s: &mut Window| s.set_font_size(s.settings.font_size + by))
    };
    let size = row()
        .gap(8.0)
        .items_center()
        .child(step("smaller", "−", -1.0))
        .child(
            text(format!("{:.0}", s.settings.font_size))
                .font(BODY)
                .color(l.text)
                .w(22.0)
                .center(),
        )
        .child(step("larger", "+", 1.0));
    let font = row()
        .key("font")
        .h(28.0)
        .px(10.0)
        .gap(6.0)
        .items_center()
        .radius(14.0)
        .fill(l.hover)
        .hover_fill(l.active)
        .role("button")
        .label(t("Terminal font"))
        .child(
            text(s.font())
                .font(BODY)
                .color(l.text)
                .truncate()
                .max_w(240.0),
        )
        .child(icon(&icons::CHEVRON_RIGHT, 13.0).color(l.muted))
        .on_press(|s: &mut Window, tx: &mut Tx| s.act(Action::Font, tx));
    let sizes = [8, 24, 100, 500];
    let size_at = sizes.iter().position(|m| *m == s.settings.scrollback);
    let scrollback = SegmentedControl::new(&["8 MB", "24 MB", "100 MB", "500 MB"], size_at)
        .label(t("Scrollback"))
        .fit()
        .on_pick(move |s: &mut Window, at, _| {
            s.settings.scrollback = sizes[at];
            s.save_settings();
        })
        .build(&l.kit);
    let switch = |on: bool, label: &str, set: fn(&mut Window)| {
        Switch::new(on)
            .label(label)
            .hide_label()
            .on_toggle(move |s: &mut Window| {
                set(s);
                s.save_settings();
            })
            .build(&l.kit)
    };
    let frames = switch(s.settings.frame_prod, t("Production frame"), |s| {
        s.settings.frame_prod = !s.settings.frame_prod
    });
    let sure = switch(
        s.settings.confirm_prod,
        t("Confirm closing on production hosts"),
        |s| s.settings.confirm_prod = !s.settings.confirm_prod,
    );
    let copies = switch(s.settings.copy_on_select, t("Select to copy"), |s| {
        s.settings.copy_on_select = !s.settings.copy_on_select;
    });
    let asks = switch(
        s.settings.confirm_multiline_paste,
        t("Confirm multi-line paste"),
        |s| {
            s.settings.confirm_multiline_paste = !s.settings.confirm_multiline_paste;
        },
    );
    let right = switch(
        s.settings.right_click_pastes,
        t("Right click to copy and paste"),
        |s| s.settings.right_click_pastes = !s.settings.right_click_pastes,
    );
    let plain = switch(s.settings.plain_copy, t("Force Ctrl+C copy"), |s| {
        s.settings.plain_copy = !s.settings.plain_copy;
    });
    let again = switch(s.settings.reconnect, t("Reconnect automatically"), |s| {
        s.settings.reconnect = !s.settings.reconnect;
    });
    let reopen = switch(s.settings.reopen, t("Restore tabs at start"), |s| {
        s.settings.reopen = !s.settings.reopen;
        s.remember_tabs();
    });
    let logs = switch(s.settings.log_sessions, t("Session logging"), |s| {
        s.settings.log_sessions = !s.settings.log_sessions;
    });
    let logs_go = match crate::sessions::logs() {
        Some(folder) => tf!("Plain text, in {folder}", folder = folder.display()),
        None => String::new(),
    };
    let checks = switch(s.settings.check_hosts, t("Reachability check"), |s| {
        s.settings.check_hosts = !s.settings.check_hosts;
        s.check_hosts();
    });
    let looks = switch(
        s.settings.look_for_guests,
        t("Detect containers and VMs"),
        |s| s.settings.look_for_guests = !s.settings.look_for_guests,
    );
    let colors = switch(s.settings.colored_icons, t("Coloured system icons"), |s| {
        s.settings.colored_icons = !s.settings.colored_icons;
    });
    let usage = switch(s.settings.show_usage, t("Monitoring"), |s| {
        s.toggle_usage();
    });
    let news = switch(
        s.settings.look_for_updates,
        t("Look for updates every day"),
        |s| s.settings.look_for_updates = !s.settings.look_for_updates,
    );
    let after = switch(
        s.settings.files_after_connect,
        t("Show files on connect"),
        |s| s.settings.files_after_connect = !s.settings.files_after_connect,
    );
    let follow = switch(
        s.settings.files_follow,
        t("Files follow terminal folder"),
        |s| {
            s.settings.files_follow = !s.settings.files_follow;
        },
    );
    let sudo = switch(s.settings.files_follow_sudo, t("Files follow sudo"), |s| {
        s.settings.files_follow_sudo = !s.settings.files_follow_sudo;
        s.settle_sudo();
    });
    let old_files = switch(s.settings.leave_backups, t("Keep .bak on save"), |s| {
        s.settings.leave_backups = !s.settings.leave_backups;
    });
    let kinds = [EditorKeys::Normal, EditorKeys::Vim, EditorKeys::Nano];
    let kind = kinds.iter().position(|k| *k == s.settings.editor_keys);
    let keys = SegmentedControl::new(&[t("Normal"), "Vim", "nano"], kind)
        .label(t("Editor keys"))
        .fit()
        .on_pick(move |s: &mut Window, at, _| {
            s.settings.editor_keys = kinds[at];
            s.save_settings();
        })
        .build(&l.kit);
    let minutes = [5, 15, 60];
    let lock_at = minutes.iter().position(|m| *m == s.settings.lock_after);
    let locks = SegmentedControl::new(&[t("5 min"), t("15 min"), t("1 hour")], lock_at)
        .label(t("Auto-lock password safe"))
        .fit()
        .on_pick(move |s: &mut Window, at, _| {
            s.settings.lock_after = minutes[at];
            s.save_settings();
        })
        .build(&l.kit);
    let ask_master = switch(
        s.settings.ask_master,
        t("Master password at every start"),
        |s| {
            s.settings.ask_master = !s.settings.ask_master;
            s.settle_memory();
        },
    );
    let used = s.default_shell().map(|shell| shell.name);
    let shells = col()
        .w_full()
        .gap(1.0)
        .children(s.shells.iter().map(|shell| {
            let on = used.as_ref() == Some(&shell.name);
            let name = shell.name.clone();
            let mark = crate::shells::symbol(shell);
            let plain = if on { l.accent } else { l.faint };
            row()
                .key(format!("use-{name}"))
                .w_full()
                .h(28.0)
                .px(8.0)
                .gap(9.0)
                .items_center()
                .radius(6.0)
                .hover_fill(l.hover)
                .cursor(Cursor::Default)
                .role("radio")
                .checked(on)
                .child(icon(mark, 14.0).color(crate::logos::ink(s, mark, Under::Card, plain)))
                .child(
                    text(name.as_str())
                        .font(BODY)
                        .color(if on { l.text } else { l.muted })
                        .grow(1.0),
                )
                .children(on.then(|| text(t("In use")).font(SMALL).color(l.accent)))
                .on_press(move |s: &mut Window| {
                    s.settings.shell.clone_from(&name);
                    s.save_settings();
                })
        }));
    let pill = |label: &str| {
        row()
            .key(label)
            .h(28.0)
            .px(12.0)
            .items_center()
            .radius(14.0)
            .fill(l.hover)
            .hover_fill(l.active)
            .role("button")
            .child(text(label).font(BODY).color(l.text))
    };
    let act = |label: &str, action: Action| {
        pill(label).on_press(move |s: &mut Window, tx: &mut Tx| s.act(action, tx))
    };
    let tags = pill(t("Edit…")).on_press(Window::show_tags);
    let hotkeys = pill(t("Edit…")).on_press(Window::show_hotkeys);
    let setup = row()
        .gap(8.0)
        .child(act(t("Import…"), Action::Import))
        .child(act(t("Export…"), Action::ExportSetup));
    let updates = crate::update::setting(s, l).map(|button| {
        let news = line(
            t("Look for updates every day"),
            t("Asks GitHub. Nothing is installed until you say so."),
            news,
        );
        [line(t("Updates"), &crate::update::about(), button), news]
    });
    let mut rows: Vec<El> = Vec::new();
    match s.settings_page {
        Page::Look => {
            rows.push(line(t("Mode"), "", appearance));
            rows.push(line(t("Theme"), "", theme));
            rows.push(line(t("Accent colour"), "", crate::themes::accents(s, l)));
            rows.extend(grays.map(|grays| line(t("Tone"), "", grays)));
            rows.push(line(t("Transparency"), "", glass));
            rows.push(line(t("Coloured system icons"), "", colors));
            rows.extend(crate::background::settings(s, l));
        }
        Page::Terminal => {
            rows.push(line(t("Font"), "", font));
            rows.push(line(t("Font size"), "", size));
            rows.push(line(
                t("Scrollback"),
                t("Memory per new terminal"),
                scrollback,
            ));
            rows.push(line(t("Select to copy"), "", copies));
            rows.push(line(t("Confirm multi-line paste"), "", asks));
            rows.push(line(
                t("Right click to copy and paste"),
                t("Overrides program mouse input. Shift+right click opens the menu"),
                right,
            ));
            rows.extend((!MAC).then(|| line(t("Force Ctrl+C copy"), t("And Ctrl+V paste"), plain)));
        }
        Page::Sessions => {
            rows.push(line(t("Reconnect automatically"), "", again));
            rows.push(line(t("Restore tabs at start"), "", reopen));
            rows.push(line(t("Session logging"), &logs_go, logs));
            rows.push(
                col()
                    .w_full()
                    .pt(6.0)
                    .gap(4.0)
                    .child(text(t("Default shell")).font(STRONG).color(l.text))
                    .child(shells),
            );
        }
        Page::Hosts => {
            rows.push(line(t("Production frame"), "", frames));
            rows.push(line(t("Confirm closing on production hosts"), "", sure));
            rows.push(line(t("Tags"), "", tags));
            rows.push(line(t("Monitoring"), "", usage));
            rows.push(line(
                t("Reachability check"),
                t("Open folders, at start"),
                checks,
            ));
            rows.push(line(t("Detect containers and VMs"), "", looks));
        }
        Page::Files => {
            rows.push(line(t("Show files on connect"), "", after));
            rows.push(line(t("Files follow terminal folder"), "", follow));
            rows.push(line(
                t("Files follow sudo"),
                t("Opens files as root while the shell is root"),
                sudo,
            ));
            rows.push(line(t("Editor keys"), "", keys));
            rows.push(line(t("Keep .bak on save"), "", old_files));
        }
        Page::App => {
            rows.extend(crate::language::rows(s, l).into_iter().flatten());
            rows.push(line(t("Master password at every start"), "", ask_master));
            if s.settings.ask_master {
                rows.push(line(t("Auto-lock password safe"), "", locks));
            }
            rows.push(line(t("Hotkeys"), "", hotkeys));
            rows.push(line(t("Backup"), "", setup));
            rows.extend(updates.into_iter().flatten());
        }
    }
    let at = Page::ALL.iter().position(|p| *p == s.settings_page);
    let pages = SegmentedControl::new(&Page::ALL.map(Page::name), at)
        .key("settings-pages")
        .label(t("Kinds of settings"))
        .as_tabs()
        .width(None)
        .on_pick(|s: &mut Window, at, _| s.settings_page = Page::ALL[at])
        .build(&l.kit);
    // A fine line between them, as in the hosts list.
    let rows = rows.into_iter().enumerate().flat_map(|(at, row)| {
        let line = (at > 0).then(|| el().w_full().h(1.0).fill(l.line));
        [line, Some(row)]
    });
    let body = col()
        .w_full()
        .gap(14.0)
        .child(pages)
        // As tall for every page, so that nothing moves when turning to another.
        .child(
            col()
                .w_full()
                .min_h(PAGE_HEIGHT)
                .gap(8.0)
                .children(rows.flatten()),
        );
    s.frame(t("Settings"), 540.0, Window::close_dialog)
        .body_scrollable(true)
        .child(body)
        .build(&l.kit, layer);
}

#[cfg(test)]
mod tests {
    use rune::{App, AppSpec, Env, Runtime};
    use tokio::sync::oneshot::{self, Receiver, error::TryRecvError};

    use super::*;
    use crate::layout::Layout;
    use crate::state::{Link, Run, Source};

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
