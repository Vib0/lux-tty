//! Files that are open in the editor stay with the tab of the server they came from.
//!
//! A tab with nothing but such files belongs to the tab that has their terminal. The tabs along
//! the top leave it out, and a second line under them shows it while that server is in use.
//! Whose it is gets worked out from `Editor::from` each time, so moving panes can't break it.

use std::time::Duration;
use tty_lang::{later, t, tf};

use rune::{El, Tx, col, el, icon, row, text};

use crate::arrange;
use crate::dialogs::Dialog;
use crate::icons;
use crate::layout::PaneId;
use crate::look::{GAP, Look, SMALL};
use crate::state::{Pane, Run, Tab, Window};
use crate::view::tab_key;

const LINE: f32 = 26.0;
const FILES: &str = "open-files";
/// How long the pointer rests on another server's tab until its files show, so that nothing comes
/// up when it only passes.
const REST: Duration = Duration::from_millis(350);
/// Time to get from the tab to the list.
const LINGER: Duration = Duration::from_millis(250);
const CARD: f32 = 300.0;
/// Why a terminal that is done is still there.
pub const ENDED: &str = later("Ended. Files still open");
pub const COPYING: &str = later("Ended. Copy in progress");

/// The list of files under another server's tab.
#[derive(Default)]
pub struct Peek {
    /// The tab, and where the list is.
    shown: Option<(u64, [f32; 2])>,
    /// Counts what the pointer did, to tell an old wait from the last one.
    moves: u64,
}

impl Window {
    pub fn tab_at(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    fn tab_with(&self, pane: PaneId) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.layout.panes().contains(&pane))
    }

    /// The tab a pane's file belongs to.
    pub fn home_of(&self, pane: PaneId) -> Option<u64> {
        let from = self.panes.get(&pane)?.editor.as_ref()?.from;
        self.tab_with(from).map(|t| t.id)
    }

    /// The tab that this one belongs to. `None` for one along the top.
    pub fn owner(&self, tab: &Tab) -> Option<u64> {
        let panes = tab.layout.panes();
        let is_file = |id: &PaneId| self.panes.get(id).is_some_and(|p| p.editor.is_some());
        let owner = self.home_of(panes[0]).filter(|id| *id != tab.id)?;
        panes.iter().all(is_file).then_some(owner)
    }

    /// The tab along the top that shows for this one.
    pub fn root_of(&self, id: u64) -> u64 {
        let tab = self.tab_at(id).map(|at| &self.tabs[at]);
        tab.and_then(|t| self.owner(t)).unwrap_or(id)
    }

    /// The tabs along the top.
    pub fn roots(&self) -> Vec<&Tab> {
        let all = self.tabs.iter();
        all.filter(|t| self.owner(t).is_none()).collect()
    }

    /// The tabs with files that belong to `root`.
    pub fn attached(&self, root: u64) -> Vec<&Tab> {
        let all = self.tabs.iter();
        all.filter(|t| self.owner(t) == Some(root)).collect()
    }

    /// The tabs in the same line as this one.
    pub fn beside(&self, id: u64) -> Vec<u64> {
        let tab = self.tab_at(id).map(|at| &self.tabs[at]);
        let line = match tab.and_then(|t| self.owner(t)) {
            Some(root) => self.attached(root),
            None => self.roots(),
        };
        line.iter().map(|t| t.id).collect()
    }

    /// All tabs as they are seen: each server, and then its files.
    fn in_order(&self) -> Vec<u64> {
        let roots = self.roots().into_iter();
        let groups = roots.flat_map(|root| {
            let files = self.attached(root.id).into_iter();
            std::iter::once(root.id).chain(files.map(|t| t.id))
        });
        groups.collect()
    }

    pub fn next_tab(&mut self, back: bool, tx: &mut Tx) {
        let order = self.in_order();
        let Some(id) = self.tab().map(|t| t.id) else {
            return;
        };
        let Some(at) = order.iter().position(|other| *other == id) else {
            return;
        };
        let to = match back {
            true => at + order.len() - 1,
            false => at + 1,
        };
        if let Some(at) = self.tab_at(order[to % order.len()]) {
            self.show_tab(at, tx);
        }
    }

    /// A tab along the top was pressed: back to the file that was last in use there, or from a
    /// file to the terminal.
    pub fn press_root(&mut self, root: u64, tx: &mut Tx) {
        let here = self.tab().map(|t| self.root_of(t.id)) == Some(root);
        let last = self.tab_at(root).and_then(|at| self.tabs[at].last_file);
        let last = last.filter(|id| !here && self.root_of(*id) == root);
        let to = last.and_then(|id| self.tab_at(id));
        if let Some(at) = to.or_else(|| self.tab_at(root)) {
            self.show_tab(at, tx);
        }
    }

    /// Remembers which file of a server is in use, or that it is the terminal.
    pub fn note_shown(&mut self, at: usize) {
        self.peek.shown = None;
        let id = self.tabs[at].id;
        let root = self.root_of(id);
        if let Some(at) = self.tab_at(root) {
            self.tabs[at].last_file = (root != id).then_some(id);
        }
    }

    /// What to show in the place of a tab that closes.
    pub fn after(&self, id: u64) -> Option<u64> {
        let line = self.beside(id);
        let at = line.iter().position(|other| *other == id)?;
        let near = line.get(at + 1).or_else(|| line[..at].last()).copied();
        let root = self.root_of(id);
        near.or_else(|| (root != id).then_some(root))
    }

    /// The names of files that a tab has open, in it or attached to it, and how many are unsaved.
    fn files_of(&self, root: &Tab) -> (usize, usize) {
        let attached = self.attached(root.id).into_iter();
        let panes = attached
            .chain([root])
            .flat_map(|t| t.layout.panes())
            .filter_map(|id| self.panes.get(&id))
            .filter(|p| p.editor.is_some());
        panes.fold((0, 0), |(all, unsaved), p| {
            (all + 1, unsaved + usize::from(p.is_unsaved()))
        })
    }

    /// The pane that a tab along the top is named after: a server rather than its file.
    pub fn face(&self, tab: &Tab) -> Option<&Pane> {
        let pane = self.panes.get(&tab.focus)?;
        let from = pane.editor.as_ref().map(|e| e.from);
        let from = from.filter(|id| tab.layout.panes().contains(id));
        from.and_then(|id| self.panes.get(&id)).or(Some(pane))
    }

    /// Asks before a server's tab closes with files that are not saved. True when it does.
    pub fn asks_for_files(&mut self, root: u64, tx: &mut Tx) -> bool {
        let Some(at) = self.tab_at(root) else {
            return false;
        };
        let attached = self.attached(root);
        if attached.is_empty() {
            return false;
        }
        let tabs = attached.into_iter().chain([&self.tabs[at]]);
        let panes: Vec<PaneId> = tabs.flat_map(|t| t.layout.panes()).collect();
        let find = |id: &PaneId| self.panes.get(id);
        let unsaved = panes.iter().filter_map(find).filter(|p| p.is_unsaved());
        let unsaved: Vec<String> = unsaved.map(|p| p.name().to_owned()).collect();
        if unsaved.is_empty() {
            return false;
        }
        let server = self.face(&self.tabs[at]).map_or("", Pane::name);
        let busy = |p: &&Pane| p.copies() > 0 || self.runs_on_prod(p);
        let busy = panes.iter().filter_map(find).any(|p| busy(&p));
        let dialog = Dialog::unsaved_files(server, &unsaved, busy, panes.clone());
        self.show(dialog, tx);
        true
    }

    /// Finds the files of a pane that goes another pane, or closes them with the last one of their
    /// server. What is not saved always stays.
    pub fn leave_files(&mut self, gone: PaneId, source: &crate::state::Source, tx: &mut Tx) {
        let of_it = |p: &Pane| p.editor.as_ref().is_some_and(|e| e.from == gone);
        let files = self.panes.iter().filter(|(_, p)| of_it(p));
        let files: Vec<PaneId> = files.map(|(id, _)| *id).collect();
        if files.is_empty() {
            return;
        }
        let twin = self.tab_with(gone).and_then(|tab| {
            let mut others = tab.layout.panes().into_iter().filter(|id| *id != gone);
            others.find(|id| self.panes.get(id).is_some_and(|p| p.source == *source))
        });
        if let Some(twin) = twin {
            for id in files {
                if let Some(editor) = self.editor(id) {
                    editor.from = twin;
                }
            }
            return;
        }
        let alone = |t: &Tab| t.layout.panes().len() == 1;
        if self.tab_with(gone).is_some_and(alone) {
            self.close_saved(gone, tx);
        }
    }

    /// Closes the files opened from a terminal, except those that are not saved.
    pub fn close_saved(&mut self, from: PaneId, tx: &mut Tx) {
        let saved = |p: &Pane| p.editor.as_ref().is_some_and(|e| e.from == from) && !p.is_unsaved();
        let files = self.panes.iter().filter(|(_, p)| saved(p));
        let files: Vec<PaneId> = files.map(|(id, _)| *id).collect();
        for id in files {
            self.drop_pane(id, tx);
        }
    }

    /// Whether files opened from a terminal are still open. One that ended stays for them.
    pub fn keeps_files(&self, id: PaneId) -> bool {
        let from = |p: &Pane| p.editor.as_ref().is_some_and(|e| e.from == id);
        self.panes.values().any(from)
    }

    /// Ends the connection of a terminal that is done, once nothing is copied through it and none of
    /// its files is open. Closes it too, if it only stayed for its files.
    pub fn let_go(&mut self, id: PaneId, tx: &mut Tx) {
        let files = self.keeps_files(id);
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        let copying = pane.copies() > 0;
        let Run::Ended(reason) = &mut pane.run else {
            return;
        };
        if copying {
            return;
        }
        if files {
            if reason == COPYING {
                ENDED.clone_into(reason);
            }
            return;
        }
        if reason == ENDED {
            return self.drop_pane(id, tx);
        }
        if reason == COPYING {
            later("Ended").clone_into(reason);
        }
        pane.connection = None;
        pane.let_go_of_files();
        self.close_unused();
    }

    // The list under another server's tab

    /// Whether resting on this tab shows its files.
    fn can_peek(&self, root: u64) -> bool {
        let here = self.tab().is_some_and(|t| self.root_of(t.id) == root);
        !here && !self.attached(root).is_empty()
    }

    fn peek_over(&mut self, root: u64, on: bool, tx: &mut Tx) {
        self.peek.moves += 1;
        let moves = self.peek.moves;
        let shown = self.peek.shown.map(|(id, _)| id);
        match (on, shown) {
            (true, Some(id)) if id == root => tx.live_only(),
            (true, _) => {
                self.peek.shown = None;
                if !self.can_peek(root) {
                    return;
                }
                let wait = async { tokio::time::sleep(REST).await };
                self.link.run(wait, move |s, (), tx| {
                    if s.peek.moves == moves {
                        s.open_peek(root, tx);
                    }
                });
            }
            (false, None) => tx.live_only(),
            (false, Some(_)) => {
                let wait = async { tokio::time::sleep(LINGER).await };
                self.link.run(wait, move |s, (), _| {
                    if s.peek.moves == moves {
                        s.peek.shown = None;
                    }
                });
                tx.live_only();
            }
        }
    }

    pub fn open_peek(&mut self, root: u64, tx: &mut Tx) {
        if self.carry.is_some() || self.menu.is_some() || !self.can_peek(root) {
            return;
        }
        tx.read_layout("main", move |_: &mut Window, main, tx| {
            let [left, _, width, _] = main.unwrap_or_default();
            tx.read_layout(tab_key(root), move |s: &mut Window, tab, _| {
                let Some([x, y, _, h]) = tab else { return };
                let x = x.min(left + width - CARD - GAP).max(GAP);
                s.peek.shown = Some((root, [x, y + h + 2.0]));
            });
        });
    }

    /// As if the pointer rested on a tab.
    #[cfg(feature = "demo")]
    pub fn picture_peek(&mut self, tab: usize, at: [f32; 2]) {
        self.peek.shown = Some((self.tabs[tab].id, at));
    }

    pub fn close_peek(&mut self) {
        self.peek.shown = None;
        self.peek.moves += 1;
    }
}

/// Lets a tab along the top show its files, or only its whole name.
pub fn with_peek(tab: El, s: &Window, root: u64, name: String) -> El {
    let tab = match s.can_peek(root) {
        true => tab,
        false => tab.help(name),
    };
    tab.on_hover_change(move |s: &mut Window, on, tx| s.peek_over(root, on, tx))
}

/// Says on a tab along the top that it has open files, and whether all are saved.
pub fn badge(s: &Window, l: &Look, root: &Tab) -> Option<El> {
    if !has_badge(s, root) {
        return None;
    }
    let (all, unsaved) = s.files_of(root);
    let ink = if unsaved > 0 { l.accent } else { l.faint };
    let words = match (all, unsaved) {
        (1, 0) => t("1 open file").to_owned(),
        (n, 0) => tf!("{n} open files", n),
        (n, unsaved) => tf!("{n} open files, {unsaved} unsaved", n, unsaved),
    };
    let badge = row()
        .key("files")
        .gap(3.0)
        .items_center()
        .role("status")
        .label(words)
        .child(icon(&icons::FILE, 12.0).color(ink))
        .children((unsaved > 0).then(|| dot(l)));
    Some(badge)
}

pub fn has_badge(s: &Window, root: &Tab) -> bool {
    // One with files only is named after them.
    let named = s.face(root).is_some_and(|p| p.editor.is_some());
    s.files_of(root).0 > 0 && !named
}

fn dot(l: &Look) -> El {
    el().size(6.0, 6.0).radius(3.0).fill(l.accent)
}

/// The line under the tabs: the server in use and its open files. Not there without files.
pub fn line(s: &Window, l: &'static Look) -> Option<El> {
    let shown = s.tab()?.id;
    let root = s.root_of(shown);
    let files = s.attached(root);
    if files.is_empty() {
        return None;
    }
    let tab = &s.tabs[s.tab_at(root)?];
    let entry = |id: u64, on: bool, bright: bool| {
        let base = row()
            .role("tab")
            .a11y_selected(on)
            .h(LINE)
            .max_w(220.0)
            .min_w(64.0)
            .pl(9.0)
            .pr(6.0)
            .gap(7.0)
            .items_center()
            .radius(7.0)
            .hover_group();
        let base = match on {
            true => base.fill(l.accent.alpha(0.16)),
            false => base.hover_fill(l.hover),
        };
        let ink = if on || bright { l.text } else { l.muted };
        let press = move |s: &mut Window, tx: &mut Tx| {
            if let Some(at) = s.tab_at(id) {
                s.show_tab(at, tx);
            }
        };
        (base.on_press(press), ink)
    };
    let server = s.face(tab).map(|pane| {
        let on = shown == root;
        let (base, ink) = entry(root, on, tab.news);
        let base = base
            .key("server")
            .pr(10.0)
            .help(pane.tab_help())
            .child(icon(&icons::TERMINAL, 13.0).color(if on { l.accent } else { l.faint }))
            .child(text(pane.name()).font(SMALL).color(ink).truncate());
        arrange::by_server(base, root)
    });
    let files = files.into_iter().filter_map(|tab| {
        let pane = s.panes.get(&tab.focus)?;
        let (id, on) = (tab.id, shown == tab.id);
        let (base, ink) = entry(id, on, false);
        let unsaved = tab.layout.panes().into_iter();
        let unsaved = unsaved
            .filter_map(|id| s.panes.get(&id))
            .any(Pane::is_unsaved);
        let shut = move |s: &mut Window, tx: &mut Tx| {
            if let Some(at) = s.tab_at(id) {
                s.close_tab(at, tx);
            }
        };
        let rest = if on && !unsaved { 0.7 } else { 0.0 };
        let close = el()
            .key("close")
            .size(16.0, 16.0)
            .center()
            .radius(4.0)
            .hover_fill(l.active)
            .role("button")
            .label(t("Close file"))
            .group_opacity(rest, 1.0)
            .child(icon(&icons::CLOSE, 11.0).color(l.muted))
            .on_press(shut);
        // Where the button to close it comes up.
        let mark = unsaved.then(|| {
            el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .center()
                .inert()
                .group_opacity(1.0, 0.0)
                .child(dot(l))
        });
        let end = el().size(16.0, 16.0).children(mark).child(close);
        let more = tab.layout.panes().len() - 1;
        let name = match more {
            0 => pane.name().to_owned(),
            n => tf!("{pane} and {n} more", pane = pane.name(), n),
        };
        let help = match unsaved {
            true => tf!("{pane}, unsaved", pane = pane.tab_help()),
            false => pane.tab_help(),
        };
        let base = base
            .key(tab_key(id))
            .help(help)
            .child(icon(&icons::FILE, 13.0).color(if on { l.accent } else { l.faint }))
            .child(
                text(name)
                    .font(SMALL)
                    .color(ink)
                    .truncate()
                    .grow(1.0)
                    .min_w(0.0),
            )
            .child(end)
            .on_middle_press(shut);
        Some(arrange::by_file(base, s, l, id))
    });
    let entries = row()
        .key(FILES)
        .role("tablist")
        .min_w(0.0)
        .shrink()
        .gap(2.0)
        .children(server)
        .child(el().w(1.0).h(14.0).fill(l.line))
        .items_center()
        .children(files)
        .scroll_x()
        .scroll_edge_fade(24.0)
        .on_wheel(|_: &mut Window, event, tx| {
            if event.dy == 0.0 {
                return false;
            }
            tx.scroll_by_f64(FILES, Some(-f64::from(event.dy)), None);
            true
        });
    let left = if s.settings.sidebar_open { 0.0 } else { GAP };
    let line = row()
        .key("files-line")
        .w_full()
        .fill(l.edge)
        .pl(left)
        .pr(GAP)
        .pb(GAP)
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .px(2.0)
                .py(2.0)
                .radius(9.0)
                .fill(l.accent.alpha(0.07))
                .child(entries),
        );
    Some(line)
}

/// Brings a tab into view, in the line that has it.
pub fn scroll_to(s: &Window, id: u64, tx: &mut Tx) {
    let root = s.root_of(id);
    tx.scroll_into_view_in(crate::view::TABS, tab_key(root));
    if root != id {
        tx.scroll_into_view_in(FILES, tab_key(id));
    }
}

/// The files of another server, over the page.
pub fn peek(s: &Window, layer: &mut Vec<El>) {
    let l = s.look();
    let Some((root, [x, y])) = s
        .peek
        .shown
        .filter(|(root, _)| s.menu.is_none() && s.can_peek(*root))
    else {
        return;
    };
    let Some(server) = s.tab_at(root).and_then(|at| s.face(&s.tabs[at])) else {
        return;
    };
    let files = s.attached(root).into_iter().flat_map(|tab| {
        let panes = tab.layout.panes().into_iter();
        panes.map(|pane| (tab.id, pane))
    });
    let files = files.filter_map(|(tab, id)| {
        let pane = s.panes.get(&id)?;
        let editor = pane.editor.as_ref()?;
        let line = row()
            .key(format!("peek-{}", id.0))
            .role("button")
            .w_full()
            .h(28.0)
            .px(8.0)
            .gap(8.0)
            .items_center()
            .radius(7.0)
            .hover_fill(l.hover)
            .child(icon(&icons::FILE, 13.0).color(l.muted))
            .child(text(pane.name()).font(SMALL).color(l.text).truncate())
            .child(
                text(editor.path.shown())
                    .font(SMALL)
                    .color(l.faint)
                    .truncate()
                    .grow(1.0)
                    .min_w(0.0),
            )
            .children(
                pane.is_unsaved()
                    .then(|| dot(l).role("status").label(t("Unsaved"))),
            )
            .on_press(move |s: &mut Window, tx: &mut Tx| {
                s.close_peek();
                if s.tab_at(tab).is_some() {
                    s.focus_pane(id, tx);
                }
            });
        Some(line)
    });
    let list = col().w_full().children(files);
    let card = col()
        .key("peek")
        .absolute(x, y)
        .w(CARD)
        .px(5.0)
        .py(5.0)
        .radius(10.0)
        .fill(l.kit.c.layer_02)
        .border(1.0, l.line)
        .shadow(6.0, 20.0, rune::Color::BLACK.alpha(0.3))
        .child(
            row()
                .px(8.0)
                .pt(4.0)
                .pb(6.0)
                .child(text(server.tab_help()).font(SMALL).color(l.muted).wrap()),
        )
        .child(
            col()
                .key("peek-list")
                .w_full()
                .max_h(280.0)
                .child(list)
                .scroll(rune::ScrollSpec::default()),
        )
        .on_hover_change(move |s: &mut Window, on, tx| s.peek_over(root, on, tx));
    layer.push(card);
}
