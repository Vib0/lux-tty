//! Questions with yes and no: what is asked before something is done, and doing it.

use tty_lang::{later, t, tf};

use rune::{El, Tx, row, text};
use rune_kit::Switch;
use tty_core::{Host, NAME};
use tty_ssh::{Entry, Kind, RemotePath, Replace};

use crate::dialogs::{Dialog, buttons, cancel, primary, said_with};
use crate::files::Copy;
use crate::keys::MAC;
use crate::layout::PaneId;
use crate::look::{BODY, Look, STRONG};
use crate::picks::Batch;
use crate::state::Window;

pub struct Confirm {
    title: String,
    pub words: String,
    /// Shown as it is, such as text about to be pasted.
    pub quote: String,
    /// A red line in capitals stands over the words.
    warning: bool,
    button: String,
    danger: bool,
    /// Something to switch on or off with it.
    choice: Option<(&'static str, bool)>,
    pub sure: Sure,
}

#[derive(Clone, Debug)]
pub enum Sure {
    DeleteHosts(Batch),
    DeleteTheme(String),
    DeleteSession(String),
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
    /// Upload each save of the external editor at once.
    AutoUpload,
    /// Put a safe aside that nobody can open any more.
    NewSafe,
}

impl Dialog {
    pub fn confirm(title: String, words: &str, button: &str, danger: bool, sure: Sure) -> Dialog {
        let (words, button) = (words.into(), button.into());
        Dialog::Confirm(Box::new(Confirm {
            title,
            words,
            quote: String::new(),
            warning: false,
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

    pub fn delete_session(name: &str) -> Dialog {
        let (title, sure) = (
            tf!("Delete the session {name}?", name),
            Sure::DeleteSession(name.into()),
        );
        Dialog::confirm(title, t("This cannot be undone."), t("Delete"), true, sure)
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

    /// Many editors save by themselves while someone types.
    pub fn auto_upload() -> Dialog {
        let words = t(
            "Turn off autosave in your editor first. Otherwise, unfinished changes go straight to the server.",
        );
        let (title, sure) = (t("Turn on auto-upload?"), Sure::AutoUpload);
        let mut dialog = Dialog::confirm(title.into(), words, t("Turn on"), true, sure);
        if let Dialog::Confirm(confirm) = &mut dialog {
            confirm.warning = true;
        }
        dialog
    }

    /// The same for a file that another program has open, where it may well be saved.
    pub fn not_uploaded(id: PaneId, name: &str) -> Dialog {
        Dialog::confirm(
            tf!("Close {name} without uploading?", name),
            t("Changes that were not uploaded will be lost."),
            t("Close without uploading"),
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
            tf!("{name} changed on disk", name),
            t("Modified after it was opened. Saving overwrites those changes."),
            t("Save anyway"),
            true,
            Sure::Overwrite(id),
        );
        if let Dialog::Confirm(confirm) = &mut dialog {
            confirm.choice = Some((t("Keep version on disk as name.bak"), keeps));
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
            warning: false,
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
            warning: false,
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
            warning: false,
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
    /// `place` says where they are, as a part of a sentence.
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
            "{place}{prod}{inside}. This cannot be undone.",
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
    pub fn answer_sure(&mut self, tx: &mut Tx) {
        let Some(Dialog::Confirm(confirm)) = self.dialog.take() else {
            return;
        };
        self.close_dialog(tx);
        match confirm.sure {
            Sure::DeleteHosts(batch) => self.delete_batch(&batch, tx),
            Sure::DeleteTheme(name) => self.delete_theme(&name),
            Sure::DeleteSession(name) => self.delete_session(&name),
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
            Sure::AutoUpload => {
                self.settings.auto_upload = true;
                self.save_settings();
            }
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
}

pub fn view(s: &Window, l: &'static Look, confirm: &Confirm, layer: &mut Vec<El>) {
    let mut dialog = s.frame(&confirm.title, 420.0, Window::close_dialog);
    if confirm.warning {
        let words = text(t("WARNING: THIS CAN BREAK THINGS"));
        dialog = dialog.child(words.font(STRONG).color(l.prod).w_full().pb(8.0));
    }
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
