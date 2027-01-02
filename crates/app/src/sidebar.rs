//! The hosts on the left, in their folders.

use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use tty_lang::{t, tf};

use rune::{
    Color, Cursor, El, GrowthSpec, Key, KeyEvent, PointerPress, ScrollSpec, Side, Span, TextEdit,
    Tx, col, el, icon, row, text, text_input,
};
use rune_kit::ScrollBar as _;
use tty_core::{Guest, GuestKind, Host, HostId, Item, Library, MuxSession, Protocol, Tag, TreeRow};
use tty_session::Shell;

use crate::actions::Action;
use crate::below::{self, Part};
use crate::dialogs::Dialog;
use crate::guests::{self, GuestId, MuxId};
use crate::icons;
use crate::logos;
use crate::look::{BAR, BODY, FOLDER, Look, MEDIUM, SMALL, Under};
use crate::menus::{About, menu_under};
use crate::moving::{Moving, can_be_dragged, is_near_lines, takes_drops};
use crate::peek::Card;
use crate::picks::{Batch, Picks, Selected};
use crate::shells;
use crate::state::{Pane, Run, Source, Window, field};
use crate::view::{glider, pressed};

pub const UNDO: &str = crate::keys::shown("Ctrl+Z", "⌘Z");
pub const FIELD: &str = "host-filter";
pub const LIST: &str = "hosts";
pub const ROW: f32 = 30.0;
/// Above a group that is not the first.
const ABOVE: f32 = 8.0;
/// How much is seen of what is dragged, where it would go.
const GAP: f32 = 0.45;
const PILL: f32 = 22.0;
/// Around the lines in the card below the files.
pub const IN_CARD: f32 = 4.0;
/// How much further to the right a line begins than its folder.
const STEP: f32 = 14.0;
const MARK: f32 = 11.0;
const DOT: f32 = 6.0;
/// On a Mac the window's own buttons are in the first line too.
const NARROWEST: f32 = if crate::keys::MAC { 248.0 } else { 210.0 };
/// More tabs than this at once are a mistake.
const MOST_AT_ONCE: usize = 16;

pub struct Sidebar {
    pub filter: TextEdit,
    /// Among the hosts.
    pub picks: Picks,
    /// Below the files, which has a selection of its own.
    pub below: Picks,
    /// What was searched for when a line was last selected. Until then the search marks what
    /// Enter opens.
    picked_for: String,
    /// What is dragged along the list.
    pub moving: Option<Moving>,
    /// The list before and after the last move or delete.
    undo: Option<Box<[Library; 2]>>,
    pub card: Card,
    /// The width when a drag of its edge began.
    from: f32,
    /// How high the place for the hosts or files is. A guess until the first layout.
    pub room: f32,
    /// Whether something in the sidebar has the keyboard, and whether that is the search field.
    pub keyed: bool,
    searching: bool,
}

impl Default for Sidebar {
    fn default() -> Self {
        Sidebar {
            filter: field(""),
            keyed: false,
            searching: false,
            picks: Picks::default(),
            below: Picks::default(),
            picked_for: String::new(),
            moving: None,
            undo: None,
            card: Card::default(),
            from: 0.0,
            room: 560.0,
        }
    }
}

impl Sidebar {
    /// Where something new goes: into the selected folder, or else to the top level.
    pub fn folder(&self) -> String {
        match self.picks.cursor() {
            Some(Selected::Folder(path)) => path.clone(),
            _ => String::new(),
        }
    }
}

impl Window {
    pub fn filter_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        match event.key {
            Key::Up | Key::Down => {
                if self.sidebar.filter.text.trim().is_empty() {
                    return false;
                }
                self.step_found(event.key == Key::Down, tx);
                true
            }
            Key::Enter => {
                let query = self.sidebar.filter.text.trim().to_owned();
                if query.is_empty() {
                    return true;
                }
                match self.found_line() {
                    Some(one) => self.open_line(&one, tx),
                    None => match Host::parse_target(&query) {
                        Some(host) => self.open(host, tx),
                        None => {
                            self.say(tf!("No host matches {query}", query));
                            return true;
                        }
                    },
                }
                self.clear_search();
                true
            }
            Key::Escape => {
                self.clear_search();
                self.refocus(tx);
                true
            }
            _ => false,
        }
    }

    fn clear_search(&mut self) {
        self.sidebar.filter = field("");
        self.sidebar.picked_for.clear();
    }

    /// What Enter in the search field opens without a line selected: the best host, or else what
    /// runs on one, or else a shell. A shell is before an address, as nearly every single word
    /// could be one.
    fn best_line(&self) -> Option<Selected> {
        let query = self.sidebar.filter.text.trim();
        if query.is_empty() {
            return None;
        }
        if let Some(host) = self.library.best_host(query) {
            return Some(Selected::Host(host.id));
        }
        if let Some((host, guest)) = self.guests_with(query).first() {
            return Some(Selected::Guest(GuestId::new(host.id, guest)));
        }
        if let Some(id) = self.session_with(query) {
            return Some(Selected::Mux(id));
        }
        let shells = shells::matching(self, query);
        shells.first().map(|s| Selected::Shell(s.name.clone()))
    }

    /// The line that Enter in the search field opens.
    fn found_line(&self) -> Option<Selected> {
        let picked = self.sidebar.picks.cursor().filter(|one| {
            self.sidebar.picked_for == self.sidebar.filter.text
                && one.opens()
                && rows(self).iter().any(|row| row.selects() == **one)
        });
        picked.cloned().or_else(|| self.best_line())
    }

    /// Moves to the next or previous line that opens, from the search field.
    fn step_found(&mut self, down: bool, tx: &mut Tx) {
        let rows = rows(self);
        let found = self.found_line();
        let at = rows.iter().position(|row| Some(row.selects()) == found);
        let opens = |row: &&Row| row.selects().opens();
        let next = match (at, down) {
            (Some(at), true) => rows[at + 1..].iter().find(opens),
            (Some(at), false) => rows[..at].iter().rfind(opens),
            (None, _) => rows.iter().find(opens),
        };
        // At either end it stays where it is.
        let Some(row) = next.or_else(|| at.map(|at| &rows[at])) else {
            return;
        };
        tx.scroll_into_view(row.key());
        self.pick_line(row.selects());
    }

    /// Selects one line, which the search then keeps to.
    pub fn pick_line(&mut self, one: Selected) {
        self.keep_picks();
        self.picks_mut().only(one);
    }

    /// What is selected in the list in sight.
    pub fn picks(&self) -> &Picks {
        match self.is_files_in_sight() {
            true => &self.sidebar.below,
            false => &self.sidebar.picks,
        }
    }

    fn picks_mut(&mut self) -> &mut Picks {
        match self.is_files_in_sight() {
            true => &mut self.sidebar.below,
            false => &mut self.sidebar.picks,
        }
    }

    /// The lines of the list in sight.
    fn lines(&self) -> Vec<Row> {
        match self.is_files_in_sight() {
            true => below::lines(self),
            false => rows(self),
        }
    }

    /// Leaves out of the selection what is not there any more. Below the files that is also what
    /// belongs to another host, or shows no longer.
    pub fn drop_gone_picks(&mut self) {
        let shown: BTreeSet<Selected> = order(&below::lines(self)).into_iter().collect();
        self.sidebar.below.keep(|one| shown.contains(one));
        let mut picks = std::mem::take(&mut self.sidebar.picks);
        picks.keep(|one| match one {
            Selected::Host(id) => self.library.host(*id).is_some(),
            Selected::Guest(id) => self.guest(id).is_some(),
            Selected::Mux(id) => self.mux_session(id).is_some(),
            Selected::Shell(name) => shells::matching(self, "").iter().any(|s| s.name == *name),
            _ => true,
        });
        self.sidebar.picks = picks;
        let is_picks = |m: &crate::menus::Open| m.about == About::Picks;
        if self.picks().count() == 0 && self.menu.as_ref().is_some_and(is_picks) {
            self.menu = None;
            self.note_capture_change();
        }
    }

    /// The selection counts for what is searched for now.
    fn keep_picks(&mut self) {
        self.sidebar
            .picked_for
            .clone_from(&self.sidebar.filter.text);
    }

    fn tree_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        self.keep_picks();
        self.drop_gone_picks();
        let rows = rows(self);
        let cursor = self.sidebar.picks.cursor().cloned();
        let at = rows.iter().position(|row| Some(row.selects()) == cursor);
        let several = self.sidebar.picks.count() > 1;
        if self.step_key(&rows, at, event, tx) {
            return true;
        }
        match event.key {
            Key::Backspace if crate::keys::MAC && event.mods.cmd => {
                self.ask_delete_picks(tx);
            }
            Key::Delete => match cursor {
                Some(Selected::Shell(name)) if !several => match self.is_session(&name) {
                    // A saved one is in no list to be left out of, so it can only be deleted.
                    true => self.ask_delete_session(&name, tx),
                    false => self.hide_shell(&name),
                },
                _ => self.ask_delete_picks(tx),
            },
            Key::Command('z') => self.undo_hosts(),
            // It would press the list itself, which clears the selection.
            Key::Command(' ') => {}
            Key::Text(ref text) if text == " " => {}
            Key::Function(2) => match cursor {
                Some(Selected::Host(id)) => self.edit_host(id, tx),
                Some(Selected::Folder(path)) => self.show(Dialog::rename_folder(&path), tx),
                _ => {}
            },
            Key::Enter | Key::Left | Key::Right => match (at.map(|at| &rows[at]), &event.key) {
                (Some(row), Key::Enter) if row.selects().opens() => {
                    self.open_line(&row.selects(), tx);
                }
                (Some(Row::Tree(TreeRow::Host { id, .. })), key) => {
                    let closed = self.found(*id).is_some_and(|f| f.closed);
                    if closed == (*key == Key::Right) {
                        self.toggle_guests(*id);
                    }
                }
                (Some(Row::Shell(_)), Key::Left) => self.sidebar.picks.only(Selected::Shells),
                (Some(Row::Shells { open, .. }), key)
                    if *key == Key::Enter || (*key == Key::Right) != *open =>
                {
                    self.fold_shells();
                }
                (Some(Row::Mux { id, .. }), Key::Left) => {
                    self.sidebar.picks.only(Selected::Host(id.host));
                }
                (Some(Row::Guest { id, .. }), Key::Left) => {
                    self.sidebar.picks.only(Selected::Host(id.host));
                }
                (Some(Row::Tree(TreeRow::Folder { path, open, .. })), key)
                    if *key == Key::Enter || (*key == Key::Right) != *open =>
                {
                    self.library.toggle_folder(path);
                    self.save_library();
                }
                _ => {}
            },
            _ => return false,
        }
        true
    }

    /// The keys that both lists have: moving, selecting, and opening several. False for others.
    pub fn step_key(
        &mut self,
        rows: &[Row],
        at: Option<usize>,
        event: &KeyEvent,
        tx: &mut Tx,
    ) -> bool {
        // With Shift it goes past headings, as those are not selected with others.
        let shift = event.mods.shift;
        let fits = |at: &usize| !shift || rows[*at].selects().joins();
        let to = match (&event.key, at) {
            (Key::Up, Some(at)) => (0..at).rev().find(fits).or(Some(at)),
            (Key::Down, Some(at)) => (at + 1..rows.len()).find(fits).or(Some(at)),
            (Key::Up | Key::Down | Key::Home, _) => (0..rows.len()).find(fits),
            (Key::End, _) => (0..rows.len()).rev().find(fits),
            (Key::Command('a'), _) => {
                self.picks_mut().every(&order(rows));
                return true;
            }
            (Key::Enter, _) if self.picks().count() > 1 => {
                self.open_picks(tx);
                return true;
            }
            _ => return false,
        };
        if let Some(row) = to.map(|to| &rows[to]) {
            let mods = rune::Mods {
                shift,
                ..rune::Mods::NONE
            };
            self.picks_mut().press(row.selects(), mods, &order(rows));
            tx.scroll_into_view(row.key());
        }
        true
    }

    /// Selects as a press on a line does. True when that was all the press was for.
    pub fn press_line(&mut self, one: Selected, tx: &mut Tx) -> bool {
        let mods = tx.mods();
        self.drop_gone_picks();
        let order = order(&self.lines());
        self.keep_picks();
        self.picks_mut().press(one, mods, &order);
        let list = match self.is_files_in_sight() {
            true => below::LIST,
            false => LIST,
        };
        tx.focus(list, false);
        mods.shift || crate::keys::main(mods)
    }

    /// Whether files have the place of the hosts. Looking for a host brings the list back.
    pub fn is_files_in_sight(&self) -> bool {
        self.shown_files().is_some() && self.sidebar.filter.text.trim().is_empty()
    }

    /// Selects a host and brings its line into view, with its folders unfolded.
    pub fn show_in_list(&mut self, id: HostId, tx: &mut Tx) {
        let folder = self
            .library
            .host(id)
            .map_or(String::new(), |h| h.folder.clone());
        let mut unfolded = false;
        loop {
            let closed = rows(self).into_iter().find_map(|row| match row {
                Row::Tree(TreeRow::Folder {
                    path, open: false, ..
                }) if folder == path || folder.starts_with(&format!("{path}/")) => Some(path),
                _ => None,
            });
            let Some(path) = closed else { break };
            self.library.toggle_folder(&path);
            unfolded = true;
        }
        if unfolded {
            self.save_library();
        }
        let one = Selected::Host(id);
        if let Some(row) = rows(self).iter().find(|row| row.selects() == one) {
            tx.scroll_into_view(row.key());
        }
        self.keep_picks();
        self.sidebar.picks.only(one);
    }

    /// Opens the menu of a line, or of everything selected if it is part of that.
    pub fn line_menu(&mut self, one: Selected, about: About, at: PointerPress) {
        self.drop_gone_picks();
        if self.picks().count() > 1 && self.picks().has(&one) {
            return self.open_menu(About::Picks, at);
        }
        self.pick_line(one);
        self.open_menu(about, at);
    }

    /// All that is selected, in the order of the list. What is folded away comes last.
    pub fn picked(&self) -> Vec<Selected> {
        let mut left = self.picks().all().clone();
        let lines = order(&self.lines()).into_iter();
        let mut picked: Vec<Selected> = lines.filter(|one| left.remove(one)).collect();
        picked.extend(left);
        picked
    }

    /// Those of it that open in a tab.
    pub fn picked_to_open(&self) -> Vec<Selected> {
        let opens = |one: &Selected| match one {
            Selected::Host(id) => {
                let host = self.library.host(*id);
                host.is_some_and(|h| h.protocol == Protocol::Ssh)
            }
            other => other.opens(),
        };
        self.picked().into_iter().filter(opens).collect()
    }

    pub fn open_picks(&mut self, tx: &mut Tx) {
        self.drop_gone_picks();
        let picked = self.picked_to_open();
        if picked.len() > MOST_AT_ONCE {
            return self.say(tf!("Maximum {MOST_AT_ONCE} at once", MOST_AT_ONCE));
        }
        let tried = picked.iter().map(|one| self.try_line(one, tx));
        let refused = tried.filter_map(Result::err).collect();
        self.say_refused(refused);
    }

    /// Changes the list in a way that can be taken back. False when it was not saved, which the
    /// user is told.
    pub fn change_hosts<T>(&mut self, change: impl FnOnce(&mut Library) -> T) -> bool {
        let before = self.library.clone();
        change(&mut self.library);
        self.sidebar.undo = Some(Box::new([before, self.library.clone()]));
        let saved = self.save_library();
        self.adopt_capture_settings();
        self.sync_capture();
        saved
    }

    /// Gives the selected hosts a tag, or none if it has no name.
    pub fn mark_picks(&mut self, tag: &str) {
        let hosts = self.sidebar.picks.batch().hosts;
        self.change_hosts(|l| l.mark(&hosts, tag));
    }

    pub(crate) fn undo_hosts(&mut self) {
        let Some(undo) = self.sidebar.undo.take() else {
            return self.say(t("Nothing to undo"));
        };
        let [before, after] = *undo;
        if self.library.put_back(&before, &after) {
            self.sidebar.picks.clear();
            self.save_library();
            self.adopt_capture_settings();
            self.sync_capture();
            self.stop_stray_visit();
            self.say(t("Undone"));
        } else {
            self.say(t("Cannot undo: the list has changed"));
        }
    }

    pub fn move_batch(&mut self, batch: &Batch, to: &str, tx: &mut Tx) {
        tx.focus(LIST, false);
        let moved = self
            .library
            .clone()
            .move_all(&batch.hosts, &batch.folders, to);
        if moved == 0 {
            return;
        }
        let saved = self.change_hosts(|l| l.move_all(&batch.hosts, &batch.folders, to));
        // Folders have other names now.
        self.sidebar.picks.clear();
        if saved {
            self.say_moved(batch, moved, to);
        }
    }

    pub fn ask_delete_picks(&mut self, tx: &mut Tx) {
        let batch = self.sidebar.picks.batch();
        if batch.len() > 0 {
            let name = match (batch.hosts.as_slice(), batch.folders.as_slice()) {
                ([id], []) => self.library.host(*id).map(|h| h.title().to_owned()),
                ([], [path]) => path.rsplit('/').next().map(|n| tf!("the folder {n}", n)),
                _ => None,
            };
            let name = name.unwrap_or_else(|| batch.describe());
            let behind = self.library.behind(&batch.hosts);
            let dialog = Dialog::delete_hosts(&name, batch, &behind);
            self.show(dialog, tx);
        }
    }

    pub fn delete_batch(&mut self, batch: &Batch, tx: &mut Tx) {
        tx.focus(LIST, false);
        let saved = self.change_hosts(|l| l.remove_all(&batch.hosts, &batch.folders));
        self.stop_stray_visit();
        // What ran on them is forgotten at the next start, so that they can come back whole.
        self.sidebar.picks.clear();
        if !saved {
            return;
        }
        self.say(tf!(
            "Deleted {what}. {UNDO} in the list takes it back",
            what = batch.describe(),
            UNDO
        ));
    }
}

/// A line of the list.
pub enum Row {
    Tree(TreeRow),
    Guest {
        id: GuestId,
        guest: Guest,
        /// The app looked since it started, so it knows what is running.
        fresh: bool,
        depth: usize,
    },
    Mux {
        id: MuxId,
        session: MuxSession,
        fresh: bool,
        depth: usize,
    },
    /// The line above the shells of this computer.
    Shells {
        open: bool,
        count: usize,
    },
    Shell(Shell),
    /// The line above a part of what runs on a host, below its files.
    Part {
        part: Part,
        name: &'static str,
        open: bool,
        count: usize,
    },
}

impl Row {
    pub fn key(&self) -> String {
        match self {
            Row::Tree(TreeRow::Host { id, .. }) => format!("host-{}", id.0),
            Row::Tree(TreeRow::Folder { path, .. }) => format!("folder-{path}"),
            Row::Guest { id, .. } => id.key(),
            Row::Mux { id, .. } => id.key(),
            Row::Shells { .. } => "shells".into(),
            Row::Part { part, .. } => part.key().into(),
            Row::Shell(shell) => format!("shell-{}", shell.name),
        }
    }

    pub fn selects(&self) -> Selected {
        match self {
            Row::Tree(TreeRow::Host { id, .. }) => Selected::Host(*id),
            Row::Tree(TreeRow::Folder { path, .. }) => Selected::Folder(path.clone()),
            Row::Guest { id, .. } => Selected::Guest(id.clone()),
            Row::Mux { id, .. } => Selected::Mux(id.clone()),
            Row::Shells { .. } => Selected::Shells,
            Row::Part { part, .. } => Selected::Part(*part),
            Row::Shell(shell) => Selected::Shell(shell.name.clone()),
        }
    }
}

fn order(rows: &[Row]) -> Vec<Selected> {
    rows.iter().map(Row::selects).collect()
}

/// The shells of this computer that `filter` leaves, below a line of their own.
fn shell_rows(s: &Window, filter: &str) -> Vec<Row> {
    let shells = shells::matching(s, filter);
    if shells.is_empty() {
        return Vec::new();
    }
    let open = !s.settings.shells_closed || !filter.trim().is_empty();
    let count = shells.len();
    let mut rows = vec![Row::Shells { open, count }];
    if open {
        rows.extend(shells.into_iter().cloned().map(Row::Shell));
    }
    rows
}

/// Pinned hosts, the shells of this computer unless they were moved, folders, hosts, and what runs
/// on them. A filter leaves
/// only the guests that match it, and has the shells last, as Enter opens a host first.
pub fn rows(s: &Window) -> Vec<Row> {
    let filter = &s.sidebar.filter.text;
    let words: Vec<String> = filter.split_whitespace().map(str::to_lowercase).collect();
    let found = s.finds.indexed();
    let has = |host: &Host| {
        found(host).is_some_and(|f| {
            f.guests.iter().any(|g| guests::fits(g, &words))
                || f.sessions.iter().any(|m| guests::session_fits(m, &words))
        })
    };
    let tree = s.library.tree_and(filter, has);
    let mut shells = shell_rows(s, filter);
    if tree.is_empty() {
        return shells;
    }
    let mut rows = Vec::with_capacity(tree.len());
    let below = s.library.below_local();
    let hosts: HashMap<_, _> = s.library.hosts().iter().map(|h| (h.id, h)).collect();
    for row in tree {
        let under = match &row {
            // Past the arrow and the logo of their host.
            TreeRow::Host { id, depth } => hosts.get(id).map(|h| (*h, depth + 2)),
            TreeRow::Folder { .. } => None,
        };
        let is_below = match (&row, &below) {
            (TreeRow::Host { id, .. }, Some(Item::Host(below))) => {
                id == below && under.is_some_and(|(h, _)| !h.pinned)
            }
            (TreeRow::Folder { path, .. }, Some(Item::Folder(below))) => path == below,
            _ => false,
        };
        if words.is_empty() && is_below {
            rows.append(&mut shells);
        }
        rows.push(Row::Tree(row));
        let Some((host, depth)) = under else { continue };
        let Some(found) = found(host) else { continue };
        if words.is_empty() && found.closed {
            continue;
        }
        // What is worked in comes before what just runs.
        let shown = found.sessions.iter();
        let shown = shown.filter(|m| guests::session_fits(m, &words));
        rows.extend(shown.map(|session| Row::Mux {
            id: MuxId::new(host.id, session),
            session: session.clone(),
            fresh: found.fresh,
            depth,
        }));
        let shown = found.guests.iter().filter(|g| guests::fits(g, &words));
        rows.extend(shown.map(|guest| Row::Guest {
            id: GuestId::new(host.id, guest),
            guest: guest.clone(),
            fresh: s.is_fresh(host, found, guest),
            depth,
        }));
    }
    rows.append(&mut shells);
    rows
}

/// How wide the sidebar is shown. The setting may be from before a Mac needed more.
pub fn shown_width(s: &Window) -> f32 {
    s.settings.sidebar_width.max(NARROWEST)
}

fn host_list(s: &Window, l: &'static Look, filter: &str) -> El {
    let rows = s.shown_rows();
    let list = if s.library.is_empty() && filter.is_empty() {
        col().w_full().child(arranged(s, rows)).child(empty(l))
    } else if rows.is_empty() {
        let hint = match Host::parse_target(filter) {
            Some(host) => tf!(
                "Not in list. Enter connects to {target}.",
                target = host.target()
            ),
            None => t("No host matches").into(),
        };
        col()
            .padding(10.0)
            .child(text(hint).font(SMALL).color(l.muted).wrap())
    } else {
        arranged(s, rows)
    };
    col()
        .key(LIST)
        .label(t("Hosts"))
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .px(8.0)
        .pb(8.0)
        .focusable(true)
        .no_focus_ring()
        .on_key(Window::tree_key)
        // A press beside the lines leaves the selection, and with it the selected folder. The
        // keyboard goes back to where it came from.
        .on_press(|s: &mut Window, tx: &mut Tx| {
            s.sidebar.picks.clear();
            s.refocus(tx);
        })
        .on_secondary_press(|s: &mut Window, at, _| {
            s.sidebar.picks.clear();
            s.open_menu(About::Hosts, at);
        })
        // What is below the lines is the end of the list, which a full one has room for too.
        .child(
            takes_drops(list)
                .pb(if s.sidebar.moving.is_some() { ROW } else { 0.0 })
                .min_h_frac(1.0)
                .animated_changes(),
        )
        .scroll(ScrollSpec::default())
        .scroll_bar(&l.kit)
}

/// `leading` is what the window's own buttons take of the top on the left, as on a Mac.
pub fn view(s: &Window, leading: f32) -> El {
    let l = s.look_of_lists();
    let width = shown_width(s);
    let filter = &s.sidebar.filter.text;
    // Looking for a host brings the list back for as long as it takes.
    let files = s.shown_files();
    let body = match files {
        Some((id, panel)) if filter.trim().is_empty() => {
            let shield = s.panes.get(&id).and_then(crate::root::shield);
            let of = s.panes.get(&id);
            let local = s.panes.get(&id).is_some_and(|p| p.is_local());
            let height = s.sidebar.room * below::SHARE;
            let below = of.and_then(|pane| below::view(s, l, pane, height));
            col()
                .w_full()
                .h_full()
                .child(crate::files::view(l, id, panel, shield, local, width))
                .children(below)
        }
        _ => host_list(s, l, filter),
    };
    let edge = el()
        .key("sidebar-edge")
        .pin(None, Some(0.0), Some(-3.0), Some(0.0))
        .w(6.0)
        .cursor(Cursor::ResizeColumn)
        .on_drag(|s: &mut Window, drag, tx| {
            let [x, _] = drag.window_point();
            if drag.phase == rune::Phase::Down {
                s.sidebar.from = shown_width(s) - x;
            }
            s.settings.sidebar_width = (s.sidebar.from + x).round().clamp(NARROWEST, 560.0);
            tx.instant();
            if drag.phase == rune::Phase::Up {
                s.save_settings();
            }
        });
    let sidebar = col()
        .key("sidebar")
        .w(width)
        .fill(l.edge)
        .h_full()
        .on_focus_within_change(|s: &mut Window, on, _| s.sidebar.keyed = on)
        .child(top(s, l, files.is_some(), leading))
        .children(crate::keys::MAC.then(|| {
            let switch = switch(s, l, files.is_some(), width - 16.0);
            row().w_full().px(8.0).pb(8.0).child(switch)
        }))
        .child(row().w_full().px(8.0).pb(8.0).child(search_field(s, l)))
        .children(s.is_list_broken().then(|| {
            let words = t("Host list unreadable. Changes are not saved.");
            let words = text(words)
                .font(SMALL)
                .color(l.prod)
                .wrap()
                .grow(1.0)
                .min_w(0.0);
            row().w_full().px(16.0).pb(8.0).child(words.role("alert"))
        }))
        .child(
            // Hosts and files take each other's place at once, and so do the files of two servers.
            col()
                .key("side-body")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .instant_changes()
                .on_layout(|s: &mut Window, [_, _, _, h]| s.sidebar.room = h)
                .child(body),
        )
        .children(crate::update::line(s, l))
        .children(crate::news::line(s, l))
        .child(passwords(s, l))
        .child(edge);
    is_near_lines(sidebar)
}

/// What the switch between hosts and files does when `turned` to the other side.
fn turn(line: El, turned: bool) -> El {
    line.on_press(move |s: &mut Window, tx: &mut Tx| {
        if turned {
            s.act(Action::Files, tx);
        }
    })
}

/// Hosts and files as two tabs in a capsule of that width.
fn switch(s: &Window, l: &'static Look, files: bool, width: f32) -> El {
    let has_files = s.files_pane().is_some();
    let half = |name: &'static str, on: bool, there: bool| {
        let ink = match (on, there) {
            (true, _) => l.text,
            (_, true) => l.muted,
            _ => l.faint.alpha(0.6),
        };
        let half = row()
            .key(format!("show-{name}"))
            .grow(1.0)
            .flex_basis(0.0)
            .h(26.0)
            .center()
            .radius(13.0)
            .role("tab")
            .a11y_selected(on)
            .help(s.hint(name, Action::Files))
            .child(text(name).font(MEDIUM).color(ink));
        if on {
            half
        } else {
            pressed(half.hover_fill(l.hover), l.press)
        }
    };
    const INSET: f32 = 2.0;
    // Two halves with a gap.
    let half_width = (width - 3.0 * INSET) / 2.0;
    let x = INSET + if files { half_width + INSET } else { 0.0 };
    row()
        .w(width)
        .no_window_drag()
        .h(30.0)
        .px(INSET)
        .gap(INSET)
        .items_center()
        .radius(15.0)
        .fill(l.hover)
        .border(1.0, l.line)
        .child(glider(l, "side-mark", half_width, 26.0).absolute(x, INSET))
        .child(turn(half(t("Hosts"), !files, true), files))
        .child(turn(half(t("Files"), files, has_files), !files))
}

/// The way to the password safe.
fn passwords(s: &Window, l: &Look) -> El {
    // Open for connecting only, unless it asks at every start.
    let open = match s.settings.ask_master {
        true => &icons::LOCK_OPEN,
        false => &icons::LOCK,
    };
    let (symbol, state) = match s.safe.opened_safe() {
        Some(safe) => match safe.accounts().len() {
            1 => (open, t("1 identity").into()),
            n => (open, tf!("{n} identities", n)),
        },
        None if s.safe.exists() => (&icons::LOCK, t("Locked").into()),
        None => (&icons::LOCK, t("Set up").into()),
    };
    let line = row()
        .key("safe")
        .w_full()
        .h(30.0)
        .px(8.0)
        .gap(9.0)
        .items_center()
        .radius(6.0)
        .hover_fill(l.hover)
        .role("button")
        .label(t("Password safe"))
        .help(t("Encrypted identity store"))
        .child(icon(symbol, 14.0).color(l.muted))
        .child(text(t("Password safe")).font(BODY).color(l.text).grow(1.0))
        .child(text(state).font(SMALL).color(l.faint))
        .on_press(|s: &mut Window, tx: &mut Tx| s.act(Action::Safe, tx));
    let line = pressed(line, l.press);
    row().w_full().px(8.0).py(5.0).child(line)
}

fn top(s: &Window, l: &'static Look, files: bool, leading: f32) -> El {
    // On a Mac the window's own buttons are here, and the switch is below them.
    let buttons = 2.0 * 28.0 + 2.0 * 2.0;
    let switch = (!crate::keys::MAC).then(|| {
        let room = shown_width(s) - 2.0 * 8.0 - buttons - 6.0;
        switch(s, l, files, room.min(200.0))
    });
    row()
        .w_full()
        .h(BAR)
        .pl(if leading > 0.0 { leading + 12.0 } else { 8.0 })
        .pr(8.0)
        .gap(2.0)
        .items_center()
        .window_drag()
        .children(switch)
        .child(el().grow(1.0))
        .child(
            crate::view::icon_button(l, "host-add", &icons::ADD, t("Add or import hosts"))
                .on_press(|_: &mut Window, tx: &mut Tx| menu_under(tx, "host-add", About::Hosts)),
        )
        .child(
            crate::view::icon_button(l, "sidebar-hide", &icons::PANEL_LEFT, t("Hide hosts"))
                .on_press(|s: &mut Window, tx: &mut Tx| s.act(Action::Sidebar, tx)),
        )
}

fn search_field(s: &Window, l: &Look) -> El {
    row()
        .w_full()
        .h(30.0)
        .px(9.0)
        .gap(7.0)
        .items_center()
        .radius(7.0)
        .fill(if s.sidebar.searching {
            l.accent.alpha(0.10)
        } else {
            l.hover
        })
        .border(
            1.0,
            l.accent.alpha(if s.sidebar.searching { 0.8 } else { 0.0 }),
        )
        .on_focus_within_change(|s: &mut Window, on, _| s.sidebar.searching = on)
        .child(icon(&icons::SEARCH, 14.0).color(l.faint))
        .child(
            text_input(&s.sidebar.filter, BODY)
                .key(FIELD)
                .label(t("Host or address"))
                .placeholder(t("Find or connect"), l.faint)
                .color(l.text)
                .caret_color(l.accent)
                .grow(1.0)
                .min_w(0.0)
                .on_edit(|s: &mut Window| &mut s.sidebar.filter)
                .on_key_preview(Window::filter_key),
        )
}

fn empty(l: &'static Look) -> El {
    let link = |label: &'static str, icon_of: &'static rune::Icon, action: Action| {
        let line = row()
            .key(label)
            .w_full()
            .h(30.0)
            .px(8.0)
            .gap(9.0)
            .items_center()
            .radius(6.0)
            .hover_fill(l.hover)
            .cursor(Cursor::Pointer)
            .role("button")
            .child(icon(icon_of, 15.0).color(l.muted))
            .child(text(label).font(BODY).color(l.text))
            .on_press(move |s: &mut Window, tx: &mut Tx| s.act(action, tx));
        pressed(line, l.press)
    };
    col()
        .w_full()
        .child(
            col()
                .px(8.0)
                .pt(12.0)
                .pb(10.0)
                .child(text(t("No hosts yet.")).font(SMALL).color(l.muted).wrap()),
        )
        .child(link(t("New host"), &icons::ADD, Action::NewHost))
        .child(link(
            t("Import MobaXterm, PuTTY…"),
            &icons::IMPORT,
            Action::Import,
        ))
        .child(link(
            t("Import SSH config"),
            &icons::IMPORT,
            Action::ImportSshConfig,
        ))
}

/// Lies over what a line or a pill is drawn on, and shows while the pointer is down on it. Its
/// line has to be a `press_group`.
fn down(l: &Look, left: f32, radius: f32) -> El {
    let over = el()
        .pin(Some(left), Some(0.0), Some(0.0), Some(0.0))
        .radius(radius)
        .fill(l.active.alpha(0.0))
        .group_press();
    pressed(over, l.active)
}

#[allow(clippy::too_many_arguments)]
fn tree_line(
    l: &'static Look,
    depth: usize,
    height: f32,
    on: Selected,
    moves: bool,
    selected: bool,
) -> El {
    // A pill has its arrow further in, and still above the line down from it.
    let pill = matches!(on, Selected::Folder(_) | Selected::Shells);
    let first = if pill { 0.0 } else { 6.0 };
    let base = row()
        .w_full()
        .h(height)
        .pl(first + STEP * depth as f32)
        .pr(8.0)
        .gap(7.0)
        .items_center()
        .radius(6.0)
        .hover_group()
        .press_group();
    // What a line is in, as fine lines below the arrows. A guest has no arrow above its logo,
    // unless it is in a group of its own.
    let levels = match on {
        Selected::Guest(_) | Selected::Mux(_) if depth > 1 => depth - 1,
        _ => depth,
    };
    let base = base.children((0..levels).map(|level| {
        el().absolute(12.0 + STEP * level as f32, 0.0)
            .size(1.0, height)
            .fill(l.line)
            .inert()
    }));
    // The pill shows it itself.
    let back = (!pill).then(|| {
        // Only right of the line down from its folder.
        let left = if depth > 0 {
            STEP * depth as f32 + 1.0
        } else {
            0.0
        };
        let back = el()
            .pin(Some(left), Some(0.0), Some(0.0), Some(0.0))
            .radius(6.0)
            .inert();
        match selected {
            true => back
                .fill(l.accent.alpha(0.24))
                .border(1.0, l.accent.alpha(0.40)),
            false => back.group_fill(l.hover),
        }
    });
    let base = base.children(back);
    let base = base.children((!pill).then(|| {
        let left = if depth > 0 {
            STEP * depth as f32 + 1.0
        } else {
            0.0
        };
        down(l, left, 6.0)
    }));
    match moves {
        true => can_be_dragged(base, l, on),
        false => base,
    }
}

/// The room above a line, if it begins something.
fn room_above(rows: &[Row], at: usize) -> f32 {
    let Some(before) = at.checked_sub(1).map(|before| &rows[before]) else {
        return 0.0;
    };
    match (before, &rows[at]) {
        // Folded, two of them are right below each other.
        (Row::Part { .. }, Row::Part { .. }) => 0.0,
        // So that what lights up a line stays clear of the strips.
        (Row::Part { .. }, _) | (_, Row::Part { .. }) => IN_CARD,
        (_, Row::Tree(TreeRow::Folder { depth: 0, .. }) | Row::Shells { .. }) => ABOVE,
        // The hosts at the top level, right below the shells.
        (Row::Shell(_) | Row::Shells { .. }, Row::Tree(TreeRow::Host { depth: 0, .. })) => ABOVE,
        _ => 0.0,
    }
}

/// How high a line is, with the room above it.
pub fn height(rows: &[Row], at: usize) -> f32 {
    ROW + room_above(rows, at)
}

/// The lines below each other, with a fine one between any two that are not folders, and room
/// between groups.
pub fn arranged(s: &Window, rows: Vec<Row>) -> El {
    let rows = Rc::new(rows);
    // Until a line is selected, the search marks the one that Enter opens.
    let searching = s.sidebar.picked_for != s.sidebar.filter.text;
    let best = searching.then(|| s.best_line()).flatten();
    let (keys, heights) = (rows.clone(), rows.clone());
    col()
        .key("host-lines")
        .w_full()
        .growth(GrowthSpec::default())
        // Only those in sight are made, as there may be thousands.
        .virtual_rows(
            rows.len(),
            ROW,
            // What has the key also has the room above the line, which comes and goes.
            move |_: &Window, at| keys[at].key().into(),
            move |s: &Window, at| {
                let one = rows[at].selects();
                let lit = match &best {
                    Some(best) => *best == one,
                    None => s.picks().has(&one),
                };
                let line = line_view(s, &rows[at], lit);
                let line = match s.is_gap(&rows[at]) {
                    true => line.opacity(GAP),
                    false => line,
                };
                // Only a folder lights up below what is dragged, as only that takes it in.
                let line = match s.sidebar.moving {
                    Some(_) => line.inert(),
                    None => line,
                };
                let under_folder = at == 0
                    || matches!(
                        rows[at - 1],
                        Row::Tree(TreeRow::Folder { .. }) | Row::Shells { .. } | Row::Part { .. }
                    );
                let depth = match &rows[at] {
                    Row::Tree(TreeRow::Host { depth, .. })
                    | Row::Guest { depth, .. }
                    | Row::Mux { depth, .. } => Some(*depth),
                    Row::Shell(_) => Some(1),
                    _ => None,
                };
                let room = room_above(&rows, at);
                let line = match &rows[at] {
                    Row::Part { .. } if at > 0 => {
                        let above = el().pin(Some(-IN_CARD), Some(0.0), Some(-IN_CARD), None);
                        line.child(above.h(1.0).fill(s.look_of_lists().line).inert())
                    }
                    _ => line,
                };
                let line = match depth {
                    Some(depth) if !under_folder && room == 0.0 => {
                        // From where the names begin.
                        let left = 27.0 + STEP * depth as f32;
                        let above = el().pin(Some(left), Some(0.0), Some(0.0), None);
                        let l = s.look_of_lists();
                        line.child(above.h(1.0).fill(l.line).inert())
                    }
                    _ => line,
                };
                col().w_full().pt(room).child(line)
            },
        )
        .virtual_row_heights(move |_: &Window, at| height(&heights, at))
}

/// `lit` marks the line as selected.
fn line_view(s: &Window, row: &Row, lit: bool) -> El {
    let l = s.look_of_lists();
    match row {
        Row::Tree(TreeRow::Folder {
            path,
            name,
            depth,
            open,
            hosts,
        }) => folder_row(s, l, path, name, *depth, *open, *hosts, lit),
        Row::Tree(TreeRow::Host { id, depth }) => host_row(s, l, *id, *depth, lit),
        Row::Guest {
            id,
            guest,
            fresh,
            depth,
        } => guest_row(s, l, id, guest, *fresh, *depth, lit),
        Row::Mux {
            id,
            session,
            fresh,
            depth,
        } => mux_row(s, l, id, session, *fresh, *depth, lit),
        Row::Shells { open, count } => shells_row(l, *open, *count, lit),
        Row::Part {
            part,
            name,
            open,
            count,
        } => part_row(l, *part, name, *open, *count, lit),
        Row::Shell(shell) => shell_row(s, l, shell, lit),
    }
}

#[allow(clippy::too_many_arguments)]
fn folder_row(
    s: &Window,
    l: &'static Look,
    path: &str,
    name: &str,
    depth: usize,
    open: bool,
    hosts: usize,
    lit: bool,
) -> El {
    let on = Selected::Folder(path.to_owned());
    let (toggled, asked) = (path.to_owned(), path.to_owned());
    let ink = if depth == 0 { l.text } else { l.muted };
    let chosen = s.is_held_over(path) || lit;
    let name = marked(name, &s.sidebar.filter.text, ink, l);
    let line = tree_line(l, depth, ROW, on, true, lit)
        .role("treeitem")
        .expanded(open);
    line.child(pill(l, name, open, hosts, chosen))
        .on_press(move |s: &mut Window, tx: &mut Tx| {
            if !s.press_line(Selected::Folder(toggled.clone()), tx) {
                s.library.toggle_folder(&toggled);
                s.save_library();
            }
        })
        .on_secondary_press(move |s: &mut Window, at, _| {
            let folder = Selected::Folder(asked.clone());
            s.line_menu(folder, About::Folder(asked.clone()), at);
        })
}

/// The name of a group of lines that folds, with how many there are while it is closed.
fn pill(l: &Look, name: El, open: bool, lines: usize, chosen: bool) -> El {
    let turn = if open {
        std::f32::consts::FRAC_PI_2
    } else {
        0.0
    };
    let arrow = icon(&icons::CHEVRON_RIGHT, 13.0)
        .color(l.faint)
        .rotate(turn);
    let count = (!open).then(|| text(lines.to_string()).font(SMALL).color(l.faint));
    row()
        .h(PILL)
        .min_w(0.0)
        .pl(6.0)
        .pr(10.0)
        .gap(5.0)
        .items_center()
        .radius(PILL / 2.0)
        .fill(if chosen {
            l.accent.alpha(0.24)
        } else {
            l.hover
        })
        .border(1.0, if chosen { l.accent.alpha(0.40) } else { l.line })
        .group_fill(l.active)
        .child(down(l, 0.0, PILL / 2.0))
        .child(arrow)
        .child(name.font(FOLDER).truncate().min_w(0.0))
        .children(count)
}

fn shells_row(l: &'static Look, open: bool, count: usize, lit: bool) -> El {
    let name = text(t("Local")).color(l.text);
    tree_line(l, 0, ROW, Selected::Shells, true, lit)
        .role("treeitem")
        .expanded(open)
        .child(pill(l, name, open, count, lit))
        .on_press(|s: &mut Window, tx: &mut Tx| {
            if !s.press_line(Selected::Shells, tx) {
                s.fold_shells();
            }
        })
        .on_secondary_press(|s: &mut Window, at, _| {
            s.line_menu(Selected::Shells, About::Shells, at);
        })
}

/// The heading of a part below the files, as a strip from one side of their card to the other.
fn part_row(l: &'static Look, part: Part, name: &str, open: bool, count: usize, lit: bool) -> El {
    let turn = if open {
        std::f32::consts::FRAC_PI_2
    } else {
        0.0
    };
    let arrow = icon(&icons::CHEVRON_RIGHT, 13.0)
        .color(l.faint)
        .rotate(turn);
    let name = text(name).font(FOLDER).color(l.text);
    let count = (!open).then(|| text(count.to_string()).font(SMALL).color(l.faint));
    let strip = || {
        el().pin(Some(-IN_CARD), Some(0.0), Some(-IN_CARD), Some(0.0))
            .inert()
    };
    let back = match lit {
        true => strip().fill(l.accent.alpha(0.24)),
        false => strip().fill(l.hover).group_fill(l.active),
    };
    row()
        .w_full()
        .h(ROW)
        .pl(6.0)
        .pr(8.0)
        .gap(5.0)
        .items_center()
        .hover_group()
        .press_group()
        .role("treeitem")
        .expanded(open)
        .child(back)
        .child(pressed(strip(), l.active))
        .child(arrow)
        .child(name.truncate().grow(1.0).min_w(0.0))
        .children(count)
        .on_press(move |s: &mut Window, tx: &mut Tx| {
            if !s.press_line(Selected::Part(part), tx) {
                s.fold_part(part);
            }
        })
}

fn shell_row(s: &Window, l: &'static Look, shell: &Shell, lit: bool) -> El {
    let name = shell.name.clone();
    let is_open = |p: &Pane| matches!(&p.source, Source::Local(o) if p.is_live() && o.name == name);
    let ink = if s.panes.values().any(is_open) {
        l.accent
    } else {
        l.faint
    };
    let symbol = shells::symbol(shell);
    let brand = brand(s, symbol, lit);
    let name_ink = match brand.is_some() && ink == l.accent {
        true => l.accent,
        false => l.text,
    };
    let label = marked(&name, &s.sidebar.filter.text, name_ink, l)
        .font(MEDIUM)
        .truncate();
    let on = Selected::Shell(name.clone());
    let (pressed, asked, opened) = (on.clone(), on.clone(), shell.clone());
    tree_line(l, 1, ROW, on, false, lit)
        .role("treeitem")
        .child(icon(symbol, 14.0).color(brand.unwrap_or(ink)))
        .child(label.grow(1.0).min_w(0.0))
        .on_press(move |s: &mut Window, tx: &mut Tx| {
            s.press_line(pressed.clone(), tx);
        })
        .on_double_press(move |s: &mut Window, tx: &mut Tx| {
            s.open_shell(Some(opened.clone()), tx);
        })
        .on_secondary_press(move |s: &mut Window, at, _| {
            s.line_menu(asked.clone(), About::Shell(name.clone()), at);
        })
}

pub fn host_key(id: HostId) -> String {
    format!("host-{}", id.0)
}

fn is_open(s: &Window, id: HostId) -> bool {
    let mut panes = s.panes.values();
    panes.any(|p| p.is_live() && p.host().is_some_and(|h| h.id == id))
}

/// Whether there is a way to the host now, as far as that is known. Unless the user wants to see
/// which hosts answer, only a connection that failed says something.
pub fn reached(s: &Window, host: &Host, open: bool) -> Option<bool> {
    let panes = || {
        let all = s.panes.values();
        all.filter(|p| p.host().is_some_and(|h| h.id == host.id))
    };
    match open {
        // One in use answers, also where that could not be asked.
        true => s.settings.check_hosts.then_some(true),
        false if panes().any(Pane::is_lost) => Some(false),
        false => s.answers(host).or_else(|| {
            let failed = |p: &Pane| p.unreached && matches!(p.run, Run::Failed { .. });
            panes().any(failed).then_some(false)
        }),
    }
}

fn host_row(s: &Window, l: &'static Look, id: HostId, depth: usize, lit: bool) -> El {
    let Some(host) = s.library.host(id) else {
        return el();
    };
    let symbol = symbol(s, host);
    let open = is_open(s, id);
    let ink = if open { l.accent } else { l.faint };
    let found = s.found(id);
    let answers = reached(s, host, open);
    let brand = (answers != Some(false))
        .then(|| brand(s, symbol, lit))
        .flatten();
    let unfold = found
        .filter(|f| !f.guests.is_empty() || !f.sessions.is_empty())
        .map(|found| {
            let unfolded = !found.closed || !s.sidebar.filter.text.trim().is_empty();
            let turn = if unfolded {
                std::f32::consts::FRAC_PI_2
            } else {
                0.0
            };
            row()
                .key(format!("unfold-{}", id.0))
                .w(14.0)
                .h_full()
                .items_center()
                .role("button")
                .label(t("Show or hide containers and VMs"))
                .child(
                    icon(&icons::CHEVRON_RIGHT, 13.0)
                        .color(l.faint)
                        .rotate(turn),
                )
                .on_press(move |s: &mut Window| s.toggle_guests(id))
        });
    let height = ROW;
    let line = tree_line(l, depth, height, Selected::Host(id), true, lit).role("treeitem");
    let line = line.on_hover_change(move |s: &mut Window, on, tx| s.rest_on_host(id, on, tx));
    let line = line
        .children(unfold)
        .child(icon(symbol, 14.0).color(brand.unwrap_or(ink)));
    let name_ink = match answers {
        Some(false) => l.muted,
        // The logo keeps its colour, so the name says that it is open.
        _ if open && brand.is_some() => l.accent,
        _ => l.text,
    };
    let name = marked(host.title(), &s.sidebar.filter.text, name_ink, l)
        .font(MEDIUM)
        .truncate();
    let line = line.child(name.grow(1.0).min_w(0.0));
    let pin = || icon(&icons::PIN, 12.0).color(l.faint);
    let line = line.children(host.pinned.then(|| el().label(t("Pinned")).child(pin())));
    let notes = (!host.import_notes.is_empty()).then(|| {
        let mark = icon(&icons::CIRCLE_ALERT, 13.0).color(l.test);
        el().label(t("Import incomplete")).child(mark)
    });
    let line = line.children(notes);
    // The only red in the list, and a thin ring, as many may be off at once.
    let dot = match answers {
        Some(false) => el()
            .size(DOT, DOT)
            .radius(DOT / 2.0)
            .border(1.0, l.prod)
            .label(t("Unreachable")),
        _ => dot(l, answers),
    };
    let looks = s.visits.is_at(id).then(|| {
        let turning = rune_kit::Spinner::new().size(14.0).color(l.muted);
        el().label(t("Checking…")).child(turning.build(&l.kit))
    });
    let line = line.children(looks);
    let shown = s.settings.check_hosts || answers.is_some();
    let line = line.children(shown.then_some(dot));
    line.on_press(move |s: &mut Window, tx: &mut Tx| {
        s.close_card();
        s.press_line(Selected::Host(id), tx);
    })
    .on_double_press(move |s: &mut Window, tx: &mut Tx| s.open_host(id, tx))
    .on_secondary_press(move |s: &mut Window, at, _| {
        s.close_card();
        s.line_menu(Selected::Host(id), About::Host(id), at);
    })
}

/// A tag as a shape in its colour. Production is filled, and gray: its red is only around the panes.
pub fn mark(l: &Look, tag: &Tag) -> El {
    let shape = match tag.production {
        true => &icons::MARK_PROD,
        false => &icons::MARK_OTHER,
    };
    let shape = icon(shape, MARK).color(l.of_tag(tag));
    el().label(tag.name.as_str()).child(shape)
}

/// A dot for what runs, a ring for what does not, and nothing where it isn't known.
fn dot(l: &Look, runs: Option<bool>) -> El {
    let dot = el().size(DOT, DOT).radius(DOT / 2.0);
    match runs {
        None => dot,
        Some(true) => dot.fill(l.accent),
        Some(false) => dot.border(1.0, l.faint),
    }
}

/// The logo of its system, once that is known.
pub fn symbol(s: &Window, host: &Host) -> &'static rune::Icon {
    let system = s.finds.of(host).map_or("", |f| &f.system);
    match host.protocol {
        Protocol::Ssh => logos::of(system).unwrap_or(&icons::TERMINAL),
        Protocol::Rdp | Protocol::Vnc => &icons::MONITOR,
    }
}

#[allow(clippy::too_many_arguments)]
fn guest_row(
    s: &Window,
    l: &'static Look,
    id: &GuestId,
    guest: &Guest,
    fresh: bool,
    depth: usize,
    lit: bool,
) -> El {
    let is_open = |p: &Pane| match &p.source {
        Source::Guest(host, g) => p.is_live() && GuestId::new(host.id, g) == *id,
        _ => false,
    };
    let open = s.panes.values().any(is_open);
    let state = match (fresh, guest.running) {
        (false, true) => t(", running (last check)"),
        (false, false) => t(", stopped (last check)"),
        (true, true) => t(", running"),
        (true, false) => t(", stopped"),
    };
    let help = format!("{}{state}", guests::describe(guest));
    let stopped = fresh && !guest.running;
    let symbol = guests::symbol(guest);
    let brand = (!stopped).then(|| brand(s, symbol, lit)).flatten();
    let name_ink = match stopped {
        true => l.faint,
        false if open && brand.is_some() => l.accent,
        false => l.text,
    };
    let name = marked(&guest.name, &s.sidebar.filter.text, name_ink, l).font(MEDIUM);
    let label = match guest.kind {
        _ if !guest.node.is_empty() => guest.node.clone(),
        GuestKind::Lxc | GuestKind::Vm => guest.id().to_owned(),
        GuestKind::Podman if guest.root => t("Podman, root").into(),
        GuestKind::Docker if guest.root => t("Docker, root").into(),
        GuestKind::Podman => "Podman".into(),
        GuestKind::Docker => "Docker".into(),
    };
    let (selected, opened, asked) = (id.clone(), id.clone(), id.clone());
    tree_line(l, depth, ROW, Selected::Guest(id.clone()), false, lit)
        .role("treeitem")
        .help(help)
        // Beside the list, not over the lines below.
        .help_side(Side::Right)
        .child(icon(symbol, 14.0).color(brand.unwrap_or(if open { l.accent } else { l.faint })))
        // Containers of one project begin alike, and differ at the end.
        .child(name.truncate_middle().grow(1.0).min_w(0.0))
        .child(text(label).font(SMALL).color(l.faint))
        .child(dot(l, fresh.then_some(guest.running)))
        .on_press(move |s: &mut Window, tx: &mut Tx| {
            s.press_line(Selected::Guest(selected.clone()), tx);
        })
        .on_double_press(move |s: &mut Window, tx: &mut Tx| s.open_guest(&opened, tx))
        .on_secondary_press(move |s: &mut Window, at, _| {
            s.line_menu(
                Selected::Guest(asked.clone()),
                About::Guest(asked.clone()),
                at,
            );
        })
}

#[allow(clippy::too_many_arguments)]
fn mux_row(
    s: &Window,
    l: &'static Look,
    id: &MuxId,
    session: &MuxSession,
    fresh: bool,
    depth: usize,
    lit: bool,
) -> El {
    let is_open = |p: &Pane| match &p.source {
        Source::Mux(host, m) => p.is_live() && MuxId::new(host.id, m) == *id,
        _ => false,
    };
    let open = s.panes.values().any(is_open);
    let kind = session.mux.name();
    // Otherwise the line says it all.
    let help = (!fresh).then(|| tf!("{kind} session (last check)", kind));
    let symbol = guests::session_symbol(session);
    let ink = brand(s, symbol, lit).unwrap_or(l.accent);
    let color = if open { l.accent } else { l.text };
    let name = marked(&session.name, &s.sidebar.filter.text, color, l).font(MEDIUM);
    let (selected, opened, asked) = (id.clone(), id.clone(), id.clone());
    tree_line(l, depth, ROW, Selected::Mux(id.clone()), false, lit)
        .role("treeitem")
        .help(help.unwrap_or_default())
        .help_side(Side::Right)
        .child(icon(symbol, 14.0).color(ink))
        .child(name.truncate_middle().grow(1.0).min_w(0.0))
        .child(text(kind).font(SMALL).color(l.faint))
        .child(dot(l, fresh.then_some(true)))
        .on_press(move |s: &mut Window, tx: &mut Tx| {
            s.press_line(Selected::Mux(selected.clone()), tx);
        })
        .on_double_press(move |s: &mut Window, tx: &mut Tx| s.open_mux_session(&opened, tx))
        .on_secondary_press(move |s: &mut Window, at, _| {
            s.line_menu(Selected::Mux(asked.clone()), About::Mux(asked.clone()), at);
        })
}

/// The colour of a logo on a line of the list, if it has one of its own.
fn brand(s: &Window, symbol: &rune::Icon, selected: bool) -> Option<Color> {
    let under = match selected {
        true => Under::Picked,
        false => Under::Row,
    };
    let color = logos::color_of(symbol).filter(|_| s.settings.colored_icons)?;
    Some(s.look_of_lists().brand(color, under))
}

/// A name with the part that was searched for set off.
fn marked(name: &str, filter: &str, ink: Color, l: &Look) -> El {
    let label = text(name).color(ink);
    let filter = filter.trim().to_lowercase();
    match name.to_lowercase().find(&filter) {
        // Lower case may differ in length; then the mark would be off.
        Some(at) if !filter.is_empty() && name.is_ascii() => {
            let set_off = if ink == l.accent { l.text } else { l.accent };
            label.spans([Span::new(at, at + filter.len()).color(set_off)])
        }
        _ => label,
    }
}
