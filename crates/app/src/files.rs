//! The files of a server, a container or this computer, in the place of the host list.

use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tty_lang::{t, tf};

use rune::{
    Color, Cursor, El, FileDialogOptions, GrowthSpec, Key, KeyEvent, PointerPress, ScrollSpec,
    TextEdit, Tx, col, el, icon, row, text, text_input,
};
use rune_kit::{Button, ButtonVariant, Menu, MenuItem, ScrollBar as _, TextInput};
use tokio::task::AbortHandle;
use tty_core::FileSort;
use tty_ssh::{Entry, Error, Files, Finder, Kind, Leftover, Progress, RemotePath, Replace};

use crate::dialogs::Dialog;
use crate::icons;
use crate::layout::PaneId;
use crate::look::{BODY, Look, SMALL, TINY};
use crate::menus::About;
use crate::prompts::Then;
use crate::root::Sudo;
use crate::state::{Pane, Source, Window, downloads, field};
use crate::view::{icon_button, icon_inked, pressed};

const ROW: f32 = 26.0;
/// How long the files wait for the terminal's folder when they open.
const FIRST_FIND: Duration = Duration::from_secs(2);
/// Folders remembered per terminal.
const MOST_SEEN: usize = 200;
/// Larger folders are read again each time.
const LARGEST_SEEN: usize = 5000;

pub struct FilesPanel {
    /// `None` until the server has answered.
    files: Option<Arc<Files>>,
    pub folder: Option<RemotePath>,
    entries: Vec<Entry>,
    selected: BTreeSet<usize>,
    /// Where a selection with Shift starts.
    anchor: usize,
    loading: bool,
    /// Folders as they were when last seen. They show at once, and are read again behind that.
    seen: HashMap<RemotePath, Vec<Entry>>,
    /// Counts the folders gone to, so that a late answer does not turn it back.
    visit: u64,
    /// Folders being read before they are opened, with the visit that waits for one by now.
    ahead: HashMap<RemotePath, Option<u64>>,
    error: Option<String>,
    path: TextEdit,
    /// All of the folder. `entries` is what of it is in sight, which is all that can be selected,
    /// and so all that is ever copied or deleted.
    all: Vec<Entry>,
    /// What the names in sight have in them, while that is asked for.
    filter: Option<TextEdit>,
    transfers: Vec<Transfer>,
    /// Files from another program hang over the panel.
    dropping: bool,
    /// They hang over this folder in it.
    over: Option<usize>,
    /// Seen with sudo.
    root: bool,
    /// Where the user's own files were, while these are root's.
    before: Option<RemotePath>,
    sort: FileSort,
}

struct Transfer {
    id: u64,
    upload: bool,
    progress: Progress,
    task: AbortHandle,
}

/// A copy to make, kept while the user decides whether to replace what is there.
#[derive(Clone, Debug)]
pub enum Copy {
    Down { items: Vec<Entry>, to: PathBuf },
    Up { items: Vec<PathBuf>, to: RemotePath },
}

impl Drop for FilesPanel {
    fn drop(&mut self) {
        self.transfers.iter().for_each(|t| t.task.abort());
    }
}

impl FilesPanel {
    fn new(sort: FileSort) -> FilesPanel {
        FilesPanel {
            files: None,
            folder: None,
            entries: Vec::new(),
            selected: BTreeSet::new(),
            anchor: 0,
            loading: true,
            seen: HashMap::new(),
            visit: 0,
            ahead: HashMap::new(),
            error: None,
            path: field(""),
            all: Vec::new(),
            filter: None,
            transfers: Vec::new(),
            dropping: false,
            over: None,
            root: false,
            before: None,
            sort,
        }
    }

    /// The folder in sight.
    pub fn folder(&self) -> Option<&RemotePath> {
        self.folder.as_ref()
    }

    /// The unfinished files of its uploads.
    pub fn left(&self) -> Vec<Leftover> {
        self.files.as_ref().map_or_else(Vec::new, |f| f.left())
    }

    /// The files, once they are open.
    pub fn opened(&self) -> Option<Arc<Files>> {
        self.files.clone()
    }

    /// How many copies are under way.
    pub fn copies(&self) -> usize {
        self.transfers.len()
    }

    /// The same as `opened`, if they are open as root.
    pub fn root_files(&self) -> Option<Arc<Files>> {
        self.files.clone().filter(|_| self.root)
    }

    pub fn is_root(&self) -> bool {
        self.root
    }

    /// Something was begun with them, and is not done.
    pub fn is_in_use(&self) -> bool {
        self.loading || !self.transfers.is_empty() || self.dropping || self.over.is_some()
    }

    /// Before they open as the user again. Returns where they were.
    pub fn leave(&mut self) -> Option<RemotePath> {
        self.loading = true;
        self.before.clone()
    }

    /// What is in sight are the drives of Windows, which only open.
    fn has_drives(&self) -> bool {
        self.all.iter().any(|e| e.path.is_drive())
    }

    fn keep(&mut self, folder: RemotePath, entries: Cow<'_, [Entry]>) {
        if entries.len() > LARGEST_SEEN {
            self.seen.remove(&folder);
            return;
        }
        if self.seen.len() >= MOST_SEEN {
            self.seen.clear();
        }
        self.seen.insert(folder, entries.into_owned());
    }

    /// Takes entries in name order, as returned by `Files::list` or prepared by `sort_by`.
    /// True when this is another folder than before.
    fn show(&mut self, folder: &RemotePath, mut entries: Vec<Entry>) -> bool {
        if self.sort != FileSort::Name {
            arrange(&mut entries, self.sort);
        }
        let moved = self.folder.as_ref() != Some(folder);
        let names: BTreeSet<_> = self.chosen().into_iter().map(|e| e.name).collect();
        if moved {
            // It was about the folder that was left.
            self.filter = None;
        }
        self.all = entries;
        self.narrow(if moved { BTreeSet::new() } else { names });
        self.error = None;
        if moved {
            self.path = field(&folder.to_string());
            self.folder = Some(folder.clone());
            self.anchor = 0;
            self.over = None;
        }
        moved
    }

    fn sort_by(&mut self, sort: FileSort) {
        self.sort = sort;
        let Some(folder) = self.folder.clone() else {
            return;
        };
        let mut entries = self.all.clone();
        // By name first, which decides between equals.
        arrange(&mut entries, FileSort::Name);
        self.show(&folder, entries);
        self.anchor = self.selected.first().copied().unwrap_or(0);
        self.over = None;
    }

    /// Puts in sight what the filter lets through, with those of `names` selected.
    fn narrow(&mut self, names: BTreeSet<String>) {
        let wanted = self
            .filter
            .as_ref()
            .map_or(String::new(), |f| f.text.to_lowercase());
        let fits = |e: &&Entry| wanted.is_empty() || e.name.to_lowercase().contains(&wanted);
        self.entries = self.all.iter().filter(fits).cloned().collect();
        let kept = self.entries.iter().enumerate();
        let kept = kept.filter(|(_, e)| names.contains(&e.name));
        self.selected = kept.map(|(i, _)| i).collect();
        self.anchor = self.anchor.min(self.entries.len().saturating_sub(1));
    }

    /// Follows what was typed. What goes out of sight is no longer selected.
    fn refilter(&mut self) {
        let names = self.chosen().into_iter().map(|e| e.name).collect();
        self.narrow(names);
        self.anchor = self.selected.first().copied().unwrap_or(0);
        self.over = None;
    }

    fn chosen(&self) -> Vec<Entry> {
        self.selected
            .iter()
            .filter_map(|&i| self.entries.get(i).cloned())
            .collect()
    }

    fn select(&mut self, at: usize, mods: rune::Mods) {
        if mods.shift {
            let (from, to) = (self.anchor.min(at), self.anchor.max(at));
            self.selected = (from..=to).collect();
            return;
        }
        if !crate::keys::main(mods) {
            self.selected.clear();
        }
        if !self.selected.remove(&at) {
            self.selected.insert(at);
        }
        self.anchor = at;
    }
}

/// Sorts what is in the order of names already, or brings it back into that order.
fn arrange(entries: &mut [Entry], sort: FileSort) {
    let folder = |e: &Entry| e.kind != Kind::Folder;
    match sort {
        FileSort::Name => entries.sort_by_cached_key(|e| (folder(e), e.name.to_lowercase())),
        FileSort::Date => entries.sort_by_key(|e| (folder(e), Reverse(e.modified))),
        // The size of a folder says nothing about what is in it.
        FileSort::Size => {
            entries.sort_by_key(|e| (folder(e), Reverse(if folder(e) { e.size } else { 0 })));
        }
    }
}

#[cfg(feature = "demo")]
impl FilesPanel {
    pub fn picture(folder: &str, entries: Vec<Entry>) -> FilesPanel {
        FilesPanel {
            files: None,
            folder: RemotePath::absolute(folder),
            all: entries.clone(),
            filter: None,
            entries,
            selected: BTreeSet::from([5]),
            anchor: 5,
            loading: false,
            seen: HashMap::new(),
            visit: 0,
            ahead: HashMap::new(),
            error: None,
            path: field(folder),
            transfers: Vec::new(),
            dropping: false,
            over: None,
            root: false,
            before: None,
            sort: FileSort::Name,
        }
    }

    pub fn picture_root(&mut self) {
        self.root = true;
    }

    pub fn picture_transfer(&mut self, name: &str, task: AbortHandle) {
        let progress = Progress {
            done: 31 << 20,
            total: 48 << 20,
            name: name.into(),
        };
        self.transfers.push(Transfer {
            id: 0,
            upload: true,
            progress,
            task,
        });
    }

    /// As if every copy were through.
    #[cfg(test)]
    pub fn picture_copied(&mut self) {
        self.transfers.clear();
    }
}

impl Window {
    fn panel(&mut self, id: PaneId) -> Option<&mut FilesPanel> {
        self.panes.get_mut(&id)?.files.as_mut()
    }

    /// The pane whose files can be shown, or soon can: the one in use, or the one an editor's file
    /// is from.
    pub fn files_pane(&self) -> Option<PaneId> {
        let id = self.focused()?;
        let from = self.panes.get(&id)?.editor.as_ref().map(|e| e.from);
        let id = from.unwrap_or(id);
        self.panes.get(&id)?.gets_files().then_some(id)
    }

    /// What takes the place of the host list. There is no panel yet while the pane connects.
    pub fn shown_files(&self) -> Option<(PaneId, Option<&FilesPanel>)> {
        let id = self.files_pane().filter(|_| self.settings.sidebar_files)?;
        let pane = self.panes.get(&id)?;
        // A new connection that has not had its turn leaves the hosts where they are.
        // Nor does a shell on this computer, which connects to nothing, until they are asked for.
        let waiting = pane.turns && (self.settings.files_after_connect || pane.is_local());
        (!waiting).then_some((id, pane.files.as_ref()))
    }

    /// Turns the sidebar for a connection that is new: to its files once they are open, or to the
    /// hosts if that is the setting. A pane that is not in use has its turn when it is looked at.
    fn turn_sidebar(&mut self, id: PaneId) {
        let wanted = self.settings.files_after_connect;
        // What someone is doing with the host list is not taken away from them.
        let busy = !self.sidebar.filter.text.trim().is_empty()
            || self.sidebar.picks.count() > 1
            || self.sidebar.moving.is_some()
            || self.dialog.is_some()
            || self.menu.is_some();
        if self.focused() != Some(id) {
            return;
        }
        let Some(pane) = self.panes.get_mut(&id).filter(|p| !p.is_local()) else {
            return;
        };
        let opened = pane.files.as_ref().is_some_and(|f| f.files.is_some());
        if !pane.turns || !pane.has_files() || (wanted && !opened) {
            return;
        }
        pane.turns = false;
        self.settings.sidebar_files = wanted && !busy;
    }

    /// Turns the sidebar from the hosts to the files, or back.
    pub fn toggle_files(&mut self, tx: &mut Tx) {
        let Some(id) = self.files_pane() else {
            self.say(t(
                "Open a host, container or local terminal to browse files",
            ));
            return;
        };
        let on = !(self.settings.sidebar_open && self.shown_files().is_some());
        self.settings.sidebar_files = on;
        if on {
            self.settings.sidebar_open = true;
            self.sidebar.filter = field("");
            // Asked for, so there is nothing left to turn.
            if let Some(pane) = self.panes.get_mut(&id) {
                pane.turns = false;
            }
            self.bring_files(id);
            // The terminal may have moved while the hosts were here.
            if self.panel(id).is_some_and(|p| p.files.is_some()) {
                self.follow(id);
            }
        } else {
            // The choice of the hosts holds until there is a new connection.
            let begun = self.panes.values_mut();
            let begun = begun.filter(|p| p.gets_files() && !p.is_local());
            begun.for_each(|p| p.turns = false);
        }
        self.look_in_sight();
        self.save_settings();
        self.refocus(tx);
    }

    /// Opens a pane's files if the sidebar should show them.
    pub fn bring_files(&mut self, id: PaneId) {
        self.turn_sidebar(id);
        let shown = self.settings.sidebar_files;
        let after = self.settings.files_after_connect;
        if let Some(pane) = self.panes.get_mut(&id)
            && (shown || after && pane.turns)
            && !(pane.is_local() && pane.turns)
            && pane.files.is_none()
            && pane.has_files()
        {
            // Back to where they were, or else where the terminal is, when it says so.
            let told = || RemotePath::absolute(&pane.directory).filter(|_| !pane.is_local());
            let there = pane.kept.clone().or_else(told);
            pane.files = Some(FilesPanel::new(self.settings.files_sort));
            self.open_files(id, there);
        }
    }

    /// Opens the files again after they did not open.
    fn retry_files(&mut self, id: PaneId) {
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.let_go_of_files();
        }
        self.bring_files(id);
    }

    /// Opens the files as whoever the terminal belongs to.
    pub fn open_files(&mut self, id: PaneId, there: Option<RemotePath>) {
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        if pane.is_local() {
            return self.open_here(id, there);
        }
        let Some(connection) = pane.connection.clone() else {
            return;
        };
        let inside = pane.inside();
        // Without a folder to start in, the terminal's.
        // Going back to a folder, it is still to be known where the new shell begins.
        let back = pane.kept.is_some();
        let follow = (there.is_none() || back) && self.settings.files_follow;
        let finder = pane.place.finder().filter(|_| follow);
        let work = async move {
            let files = async {
                match inside {
                    Some(inside) => connection.files_in(&inside).await,
                    None => connection.files().await,
                }
            };
            let place = async {
                let finder = finder?;
                let find = tokio::time::timeout(FIRST_FIND, finder.find());
                find.await.ok()?.ok()??.folder
            };
            let (files, place) = tokio::join!(files, place);
            Ok::<_, Error>((files?, place))
        };
        self.link.run(work, move |s, result, tx| match result {
            Ok((files, place)) => {
                if let Some(place) = &place
                    && let Some(pane) = s.panes.get_mut(&id)
                {
                    pane.place.is_at(place);
                }
                let show = move |s: &mut Window, _: &mut Tx| {
                    s.show_opened(id, files, there.or(place), false);
                    // It may be root's since before they were open.
                    s.look_for_root(id);
                };
                let Some(panel) = s.panel(id) else { return };
                if !panel.root {
                    return show(s, tx);
                }
                panel.loading = false;
                s.once_free(id, tx, show);
            }
            Err(e) => {
                if let Some(panel) = s.panel(id) {
                    panel.loading = false;
                    panel.error = Some(e.to_string());
                }
            }
        });
    }

    /// Turns the sidebar to one folder of a pane's machine.
    pub fn show_folder(&mut self, id: PaneId, folder: RemotePath) {
        self.settings.sidebar_files = true;
        self.settings.sidebar_open = true;
        self.sidebar.filter = field("");
        self.save_settings();
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.turns = false;
            pane.kept = None;
        }
        if self.panel(id).is_some_and(|p| p.files.is_some()) {
            self.go(id, folder);
        } else if let Some(pane) = self.panes.get_mut(&id).filter(|p| p.has_files()) {
            pane.files = Some(FilesPanel::new(self.settings.files_sort));
            self.open_files(id, Some(folder));
        }
    }

    pub fn show_opened(&mut self, id: PaneId, files: Files, there: Option<RemotePath>, root: bool) {
        let Some(panel) = self.panel(id) else { return };
        let folder = there.unwrap_or_else(|| files.home().clone());
        panel.files = Some(Arc::new(files));
        if root && !panel.root {
            panel.before = panel.folder.clone();
        }
        panel.root = root;
        // What was chosen was chosen as someone else.
        panel.selected.clear();
        // Someone else may see other things.
        panel.seen.clear();
        panel.ahead.clear();
        self.go(id, folder);
        self.turn_sidebar(id);
        if root {
            self.look_with_root(id);
        }
    }

    /// Shows the same folder as root, or as the user again.
    pub fn turn_root(&mut self, id: PaneId) {
        let Some(panel) = self.panel(id).filter(|p| !p.loading) else {
            return;
        };
        if !panel.transfers.is_empty() {
            self.say(t("Copy in progress"));
            return;
        }
        let (root, there) = (panel.root, panel.folder.clone());
        if self.access(id).is_some_and(|a| a.busy) || !root && self.is_password_out(id) {
            return;
        }
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.place.seen.by_hand = true;
        }
        if !root {
            return self.files_with_sudo(id, Sudo::Pressed);
        }
        if let Some(panel) = self.panel(id) {
            panel.loading = true;
        }
        self.open_files(id, there);
    }

    /// Whether the saved password for sudo there is on its way, maybe from another terminal.
    fn is_password_out(&self, id: PaneId) -> bool {
        let pane = self.panes.get(&id);
        let user = pane.and_then(|p| Some((p.host()?, p.connection.as_ref()?.user())));
        let login = user.and_then(|(host, user)| self.sudo_login(host, user));
        login.is_some_and(|l| self.safe.is_refused(&l) == Some(false))
    }

    /// Opens the files with sudo, or takes those that are still open. Without a password it tries
    /// what the safe has, and then asks, but only someone who pressed the button.
    pub fn files_with_sudo(&mut self, id: PaneId, how: Sudo) {
        let by_itself = matches!(how, Sudo::Follow);
        let alone = self.typed_into(id) == [id];
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        let (Some(connection), Some(host)) = (pane.connection.clone(), pane.host().cloned()) else {
            return;
        };
        let (guest, inside) = (pane.is_guest(), pane.inside_as_root());
        if guest && inside.is_none() {
            return;
        }
        let (start, seen) = (pane.start_count(), &pane.place.seen);
        let link = seen.link.clone();
        let link = link.filter(|_| by_itself && self.settings.files_follow);
        // After a press the files go where the shell is, if that is root's.
        let finder = pane.place.finder();
        let finder = finder.filter(|_| !by_itself && self.settings.files_follow);
        let visit = pane.files.as_ref().map(|p| p.visit);
        // By itself only to someone who came through sudo, and never to several at once.
        let gives = !guest && (!by_itself || seen.by_sudo && !seen.together && alone);
        // If it is wrong, it must not be sent twice.
        if by_itself && gives && self.is_password_out(id) {
            return self.settle_later(id);
        }
        let Some(access) = self.access(id).filter(|a| !a.busy) else {
            return;
        };
        let kept = access.files.clone();
        let tried = by_itself && std::mem::replace(&mut access.tried, true);
        if tried && kept.is_none() {
            return;
        }
        access.busy = true;
        let gives = gives && !tried;
        let typed = match how {
            Sudo::Typed(password) => Some(password),
            Sudo::Follow | Sudo::Pressed => None,
        };
        let asked = typed.is_some();
        let user = connection.user().to_owned();
        let login = self.sudo_login(&host, &user);
        let login = login.filter(|l| gives && !asked && self.safe.is_refused(l).is_none());
        let saved = login.as_ref().and_then(|l| self.password_of(l));
        if let Some(login) = login.as_ref() {
            self.safe.sends(login);
        }
        if let Some(panel) = self.panel(id) {
            panel.loading = true;
        }
        let (at, within) = (Arc::downgrade(&connection), self.panes[&id].inside());
        let work = async move {
            let mut sent = false;
            let top = RemotePath::absolute("/").expect("an absolute path");
            let opened = async {
                if let Some(files) = kept
                    && files.resolve(&top).await.is_ok()
                {
                    return Ok(files);
                }
                if tried {
                    return Err(Error::Password);
                }
                if let Some(inside) = inside {
                    return connection.files_in(&inside).await;
                }
                if typed.is_some() {
                    return connection.files_as_root(typed).await;
                }
                match connection.files_as_root(None).await {
                    Err(Error::Password) if saved.is_some() => {
                        sent = true;
                        connection.files_as_root(saved).await
                    }
                    other => other,
                }
            };
            let opened = opened.await;
            let folder = match (&opened, link) {
                (Ok(files), Some(link)) => files.resolve(&link).await.ok(),
                (Ok(files), None) => match finder {
                    Some(finder) => theirs(&finder, files).await,
                    None => None,
                },
                _ => None,
            };
            (opened, sent, folder)
        };
        self.link.run(work, move |s, (opened, sent, folder), tx| {
            let keeps = s.settings.files_follow_sudo;
            if let Some(login) = &login {
                s.safe.answered(login, sent && opened.is_err());
            }
            if let Some(access) = s.access.iter_mut().find(|a| a.is_for(&at, &within)) {
                access.busy = false;
                access.files = opened.as_ref().ok().filter(|_| keeps).cloned();
            }
            if s.panes.get(&id).is_none_or(|p| p.start_count() != start) {
                return;
            }
            let Some(panel) = s.panel(id) else { return };
            panel.loading = false;
            match opened {
                Ok(files) if by_itself => {
                    let shown = s.shown_files().is_some_and(|(shown, _)| shown == id);
                    if s.wants_other(id) != Some(true) || !shown || s.is_in_use(id) {
                        s.settle_root(id);
                        return;
                    }
                    let mut there = s.panel(id).and_then(|p| p.folder.clone());
                    // Not the folder in sight, which any program could have reported.
                    if s.settings.files_follow {
                        let folder = folder.unwrap_or_else(|| files.home().clone());
                        if let Some(pane) = s.panes.get_mut(&id) {
                            pane.place.is_at(&folder);
                        }
                        there = Some(folder);
                    }
                    s.show_opened(id, files.again(), there, true);
                    s.watch_root(id);
                }
                Ok(files) => {
                    s.once_free(id, tx, move |s, _| {
                        // Where they are by then.
                        let panel = s.panel(id);
                        let went_on = panel.as_ref().map(|p| p.visit) != visit;
                        let mut there = panel.and_then(|p| p.folder.clone());
                        if let Some(folder) = folder.filter(|_| !went_on) {
                            if let Some(pane) = s.panes.get_mut(&id) {
                                pane.place.is_at(&folder);
                            }
                            there = Some(folder);
                        }
                        s.show_opened(id, files.again(), there, true);
                        // The shell may have changed hands meanwhile, or do so later.
                        s.settle_root(id);
                        s.watch_root(id);
                    });
                }
                // The button says that the shell is root's. That is all.
                Err(_) if by_itself => {}
                Err(Error::Password) => {
                    let ask = Dialog::sudo(id, &user, host.title(), asked);
                    s.once_free(id, tx, |s, tx| s.show(ask, tx));
                }
                Err(e) if guest => s.say(tf!("Root file access failed. {e}", e)),
                Err(e) => s.say(tf!("sudo file access failed. {e}", e)),
            }
        });
    }

    fn go(&mut self, id: PaneId, folder: RemotePath) {
        let link = self.link.clone();
        let Some(panel) = self.panel(id) else { return };
        let Some(files) = panel.files.clone() else {
            return;
        };
        panel.visit += 1;
        let visit = panel.visit;
        panel.loading = true;
        if let Some(entries) = panel.seen.get(&folder).cloned()
            && panel.show(&folder, entries)
        {
            link.app
                .update(move |_, tx| tx.scroll_to_instant(list_key(id), 0.0, 0.0));
        }
        // The first click has asked for it already. A folder in sight is read again, as it may just
        // have been changed.
        if panel.folder.as_ref() != Some(&folder)
            && let Some(waits) = panel.ahead.get_mut(&folder)
        {
            *waits = Some(visit);
            return;
        }
        let to = folder.clone();
        let work = async move { files.list(&to).await };
        link.run(work, move |s, result, tx| {
            s.arrive(id, visit, folder, result, tx);
        });
    }

    /// Shows a folder that was gone to, unless the user has gone on since.
    fn arrive(
        &mut self,
        id: PaneId,
        visit: u64,
        folder: RemotePath,
        result: Result<Vec<Entry>, Error>,
        tx: &mut Tx,
    ) {
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        let Some(panel) = pane.files.as_mut().filter(|p| p.visit == visit) else {
            return;
        };
        panel.loading = false;
        match result {
            Ok(entries) => {
                pane.kept = None;
                panel.keep(folder.clone(), Cow::Borrowed(&entries));
                if panel.show(&folder, entries) {
                    tx.scroll_to_instant(list_key(id), 0.0, 0.0);
                }
            }
            Err(e) => {
                panel.seen.remove(&folder);
                let lost = panel.folder.is_none() && pane.kept.as_ref() == Some(&folder);
                let shown = folder.shown();
                panel.error = Some(match lost {
                    true => tf!("{shown} is no longer accessible. {e}", shown, e),
                    false => format!("{shown}: {e}"),
                });
                let back = panel.folder.as_ref().map(RemotePath::to_string);
                panel.path = field(&back.unwrap_or_default());
            }
        }
    }

    /// Reads a folder that was only clicked, as the second click may be on its way.
    fn read_ahead(&mut self, id: PaneId, at: usize) {
        let link = self.link.clone();
        let Some(panel) = self.panel(id) else { return };
        let Some(entry) = panel.entries.get(at).filter(|e| e.kind == Kind::Folder) else {
            return;
        };
        let folder = entry.path.clone();
        if panel.seen.contains_key(&folder) || panel.ahead.contains_key(&folder) {
            return;
        }
        let Some(files) = panel.files.clone() else {
            return;
        };
        panel.ahead.insert(folder.clone(), None);
        let (to, reader) = (folder.clone(), files.clone());
        let work = async move { reader.list(&to).await };
        link.run(work, move |s, result, tx| {
            let Some(panel) = s.panel(id) else { return };
            // Opened anew since, maybe as someone else.
            if !panel.files.as_ref().is_some_and(|f| Arc::ptr_eq(f, &files)) {
                return;
            }
            let visit = panel.ahead.remove(&folder).flatten();
            if let Some(visit) = visit.filter(|v| *v == panel.visit) {
                return s.arrive(id, visit, folder, result, tx);
            }
            if let Ok(entries) = result {
                panel.keep(folder, Cow::Owned(entries));
            }
        });
    }

    /// The terminal has moved, and the files go along.
    pub fn follow_to(&mut self, id: PaneId, folder: RemotePath) {
        let shown = self.shown_files().is_some_and(|(shown, _)| shown == id);
        let there = self
            .panel(id)
            .is_some_and(|p| p.folder.as_ref() == Some(&folder));
        if !shown || there {
            return;
        }
        let local = self.panes.get(&id).filter(|p| p.is_local());
        let Some(files) = local.and_then(|p| p.files.as_ref()?.opened()) else {
            return self.go(id, folder);
        };
        // What a shell shows may be about another computer.
        let to = folder.clone();
        let look = async move { crate::here::is_folder(&files, &to).await };
        self.link.run(look, move |s, is_there, _| {
            let still = |p: &Pane| p.place.is_still_at(&folder);
            if is_there && s.panes.get(&id).is_some_and(still) {
                s.go(id, folder);
            }
        });
    }

    /// Sorts all files by the same, here and from now on.
    fn sort_files(&mut self, sort: FileSort) {
        self.settings.files_sort = sort;
        for pane in self.panes.values_mut() {
            if let Some(panel) = &mut pane.files {
                panel.sort_by(sort);
            }
        }
        self.save_settings();
    }

    pub fn refresh(&mut self, id: PaneId) {
        if let Some(folder) = self.panel(id).and_then(|p| p.folder.clone()) {
            self.go(id, folder);
        }
    }

    fn open_entry(&mut self, id: PaneId, at: usize, tx: &mut Tx) {
        let Some(entry) = self.panel(id).and_then(|p| p.entries.get(at).cloned()) else {
            return;
        };
        match entry.kind {
            Kind::Folder => self.go(id, entry.path),
            _ => self.open_with(id, &entry, self.settings.external_editor_in_menu, tx),
        }
    }

    /// Opens a file to edit it here.
    fn edit_entry(&mut self, id: PaneId, entry: &Entry, tx: &mut Tx) {
        if let Some(panel) = self.panel(id)
            && let Some(files) = panel.files.clone()
        {
            let root = panel.root;
            self.edit_file(id, files, entry.path.clone(), root, tx);
        }
    }

    /// Opens a file in the program that is set for that, or here.
    fn open_with(&mut self, id: PaneId, entry: &Entry, here: bool, tx: &mut Tx) {
        if here {
            return self.edit_entry(id, entry, tx);
        }
        if let Some(panel) = self.panel(id)
            && let Some(files) = panel.files.clone()
        {
            let root = panel.root;
            self.open_file(id, files, entry.path.clone(), root, tx);
        }
    }

    fn download(&mut self, id: PaneId, tx: &mut Tx) {
        let Some(items) = self.panel(id).map(|p| p.chosen()).filter(|i| !i.is_empty()) else {
            return;
        };
        let root = self.panel(id).is_some_and(|p| p.root);
        let options = FileDialogOptions {
            title: t("Download to").into(),
            directory: downloads(),
            ..Default::default()
        };
        crate::picker::open_folder(&self.link, tx, options, move |s: &mut Window, picked, _| {
            match picked {
                Ok(Some(_)) if s.panel(id).is_some_and(|p| p.root != root) => {
                    s.say(t("Download cancelled: file user changed"));
                }
                Ok(Some(to)) => s.copy(id, Copy::Down { items, to }, Replace::Never),
                Ok(None) => {}
                Err(e) => s.say(tf!("Folder dialog failed. {e}", e)),
            }
        });
    }

    fn pick_uploads(&mut self, id: PaneId, tx: &mut Tx) {
        let options = FileDialogOptions {
            title: t("Upload").into(),
            ..Default::default()
        };
        // The folder in sight when this was asked for is the one that is meant.
        let place = |p: &mut FilesPanel| (p.folder.clone(), p.root);
        let meant = self.panel(id).map(place);
        crate::picker::open_files(&self.link, tx, options, move |s: &mut Window, picked, _| {
            match picked {
                Ok(Some(items)) => {
                    if s.panel(id).map(place) == meant {
                        s.upload(id, items);
                    } else {
                        s.say(t("Upload cancelled: folder changed"));
                    }
                }
                Ok(None) => {}
                Err(e) => s.say(tf!("File dialog failed. {e}", e)),
            }
        });
    }

    fn upload(&mut self, id: PaneId, items: Vec<PathBuf>) {
        match self.panel(id).and_then(|p| p.folder.clone()) {
            Some(to) => self.copy(id, Copy::Up { items, to }, Replace::Never),
            None => self.say(t("Upload cancelled: no folder open")),
        }
    }

    /// Removes what uploads left behind when the last connection broke.
    pub fn clear_leftovers(&mut self, id: PaneId) {
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        let Some(connection) = pane.connection.clone() else {
            return;
        };
        let left = std::mem::take(&mut pane.leftovers);
        if left.is_empty() {
            return;
        }
        let inside = pane.inside();
        let work = async move {
            let files = match inside {
                Some(inside) => connection.files_in(&inside).await,
                None => connection.files().await,
            };
            let mut stayed = Vec::new();
            for one in &left {
                let gone = match &files {
                    Ok(files) => files.clear_leftover(one).await.map_err(|e| e.to_string()),
                    Err(e) => Err(e.to_string()),
                };
                if let Err(why) = gone {
                    stayed.push((one.clone(), why));
                }
            }
            (left, stayed)
        };
        self.link.run(work, move |s, (left, stayed), _| {
            match stayed.first() {
                None => s.say(tf!(
                    "Removed partial upload: {left}",
                    left = some_names(&left)
                )),
                Some((_, why)) => {
                    let still: Vec<_> = stayed.iter().map(|(l, _)| l.clone()).collect();
                    s.say(tf!(
                        "Remove manually from the server: {still}. {why}",
                        still = some_names(&still),
                        why
                    ));
                }
            }
            s.refresh(id);
        });
    }

    /// Copies files. If names are taken it asks first, and comes back with
    /// what to do about them.
    pub fn copy(&mut self, id: PaneId, copy: Copy, replace: Replace) {
        let number = self.id();
        let link = self.link.clone();
        let Some(panel) = self.panel(id) else { return };
        let Some(files) = panel.files.clone() else {
            return;
        };
        let app = link.app.clone();
        // One report on its way at a time, or a fast copy would flood the window.
        let busy = Arc::new(AtomicBool::new(false));
        let report = move |progress: Progress| {
            if busy.swap(true, Ordering::Relaxed) {
                return;
            }
            let busy = busy.clone();
            app.update_if(move |s, _| {
                busy.store(false, Ordering::Relaxed);
                let transfer = s
                    .panel(id)
                    .and_then(|p| p.transfers.iter_mut().find(|t| t.id == number));
                let known = transfer.is_some();
                if let Some(transfer) = transfer {
                    transfer.progress = progress;
                }
                known && s.is_shown(id)
            });
        };
        let (upload, work) = (matches!(copy, Copy::Up { .. }), copy.clone());
        let work = async move {
            match &work {
                Copy::Down { items, to } => {
                    let replace = replace != Replace::Never;
                    files.download(items, to, replace, &report).await
                }
                Copy::Up { items, to } => files.upload(items, to, replace, &report).await,
            }
        };
        let task = link.run(work, move |s, result, tx| {
            let Some(panel) = s.panel(id) else { return };
            let count = panel.transfers.len();
            panel.transfers.retain(|t| t.id != number);
            if panel.transfers.len() == count {
                return;
            }
            match result {
                Ok(()) if upload => s.refresh(id),
                Ok(()) => {
                    if let Copy::Down { to, .. } = &copy {
                        s.say(tf!("Downloaded to {to}", to = to.display()));
                    }
                }
                Err(Error::Exists(names)) => {
                    let keeps = s.settings.leave_backups;
                    s.show(Dialog::replace(id, copy, &names, keeps), tx)
                }
                Err(e) => {
                    s.refresh(id);
                    match e {
                        Error::Partly {
                            done,
                            failed,
                            stopped,
                        } => {
                            let dialog = Dialog::partly(t("copied"), done, &failed, stopped);
                            s.show_in_turn(dialog, tx);
                        }
                        e => s.say(tf!("Not copied. {e}", e)),
                    }
                }
            }
            s.let_go(id, tx);
        });
        let progress = Progress::default();
        panel.transfers.push(Transfer {
            id: number,
            upload,
            progress,
            task,
        });
    }

    /// Runs one change on the server, then shows the folder again.
    fn change<F>(&mut self, id: PaneId, work: impl FnOnce(Arc<Files>) -> F)
    where
        F: Future<Output = Result<(), Error>> + Send + 'static,
    {
        let Some(files) = self.panel(id).and_then(|p| p.files.clone()) else {
            return;
        };
        self.link.run(work(files), move |s, result, tx| {
            match result {
                Ok(()) => {}
                Err(Error::Partly {
                    done,
                    failed,
                    stopped,
                }) => {
                    let dialog = Dialog::partly(t("deleted"), done, &failed, stopped);
                    s.show_in_turn(dialog, tx);
                }
                Err(e) => s.say(e.to_string()),
            }
            s.refresh(id);
        });
    }

    /// Whether Windows takes this as a name. It would put some elsewhere, and its own programs could
    /// not delete others.
    fn takes_name(&mut self, id: PaneId, name: &str) -> bool {
        let local = self.panes.get(&id).is_some_and(Pane::is_local);
        let bad = cfg!(windows) && local && !tty_ssh::is_name_here(name);
        if bad {
            self.say(t("Windows does not allow this name"));
        }
        !bad
    }

    pub fn create_remote_folder(&mut self, id: PaneId, name: &str) {
        if !self.takes_name(id, name) {
            return;
        }
        let Some(folder) = self.panel(id).and_then(|p| p.folder.clone()) else {
            return;
        };
        let path = folder.join(name.as_bytes());
        self.change(id, |files| async move { files.create_folder(&path).await });
    }

    pub fn rename_remote(&mut self, id: PaneId, from: RemotePath, name: &str) {
        if !self.takes_name(id, name) {
            return;
        }
        let Some(folder) = from.parent() else { return };
        let to = folder.join(name.as_bytes());
        self.change(id, |files| async move { files.rename(&from, &to).await });
    }

    pub fn set_permissions(&mut self, id: PaneId, paths: Vec<RemotePath>, mode: u32) {
        self.change(
            id,
            |files| async move { files.set_mode(&paths, mode).await },
        );
    }

    fn ask_permissions(&mut self, id: PaneId, tx: &mut Tx) {
        let Some(items) = self.panel(id).map(|p| p.chosen()) else {
            return;
        };
        let title = match items.as_slice() {
            [] => return,
            [one] => tf!("Permissions of {one}", one = one.name),
            all => tf!("Permissions of {n} items", n = all.len()),
        };
        let first = items[0].mode;
        let same = items.iter().all(|i| i.mode == first);
        let now = first.filter(|_| same);
        let label = now.map_or(t("Such as 644").into(), |mode| {
            tf!("Now {mode}", mode = rights(mode))
        });
        let value = now.map_or(String::new(), digits);
        let then = Then::Permissions(id, items.into_iter().map(|i| i.path).collect());
        self.show(
            Dialog::prompt(&title, &label, &value, t("Change"), then),
            tx,
        );
    }

    pub fn delete_remote(&mut self, id: PaneId, items: Vec<Entry>) {
        self.change(id, |files| async move {
            files
                .remove(items.into_iter().map(|i| i.path).collect())
                .await
        });
    }

    fn ask_delete_files(&mut self, id: PaneId, tx: &mut Tx) {
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        let Some(panel) = &pane.files else { return };
        let items = panel.chosen();
        if items.is_empty() {
            return;
        }
        if panel.has_drives() {
            return;
        }
        let folder = panel.folder.as_ref().map(RemotePath::shown);
        let folder = folder.unwrap_or_default();
        let who = if panel.root { t(" as root") } else { "" };
        // The terminal may show a server by now, so it is said whose files they are.
        let place = match &pane.source {
            Source::Local(shell) => {
                let path = match items.as_slice() {
                    [one] => one.path.shown(),
                    _ => tf!("From {place}", place = folder),
                };
                match shell.linux() {
                    Some(linux) => tf!("{path} in {linux} on this computer", path, linux),
                    None => tf!("{path} on this computer", path),
                }
            }
            _ => tf!(
                "From {place}",
                place = tf!("{folder} on {pane}{who}", folder, pane = pane.name(), who)
            ),
        };
        let prod = self.is_prod(pane);
        self.show(Dialog::delete_files(id, items, &place, prod), tx);
    }

    fn ask_rename_file(&mut self, id: PaneId, tx: &mut Tx) {
        let first = self
            .panel(id)
            .filter(|p| !p.has_drives())
            .and_then(|p| p.chosen().into_iter().next());
        if let Some(entry) = first {
            let then = Then::RenameFile(id, entry.path);
            self.show(
                Dialog::prompt(t("Rename"), t("Name"), &entry.name, t("Rename"), then),
                tx,
            );
        }
    }

    fn open_filter(&mut self, id: PaneId, tx: &mut Tx) {
        let Some(panel) = self.panel(id) else { return };
        panel.filter.get_or_insert_with(|| field(""));
        tx.focus_when_shown(filter_key(id), false);
    }

    fn close_filter(&mut self, id: PaneId, tx: &mut Tx) {
        let Some(panel) = self.panel(id) else { return };
        panel.filter = None;
        panel.refilter();
        tx.focus(list_key(id), false);
    }

    /// Enter and Down go from the filter to the first name it left.
    fn filter_keys(&mut self, id: PaneId, event: &KeyEvent, tx: &mut Tx) -> bool {
        match event.key {
            Key::Escape => self.close_filter(id, tx),
            Key::Enter | Key::Down => {
                let Some(panel) = self.panel(id).filter(|p| !p.entries.is_empty()) else {
                    return true;
                };
                panel.selected = BTreeSet::from([0]);
                panel.anchor = 0;
                tx.scroll_into_view_in(list_key(id), "file-0".to_owned());
                tx.focus(list_key(id), false);
            }
            _ => return false,
        }
        true
    }

    fn list_key(&mut self, id: PaneId, event: &KeyEvent, tx: &mut Tx) -> bool {
        let Some(panel) = self.panel(id) else {
            return false;
        };
        let last = panel.entries.len().saturating_sub(1);
        let to = match event.key {
            Key::Up => panel
                .anchor
                .saturating_sub(usize::from(!panel.selected.is_empty())),
            Key::Down => (panel.anchor + usize::from(!panel.selected.is_empty())).min(last),
            Key::Home => 0,
            Key::End => last,
            Key::Enter => {
                let at = panel.anchor;
                if panel.selected.len() == 1 {
                    self.open_entry(id, at, tx);
                }
                return true;
            }
            // As in the Finder. Few Macs have a key that deletes forwards.
            Key::Backspace if crate::keys::MAC && event.mods.cmd => {
                self.ask_delete_files(id, tx);
                return true;
            }
            Key::Backspace => {
                if let Some(up) = panel.folder.as_ref().and_then(RemotePath::parent) {
                    self.go(id, up);
                }
                return true;
            }
            Key::Delete => {
                self.ask_delete_files(id, tx);
                return true;
            }
            Key::Function(2) => {
                self.ask_rename_file(id, tx);
                return true;
            }
            Key::Function(5) => {
                self.refresh(id);
                return true;
            }
            Key::Command('f') => {
                self.open_filter(id, tx);
                return true;
            }
            Key::Escape if panel.filter.is_some() => {
                self.close_filter(id, tx);
                return true;
            }
            Key::Command('a') => {
                panel.selected = (0..panel.entries.len()).collect();
                return true;
            }
            _ => return false,
        };
        if !panel.entries.is_empty() {
            panel.select(to, rune::Mods::NONE);
            tx.scroll_into_view_in(list_key(id), format!("file-{to}"));
        }
        true
    }
}

fn list_key(id: PaneId) -> String {
    format!("files-{}", id.0)
}

/// The full paths of the first few, for a message.
pub fn some_names(left: &[Leftover]) -> String {
    let mut names: Vec<_> = left.iter().take(3).map(|l| l.path.shown()).collect();
    if left.len() > 3 {
        names.push(tf!("and {n} more", n = left.len() - 3));
    }
    names.join(t(", "))
}

fn filter_key(id: PaneId) -> String {
    format!("files-filter-{}", id.0)
}

/// The field that narrows the folder down, and how much of it is left in sight.
fn filter(l: &'static Look, id: PaneId, panel: &FilesPanel, width: f32) -> Option<El> {
    let typed = panel.filter.as_ref()?;
    let close = icon_button(l, "files-filter-close", &icons::CLOSE, t("Show all (Esc)"))
        .size(22.0, 22.0)
        .on_press(move |s: &mut Window, tx: &mut Tx| s.close_filter(id, tx));
    // A field does not shrink by itself: it gets the sidebar, less what is around it.
    let field = TextInput::new(typed)
        .plain()
        .label(t("Filter this folder"))
        .placeholder(t("Filter this folder"))
        .width(Some(width - 72.0))
        .on_edit_opt(move |s: &mut Window| s.panel(id)?.filter.as_mut())
        .on_change(move |s: &mut Window, _| {
            if let Some(panel) = s.panel(id) {
                panel.refilter();
            }
        })
        .on_key(move |s: &mut Window, event, tx| s.filter_keys(id, event, tx))
        .build(&l.kit)
        .key(filter_key(id));
    let input = row()
        .w_full()
        .pl(8.0)
        .pr(3.0)
        .gap(4.0)
        .items_center()
        .radius(6.0)
        .fill(l.hover)
        .border(1.0, l.accent)
        .child(icon(&icons::SEARCH, 13.0).color(l.faint))
        .child(col().grow(1.0).min_w(0.0).child(field))
        .child(close);
    let hidden = panel.all.len() - panel.entries.len();
    let count = (hidden > 0).then(|| {
        let words = tf!(
            "{n} of {all} shown, {hidden} hidden",
            n = panel.entries.len(),
            all = panel.all.len(),
            hidden
        );
        row().w_full().px(13.0).pb(6.0).child(
            text(words)
                .key("files-hidden")
                .font(TINY)
                .color(l.accent)
                .role("status"),
        )
    });
    Some(
        col()
            .w_full()
            .child(row().w_full().px(8.0).pb(4.0).child(input))
            .children(count),
    )
}

pub fn menu(
    s: &Window,
    id: PaneId,
    mut menu: Menu,
    then: impl Fn(&str, Box<dyn Fn(&mut Window, &mut Tx)>) -> MenuItem,
) -> Menu {
    let Some(panel) = s.panes.get(&id).and_then(|p| p.files.as_ref()) else {
        return menu;
    };
    let local = s.panes.get(&id).is_some_and(Pane::is_local);
    let chosen = panel.chosen();
    let download =
        || then(t("Download…"), Box::new(move |s, tx| s.download(id, tx))).icon(&icons::DOWNLOAD);
    if !local && chosen.len() > 1 {
        menu = menu.item(download());
    }
    if let [entry] = chosen.as_slice() {
        if entry.kind == Kind::Folder {
            let path = entry.path.clone();
            menu = menu.item(
                then(t("Open"), Box::new(move |s, _| s.go(id, path.clone())))
                    .icon(&icons::FOLDER_OPEN),
            );
        } else {
            let file = entry.clone();
            let edit = move |s: &mut Window, tx: &mut Tx| s.edit_entry(id, &file, tx);
            let program = &s.settings.external_editor;
            let label = match program.is_empty() {
                true => t("Edit").to_owned(),
                false => {
                    let file = entry.clone();
                    let open = move |s: &mut Window, tx: &mut Tx| s.open_with(id, &file, false, tx);
                    let label = tf!("Open in {name}", name = crate::outside::name(program));
                    menu = menu.item(then(&label, Box::new(open)).icon(&icons::WINDOW));
                    tf!("Edit in {name}", name = tty_core::NAME)
                }
            };
            menu = menu.item(then(&label, Box::new(edit)).icon(&icons::PENCIL));
        }
        let path = entry.path.to_string();
        if !local {
            menu = menu.item(download());
        }
        menu = menu.item(
            then(t("Copy path"), Box::new(move |_, tx| tx.copy(path.clone()))).icon(&icons::COPY),
        );
        if !panel.has_drives() {
            let rename = move |s: &mut Window, tx: &mut Tx| s.ask_rename_file(id, tx);
            menu = menu.item(then(t("Rename…"), Box::new(rename)).icon(&icons::TEXT_SELECT));
        }
    }
    if !chosen.is_empty() && !panel.has_drives() {
        let ask = move |s: &mut Window, tx: &mut Tx| s.ask_permissions(id, tx);
        // Windows has no such bits.
        if !(local && cfg!(windows)) {
            menu = menu.item(then(t("Permissions…"), Box::new(ask)).icon(&icons::KEY));
        }
        let delete = then(
            t("Delete…"),
            Box::new(move |s, tx| s.ask_delete_files(id, tx)),
        );
        menu = menu
            .separator()
            .item(delete.icon(&icons::TRASH).danger(true))
            .separator();
    }
    let new_folder = move |s: &mut Window, tx: &mut Tx| {
        s.show(
            Dialog::prompt(
                t("New folder"),
                t("Name"),
                "",
                t("Create"),
                Then::RemoteFolder(id),
            ),
            tx,
        );
    };
    if !local {
        let upload = then(t("Upload…"), Box::new(move |s, tx| s.pick_uploads(id, tx)));
        menu = menu.item(upload.icon(&icons::UPLOAD));
    }
    menu.item(then(t("New folder…"), Box::new(new_folder)).icon(&icons::FOLDER_PLUS))
        .item(then(t("Refresh"), Box::new(move |s, _| s.refresh(id))).icon(&icons::REFRESH_CW))
}

/// Takes the place of the files until there is something to see of them.
fn not_yet(l: &'static Look, id: PaneId, error: Option<&str>) -> El {
    let out = col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(16.0)
        .gap(10.0)
        .center();
    match error {
        None => out.child(
            row()
                .key("files-loading")
                .gap(10.0)
                .items_center()
                .role("status")
                .child(rune_kit::Spinner::new().build(&l.kit))
                .child(text(t("Loading files")).font(BODY).color(l.muted)),
        ),
        Some(error) => out
            .key("files-failed")
            .child(
                text(tf!("The files did not load. {error}", error))
                    .font(SMALL)
                    .color(l.muted)
                    .wrap(),
            )
            .child(
                Button::new(t("Try again"))
                    .variant(ButtonVariant::Neutral)
                    .on_press(move |s: &mut Window| s.retry_files(id))
                    .build(&l.kit),
            ),
    }
}

/// `shield` is there where someone has something to gain from sudo, and set when their shell has
/// it already. With `local` they are those of this computer.
pub fn view(
    l: &'static Look,
    id: PaneId,
    panel: Option<&FilesPanel>,
    shield: Option<bool>,
    local: bool,
    width: f32,
) -> El {
    let Some(panel) = panel else {
        return not_yet(l, id, None);
    };
    if panel.files.is_none()
        && let Some(error) = &panel.error
    {
        return not_yet(l, id, Some(error));
    }
    if panel.folder.is_none() && panel.loading {
        return not_yet(l, id, None);
    }
    let mut out = col()
        .key(format!("files-of-{}", id.0))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .on_drop_files(move |s: &mut Window, paths, _| {
            if let Some(panel) = s.panel(id) {
                panel.dropping = false;
            }
            s.upload(id, paths.to_vec());
        })
        .on_drop_hover(move |s: &mut Window, over, _| {
            if let Some(panel) = s.panel(id) {
                panel.dropping = over;
            }
        })
        .child(tools(l, id, panel, shield, local))
        .child(path_field(l, id, panel))
        .children(filter(l, id, panel, width))
        .children((!panel.entries.is_empty()).then(|| sorting(l, id, panel)))
        .child(list(l, id, panel));
    out = out.children(panel.transfers.iter().map(|t| transfer(l, id, t, local)));
    let over = panel.over.and_then(|at| panel.entries.get(at));
    if panel.dropping || over.is_some() {
        let to = match over {
            Some(folder) => folder.name.clone(),
            None => panel.folder.as_ref().map_or(String::new(), |f| f.name()),
        };
        // The rows stay in sight, to drop on one of the folders.
        out = out.child(
            col()
                .pin(Some(4.0), Some(2.0), Some(4.0), Some(6.0))
                .justify_end()
                .inert()
                .radius(8.0)
                .border(1.5, l.accent)
                .child(
                    row().w_full().padding(8.0).justify_center().child(
                        row().px(10.0).py(5.0).radius(6.0).fill(l.accent).child(
                            text(match local {
                                true => tf!("Copy to {to}", to),
                                false => tf!("Upload to {to}", to),
                            })
                            .font(SMALL)
                            .color(l.card)
                            .truncate(),
                        ),
                    ),
                ),
        );
    }
    out
}

fn tools(
    l: &'static Look,
    id: PaneId,
    panel: &FilesPanel,
    shield: Option<bool>,
    local: bool,
) -> El {
    let key = |name: &str| format!("files-{name}-{}", id.0);
    let up = panel.folder.as_ref().and_then(RemotePath::parent);
    let go_up = icon_button(
        l,
        key("up"),
        &icons::ARROW_UP,
        t("Up one folder (Backspace)"),
    );
    let go_up = match up {
        Some(up) => go_up.on_press(move |s: &mut Window| s.go(id, up.clone())),
        None => go_up.disabled(true).opacity(0.4),
    };
    let sudo = shield.map(|calls| {
        let inked = |symbol, help, ink: Color| {
            icon_inked(l, key("sudo"), symbol, help, ink, ink)
                .fill(ink.alpha(0.16))
                .border(1.0, ink)
        };
        let button = match (panel.root, calls) {
            (true, _) => inked(
                &icons::SHIELD_CHECK,
                t("Viewing as root. Switch back"),
                l.prod,
            ),
            (false, true) => inked(
                &icons::SHIELD,
                t("Terminal is root. Open files as root"),
                l.accent,
            ),
            (false, false) => icon_button(l, key("sudo"), &icons::SHIELD, t("Reopen with sudo")),
        };
        button.on_press(move |s: &mut Window| s.turn_root(id))
    });
    row()
        .w_full()
        .h(32.0)
        .px(5.0)
        .items_center()
        .child(go_up)
        .child(
            icon_button(l, key("home"), &icons::HOME, t("Home folder")).on_press(
                move |s: &mut Window| {
                    let home = s
                        .panel(id)
                        .and_then(|p| Some(p.files.as_ref()?.home().clone()));
                    if let Some(home) = home {
                        s.go(id, home);
                    }
                },
            ),
        )
        .child(
            icon_button(l, key("here"), &icons::LOCATE, t("Go to terminal folder"))
                .on_press(move |s: &mut Window| s.go_to_terminal(id)),
        )
        .child(
            icon_button(l, key("refresh"), &icons::REFRESH_CW, t("Refresh (F5)"))
                .on_press(move |s: &mut Window| s.refresh(id)),
        )
        .child(el().grow(1.0))
        .children(sudo)
        .child(
            icon_button(l, key("new"), &icons::FOLDER_PLUS, t("New folder")).on_press(
                move |s: &mut Window, tx: &mut Tx| {
                    let then = Then::RemoteFolder(id);
                    s.show(
                        Dialog::prompt(t("New folder"), t("Name"), "", t("Create"), then),
                        tx,
                    );
                },
            ),
        )
        .children((!local).then(|| {
            icon_button(l, key("upload"), &icons::UPLOAD, t("Upload"))
                .on_press(move |s: &mut Window, tx: &mut Tx| s.pick_uploads(id, tx))
        }))
}

fn path_field(l: &Look, id: PaneId, panel: &FilesPanel) -> El {
    let find = icon_button(
        l,
        format!("files-find-{}", id.0),
        &icons::SEARCH,
        crate::keys::shown(
            t("Filter this folder (Ctrl+F)"),
            t("Filter this folder (⌘F)"),
        ),
    )
    .size(26.0, 26.0)
    .on_press(move |s: &mut Window, tx: &mut Tx| {
        match s.panel(id).is_some_and(|p| p.filter.is_some()) {
            true => s.close_filter(id, tx),
            false => s.open_filter(id, tx),
        }
    });
    // A long path wraps, and the field grows with it.
    let path = row()
        .key(format!("files-path-box-{}", id.0))
        .grow(1.0)
        .min_w(0.0)
        .min_h(26.0)
        .px(8.0)
        .py(4.0)
        .items_center()
        .gap(6.0)
        .radius(6.0)
        .fill(l.hover)
        .children(
            panel
                .root
                .then(|| text("root").font(TINY).color(l.prod).role("status")),
        )
        .child(
            text_input(&panel.path, SMALL)
                .key(format!("files-path-{}", id.0))
                .wrap_anywhere()
                .label(t("Path"))
                .color(l.muted)
                .caret_color(l.accent)
                .grow(1.0)
                .min_w(0.0)
                .on_edit_opt(move |s: &mut Window| s.panel(id).map(|p| &mut p.path))
                .on_submit(move |s: &mut Window, _| {
                    let typed = s
                        .panel(id)
                        .map_or(String::new(), |p| p.path.text.trim().to_owned());
                    let native = |p: &Pane| p.is_native();
                    let native = s.panes.get(&id).is_some_and(native);
                    let folder = match native {
                        true => RemotePath::windows(&typed),
                        false => RemotePath::absolute(&typed),
                    };
                    match folder {
                        Some(folder) => s.go(id, folder),
                        None => s.say(t("Enter an absolute path")),
                    }
                }),
        )
        .children(
            panel
                .loading
                .then(|| text(t("Loading…")).font(TINY).color(l.faint).role("status")),
        );
    row()
        .w_full()
        .px(8.0)
        .pb(6.0)
        .gap(4.0)
        .items_center()
        .child(path)
        .child(find)
}

/// What the files are sorted by, above them.
fn sorting(l: &'static Look, id: PaneId, panel: &FilesPanel) -> El {
    let by = |name: &'static str, sort: FileSort, help: &'static str| {
        let on = panel.sort == sort;
        text(name)
            .key(format!("files-by-{name}-{}", id.0))
            .font(TINY)
            .color(if on { l.text } else { l.faint })
            .cursor(Cursor::Pointer)
            .role("radio")
            .checked(on)
            .help(help)
            .on_press(move |s: &mut Window| s.sort_files(sort))
    };
    row()
        .w_full()
        .px(13.0)
        .pb(4.0)
        .gap(12.0)
        .items_center()
        .child(by(t("Name"), FileSort::Name, t("Sort by name")))
        .child(el().grow(1.0))
        .child(by(t("Date"), FileSort::Date, t("The newest first")))
        .child(by(t("Size"), FileSort::Size, t("The largest first")))
}

fn list(l: &'static Look, id: PaneId, panel: &FilesPanel) -> El {
    let hint = |words: String| {
        col()
            .w_full()
            .px(12.0)
            .py(8.0)
            .child(text(words).font(SMALL).color(l.muted).wrap())
    };
    let list = col()
        .key(list_key(id))
        .label(t("Files"))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(6.0)
        .pb(6.0)
        .focusable(true)
        .no_focus_ring()
        .on_key(move |s: &mut Window, event, tx| s.list_key(id, event, tx))
        // A press beside the lines gives the keyboard back to where it came from.
        .on_press(|s: &mut Window, tx: &mut Tx| s.refocus(tx))
        .on_secondary_press(move |s: &mut Window, at, _| {
            if let Some(panel) = s.panel(id) {
                panel.selected.clear();
            }
            s.open_menu(About::Files(id), at);
        })
        .scroll(ScrollSpec::default());
    let list = if let Some(error) = &panel.error {
        list.child(hint(error.clone()))
    } else if panel.entries.is_empty() && !panel.all.is_empty() {
        let typed = panel.filter.as_ref().map_or("", |f| f.text.as_str());
        list.child(hint(tf!("No match for \u{201c}{typed}\u{201d}", typed)))
    } else if panel.entries.is_empty() {
        list.child(hint(if panel.loading {
            t("Loading…").into()
        } else {
            t("Empty folder").into()
        }))
    } else {
        list.child(
            col()
                .key("rows")
                .w_full()
                .growth(GrowthSpec::default())
                .virtual_rows(
                    panel.entries.len(),
                    ROW,
                    |_: &Window, i| format!("file-{i}").into(),
                    move |s: &Window, i| file_row(s, id, i),
                ),
        )
    };
    list.scroll_bar(&l.kit)
}

fn file_row(s: &Window, id: PaneId, at: usize) -> El {
    let l = s.look();
    let panel = s.panes.get(&id).and_then(|p| p.files.as_ref());
    let Some((panel, entry)) = panel.and_then(|p| Some((p, p.entries.get(at)?))) else {
        return el();
    };
    let folder = entry.kind == Kind::Folder;
    let symbol = if folder { &icons::FOLDER } else { &icons::FILE };
    let detail = match panel.sort {
        FileSort::Date => entry.modified.map_or(String::new(), |at| {
            age(UNIX_EPOCH + Duration::from_secs(at.into()))
        }),
        _ if folder => String::new(),
        _ => size(entry.size),
    };
    let mut hint = entry.name.clone();
    if let Some(mode) = entry.mode {
        hint.push_str(&format!(" · {}", rights(mode)));
    }
    if let Some(at) = entry.modified {
        hint.push_str(&format!(" · {}", ago(at)));
    }
    let line = row()
        .w_full()
        .h(ROW)
        .px(7.0)
        .gap(8.0)
        .items_center()
        .radius(6.0)
        .role("option")
        .a11y_selected(panel.selected.contains(&at))
        .help(hint)
        .child(icon(symbol, 14.0).color(if folder { l.accent } else { l.faint }))
        .child(
            text(entry.name.as_str())
                .font(BODY)
                .color(if entry.name.starts_with('.') {
                    l.muted
                } else {
                    l.text
                })
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .child(text(detail).font(SMALL).color(l.faint));
    let line = match folder {
        true => line
            .on_drop_files(move |s: &mut Window, paths, _| {
                let Some(panel) = s.panel(id) else { return };
                panel.over = None;
                let to = panel.entries.get(at).map(|e| e.path.clone());
                if let Some(to) = to {
                    let items = paths.to_vec();
                    s.copy(id, Copy::Up { items, to }, Replace::Never);
                }
            })
            .on_drop_hover(move |s: &mut Window, over, _| {
                if let Some(panel) = s.panel(id) {
                    match over {
                        true => panel.over = Some(at),
                        false if panel.over == Some(at) => panel.over = None,
                        false => {}
                    }
                }
            }),
        false => line,
    };
    let line = if panel.over == Some(at) {
        line.fill(l.accent.alpha(0.22))
    } else if panel.selected.contains(&at) {
        line.fill(l.active)
    } else {
        line.hover_fill(l.hover)
    };
    let line = pressed(line, l.press);
    line.on_press(move |s: &mut Window, tx: &mut Tx| {
        let mods = tx.mods();
        if let Some(panel) = s.panel(id) {
            panel.select(at, mods);
        }
        s.read_ahead(id, at);
        tx.focus(list_key(id), false);
    })
    .on_double_press(move |s: &mut Window, tx: &mut Tx| s.open_entry(id, at, tx))
    .on_secondary_press(move |s: &mut Window, point: PointerPress, _| {
        if let Some(panel) = s.panel(id)
            && !panel.selected.contains(&at)
        {
            panel.select(at, rune::Mods::NONE);
        }
        s.open_menu(About::Files(id), point);
    })
}

fn transfer(l: &'static Look, id: PaneId, transfer: &Transfer, local: bool) -> El {
    let Progress { done, total, name } = &transfer.progress;
    let part = if *total == 0 {
        0.0
    } else {
        (*done as f32 / *total as f32).clamp(0.0, 1.0)
    };
    let number = transfer.id;
    let verb = if local {
        t("Copying")
    } else if transfer.upload {
        t("Uploading")
    } else {
        t("Downloading")
    };
    col()
        .key(format!("copy-{number}"))
        .w_full()
        .px(12.0)
        .pt(7.0)
        .pb(9.0)
        .gap(6.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], l.line)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .items_center()
                .child(
                    text(format!("{verb} {name}"))
                        .font(SMALL)
                        .color(l.text)
                        .truncate()
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(
                    text(tf!(
                        "{done} of {total}",
                        done = size(*done),
                        total = size(*total)
                    ))
                    .font(SMALL)
                    .color(l.faint),
                )
                .child(
                    icon_button(l, "stop", &icons::CLOSE, t("Stop"))
                        .size(20.0, 20.0)
                        .on_press(move |s: &mut Window, tx: &mut Tx| {
                            if let Some(panel) = s.panel(id) {
                                panel.transfers.retain(|t| {
                                    if t.id == number {
                                        t.task.abort();
                                    }
                                    t.id != number
                                });
                            }
                            s.refresh(id);
                            s.let_go(id, tx);
                        }),
                ),
        )
        .child(
            el().w_full()
                .h(3.0)
                .radius(1.5)
                .fill(l.active)
                .role("progressbar")
                .label(verb)
                .child(el().h_full().w_frac(part).radius(1.5).fill(l.accent)),
        )
}

pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 || value >= 10.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Permission bits as `ls` shows them, such as `rw-r--r--`.
fn rights(mode: u32) -> String {
    let mut out = String::with_capacity(9);
    // What the special bits make of the `x` of the user, the group and the others.
    for (shift, special, letter) in [(6, 0o4000, 's'), (3, 0o2000, 's'), (0, 0o1000, 't')] {
        let bits = mode >> shift;
        out.push(if bits & 4 != 0 { 'r' } else { '-' });
        out.push(if bits & 2 != 0 { 'w' } else { '-' });
        out.push(match (bits & 1 != 0, mode & special != 0) {
            (true, true) => letter,
            (false, true) => letter.to_ascii_uppercase(),
            (true, false) => 'x',
            (false, false) => '-',
        });
    }
    out
}

/// Permission bits as `chmod` takes them.
fn digits(mode: u32) -> String {
    format!("{:03o}", mode & 0o7777)
}

/// Reads permission bits such as `644`.
pub fn mode_of(typed: &str) -> Option<u32> {
    let right = matches!(typed.len(), 3 | 4) && typed.bytes().all(|b| (b'0'..=b'7').contains(&b));
    u32::from_str_radix(typed, 8).ok().filter(|_| right)
}

/// How long ago, for a narrow column.
pub fn age(at: SystemTime) -> String {
    let age = SystemTime::now().duration_since(at).unwrap_or_default();
    match age.as_secs() / 60 {
        0 => t("now").into(),
        n @ 1..60 => tf!("{n} min", n),
        n @ 60..1440 => tf!("{n} h", n = n / 60),
        n @ 1440..525_600 => tf!("{n} d", n = n / 1440),
        n => tf!("{n} y", n = n / 525_600),
    }
}

/// How long ago, for a time in seconds since 1970.
fn ago(at: u32) -> String {
    let at = UNIX_EPOCH + Duration::from_secs(at.into());
    let Ok(age) = SystemTime::now().duration_since(at) else {
        return t("changed just now").into();
    };
    match age.as_secs() / 60 {
        0 => t("changed just now").into(),
        1 => t("changed 1 minute ago").into(),
        n @ 2..60 => tf!("changed {n} minutes ago", n),
        60..120 => t("changed 1 hour ago").into(),
        n @ 120..1440 => tf!("changed {n} hours ago", n = n / 60),
        1440..2880 => t("changed 1 day ago").into(),
        n @ 2880..525_600 => tf!("changed {n} days ago", n = n / 1440),
        525_600..1_051_200 => t("changed 1 year ago").into(),
        n => tf!("changed {n} years ago", n = n / 525_600),
    }
}

/// Where root's shell is, if that is in front of a terminal, as after `sudo -i`. `None` while it
/// is the user's own, also with `sudo something` running in it.
async fn theirs(finder: &Finder, root: &Files) -> Option<RemotePath> {
    let look = async {
        let (front, shell) = finder.find_shell().await.ok()??;
        shell.filter(|s| s.root)?;
        root.resolve(&front.link).await.ok()
    };
    tokio::time::timeout(FIRST_FIND, look).await.ok()?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_that_outgrows_the_cache_forgets_its_old_entries() {
        let mut panel = FilesPanel::new(FileSort::Name);
        let folder = RemotePath::absolute("/a").unwrap();
        let entry = Entry {
            path: RemotePath::absolute("/a/x").unwrap(),
            name: "x".into(),
            kind: Kind::File,
            link: false,
            size: 1,
            modified: None,
            mode: None,
        };
        let mut entries = vec![entry; LARGEST_SEEN];
        panel.keep(folder.clone(), Cow::Borrowed(&entries));
        assert_eq!(panel.seen[&folder], entries);
        entries.push(entries[0].clone());
        panel.keep(folder.clone(), Cow::Borrowed(&entries));
        assert!(!panel.seen.contains_key(&folder));
        entries.truncate(1);
        panel.keep(folder.clone(), Cow::Owned(entries));
        assert_eq!(panel.seen[&folder].len(), 1);
    }

    #[test]
    fn only_what_the_filter_leaves_in_sight_can_be_chosen() {
        let entry = |name: &str| Entry {
            path: RemotePath::absolute(&format!("/a/{name}")).unwrap(),
            name: name.into(),
            kind: Kind::File,
            link: false,
            size: 1,
            modified: None,
            mode: None,
        };
        let folder = RemotePath::absolute("/a").unwrap();
        let mut panel = FilesPanel::new(FileSort::Name);
        panel.show(
            &folder,
            vec![entry("app.log"), entry("app.toml"), entry("Error.LOG")],
        );
        panel.selected = (0..3).collect();
        panel.filter = Some(field("log"));
        panel.refilter();
        let names = |p: &FilesPanel| p.chosen().into_iter().map(|e| e.name).collect::<Vec<_>>();
        assert_eq!(names(&panel), ["app.log", "Error.LOG"]);
        // Read again, or sorted otherwise, it stays narrowed down.
        panel.sort_by(FileSort::Size);
        assert_eq!(panel.entries.len(), 2);
        // What comes back into sight is not selected by that.
        panel.selected.clear();
        panel.filter = None;
        panel.refilter();
        assert_eq!(panel.entries.len(), 3);
        assert!(panel.chosen().is_empty());
        // Another folder shows all of itself.
        panel.filter = Some(field("log"));
        let other = RemotePath::absolute("/b").unwrap();
        panel.show(&other, vec![entry("x"), entry("y")]);
        assert!(panel.filter.is_none());
        assert_eq!(panel.entries.len(), 2);
    }

    #[test]
    fn folders_stay_first_however_files_are_sorted() {
        let entry = |name: &str, kind: Kind, size: u64, modified: u32| Entry {
            path: RemotePath::absolute(&format!("/{name}")).unwrap(),
            name: name.into(),
            kind,
            link: false,
            size,
            modified: Some(modified),
            mode: None,
        };
        let mut all = [
            entry("z", Kind::Folder, 9, 3),
            entry("B", Kind::File, 5, 1),
            entry("a", Kind::File, 5, 4),
            entry("x", Kind::Folder, 1, 8),
            entry("c", Kind::File, 7, 2),
        ];
        arrange(&mut all, FileSort::Name);
        let mut panel = FilesPanel::new(FileSort::Name);
        panel.show(&RemotePath::absolute("/").unwrap(), all.into());
        let mut by = |sort| {
            panel.sort_by(sort);
            panel
                .entries
                .iter()
                .map(|e| e.name.as_str())
                .collect::<String>()
        };
        assert_eq!(by(FileSort::Name), "xzaBc");
        assert_eq!(by(FileSort::Date), "xzacB");
        assert_eq!(by(FileSort::Size), "xzcaB");
        assert_eq!(by(FileSort::Name), "xzaBc");
    }

    #[test]
    fn permissions_are_shown_and_read() {
        assert_eq!(rights(0o100_644), "rw-r--r--");
        assert_eq!(rights(0o106_754), "rwsr-sr--");
        assert_eq!(rights(0o041_776), "rwxrwxrwT");
        assert_eq!(
            (digits(0o100_044), digits(0o104_755)),
            ("044".into(), "4755".into())
        );
        assert_eq!(mode_of("0755"), Some(0o755));
        for wrong in ["", "64", "648", "+644", "06440", "u+x"] {
            assert_eq!(mode_of(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn sizes_stay_short() {
        let shown = [0, 999, 1000, 1024, 15 * 1024, 3 * 1024 * 1024, u64::MAX].map(size);
        assert_eq!(
            shown,
            [
                "0 B",
                "999 B",
                "1.0 KB",
                "1.0 KB",
                "15 KB",
                "3.0 MB",
                "16777216 TB"
            ]
        );
    }
}
