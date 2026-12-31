//! Sessions in a shell of this computer that the user saved to open again.

use std::path::PathBuf;

use rune::{Cursor, El, TextEdit, Tx, col, icon, row, text};
use rune_kit::TextInput;
use tty_core::LocalSession;
use tty_core::setup::key_path;
use tty_lang::{t, tf};
use tty_session::{Saved, Shell};

use crate::dialogs::{Dialog, buttons, cancel, labelled, primary};
use crate::logos;
use crate::look::{BODY, Look, SMALL, Under};
use crate::state::{Source, Window, field};

/// Whether a folder is the same however Lux was started. WSL has its own `/` and `~`.
fn is_full(folder: &str) -> bool {
    folder.is_empty()
        || folder.starts_with(['~', '/', '\\'])
        || std::path::Path::new(folder).is_absolute()
}

pub struct SessionForm {
    /// What it was called when the dialog opened. Empty for a new one.
    old: String,
    name: TextEdit,
    /// By name. Empty: the default one.
    shell: String,
    folder: TextEdit,
    start: TextEdit,
    error: Option<String>,
}

impl SessionForm {
    pub fn new(session: &LocalSession) -> SessionForm {
        SessionForm {
            old: session.name.clone(),
            name: field(&session.name),
            shell: session.shell.clone(),
            folder: field(&session.folder),
            start: field(&session.start),
            error: None,
        }
    }
}

/// The shell that a saved session opens, going by the shells there are.
fn resolve(session: &LocalSession, shells: &[Shell], default: Option<Shell>) -> Shell {
    let chosen = match session.shell.as_str() {
        "" => default,
        name => shells.iter().find(|s| s.name == name).cloned(),
    };
    // One that is gone is listed all the same, to be changed, but starts nothing.
    let base = chosen.unwrap_or_else(|| Shell {
        program: PathBuf::new(),
        ..Shell::at("")
    });
    let folder = match session.folder.as_str() {
        // WSL reads `~` as the home of the distribution.
        folder if base.linux().is_some() => folder.to_owned(),
        "" => String::new(),
        "~" => std::env::home_dir().map_or_else(String::new, |home| home.display().to_string()),
        folder => key_path(folder).to_string_lossy().into_owned(),
    };
    Shell {
        name: session.name.clone(),
        saved: Some(Saved {
            folder,
            start: session.start.clone(),
        }),
        ..base
    }
}

impl Window {
    /// Puts the saved sessions after the shells that this computer has.
    pub fn list_sessions(&mut self) {
        self.shells.retain(|shell| shell.saved.is_none());
        let default = self.default_shell();
        let mut names: Vec<String> = self.shells.iter().map(|s| s.name.to_lowercase()).collect();
        for session in &self.settings.local_sessions {
            // The settings file can say anything. A name finds only one.
            let name = session.name.to_lowercase();
            if name.is_empty() || names.contains(&name) {
                continue;
            }
            names.push(name);
            let shell = resolve(session, &self.shells, default.clone());
            self.shells.push(shell);
        }
    }

    pub fn is_session(&self, name: &str) -> bool {
        let mut shells = self.shells.iter();
        shells.any(|s| s.saved.is_some() && s.name == name)
    }

    pub fn new_session(&mut self, tx: &mut Tx) {
        let form = SessionForm::new(&LocalSession::default());
        self.show(Dialog::Session(Box::new(form)), tx);
    }

    pub fn edit_session(&mut self, name: &str, tx: &mut Tx) {
        let mut saved = self.settings.local_sessions.iter();
        if let Some(session) = saved.find(|s| s.name == name) {
            let form = SessionForm::new(session);
            self.show(Dialog::Session(Box::new(form)), tx);
        }
    }

    pub fn ask_delete_session(&mut self, name: &str, tx: &mut Tx) {
        self.show(Dialog::delete_session(name), tx);
    }

    pub fn delete_session(&mut self, name: &str) {
        self.settings.local_sessions.retain(|s| s.name != name);
        self.sidebar.picks.clear();
        self.list_sessions();
        self.save_settings();
    }

    pub fn save_session(&mut self, tx: &mut Tx) {
        let Some(Dialog::Session(form)) = &self.dialog else {
            return;
        };
        let of = |edit: &TextEdit| edit.text.trim().to_owned();
        let session = LocalSession {
            name: of(&form.name),
            shell: form.shell.clone(),
            folder: of(&form.folder),
            start: of(&form.start),
        };
        let old = form.old.clone();
        let lower = session.name.to_lowercase();
        let others = self.shells.iter().filter(|s| s.name != old);
        let error = if session.name.is_empty() {
            Some(t("Name is required"))
        } else if { others }.any(|s| s.name.to_lowercase() == lower) {
            Some(t("Name is in use"))
        } else if !is_full(&session.folder) {
            // Or it would depend on how Lux was started.
            Some(t("Folder must be a full path"))
        } else {
            None
        };
        if let Some(error) = error {
            if let Some(Dialog::Session(form)) = &mut self.dialog {
                form.error = Some(error.into());
            }
            return;
        }
        let saved = &mut self.settings.local_sessions;
        match saved.iter_mut().find(|s| s.name == old) {
            Some(before) => *before = session.clone(),
            None => saved.push(session.clone()),
        }
        self.list_sessions();
        // Tabs that are open take it over: their name now, the rest when they start again.
        let new = self.shells.iter().find(|s| s.name == session.name);
        for pane in self.panes.values_mut() {
            if let Source::Local(shell) = &mut pane.source
                && shell.saved.is_some()
                && shell.name == old
                && let Some(new) = new
            {
                shell.clone_from(new);
            }
        }
        self.save_settings();
        self.remember_tabs();
        self.close_dialog(tx);
    }
}

fn input(
    l: &Look,
    edit: &TextEdit,
    label: &str,
    hint: &str,
    of: fn(&mut Dialog) -> Option<&mut TextEdit>,
    save: fn(&mut Window, &mut Tx),
) -> El {
    TextInput::new(edit)
        .label(label)
        .placeholder(hint)
        .on_edit_opt(move |s: &mut Window| s.dialog.as_mut().and_then(of))
        .on_submit(save)
        .build(&l.kit)
}

fn alert(l: &Look, error: &str) -> El {
    text(error).font(BODY).color(l.prod).wrap().role("alert")
}

/// The shells to choose from, the default one first.
fn shell_choice(s: &Window, l: &'static Look, chosen: &str) -> El {
    let line = |name: String, shown: String, shell: Option<&Shell>| {
        let on = name == chosen;
        let mark = shell.map_or(&crate::icons::TERMINAL, crate::shells::symbol);
        let plain = if on { l.accent } else { l.faint };
        row()
            .key(format!("in-{name}"))
            .w_full()
            .h(28.0)
            .px(8.0)
            .gap(9.0)
            .items_center()
            .radius(6.0)
            .focusable(true)
            .hover_fill(l.hover)
            .cursor(Cursor::Default)
            .role("radio")
            .checked(on)
            .child(icon(mark, 14.0).color(logos::ink(s, mark, Under::Card, plain)))
            .child(
                text(shown)
                    .font(BODY)
                    .color(if on { l.text } else { l.muted })
                    .grow(1.0),
            )
            .children(on.then(|| text("●").font(SMALL).color(l.accent)))
            .on_press(move |s: &mut Window| {
                if let Some(Dialog::Session(form)) = &mut s.dialog {
                    form.shell.clone_from(&name);
                }
            })
    };
    let default = line(String::new(), t("Default shell").to_owned(), None);
    let shells = s.shells.iter().filter(|shell| shell.saved.is_none());
    let shells = shells.map(|shell| line(shell.name.clone(), shell.name.clone(), Some(shell)));
    // A chosen one that is not on this computer stays chosen.
    let gone = !chosen.is_empty() && s.shells.iter().all(|shell| shell.name != chosen);
    let gone = gone.then(|| {
        line(
            chosen.to_owned(),
            tf!("{name} (not found)", name = chosen),
            None,
        )
    });
    col()
        .w_full()
        .gap(1.0)
        .child(default)
        .children(shells)
        .children(gone)
}

pub fn session_view(s: &Window, l: &'static Look, form: &SessionForm, layer: &mut Vec<El>) {
    let name = input(
        l,
        &form.name,
        t("Name"),
        "",
        |d| match d {
            Dialog::Session(f) => Some(&mut f.name),
            _ => None,
        },
        Window::save_session,
    )
    .key(s.first());
    let folder = input(
        l,
        &form.folder,
        t("Folder"),
        t("Home folder"),
        |d| match d {
            Dialog::Session(f) => Some(&mut f.folder),
            _ => None,
        },
        Window::save_session,
    );
    let start = input(
        l,
        &form.start,
        t("Startup command"),
        "",
        |d| match d {
            Dialog::Session(f) => Some(&mut f.start),
            _ => None,
        },
        Window::save_session,
    );
    let body = col()
        .w_full()
        .gap(14.0)
        .child(labelled(l, t("Name"), name))
        .child(
            col()
                .w_full()
                .gap(5.0)
                .child(text(t("Shell")).font(SMALL).color(l.muted))
                .child(shell_choice(s, l, &form.shell)),
        )
        .child(labelled(l, t("Folder"), folder))
        .child(labelled(l, t("Startup command"), start))
        .children(form.error.as_deref().map(|e| alert(l, e)));
    let title = match form.old.is_empty() {
        true => t("New local session"),
        false => t("Edit local session"),
    };
    s.frame(title, 460.0, Window::close_dialog)
        .child(body)
        .footer(buttons(vec![
            cancel(l, Window::close_dialog),
            primary(l, t("Save"), false, Window::save_session),
        ]))
        .build(&l.kit, layer);
}
