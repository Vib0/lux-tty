//! Dialogs that ask for one line of text: a name, or the password for sudo.

use tty_lang::{t, tf};

use rune::{El, TextEdit, Tx, col, text};
use rune_kit::TextInput;
use tty_ssh::{RemotePath, Zeroizing};

use crate::dialogs::{Dialog, buttons, cancel, labelled, paragraph, primary};
use crate::guests::GuestId;
use crate::layout::PaneId;
use crate::look::{BODY, Look};
use crate::root::Sudo;
use crate::state::{Window, field};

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

/// The password sudo wants, to show a server's files as root.
pub struct SudoForm {
    pub pane: PaneId,
    words: String,
    edit: TextEdit,
    error: Option<String>,
}

impl Dialog {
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
}

impl Window {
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
}

pub fn view(s: &Window, l: &'static Look, prompt: &Prompt, layer: &mut Vec<El>) {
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

pub fn sudo_view(s: &Window, l: &'static Look, form: &SudoForm, layer: &mut Vec<El>) {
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
