//! Dragging tabs and panes: beside another pane, into a tab of their own, or along the tabs.
//!
//! Only the layout changes. The panes and their sessions stay where they are, in `Window::panes`.

use std::time::Duration;
use tty_lang::{t, tf};

use rune::{DragPayload, El, PayloadDragOutcome, PayloadHover, Tx, el, row, text};

use crate::layout::{Area, Layout, PaneId, Side, Spot};
use crate::look::{BODY, GAP, Look, MEDIUM, RADIUS};
use crate::state::Window;
use crate::together::MOST;

/// How long something is held over a tab until that tab shows.
const REST: Duration = Duration::from_millis(500);
/// How far the zones for a whole side of the tab reach into it.
const EDGE: f32 = 24.0;

/// What is dragged.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Carried {
    Tab(u64),
    /// One of several in its tab.
    Pane(PaneId),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Over {
    Nothing,
    /// It goes before the tab `next`, or after all.
    Tabs {
        next: Option<u64>,
        /// In the line with a server's files.
        files: bool,
    },
    Panes {
        at: [f32; 2],
        room: [f32; 2],
        spot: Option<Spot>,
    },
}

pub struct Carry {
    what: Carried,
    over: Over,
    /// The tab that showed when it began.
    from: Option<u64>,
    /// The tab it is held over, which shows if it stays there.
    rests_on: Option<u64>,
    /// Counts the tabs it came over, to tell an old wait from the last one.
    rests: u64,
}

/// A place to drop something.
struct Zone {
    area: Area,
    spot: Spot,
}

/// The zones of a tab, but not those of the panes that are being dragged.
fn zones(layout: &Layout, moved: &[PaneId], [w, h]: [f32; 2]) -> Vec<Zone> {
    let mut places = layout.places([0.0, 0.0, w, h], GAP);
    places.retain(|(id, _)| !moved.contains(id));
    // With one pane, its sides are the tab's.
    let edges = places.len() > 1;
    let mut zones = Vec::new();
    let rim = if edges { EDGE } else { 0.0 };
    if edges {
        let sides = [
            (Side::Left, [0.0, 0.0, rim, h]),
            (Side::Right, [w - rim, 0.0, rim, h]),
            (Side::Up, [rim, 0.0, w - 2.0 * rim, rim]),
            (Side::Down, [rim, h - rim, w - 2.0 * rim, rim]),
        ];
        zones.extend(sides.map(|(side, area)| Zone {
            area,
            spot: Spot::Edge(side),
        }));
    }
    for (id, [x, y, pw, ph]) in places {
        let (left, top) = (x.max(rim), y.max(rim));
        let (right, bottom) = ((x + pw).min(w - rim), (y + ph).min(h - rim));
        let (third, half) = ((right - left) / 3.0, (bottom - top) / 2.0);
        if third <= 0.0 || half <= 0.0 {
            continue;
        }
        let sides = [
            (Side::Left, [left, top, third, 2.0 * half]),
            (Side::Right, [right - third, top, third, 2.0 * half]),
            (Side::Up, [left + third, top, third, half]),
            (Side::Down, [left + third, top + half, third, half]),
        ];
        zones.extend(sides.map(|(side, area)| Zone {
            area,
            spot: Spot::Beside(id, side),
        }));
    }
    zones
}

fn is_in([px, py]: [f32; 2], [x, y, w, h]: Area) -> bool {
    px >= x && px < x + w && py >= y && py < y + h
}

/// The zone at a point. `None` over what is being dragged, which so stays where it is.
fn spot_at(layout: &Layout, moved: &[PaneId], room: [f32; 2], at: [f32; 2]) -> Option<Spot> {
    let zones = zones(layout, moved, room);
    if let Some(zone) = zones.iter().find(|z| is_in(at, z.area)) {
        return Some(zone.spot);
    }
    let places = layout.places([0.0, 0.0, room[0], room[1]], GAP);
    if places
        .iter()
        .any(|(id, area)| moved.contains(id) && is_in(at, *area))
    {
        return None;
    }
    // Between two panes, the nearest one.
    let distance = |[x, y, w, h]: Area| {
        let dx = (x - at[0]).max(at[0] - (x + w)).max(0.0);
        let dy = (y - at[1]).max(at[1] - (y + h)).max(0.0);
        dx.hypot(dy)
    };
    zones
        .iter()
        .min_by(|a, b| distance(a.area).total_cmp(&distance(b.area)))
        .map(|zone| zone.spot)
}

/// The space that several panes take together.
fn around(places: &[(PaneId, Area)], panes: &[PaneId]) -> Option<Area> {
    let areas = places.iter().filter(|(id, _)| panes.contains(id));
    areas
        .map(|(_, area)| *area)
        .reduce(|[x, y, w, h], [ox, oy, ow, oh]| {
            let (left, top) = (x.min(ox), y.min(oy));
            let (right, bottom) = ((x + w).max(ox + ow), (y + h).max(oy + oh));
            [left, top, right - left, bottom - top]
        })
}

impl Window {
    /// What is dragged by a pane's header. The only pane of a tab is the tab.
    fn carried_by(&self, id: PaneId) -> Option<Carried> {
        let mut tabs = self.tabs.iter();
        let tab = tabs.find(|t| t.layout.panes().contains(&id))?;
        Some(match tab.layout {
            Layout::Pane(_) => Carried::Tab(tab.id),
            Layout::Split(_) => Carried::Pane(id),
        })
    }

    /// The server's tab that what is dragged belongs to, for files.
    fn carried_home(&self, what: Carried) -> Option<u64> {
        match what {
            Carried::Tab(id) => self.owner(&self.tabs[self.tab_at(id)?]),
            Carried::Pane(id) => self.home_of(id),
        }
    }

    /// The panes that are dragged, as they lie, and the one of them with the keyboard.
    fn load_of(&self, what: Carried) -> Option<(Layout, PaneId)> {
        match what {
            Carried::Tab(id) => {
                let tab = &self.tabs[self.tab_at(id)?];
                Some((tab.layout.clone(), tab.focus))
            }
            Carried::Pane(id) => (self.panes.contains_key(&id)).then_some((Layout::Pane(id), id)),
        }
    }

    /// The shown tab, once `what` was dropped there.
    fn layout_with(&self, what: Carried, spot: Spot) -> Option<Layout> {
        let (load, _) = self.load_of(what)?;
        let shown = self.tab()?.layout.clone();
        let mut layout = load
            .panes()
            .iter()
            .try_fold(shown, |rest, id| rest.without(*id))?;
        layout.put(load, spot).then_some(layout)
    }

    /// The shown tab, if `what` was let go now, or why nothing can go there.
    fn lands(&self, what: Carried, spot: Option<Spot>) -> Result<Option<Layout>, String> {
        let shown = self.tab();
        if shown.is_some_and(|tab| what == Carried::Tab(tab.id)) {
            return match self.tabs.len() {
                0 | 1 => Ok(None),
                _ => Err(t("Hold over another tab to combine").to_owned()),
            };
        }
        let before = shown.map_or(0, |tab| tab.layout.panes().len());
        let after = spot.and_then(|spot| self.layout_with(what, spot));
        match after {
            Some(after) if after.panes().len() > before.max(MOST) => {
                Err(tf!("Maximum {MOST} panes per tab", MOST))
            }
            after => Ok(after),
        }
    }

    /// What is written on it while it is dragged.
    fn name_of(&self, what: Carried) -> Option<String> {
        let (layout, focus) = self.load_of(what)?;
        let name = self.panes.get(&focus)?.name();
        Some(match layout.panes().len() {
            1 => name.to_owned(),
            n => tf!("{name} and {n} more", name, n = n - 1),
        })
    }

    fn carry(&mut self, what: Carried) {
        self.close_peek();
        self.carry = Some(Carry {
            what,
            over: Over::Nothing,
            from: self.tab().map(|t| t.id),
            rests_on: None,
            rests: 0,
        });
        self.note_capture_change();
    }

    /// As if a tab was held at a point of the panes' space.
    #[cfg(feature = "demo")]
    pub fn picture_carry(&mut self, tab: usize, at: [f32; 2], room: [f32; 2]) {
        self.carry(Carried::Tab(self.tabs[tab].id));
        self.carry_over_panes(at, room);
    }

    fn carry_over_panes(&mut self, at: [f32; 2], room: [f32; 2]) {
        let Some(carry) = &self.carry else { return };
        let what = carry.what;
        let spot = match (self.tab(), self.load_of(what)) {
            (Some(tab), Some((load, _))) => spot_at(&tab.layout, &load.panes(), room, at),
            _ => None,
        };
        if let Some(carry) = &mut self.carry {
            carry.over = Over::Panes { at, room, spot };
        }
    }

    /// Over a tab, which shows after a moment, so that something can be dropped in it.
    fn carry_over_tab(&mut self, id: u64, after: bool) {
        let Some(at) = self.tab_at(id) else { return };
        let Some(what) = self.carry.as_ref().map(|c| c.what) else {
            return;
        };
        let line = self.beside(id);
        let here = line.iter().position(|other| *other == id);
        let next = match after {
            true => here.and_then(|at| line.get(at + 1)).copied(),
            false => Some(id),
        };
        let files = self.owner(&self.tabs[at]);
        // Files stay in the line of their server, and nothing else goes there.
        let fits = match (files, self.carried_home(what)) {
            (None, Some(_)) => matches!(what, Carried::Pane(_)),
            (files, home) => files == home,
        };
        let shown = at == self.active;
        let Some(carry) = &mut self.carry else { return };
        carry.over = match fits {
            true => Over::Tabs {
                next,
                files: files.is_some(),
            },
            false => Over::Nothing,
        };
        if carry.rests_on == Some(id) {
            return;
        }
        carry.rests_on = Some(id);
        carry.rests += 1;
        // Nothing can be dropped in the tab that is dragged.
        if shown || carry.what == Carried::Tab(id) {
            return;
        }
        let rests = carry.rests;
        let wait = async { tokio::time::sleep(REST).await };
        self.link.run(wait, move |s, (), tx| {
            let still = |c: &Carry| c.rests_on == Some(id) && c.rests == rests;
            if s.carry.as_ref().is_some_and(still)
                && let Some(at) = s.tab_at(id)
            {
                s.show_tab(at, tx);
            }
        });
    }

    fn carry_off(&mut self) {
        if let Some(carry) = &mut self.carry {
            carry.over = Over::Nothing;
            carry.rests_on = None;
        }
    }

    fn carry_end(&mut self, outcome: PayloadDragOutcome, tx: &mut Tx) {
        let Some(carry) = self.carry.take() else {
            return;
        };
        self.note_capture_change();
        // Given up: back to the tab it began in.
        if outcome != PayloadDragOutcome::Dropped
            && let Some(at) = carry.from.and_then(|id| self.tab_at(id))
            && at != self.active
        {
            self.show_tab(at, tx);
        }
    }

    fn drop_on_panes(&mut self, what: Carried, tx: &mut Tx) {
        let Some(tab) = self.tab() else { return };
        let target = tab.id;
        let spot = match &self.carry {
            Some(Carry {
                over: Over::Panes { spot, .. },
                ..
            }) => *spot,
            _ => None,
        };
        let Ok(Some(layout)) = self.lands(what, spot) else {
            return;
        };
        let Some((load, focus)) = self.load_of(what) else {
            return;
        };
        for id in load.panes() {
            self.take_out(id, Some(target));
        }
        if let Some(at) = self.tab_at(target) {
            self.tabs[at].layout = layout;
            self.tabs[at].focus = focus;
            self.show_tab(at, tx);
        }
        self.remember_tabs();
    }

    /// Takes a pane out of its tab, unless that is `but`. Someone else has to show it then.
    pub fn take_out(&mut self, id: PaneId, but: Option<u64>) {
        let shown = self.tab().map(|t| t.id);
        self.tabs.retain_mut(|tab| {
            Some(tab.id) == but || !tab.layout.panes().contains(&id) || tab.lose(id)
        });
        self.active = shown.and_then(|id| self.tab_at(id)).unwrap_or(0);
    }

    /// Before the tab `next`, or after all.
    fn drop_on_tabs(&mut self, what: Carried, next: Option<u64>, tx: &mut Tx) {
        match what {
            Carried::Tab(id) => {
                let Some(at) = self.tab_at(id).filter(|_| next != Some(id)) else {
                    return;
                };
                let shown = self.tab().map(|t| t.id);
                let tab = self.tabs.remove(at);
                let to = next.and_then(|id| self.tab_at(id));
                self.tabs.insert(to.unwrap_or(self.tabs.len()), tab);
                if let Some(at) = shown.and_then(|id| self.tab_at(id)) {
                    self.show_tab(at, tx);
                }
            }
            Carried::Pane(id) => {
                if !self.panes.contains_key(&id) {
                    return;
                }
                self.take_out(id, None);
                let tab = self.new_tab(Layout::Pane(id), id);
                let to = next.and_then(|id| self.tab_at(id));
                let to = to.unwrap_or(self.tabs.len());
                self.tabs.insert(to, tab);
                self.show_tab(to, tx);
            }
        }
        self.remember_tabs();
    }

    /// Whether the mark for a drop is before the tab `next`, or after the last one, in the line of
    /// tabs along the top or in that of files.
    fn is_dropped_at(&self, next: Option<u64>, files: bool) -> bool {
        let Some(carry) = &self.carry else {
            return false;
        };
        if carry.over != (Over::Tabs { next, files }) {
            return false;
        }
        match carry.what {
            // Not where it is already.
            Carried::Tab(id) => {
                let line = self.beside(id);
                let after = line.iter().skip_while(|other| **other != id).nth(1);
                next != Some(id) && next != after.copied()
            }
            // It goes to its server's line, wherever it is let go.
            Carried::Pane(id) => files || self.home_of(id).is_none(),
        }
    }
}

/// Lets `base` be dragged as `what` says.
fn can_be_dragged(
    base: El,
    l: &'static Look,
    what: impl Fn(&Window) -> Option<Carried> + Copy + 'static,
) -> El {
    base.draggable(move |s: &Window| what(s).map(DragPayload::new))
        .drag_preview(move |s: &Window| {
            let name = what(s).and_then(|what| s.name_of(what));
            row()
                .h(30.0)
                .max_w(240.0)
                .px(11.0)
                .items_center()
                .radius(8.0)
                .fill(l.kit.c.layer_02)
                .border(1.0, l.text.alpha(0.12))
                .child(
                    text(name.unwrap_or_default())
                        .font(BODY)
                        .color(l.text)
                        .truncate(),
                )
        })
        .on_payload_drag_start(|s: &mut Window, payload, _| {
            if let Some(what) = payload.downcast_ref::<Carried>() {
                s.carry(*what);
            }
        })
        .on_payload_drag_end(|s: &mut Window, outcome, tx| s.carry_end(outcome, tx))
}

/// Lets a pane be dragged by its header.
pub fn by_pane(header: El, l: &'static Look, id: PaneId) -> El {
    can_be_dragged(header, l, move |s| s.carried_by(id))
}

/// Tells what is under the pointer. The window is drawn again only if that changed.
fn takes(base: El, over: impl Fn(&mut Window, &PayloadHover) + 'static) -> El {
    let seen = |s: &Window| {
        s.carry.as_ref().map(|c| match c.over {
            Over::Panes { room, spot, .. } => Over::Panes {
                at: [0.0; 2],
                room,
                spot,
            },
            over => over,
        })
    };
    base.on_payload_hover(move |s: &mut Window, hover, tx| {
        let before = seen(s);
        match hover.left() {
            true => s.carry_off(),
            false => over(s, hover),
        }
        if seen(s) == before {
            tx.live_only();
        }
    })
}

/// Lets a tab be dragged, and others be dropped before or after it.
pub fn by_tab(tab: El, s: &Window, l: &'static Look, id: u64) -> El {
    in_line(tab, s, l, id, false)
}

/// The same for a tab with files, under that of its server.
pub fn by_file(tab: El, s: &Window, l: &'static Look, id: u64) -> El {
    in_line(tab, s, l, id, true)
}

/// Shows a server's terminal while something is held over it.
pub fn by_server(entry: El, root: u64) -> El {
    takes(entry, move |s, _| {
        s.carry_over_tab(root, false);
        if let Some(carry) = &mut s.carry {
            carry.over = Over::Nothing;
        }
    })
}

fn in_line(tab: El, s: &Window, l: &'static Look, id: u64, files: bool) -> El {
    let mark = || {
        el().w(2.0)
            .radius(1.0)
            .fill(l.accent)
            .inert()
            .key("drop-mark")
    };
    let before = s
        .is_dropped_at(Some(id), files)
        .then(|| mark().pin(Some(0.0), Some(5.0), None, Some(5.0)));
    let last = s.is_dropped_at(None, files) && s.beside(id).last() == Some(&id);
    let after = last.then(|| mark().pin(None, Some(5.0), Some(0.0), Some(5.0)));
    let tab = can_be_dragged(tab, l, move |_| Some(Carried::Tab(id)))
        .children(before)
        .children(after);
    let over = takes(tab, move |s, hover| {
        if let Some(at) = hover.point() {
            s.carry_over_tab(id, at.x > at.w / 2.0);
        }
    });
    drops_on_tabs(over)
}

/// The room after the tabs.
pub fn end_of_tabs(room: El) -> El {
    drops_on_tabs(takes(room, |s, _| {
        let what = s.carry.as_ref().map(|c| c.what);
        // A tab with files has its place below.
        let file = |what| matches!(what, Carried::Tab(_)) && s.carried_home(what).is_some();
        let stays = what.is_some_and(file);
        if let Some(carry) = &mut s.carry
            && !stays
        {
            carry.over = Over::Tabs {
                next: None,
                files: false,
            };
        }
    }))
}

fn drops_on_tabs(base: El) -> El {
    base.on_payload_drop_as(|s: &mut Window, what: &Carried, _, tx| {
        if let Some(Carry {
            over: Over::Tabs { next, .. },
            ..
        }) = s.carry
        {
            s.drop_on_tabs(*what, next, tx);
        }
    })
}

/// Lets something be dropped beside the panes of the shown tab, and shows where it would go.
pub fn over_panes(panes: El, s: &Window, l: &'static Look) -> El {
    let base = takes(panes, |s, hover| {
        if let Some(at) = hover.point() {
            s.carry_over_panes([at.x, at.y], [at.w, at.h]);
        }
    })
    .on_payload_drop_as(|s: &mut Window, what: &Carried, _, tx| s.drop_on_panes(*what, tx));
    base.children(landing(s, l).unwrap_or_default())
}

/// Dims the panes, and fills the place where what is held would come to lie.
fn landing(s: &Window, l: &Look) -> Option<Vec<El>> {
    let carry = s.carry.as_ref()?;
    let Over::Panes { room, spot, .. } = carry.over else {
        return None;
    };
    let place = |[x, y, w, h]: Area| el().absolute(x, y).size(w, h).inert();
    let all = [0.0, 0.0, room[0], room[1]];
    let words = |words: String, ink| text(words).font(MEDIUM).color(ink).truncate().min_w(0.0);
    let dimmed = place(all).key("drop-dim").fill(l.bg.alpha(0.45));
    let after = match s.lands(carry.what, spot) {
        Ok(after) => after?,
        Err(why) => {
            let why = row()
                .key("drop-hint")
                .h(32.0)
                .px(14.0)
                .items_center()
                .radius(16.0)
                .fill(l.kit.c.layer_02)
                .border(1.0, l.line)
                .child(words(why, l.text));
            return Some(vec![dimmed, place(all).center().child(why)]);
        }
    };
    // What is dragged leaves its old place.
    let moved = s.load_of(carry.what)?.0.panes();
    let area = around(&after.places(all, GAP), &moved)?;
    let name = s.name_of(carry.what).unwrap_or_default();
    let there = place(area)
        .key("drop-place")
        .center()
        .px(12.0)
        .radius(RADIUS)
        .fill(l.accent.alpha(0.24))
        .border(2.0, l.accent)
        .child(words(name, l.text));
    Some(vec![dimmed, there])
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: [f32; 2] = [900.0, 600.0];

    #[test]
    fn the_nearest_side_of_the_pane_under_the_pointer_counts() {
        let layout = Layout::grid(&[PaneId(1), PaneId(2)]);
        let at = |x, y| spot_at(&layout, &[], ROOM, [x, y]);
        let beside = |id, side| Some(Spot::Beside(PaneId(id), side));
        assert_eq!(at(30.0, 300.0), beside(1, Side::Left));
        assert_eq!(at(5.0, 300.0), Some(Spot::Edge(Side::Left)));
        assert_eq!(at(225.0, 30.0), beside(1, Side::Up));
        assert_eq!(at(675.0, 570.0), beside(2, Side::Down));
        assert_eq!(at(675.0, 590.0), Some(Spot::Edge(Side::Down)));
        // Between the two.
        assert_eq!(at(447.5, 300.0), beside(1, Side::Right));
    }

    #[test]
    fn over_itself_nothing_moves() {
        let layout = Layout::grid(&[PaneId(1), PaneId(2)]);
        let at = |moved: &[PaneId]| spot_at(&layout, moved, ROOM, [100.0, 300.0]);
        assert_eq!(at(&[PaneId(1)]), None);
        assert_eq!(at(&[PaneId(1), PaneId(2)]), None);
        assert!(at(&[PaneId(2)]).is_some());
    }

    #[test]
    fn zones_do_not_overlap() {
        let panes: Vec<PaneId> = (1..=5).map(PaneId).collect();
        let zones = zones(&Layout::grid(&panes), &[], ROOM);
        assert_eq!(zones.len(), 4 + 4 * 5);
        for (n, one) in zones.iter().enumerate() {
            let [x, y, w, h] = one.area;
            let middle = [x + w / 2.0, y + h / 2.0];
            let hit = zones.iter().position(|z| is_in(middle, z.area));
            assert_eq!(hit, Some(n));
        }
    }
}
