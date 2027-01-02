//! Several sessions side by side, and typing into them at once.

use rune::{El, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, Checkbox};
use tty_core::{Host, Protocol};
use tty_lang::{t, tf};

use crate::actions::Action;
use crate::dialogs::Dialog;
use crate::icons;
use crate::layout::{Layout, PaneId, Split};
use crate::look::{GAP, Look, MEDIUM, SMALL};
use crate::picks::Selected;
use crate::state::{Pane, Tab, Window};

/// More than this in one tab leaves none of them room.
pub const MOST: usize = 16;

impl Tab {
    /// Whether what is typed into one of its sessions goes to this one, too.
    pub fn takes_typing(&self, id: PaneId) -> bool {
        self.together.as_ref().is_some_and(|t| t.contains(&id))
    }
}

fn is_inside(host: &Host, folder: &str) -> bool {
    let rest = host.folder.strip_prefix(folder);
    rest.is_some_and(|r| r.is_empty() || r.starts_with('/'))
}

impl Window {
    /// The panes of a tab with a terminal in them.
    fn terminals(&self, tab: &Tab) -> Vec<PaneId> {
        let mut panes = tab.layout.panes();
        let is_terminal = |p: &Pane| p.editor.is_none() && !p.is_desktop();
        panes.retain(|id| self.panes.get(id).is_some_and(is_terminal));
        panes
    }

    fn has_several(&self, tab: &Tab) -> bool {
        tab.together.is_some() || self.terminals(tab).len() > 1
    }

    /// Whether the switch for it has a use.
    pub fn can_type_together(&self) -> bool {
        self.tab().is_some_and(|t| self.has_several(t))
    }

    /// How wide the switch is. All tabs keep the same room for it, so that the tabs along the top
    /// stay where they are when another one shows.
    pub fn switch_width(&self) -> f32 {
        match self.tabs.iter().any(|t| self.has_several(t)) {
            true => 112.0,
            false => 0.0,
        }
    }

    pub fn toggle_together(&mut self) {
        let Some(tab) = self.tab() else { return };
        let live = self.live(tab);
        if tab.together.is_none() && live.len() < 2 {
            let words = match self.terminals(tab).len() {
                0 | 1 => tf!(
                    "Only one session in this tab. See \"{gather}\"",
                    gather = Action::Gather.name()
                ),
                _ => t("Requires two connected sessions").into(),
            };
            return self.say(words);
        }
        let tab = &mut self.tabs[self.active];
        tab.together = match tab.together {
            Some(_) => None,
            None => Some(live.into_iter().collect()),
        };
    }

    /// The sessions of a tab that are running.
    fn live(&self, tab: &Tab) -> Vec<PaneId> {
        let mut panes = self.terminals(tab);
        panes.retain(|id| self.panes.get(id).is_some_and(|p| p.is_live()));
        panes
    }

    /// A session that ended has no part in it any more. A new one in its place starts in another
    /// folder and maybe as another user, and would get the rest of a command being typed.
    pub fn untick(&mut self, id: PaneId) {
        for tab in &mut self.tabs {
            if let Some(chosen) = &mut tab.together {
                chosen.remove(&id);
            }
        }
    }

    fn tick(&mut self, id: PaneId) {
        if !self.panes.get(&id).is_some_and(|p| p.is_live()) {
            return self.say(t("Session not connected"));
        }
        let tab = self.tabs.get_mut(self.active);
        if let Some(chosen) = tab.and_then(|t| t.together.as_mut())
            && !chosen.remove(&id)
        {
            chosen.insert(id);
        }
    }

    /// The sessions that get what is typed into `id`. One without a tick has it for itself.
    pub fn typed_into(&self, id: PaneId) -> Vec<PaneId> {
        let tab = self.tabs.iter().find(|t| t.takes_typing(id));
        let Some(chosen) = tab.and_then(|t| t.together.as_ref()) else {
            return vec![id];
        };
        let live = |id: &PaneId| self.panes.get(id).is_some_and(|p| p.is_live());
        chosen.iter().copied().filter(live).collect()
    }

    /// The same for text that is on its way now. Of several, each remembers that.
    pub fn send_into(&mut self, id: PaneId) -> Vec<PaneId> {
        let panes = self.typed_into(id);
        self.note_together(&panes);
        panes
    }

    /// Those of several that take typing now. While a question was open, one may have ended and
    /// another begun in its place.
    pub fn still_typed_into(&self, panes: &[PaneId]) -> Vec<PaneId> {
        let takes = |id: &PaneId| self.tabs.iter().any(|t| t.takes_typing(*id));
        let kept = panes.iter().copied();
        kept.filter(|id| panes.len() == 1 || takes(id)).collect()
    }

    /// Pastes into several sessions. They are asked about together, not one by one.
    pub fn paste_into(&mut self, panes: &[PaneId], text: &str, sure: bool) {
        // A line copied with its line end should wait for Enter, not run.
        let text = match sure {
            true => text,
            false => text.trim_end_matches(['\r', '\n']),
        };
        if !sure && self.settings.confirm_multiline_paste && text.contains(['\r', '\n']) {
            self.dialog = Some(Dialog::risky_paste(panes.to_vec(), text.to_owned()));
            self.note_capture_change();
            return;
        }
        let panes = self.still_typed_into(panes);
        self.note_together(&panes);
        for id in &panes {
            self.type_into_desktop(*id, text);
            if let Some(session) = self.panes.get(id).and_then(|p| p.session.as_ref()) {
                session.paste(text.to_owned(), true);
            }
        }
    }

    /// The selected hosts, and all that are in the selected folders.
    pub fn picked_hosts(&self) -> Vec<Host> {
        let batch = self.picks().batch();
        let inside = |host: &Host| batch.folders.iter().any(|folder| is_inside(host, folder));
        let hosts = self.library.hosts().iter();
        hosts
            .filter(|h| batch.hosts.contains(&h.id) || inside(h))
            .cloned()
            .collect()
    }

    /// All that is selected and opens a terminal, with the hosts in the selected folders.
    pub fn picked_to_connect(&self) -> Vec<Selected> {
        let mut picked = self.picked_to_open();
        let in_folder = |host: &Host| {
            let mut all = self.picks().all().iter();
            all.any(|one| matches!(one, Selected::Folder(path) if is_inside(host, path)))
        };
        let hosts = self.library.hosts().iter();
        let hosts = hosts.filter(|h| h.protocol == Protocol::Ssh && in_folder(h));
        for one in hosts.map(|h| Selected::Host(h.id)) {
            if !picked.contains(&one) {
                picked.push(one);
            }
        }
        picked
    }

    /// Opens all that is selected in one new tab. A session that a tab is attached to already comes
    /// over from there.
    pub fn open_picks_beside(&mut self, tx: &mut Tx) {
        self.drop_gone_picks();
        let picked = self.picked_to_connect();
        match picked.len() {
            0 => return self.say(t("No SSH hosts selected")),
            n if n > MOST => return self.say(tf!("Maximum {MOST} panes per tab", MOST)),
            _ => {}
        }
        let (mut panes, mut refused) = (Vec::new(), Vec::new());
        for one in &picked {
            let attached = match one {
                Selected::Mux(id) => self.attached_to(id),
                _ => None,
            };
            match (attached, self.source_of(one)) {
                (Some(pane), _) => panes.push(pane),
                (None, Ok(source)) => panes.push(self.add_pane(source)),
                (None, Err(reason)) => refused.push(reason),
            }
        }
        for id in &panes {
            self.take_out(*id, None);
        }
        if let Some(first) = panes.first() {
            self.add_tab(Layout::grid(&panes), *first, tx);
        }
        self.say_refused(refused);
    }

    /// Brings the sessions of all tabs into one.
    pub fn gather(&mut self, tx: &mut Tx) {
        let all: Vec<PaneId> = self.tabs.iter().flat_map(|t| self.terminals(t)).collect();
        match all.len() {
            0 | 1 => return self.say(t("No other sessions")),
            n if n > MOST => return self.say(tf!("Maximum {MOST} panes per tab", MOST)),
            _ => {}
        }
        let focus = self.focused().filter(|id| all.contains(id));
        for tab in std::mem::take(&mut self.tabs) {
            let rest = all
                .iter()
                .try_fold(tab.layout, |rest, id| rest.without(*id));
            if let Some(layout) = rest {
                let focus = layout.panes()[0];
                self.tabs.push(Tab {
                    layout,
                    focus,
                    together: None,
                    ..tab
                });
            }
        }
        self.active = 0;
        self.add_tab(Layout::grid(&all), focus.unwrap_or(all[0]), tx);
    }

    /// Gives each pane of the shown tab a tab of its own.
    pub fn scatter(&mut self, tx: &mut Tx) {
        let Some(id) = self.tab().map(|tab| tab.id) else {
            return;
        };
        self.scatter_tab(id, tx);
    }

    /// Puts the tab with `id` beside the shown one, each taking half of the room.
    /// `across` lays them left and right; otherwise one above the other.
    pub fn tile_with_current(&mut self, id: u64, across: bool, tx: &mut Tx) {
        let Some(shown) = self.tab().and_then(|tab| self.tab_at(self.root_of(tab.id))) else {
            return;
        };
        let Some(at) = self.tab_at(id).filter(|at| *at != shown) else {
            return;
        };
        if self.tabs[shown].layout.panes().len() + self.tabs[at].layout.panes().len() > MOST {
            return self.say(tf!("Maximum {MOST} panes per tab", MOST));
        }
        let other = self.tabs.remove(at);
        let shown = shown - usize::from(at < shown);
        let left = self.tabs[shown].layout.clone();
        self.tabs[shown].layout = Layout::Split(Box::new(Split {
            across,
            ratio: 0.5,
            parts: [left, other.layout],
        }));
        self.show_tab(shown, tx);
        self.remember_tabs();
    }

    /// Gives each pane of the tab with `id` a tab of its own.
    pub fn scatter_tab(&mut self, id: u64, tx: &mut Tx) {
        let Some(at) = self.tab_at(id) else { return };
        let (panes, focus) = (self.tabs[at].layout.panes(), self.tabs[at].focus);
        if panes.len() < 2 {
            return;
        }
        self.tabs.remove(at);
        for (n, pane) in panes.iter().enumerate() {
            let tab = self.new_tab(Layout::Pane(*pane), *pane);
            self.tabs.insert(at + n, tab);
        }
        self.focus_pane(focus, tx);
        self.remember_tabs();
    }
}

/// The box in a pane's header that lets its session take part.
pub fn tick(s: &Window, l: &Look, id: PaneId) -> Option<El> {
    let tab = s.tab().filter(|t| t.together.is_some())?;
    if !s.terminals(tab).contains(&id) {
        return None;
    }
    let name = s.panes.get(&id)?.name();
    let tick = Checkbox::new(tab.takes_typing(id))
        .label(tf!("Type into {name}", name))
        .hide_label()
        .on_toggle_tx(move |s: &mut Window, tx| {
            s.tick(id);
            s.refocus(tx);
        })
        .build(&l.kit);
    Some(tick)
}

/// Turns it on and off, at the end of the tabs.
pub fn switch(s: &Window, l: &'static Look) -> Option<El> {
    let tab = s.tab().filter(|_| s.can_type_together())?;
    let on = tab.together.is_some();
    let ink = if on { l.accent } else { l.muted };
    let help = s.hint(Action::Together.name(), Action::Together);
    let switch = row()
        .key("together-switch")
        .h(28.0)
        .px(11.0)
        .gap(6.0)
        .items_center()
        .radius(14.0)
        .fill(if on { l.accent.alpha(0.24) } else { l.hover })
        .border(1.0, if on { l.accent.alpha(0.6) } else { l.line })
        .hover_group()
        .no_window_drag()
        .role("button")
        .label(help.as_str())
        .help(help)
        .a11y_selected(on)
        .child(icon(&icons::KEYBOARD, 15.0).color(ink))
        .child(
            text(t("Broadcast"))
                .font(SMALL)
                .color(if on { l.text } else { l.muted })
                .group_color(l.text),
        )
        .on_press(|s: &mut Window, tx: &mut Tx| s.act(Action::Together, tx));
    Some(switch)
}

/// Says where typing goes, above the panes, for as long as that is more than one place.
pub fn bar(s: &Window, l: &'static Look) -> Option<El> {
    let tab = s.tab()?;
    let chosen = tab.together.as_ref()?;
    let all = s.terminals(tab);
    let live = s.live(tab);
    let typed: Vec<_> = chosen.iter().filter_map(|id| s.panes.get(id)).collect();
    let alone = !chosen.contains(&tab.focus);
    let words = match typed.len() {
        _ if alone => t("Broadcast: this session is excluded").to_owned(),
        n => tf!("Broadcast: {n} of {all} sessions", n, all = all.len()),
    };
    let prod = typed.iter().filter(|p| s.is_prod(p)).count();
    let warning = (prod > 0 && !alone).then(|| {
        text(tf!("{prod} production", prod))
            .font(MEDIUM)
            .color(l.prod)
    });
    let button = |name: &str| Button::new(name).variant(ButtonVariant::Ghost);
    let every = (chosen.len() < live.len()).then(|| {
        button(t("All"))
            .on_press(move |s: &mut Window, _: &mut Tx| {
                if let Some(tab) = s.tabs.get_mut(s.active) {
                    tab.together = Some(live.iter().copied().collect());
                }
            })
            .build(&l.kit)
    });
    let stop = button(t("Stop"))
        .on_press(|s: &mut Window, tx: &mut Tx| {
            s.toggle_together();
            s.refocus(tx);
        })
        .build(&l.kit);
    let ink = match alone {
        true => l.muted,
        false if prod > 0 => l.prod,
        false => l.accent,
    };
    let bar = row()
        .key("together")
        .w_full()
        .h(32.0)
        .pl(12.0)
        .pr(4.0)
        .gap(8.0)
        .items_center()
        .radius(16.0)
        .fill(ink.alpha(if alone { 0.08 } else { 0.18 }))
        .border(1.0, ink.alpha(if alone { 0.2 } else { 0.5 }))
        .child(icon(&icons::KEYBOARD, 15.0).color(ink))
        .child(text(words).font(MEDIUM).color(l.text))
        .children(warning)
        .child(el().grow(1.0))
        .children(every)
        .child(stop);
    Some(col().w_full().pb(GAP / 2.0).child(bar))
}
