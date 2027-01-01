//! A light editor for text files on a server.

use std::sync::Arc;
use tty_lang::{t, tf};

use rune::{CaretStyle, El, Key, KeyEvent, TextEdit, Tx, col, el, row, text};
use rune_kit::CodeEditor;
use rune_kit::code_editor::CodeLayoutHandle;
use tty_core::{EditorKeys, Host};
use tty_ssh::{Error, Files, RemotePath, Stamp};

use crate::dialogs::Dialog;
use crate::icons;
use crate::keys::{MAC, main, shown};
use crate::layout::{Layout, PaneId};
use crate::look::{Look, PANE_HEADER, SMALL, STRONG, TINY};
use crate::nano::{HELP, Nano};
use crate::outside::Outside;
use crate::replace::{self, Find};
use crate::state::{Pane, Source, Window};
use crate::versions::Place;
use crate::view::icon_button;
use crate::vim::{Effect, Mode, Stroke, Vim};

/// What fits on a screen a few thousand times over. Logs larger than this are for `less`.
pub const LARGEST: u64 = 2 << 20;

pub struct Editor {
    /// The pane whose files it was opened from.
    pub from: PaneId,
    /// The host it is on.
    pub host: Option<Box<Host>>,
    /// Who is signed in to the host. The host in the list may leave that open.
    user: Option<String>,
    /// What leads into the container it is in.
    inside: Option<String>,
    /// `None` in example pictures.
    files: Option<Arc<Files>>,
    pub path: RemotePath,
    root: bool,
    pub text: TextEdit,
    /// The text on the server.
    saved: String,
    pub unsaved: bool,
    /// `None` for a file that is yet to be made.
    stamp: Option<Stamp>,
    form: Form,
    saved_form: Form,
    /// The old content was kept, once for as long as it is open.
    kept: bool,
    left: Left,
    saving: bool,
    /// Closes once it is saved.
    closing: bool,
    vim: Vim,
    nano: Nano,
    height: f32,
    layout: CodeLayoutHandle,
    pub find: Option<Find>,
    /// It is open in another program.
    pub outside: Option<Outside>,
}

/// How the text is written in the file, to write it the same way again.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Form {
    /// Lines end as on Windows.
    crlf: bool,
    /// It begins with a mark that it is UTF-8.
    mark: bool,
}

impl Form {
    /// The text in a file. `None` when it is not text.
    fn read(bytes: Vec<u8>) -> Option<(Form, String)> {
        let mut text = String::from_utf8(bytes).ok()?;
        if text.contains('\0') {
            return None;
        }
        let mut form = Form::default();
        if text.starts_with('\u{feff}') {
            form.mark = true;
            text.drain(..'\u{feff}'.len_utf8());
        }
        // Only when all lines agree. Otherwise every line stays as it is.
        let ends = text.matches('\n').count();
        if ends > 0 && text.matches("\r\n").count() == ends {
            form.crlf = true;
            text = text.replace("\r\n", "\n");
        }
        Some((form, text))
    }

    pub fn write(self, text: &str) -> Vec<u8> {
        let text = match self.crlf {
            true => text.replace('\n', "\r\n"),
            false => text.to_owned(),
        };
        match self.mark {
            true => format!("\u{feff}{text}").into_bytes(),
            false => text.into_bytes(),
        }
    }
}

/// What saves that failed left on the server.
#[derive(Debug, Default, PartialEq)]
struct Left {
    /// The last save broke off, so the file may be written only in part.
    broke: bool,
    /// The copy of the file from before that. Nothing else is whole then.
    whole: Option<RemotePath>,
    /// Copies that only could not be deleted.
    rest: Vec<RemotePath>,
}

impl Left {
    /// After a save that failed. `as_before` says that it changed nothing.
    fn failed(&mut self, as_before: bool, copy: Option<RemotePath>) {
        // What a later save copies is the broken file, so the first copy stays the good one.
        match as_before || self.broke {
            true => self.rest.extend(copy),
            false => self.whole = copy,
        }
        self.broke |= !as_before;
    }

    /// After a good save. Returns what to delete, and whether the old file stays as a backup.
    fn saved(&mut self, keeps: bool) -> (Vec<RemotePath>, bool) {
        let Left {
            whole, mut rest, ..
        } = std::mem::take(self);
        let stays = keeps && whole.is_some();
        if !stays {
            rest.extend(whole);
        }
        (rest, stays)
    }
}

impl Editor {
    fn new(
        from: PaneId,
        files: Arc<Files>,
        path: RemotePath,
        root: bool,
        form: Form,
        content: String,
        stamp: Option<Stamp>,
    ) -> Editor {
        let mut text = TextEdit::new(content.as_str());
        text.set_caret(0);
        Editor {
            from,
            host: None,
            user: None,
            inside: None,
            files: Some(files),
            path,
            root,
            text,
            saved: content,
            unsaved: false,
            stamp,
            form,
            saved_form: form,
            kept: false,
            left: Left::default(),
            saving: false,
            closing: false,
            vim: Vim::default(),
            nano: Nano::default(),
            height: 0.0,
            layout: CodeLayoutHandle::new(),
            find: None,
            outside: None,
        }
    }

    /// The text as it is written to the file.
    pub fn bytes(&self) -> Vec<u8> {
        self.form.write(&self.text.text)
    }

    /// Takes over what another program saved. `None` is a file too large.
    pub fn take(&mut self, bytes: Option<Vec<u8>>) {
        let read = bytes.and_then(Form::read);
        if let Some(outside) = &mut self.outside {
            outside.refused = read.is_none();
        }
        let Some((form, text)) = read else {
            return self.check();
        };
        self.form = form;
        self.text = TextEdit::new(text);
        self.text.set_caret(0);
        self.text_replaced();
    }

    pub fn is_saving(&self) -> bool {
        self.saving
    }

    pub fn is_unsaved(&self) -> bool {
        // What was just saved in another program is not here yet.
        self.unsaved || self.outside.as_ref().is_some_and(Outside::is_ahead)
    }

    fn check(&mut self) {
        // The server may have half a file, also when this is the old text again.
        self.unsaved =
            self.text.text != self.saved || self.form != self.saved_form || self.left.broke;
        self.unsaved |= self.outside.as_ref().is_some_and(|o| o.refused);
    }

    pub fn place(&self) -> Place {
        Place::new(self.host.as_deref(), self.inside.as_deref(), &self.path)
    }

    /// What came from another program and is not on the server.
    pub fn not_uploaded(&self) -> Option<(Place, String, Form, String)> {
        let (place, host) = (self.place(), self.host_name());
        (self.outside.is_some() && self.unsaved)
            .then(|| (place, host, self.form, self.text.text.clone()))
    }

    /// Shows an earlier version, as one step to undo. Returns whether undo brings back all, as it
    /// does not know the form.
    pub fn put_back(&mut self, form: Form, text: &str) -> bool {
        let same = self.form == form;
        if let Some(outside) = &mut self.outside {
            // What could not be uploaded may be nowhere else.
            if !std::mem::take(&mut outside.refused) {
                outside.refill(&form.write(text));
            }
        }
        self.form = form;
        self.text.undo_group(|e| {
            e.set_selection(0, e.text.len());
            e.insert(text);
        });
        self.text.set_caret(0);
        self.text_replaced();
        self.search();
        same
    }

    pub fn search(&mut self) {
        if let Some(find) = &mut self.find {
            find.search(&self.text);
        }
    }

    /// After the text was replaced without a key of Vim's or nano's.
    pub fn text_replaced(&mut self) {
        self.check();
        self.nano.text_replaced();
        self.vim.text_replaced();
    }
}

impl Editor {
    pub fn host_name(&self) -> String {
        let host = self.host.as_ref();
        host.map_or_else(|| t("This computer").into(), |h| h.title().to_owned())
    }
}

/// Who a pane is signed in as.
fn user_of(pane: &Pane) -> Option<String> {
    pane.connection.as_ref().map(|c| c.user().to_owned())
}

pub fn key(id: PaneId) -> String {
    format!("edit-{}", id.0)
}

impl Window {
    pub fn editor(&mut self, id: PaneId) -> Option<&mut Editor> {
        self.panes.get_mut(&id)?.editor.as_deref_mut()
    }

    /// The editor that has a file already, opened from this pane or from another one to the same
    /// place.
    fn open_in(&self, from: PaneId, path: &RemotePath, root: bool) -> Option<PaneId> {
        let pane = self.panes.get(&from)?;
        let (inside, user) = (pane.inside(), user_of(pane));
        let place = Place::new(pane.host(), inside.as_deref(), path);
        let same = |e: &Editor| {
            let near = e.from == from || (e.user == user && e.place() == place);
            near && e.path == *path && e.root == root
        };
        let mut open = self.panes.iter();
        let open = open.find(|(_, p)| p.editor.as_deref().is_some_and(same));
        open.map(|(id, _)| *id)
    }

    /// Opens a made-up file from a pane.
    #[cfg(feature = "demo")]
    pub fn picture_file(&mut self, from: PaneId, path: &str, text: &str, tx: &mut Tx) {
        let path = RemotePath::absolute(path).expect("an absolute path");
        let (form, text) = (Form::default(), text.to_owned());
        let mut editor = Editor {
            from,
            host: None,
            user: None,
            inside: None,
            files: None,
            path,
            root: false,
            text: TextEdit::new(text.as_str()),
            saved: text,
            unsaved: false,
            stamp: None,
            form,
            saved_form: form,
            kept: false,
            left: Left::default(),
            saving: false,
            closing: false,
            vim: Vim::default(),
            nano: Nano::default(),
            height: 0.0,
            layout: CodeLayoutHandle::new(),
            find: None,
            outside: None,
        };
        editor.text.set_caret(0);
        self.open_editor(editor, true, tx);
    }

    /// Types something into a made-up file.
    #[cfg(feature = "demo")]
    pub fn picture_typing(&mut self, id: PaneId) {
        if let Some(editor) = self.editor(id) {
            editor.text.insert("# ");
            editor.check();
        }
    }

    /// Opens a file in a tab of its own, or goes to the tab that has it.
    pub fn edit_file(
        &mut self,
        from: PaneId,
        files: Arc<Files>,
        path: RemotePath,
        root: bool,
        tx: &mut Tx,
    ) {
        self.edit_with(from, files, path, root, None, tx);
    }

    /// Opens a file in another program, with a tab here that uploads what is saved there.
    pub fn edit_outside(
        &mut self,
        from: PaneId,
        files: Arc<Files>,
        path: RemotePath,
        root: bool,
        program: String,
        tx: &mut Tx,
    ) {
        self.edit_with(from, files, path, root, Some(program), tx);
    }

    fn edit_with(
        &mut self,
        from: PaneId,
        files: Arc<Files>,
        path: RemotePath,
        root: bool,
        program: Option<String>,
        tx: &mut Tx,
    ) {
        if let Some(id) = self.open_in(from, &path, root) {
            let editor = self.editor(id);
            let (outside, busy) = editor.map_or((false, true), |e| {
                (e.outside.is_some(), e.saving || e.is_unsaved())
            });
            if program.is_none() || outside || busy {
                match program.is_some() && outside {
                    true => self.open_again(id),
                    false => self.focus_pane(id, tx),
                }
                return self.read_again(id, files);
            }
            // It moves from the editor here to the other program.
            self.drop_pane(id, tx);
        }
        let (reader, wanted) = (files.clone(), path.clone());
        let work = async move { reader.read(&wanted, LARGEST).await };
        self.link.run(work, move |s, result, tx| {
            let name = path.name();
            let (bytes, stamp) = match result {
                Ok((bytes, stamp)) => (bytes, Some(stamp)),
                Err(e) => {
                    let local = s.panes.get(&from).is_some_and(Pane::is_local);
                    let rights = !root && !local && e.is_denied();
                    let hint = if rights {
                        t(". Use the shield button to open as root")
                    } else {
                        ""
                    };
                    return s.say(tf!("{name} was not opened. {e}{hint}", name, e, hint));
                }
            };
            let Some((form, content)) = Form::read(bytes) else {
                let local = s.panes.get(&from).is_some_and(Pane::is_local);
                return s.say(match local {
                    true => tf!("{name} is not a text file", name),
                    false => tf!("{name} is not a text file. Download it instead", name),
                });
            };
            // Asked for twice before it was there.
            if let Some(id) = s.open_in(from, &path, root) {
                return s.focus_pane(id, tx);
            }
            let editor = Editor::new(from, files, path, root, form, content, stamp);
            match program {
                Some(program) => s.hand_out(editor, program, tx),
                None => _ = s.open_editor(editor, true, tx),
            }
        });
    }

    /// Shows what the server has now, unless there is something unsaved. Saving notices that then.
    fn read_again(&mut self, id: PaneId, files: Arc<Files>) {
        let link = self.link.clone();
        let Some(editor) = self.editor(id) else {
            return;
        };
        if editor.unsaved || editor.saving || editor.stamp.is_none() {
            return;
        }
        let path = editor.path.clone();
        let work = async move { files.read(&path, LARGEST).await };
        link.run(work, move |s, result, _| {
            let Some(editor) = s.editor(id) else { return };
            let Ok((bytes, stamp)) = result else { return };
            if editor.unsaved || editor.saving || editor.stamp == Some(stamp) {
                return;
            }
            let Some((form, content)) = Form::read(bytes) else {
                return;
            };
            // If the other program keeps the old one, its next save is to be asked about.
            let outside = editor.outside.as_ref();
            if outside.is_some_and(|o| !o.refill(&form.write(&content))) {
                return;
            }
            let caret = editor.text.focus;
            let caret = (0..=caret.min(content.len()))
                .rev()
                .find(|at| content.is_char_boundary(*at));
            editor.text = TextEdit::new(content.as_str());
            editor.text.set_caret(caret.unwrap_or(0));
            let (place, host) = (editor.place(), editor.host_name());
            let old = (
                editor.saved_form,
                std::mem::replace(&mut editor.saved, content),
            );
            (editor.form, editor.saved_form, editor.stamp) = (form, form, Some(stamp));
            // What the old copy beside it holds is older than what is replaced next.
            editor.kept = false;
            editor.text_replaced();
            editor.search();
            let name = editor.path.name();
            s.versions.keep(place, host, old.0, &old.1);
            s.say(tf!("{name} changed on disk. Reloaded", name));
        });
    }

    /// Starts a file that is not there yet. It is made when it is saved.
    pub fn new_file(
        &mut self,
        from: PaneId,
        files: Arc<Files>,
        path: RemotePath,
        root: bool,
        tx: &mut Tx,
    ) {
        if let Some(id) = self.open_in(from, &path, root) {
            return self.focus_pane(id, tx);
        }
        let (form, text) = (Form::default(), String::new());
        let mut editor = Editor::new(from, files, path, root, form, text, None);
        editor.check();
        self.open_editor(editor, true, tx);
    }

    /// Without `shown` it stays behind the tab in use.
    pub fn open_editor(&mut self, mut editor: Editor, shown: bool, tx: &mut Tx) -> PaneId {
        let pane = self.panes.get(&editor.from);
        editor.inside = pane.and_then(Pane::inside);
        editor.user = pane.and_then(user_of);
        let host = pane.and_then(|p| p.host());
        editor.host = host.cloned().map(Box::new);
        let id = self.add_pane(Source::File(editor.path.name()));
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.editor = Some(Box::new(editor));
            pane.run = crate::state::Run::Live;
        }
        match shown {
            true => {
                self.add_tab(Layout::Pane(id), id, tx);
                self.refocus(tx);
            }
            false => _ = self.insert_tab(Layout::Pane(id), id),
        }
        id
    }

    /// Saves through another connection to the same place, as the one the file came with is gone.
    fn save_through_another(&mut self, id: PaneId, over: Option<bool>) {
        let Some(editor) = self.editor(id) else {
            return;
        };
        editor.closing = false;
        let (from, root, host) = (editor.from, editor.root, editor.host.clone());
        let (inside, user) = (editor.inside.clone(), editor.user.clone());
        let name = host
            .as_ref()
            .map_or(t("the host"), |h| h.title())
            .to_owned();
        let fits = |pane: &Pane| {
            let same = |a: &Host, b: &Host| {
                (&a.address, a.port(), &a.jump) == (&b.address, b.port(), &b.jump)
            };
            let there = host
                .as_deref()
                .zip(pane.host())
                .is_some_and(|(a, b)| same(a, b));
            let open = pane.connection.as_ref().is_some_and(|c| !c.is_closed());
            there && open && user_of(pane) == user && pane.has_files() && pane.inside() == inside
        };
        let own = self.panes.get(&from).filter(|p| fits(p)).map(|_| from);
        let another = || self.panes.iter().find(|(_, p)| fits(p)).map(|(id, _)| *id);
        let Some(at) = own.or_else(another) else {
            return self.not_saved(
                id,
                tf!(
                    "Not saved: connection lost. Reconnect to {name} as the same user",
                    name
                ),
            );
        };
        let pane = &self.panes[&at];
        let open = pane.files.as_ref().filter(|p| p.is_root() == root);
        let open = open.and_then(|p| p.opened()).filter(|f| !f.is_closed());
        let connection = pane.connection.clone();
        let Some(editor) = self.editor(id) else {
            return;
        };
        if let Some(files) = open {
            (editor.files, editor.from) = (Some(files), at);
            return self.save_file(id, over);
        }
        if root {
            return self.not_saved(
                id,
                tf!(
                    "Not saved. Reopen {name} files as root (shield), then save",
                    name
                ),
            );
        }
        let Some(connection) = connection else { return };
        editor.saving = true;
        let work = async move {
            match inside {
                Some(inside) => connection.files_in(&inside).await,
                None => connection.files().await,
            }
        };
        self.link.run(work, move |s, result, _| {
            let Some(editor) = s.editor(id) else { return };
            editor.saving = false;
            match result {
                Ok(files) => {
                    (editor.files, editor.from) = (Some(Arc::new(files)), at);
                    s.save_file(id, over);
                }
                Err(e) => s.not_saved(id, tf!("Not saved. {e}", e)),
            }
        });
    }

    /// Puts the text on the server. With `over`, also over what someone else did to it, and that
    /// says whether to keep theirs.
    pub fn save_file(&mut self, id: PaneId, over: Option<bool>) {
        let link = self.link.clone();
        let keeps = self.settings.leave_backups;
        let Some(editor) = self.editor(id) else {
            return;
        };
        let outside = editor.outside.as_mut();
        if outside.is_some_and(|o| o.waits_for_last(over)) {
            return;
        }
        if editor.outside.as_ref().is_some_and(|o| o.refused) {
            return self.not_saved(id, t("Not saved: not UTF-8 text or over 2 MB").into());
        }
        let new = editor.stamp.is_none();
        if editor.saving || !(editor.unsaved || over.is_some() || new) {
            return;
        }
        let Some(files) = editor.files.clone().filter(|f| !f.is_closed()) else {
            return self.save_through_another(id, over);
        };
        editor.saving = true;
        let text = editor.text.text.clone();
        let form = editor.form;
        let bytes = form.write(&text);
        let (used, path) = (files.clone(), editor.path.clone());
        let old = editor.stamp;
        let stamp = old.filter(|_| over.is_none());
        let keep = over.unwrap_or(keeps && !editor.kept);
        // Half a file is no backup.
        let broke = editor.left.broke;
        let keep = keep && !broke;
        let (place, host) = (editor.place(), editor.host_name());
        if !new && (&text, form) != (&editor.saved, editor.saved_form) {
            // Before it is replaced, so that it is here if that goes wrong.
            let (form, text) = (editor.saved_form, editor.saved.clone());
            self.versions.keep(place.clone(), host.clone(), form, &text);
        }
        let work = async move {
            let mut theirs = None;
            let done = match old {
                Some(_) => {
                    if over.is_some() && !broke {
                        // What someone else wrote was never here. It may not be text.
                        let read = files.read(&path, LARGEST).await;
                        theirs = read.ok().and_then(|(bytes, _)| Form::read(bytes));
                    }
                    files.save(&path, &bytes, stamp, keep).await
                }
                None => files.create(&path, &bytes).await.map(|made| (made, None)),
            };
            (done, theirs)
        };
        link.run(work, move |s, (result, theirs), tx| {
            if let Some((form, text)) = theirs {
                s.versions.keep(place, host, form, &text);
            }
            let Some(editor) = s.editor(id) else { return };
            editor.saving = false;
            editor.closing &= result.is_ok();
            match result {
                Ok((stamp, copy)) => {
                    editor.stamp = Some(stamp);
                    (editor.saved, editor.saved_form) = (text, form);
                    let (gone, stays) = editor.left.saved(keeps);
                    editor.kept |= stays || keep && copy.is_some();
                    editor.check();
                    let files = used;
                    let (from, closing) = (editor.from, editor.closing);
                    let (more, name) = (editor.unsaved, editor.path.name());
                    let outside = editor.outside.as_mut().map(|o| o.uploaded(more));
                    s.refresh(from);
                    if outside.is_some() && more && s.settings.uploads_at_once() {
                        // Saved again in the other program meanwhile.
                        s.save_file(id, None);
                    } else if outside.is_some() {
                        s.say(tf!("{name} uploaded", name));
                    }
                    if closing {
                        s.close_pane(id, tx);
                    }
                    if !gone.is_empty() {
                        let work = async move { files.remove(gone).await };
                        s.link.run(work, move |s, result, _| match result {
                            Ok(()) => s.refresh(from),
                            Err(e) => s.say(tf!("Backup copy remains. {e}", e)),
                        });
                    }
                    if let Some(copy) = copy {
                        let name = copy.name();
                        s.say(match keep {
                            true => tf!("Saved. Old file kept as {name}", name),
                            false => tf!("Saved. Old file remains as {name}", name),
                        });
                    }
                }
                Err(Error::Changed) => {
                    let name = editor.path.name();
                    let dialog = match (editor.left.broke, &editor.left.whole) {
                        (true, whole) => Dialog::broke(id, &name, whole.as_ref()),
                        _ => Dialog::changed(id, &name, keeps),
                    };
                    match editor.outside.is_some() {
                        true => s.ask_outside(id, dialog, tx),
                        false => s.show(dialog, tx),
                    }
                }
                Err(e) => {
                    let words = tf!("Not saved. {e}", e);
                    if let Error::Unsaved { now, left, .. } = e {
                        editor.stamp = now.or(editor.stamp);
                        editor.left.failed(now.is_some(), left);
                        editor.check();
                    }
                    s.not_saved(id, words);
                }
            }
        });
    }

    fn editor_key(&mut self, id: PaneId, event: &KeyEvent, tx: &mut Tx) -> bool {
        let mods = event.mods;
        let normal = self.settings.editor_keys == EditorKeys::Normal;
        let letter = match &event.key {
            Key::Command(c) => Some(c.to_ascii_lowercase()),
            _ => None,
        };
        match (&event.key, letter) {
            (_, Some('s')) if main(mods) && !mods.shift && !mods.alt => self.save_file(id, None),
            (_, Some('f')) if main(mods) && !mods.shift && !mods.alt => self.open_find(id, tx),
            // Cmd+H hides the program on a Mac.
            (_, Some('f')) if MAC && mods.cmd && mods.shift => self.open_replace(id, tx),
            // With Vim's and nano's keys, Ctrl+H is theirs.
            (_, Some('h')) if normal && mods.ctrl && !mods.shift && !mods.alt => {
                self.open_replace(id, tx);
            }
            (Key::Function(3), _) => self.step_find(id, !mods.shift, tx),
            (Key::Escape, _) if self.editor(id).is_some_and(|e| e.find.is_some()) => {
                self.close_find(id, tx);
            }
            _ => return stroke(event).is_some_and(|stroke| self.editor_stroke(id, stroke, tx)),
        }
        true
    }

    /// A key for Vim or nano. True when it was one.
    fn editor_stroke(&mut self, id: PaneId, stroke: Stroke, tx: &mut Tx) -> bool {
        let kind = self.settings.editor_keys;
        let line = self.cell().h.max(1.0);
        let Some(editor) = self.editor(id).filter(|_| kind != EditorKeys::Normal) else {
            return false;
        };
        let page = (editor.height / line) as usize;
        let indent = if uses_tabs(&editor.text.text) {
            "\t"
        } else {
            "    "
        };
        let effect = match kind {
            EditorKeys::Nano => editor.nano.stroke(stroke, &mut editor.text, page),
            _ => editor.vim.stroke(stroke, &mut editor.text, page, indent),
        };
        if effect == Effect::Other {
            // While Vim takes commands, no key types.
            return kind == EditorKeys::Vim && editor.vim.mode != Mode::Insert;
        }
        let dirty = editor.unsaved || editor.stamp.is_none();
        match effect {
            Effect::Save => self.save_file(id, None),
            Effect::SaveAndClose if dirty => {
                editor.check();
                editor.closing = true;
                self.save_file(id, None);
            }
            Effect::SaveAndClose | Effect::Drop => self.drop_pane(id, tx),
            Effect::Close => self.close_pane(id, tx),
            Effect::Copy(text) => tx.copy(text),
            Effect::Paste { after } => tx.read_clipboard(move |s: &mut Window, content, tx| {
                if let Some(editor) = s.editor(id) {
                    match kind {
                        EditorKeys::Vim => {
                            editor.vim.put_text(&mut editor.text, content.text(), after);
                        }
                        _ => editor.text.insert(content.text()),
                    }
                    editor.changed(id, line, tx);
                }
            }),
            Effect::Say(text) => self.say(text),
            Effect::Find => self.open_find(id, tx),
            Effect::Replace => self.open_replace(id, tx),
            Effect::FindNext => self.step_find(id, true, tx),
            Effect::Done | Effect::Other => {}
        }
        if let Some(editor) = self.editor(id) {
            editor.changed(id, line, tx);
        }
        true
    }

    /// The field took text by itself. In Vim's normal mode that is a key it did not show first,
    /// such as an accent that waited for its letter.
    fn typed_past(&mut self, id: PaneId, tx: &mut Tx) {
        let vim = self.settings.editor_keys == EditorKeys::Vim;
        let Some(editor) = self.editor(id) else {
            return;
        };
        if !vim || editor.vim.mode == Mode::Insert {
            return;
        }
        let last = editor.text.text[..editor.text.focus].chars().next_back();
        editor.text.undo();
        if let Some(c) = last {
            self.editor_stroke(id, Stroke::Char(c), tx);
        }
    }
}

impl Editor {
    /// After the text or the caret was changed from here.
    fn changed(&mut self, id: PaneId, line: f32, tx: &mut Tx) {
        self.check();
        self.search();
        let Some([_, y]) = self.layout.position_for_byte(self.text.focus) else {
            return;
        };
        let from = self.layout.scroll_offset()[1];
        let (above, below) = (y - 2.0 * line, y + 3.0 * line);
        let to = if y < from - self.height || y > from + 2.0 * self.height {
            y - self.height / 2.0
        } else if above < from {
            above
        } else if below > from + self.height {
            below - self.height
        } else {
            return;
        };
        tx.scroll_to_y(format!("{}/scroll", key(id)), to.max(0.0));
    }

    /// Scrolls so that a place in the text is well inside the view.
    pub fn show_caret(&self, id: PaneId, byte: usize, tx: &mut Tx) {
        if let Some([_, y]) = self.layout.position_for_byte(byte) {
            let from = self.layout.scroll_offset()[1];
            if y < from + 40.0 || y > from + self.height - 60.0 {
                let to = (y - self.height / 3.0).max(0.0);
                tx.scroll_to_y(format!("{}/scroll", key(id)), to);
            }
        }
    }
}

pub fn header(s: &Window, l: &'static Look, id: PaneId, editor: &Editor) -> El {
    let button = |name: &str, symbol, help: &str| {
        icon_button(l, format!("edit-{name}-{}", id.0), symbol, help).size(26.0, 26.0)
    };
    let state = match (editor.saving, editor.unsaved) {
        (true, _) => t("Saving…"),
        // Example pictures open files that never came from a server.
        (false, _) if editor.stamp.is_none() && !cfg!(feature = "demo") => t("New file"),
        (false, true) if editor.outside.is_some() => t("Not uploaded"),
        (false, true) => t("Not saved"),
        (false, false) => "",
    };
    let save = button(
        "save",
        &icons::SAVE,
        match editor.outside.is_some() {
            true => t("Upload"),
            false => shown(t("Save (Ctrl+S)"), t("Save (⌘S)")),
        },
    );
    let save = match (editor.unsaved || editor.stamp.is_none()) && !editor.saving {
        true => save.on_press(move |s: &mut Window| s.save_file(id, None)),
        false => save.disabled(true).opacity(0.4),
    };
    let earlier = s.versions.has(&editor.place()).then(|| {
        button("versions", &icons::HISTORY, t("Earlier versions"))
            .on_press(move |s: &mut Window, tx: &mut Tx| s.show_versions(Some(id), tx))
    });
    let root = editor
        .root
        .then(|| text("root").font(TINY).color(l.prod).role("status"));
    row()
        .key("header")
        .w_full()
        .h(PANE_HEADER)
        .pl(12.0)
        .pr(5.0)
        .gap(8.0)
        .items_center()
        .children(root)
        .child(
            text(editor.path.name())
                .font(STRONG)
                .color(l.text)
                .truncate(),
        )
        .child(
            text(format!("{}:{}", editor.host_name(), editor.path))
                .font(SMALL)
                .color(l.muted)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .child(text(state).font(SMALL).color(l.accent).role("status"))
        .children(editor.outside.is_none().then(|| {
            button(
                "find",
                &icons::SEARCH,
                shown(t("Find (Ctrl+F)"), t("Find (⌘F)")),
            )
            .on_press(move |s: &mut Window, tx: &mut Tx| s.open_find(id, tx))
        }))
        .children(earlier)
        .child(save)
        .child(
            button(
                "close",
                &icons::CLOSE,
                &s.hint(t("Close"), crate::actions::Action::ClosePane),
            )
            .on_press(move |s: &mut Window, tx: &mut Tx| s.close_pane(id, tx)),
        )
        .on_press(move |s: &mut Window, tx: &mut Tx| s.focus_pane(id, tx))
}

/// What a key is for Vim and nano.
fn stroke(event: &KeyEvent) -> Option<Stroke> {
    let event = &crate::keys::for_program(event)?;
    let mods = event.mods;
    Some(match &event.key {
        Key::Text(text) => {
            let mut chars = text.chars();
            let c = chars.next().filter(|_| chars.next().is_none())?;
            match mods.alt && !mods.ctrl {
                true => Stroke::Alt(c.to_ascii_lowercase()),
                false => Stroke::Char(c),
            }
        }
        // With Shift they are the app's.
        Key::Command(c) if mods.ctrl && (!mods.shift || !c.is_ascii_alphabetic()) => {
            Stroke::Ctrl(c.to_ascii_lowercase())
        }
        _ if mods.ctrl || mods.shift || mods.alt => return None,
        Key::Escape => Stroke::Escape,
        Key::Enter => Stroke::Enter,
        Key::Backspace => Stroke::Backspace,
        Key::Delete => Stroke::Delete,
        Key::Left => Stroke::Left,
        Key::Right => Stroke::Right,
        Key::Up => Stroke::Up,
        Key::Down => Stroke::Down,
        Key::Home => Stroke::Home,
        Key::End => Stroke::End,
        Key::PageUp => Stroke::PageUp,
        Key::PageDown => Stroke::PageDown,
        _ => return None,
    })
}

/// The line below the text, for Vim's mode and for nano's keys.
fn bottom(s: &Window, l: &'static Look, id: PaneId, editor: &Editor) -> Option<El> {
    let kind = s.settings.editor_keys;
    let style = s.cell().style;
    let say = |words: String| text(words).font(style).color(l.text);
    let line = row()
        .key(format!("editor-line-{}", id.0))
        .w_full()
        .h(24.0)
        .px(12.0)
        .gap(14.0)
        .fill(l.hover)
        .items_center();
    let line = match (kind, &editor.nano.line) {
        (EditorKeys::Normal, _) => return None,
        (EditorKeys::Vim, _) => {
            let end = if editor.vim.line.is_some() { "▏" } else { "" };
            line.child(say(format!("{}{end}", editor.vim.status())).truncate())
        }
        (EditorKeys::Nano, Some(number)) => line.child(say(tf!("Go to line: {number}▏", number))),
        (EditorKeys::Nano, None) => line.children(HELP.iter().map(|(key, what)| {
            row()
                .gap(5.0)
                .child(text(*key).font(SMALL).color(l.accent))
                .child(text(t(what)).font(SMALL).color(l.muted))
        })),
    };
    let before = &editor.text.text[..editor.text.focus];
    let column = before.rsplit('\n').next().map_or(0, |l| l.chars().count());
    let place = format!("{}:{}", before.matches('\n').count() + 1, column + 1);
    Some(
        line.child(el().grow(1.0))
            .child(text(place).font(SMALL).color(l.muted)),
    )
}

pub fn view(s: &Window, l: &'static Look, id: PaneId, editor: &Editor) -> El {
    if let Some(outside) = &editor.outside {
        return crate::outside::view(s, l, id, editor, outside);
    }
    let vim = s.settings.editor_keys == EditorKeys::Vim;
    let mut code = CodeEditor::new(&editor.text)
        .key(key(id))
        .label(editor.path.name())
        .plain()
        .language_opt(language(&editor.path.name(), &editor.text.text))
        .style(s.cell().style)
        .height(editor.height.max(60.0))
        .layout_handle(&editor.layout)
        .caret_color(l.accent)
        .use_tabs(uses_tabs(&editor.text.text))
        .on_edit_opt(move |s: &mut Window| s.editor(id).map(|e| &mut e.text))
        .on_change(move |s: &mut Window, tx| {
            s.typed_past(id, tx);
            if let Some(editor) = s.editor(id) {
                editor.check();
                editor.search();
            }
        })
        .on_key(move |s: &mut Window, event, tx| s.editor_key(id, event, tx));
    if vim && editor.vim.mode == Mode::Normal {
        let block = CaretStyle::new().width(s.cell().w).inset(-1.0);
        code = code
            .caret_style(block)
            .caret_blink(false)
            .caret_color(l.accent.alpha(0.5));
    }
    if let Some(find) = &editor.find {
        code = code.text_highlights(find.highlights(l));
    }
    let bar = editor.find.as_ref().map(|find| replace::bar(l, id, find));
    // Only the text scrolls, so its height is measured without the line below it.
    let text = col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .on_layout_tx(move |s: &mut Window, [_, _, _, h], _| {
            if let Some(editor) = s.editor(id) {
                editor.height = h;
            }
        })
        .child(code.build(&l.kit))
        .children(bar.map(|bar| el().pin(None, Some(8.0), Some(14.0), None).child(bar)));
    col()
        .key(format!("editor-{}", id.0))
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .child(text)
        .children(bottom(s, l, id, editor))
}

/// Files that are indented with tabs already go on that way.
fn uses_tabs(text: &str) -> bool {
    let first = text.lines().take(2000).find(|l| l.starts_with([' ', '\t']));
    first.is_some_and(|l| l.starts_with('\t'))
}

/// The language to colour a file as, from its name and its first line.
fn language(name: &str, text: &str) -> Option<String> {
    let name = name.to_ascii_lowercase();
    let name = name.trim_end_matches(".bak");
    let end = name.rsplit_once('.').map_or("", |(_, end)| end);
    let known = match (name, end) {
        ("dockerfile" | "containerfile", _) => "dockerfile",
        ("makefile", _) => "makefile",
        (".bashrc" | ".profile" | ".bash_profile" | ".zshrc" | ".env", _) => "bash",
        (_, "sh" | "bash" | "zsh" | "ksh") => "bash",
        (_, "yml" | "yaml") => "yaml",
        (_, "conf") if text.contains('{') => "nginx",
        (
            _,
            "conf" | "cfg" | "cnf" | "ini" | "service" | "timer" | "socket" | "repo" | "network",
        )
        | ("fstab" | "hosts" | "sshd_config", _) => "ini",
        (
            _,
            "json" | "toml" | "xml" | "html" | "css" | "js" | "ts" | "py" | "rb" | "php" | "pl"
            | "lua" | "sql" | "go" | "rs" | "c" | "h" | "cpp" | "java" | "md" | "tf" | "ps1"
            | "diff" | "vue",
        ) => end,
        _ if text.starts_with("#!") => {
            let line = text.lines().next().unwrap_or_default();
            ["python", "perl", "ruby", "bash", "node"]
                .into_iter()
                .find(|l| line.contains(l))
                .unwrap_or("bash")
        }
        _ => return None,
    };
    Some(known.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_written_the_way_it_was() {
        for file in ["a\r\nb\r\n", "\u{feff}a\nb", "a\r\nb\n", "", "no end"] {
            let (form, text) = Form::read(file.as_bytes().to_vec()).unwrap();
            assert_eq!(form.write(&text), file.as_bytes(), "{file:?}");
        }
        assert_eq!(Form::read(b"a\r\nb".to_vec()).unwrap().1, "a\nb");
        assert!(Form::read(vec![0xff, 0xfe, 0]).is_none());
        assert!(Form::read(b"ELF\0".to_vec()).is_none());
    }

    #[test]
    fn a_save_that_broke_off_never_costs_the_whole_copy() {
        let copy = |name: &str| RemotePath::absolute(&format!("/{name}")).unwrap();
        for keeps in [false, true] {
            let mut left = Left::default();
            left.failed(false, Some(copy("a.bak")));
            assert!(left.broke);
            // It breaks again, then fails with the half file put back.
            left.failed(false, Some(copy("a.bak2")));
            left.failed(true, Some(copy("a.bak3")));
            assert!(left.broke);
            assert_eq!(left.whole, Some(copy("a.bak")));
            let (gone, stays) = left.saved(keeps);
            assert_eq!(stays, keeps);
            assert_eq!(gone.contains(&copy("a.bak")), !keeps);
            assert!(gone.contains(&copy("a.bak2")) && gone.contains(&copy("a.bak3")));
            assert_eq!(left, Left::default());
        }
        // The file is as it was, so its copy is only in the way.
        let mut left = Left::default();
        left.failed(true, Some(copy("a.bak")));
        assert!(!left.broke);
        assert_eq!(left.saved(true), (vec![copy("a.bak")], false));
    }

    #[test]
    fn languages_come_from_names_and_first_lines() {
        assert_eq!(
            language("nginx.conf", "http {\n}").as_deref(),
            Some("nginx")
        );
        assert_eq!(
            language("deploy", "#!/usr/bin/env python3\n").as_deref(),
            Some("python")
        );
        assert_eq!(language("server.pem", "-----BEGIN"), None);
    }
}
