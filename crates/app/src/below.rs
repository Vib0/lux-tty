//! What runs on a host, or in a Proxmox container, below its files, in groups as the hosts are: sessions, then containers and
//! virtual machines. It only needs to know which host, and how high it may be.

use rune::{El, Key, KeyEvent, ScrollSpec, Tx, col};
use rune_kit::ScrollBar as _;
use tty_core::{Found, Guest, GuestKind};
use tty_lang::t;

use crate::guests::{GuestId, MuxId};
use crate::look::{Look, RADIUS};
use crate::picks::Selected;
use crate::sidebar::{IN_CARD, Row, arranged, height};
use crate::state::{Pane, Window};

pub const LIST: &str = "below";
/// How much of the place for the files it may take.
pub const SHARE: f32 = 0.36;
/// With less than this it is left to the files.
const LEAST: f32 = 100.0;
/// The room above and under the card.
const ABOVE: f32 = 8.0;
const UNDER: f32 = 2.0;
/// What is stopped only shows while there is no more than this.
const SHORT: usize = 8;

/// A group that folds by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Part {
    Sessions,
    /// And virtual machines.
    Containers,
}

impl Part {
    /// For the element that shows it.
    pub fn key(self) -> &'static str {
        match self {
            Part::Sessions => "part-sessions",
            Part::Containers => "part-containers",
        }
    }
}

/// What is known to run where `pane` is: on its host, or in a Proxmox container. That is as long as
/// the host is where it was when it was connected to.
fn rows(s: &Window, pane: &Pane) -> Vec<Row> {
    let (Some(host), Some(spot)) = (pane.host(), pane.spot()) else {
        return Vec::new();
    };
    let listed = s.library.host(host.id);
    let listed = listed.and_then(|h| s.finds.of_in(h, spot.lxc.as_deref()));
    let Some(found) = listed.filter(|f| f.target == host.target()) else {
        return Vec::new();
    };
    let sessions = found.sessions.iter().map(|session| Row::Mux {
        id: MuxId::new(host.id, session),
        session: session.clone(),
        fresh: found.fresh_sessions,
        depth: 1,
    });
    let guests = guests(found);
    let has_vm = guests.iter().any(|g| g.kind == GuestKind::Vm);
    let name = match has_vm {
        true => t("Containers and VMs"),
        false => t("Containers"),
    };
    let guests = guests.into_iter().map(|guest| Row::Guest {
        id: GuestId::new(host.id, guest),
        guest: guest.clone(),
        fresh: s.is_fresh(host, found, guest),
        depth: 1,
    });
    let mut out = Vec::new();
    let mut group = |part, name, closed: bool, rows: Vec<Row>| {
        if rows.is_empty() {
            return;
        }
        let (open, count) = (!closed, rows.len());
        out.push(Row::Part {
            part,
            name,
            open,
            count,
        });
        out.extend(rows.into_iter().filter(|_| open));
    };
    let closed = s.settings.sessions_closed;
    group(Part::Sessions, t("Sessions"), closed, sessions.collect());
    let closed = s.settings.containers_closed;
    group(Part::Containers, name, closed, guests.collect());
    out
}

/// The lines in sight, or that would be with more room.
pub fn lines(s: &Window) -> Vec<Row> {
    let pane = s.files_pane().and_then(|id| s.panes.get(&id));
    pane.map_or_else(Vec::new, |pane| rows(s, pane))
}

/// Those that run, and then the others if there is room for that.
fn guests(found: &Found) -> Vec<&Guest> {
    let short = found.sessions.len() + found.guests.len() <= SHORT;
    let (running, stopped): (Vec<_>, Vec<_>) = found.guests.iter().partition(|g| g.running);
    let stopped = stopped.into_iter().filter(|_| short);
    running.into_iter().chain(stopped).collect()
}

/// `None` where there is nothing to show, or no room for it.
pub fn view(s: &Window, l: &'static Look, pane: &Pane, most: f32) -> Option<El> {
    let rows = rows(s, pane);
    if rows.is_empty() || most < LEAST {
        return None;
    }
    // Under the last line there is room, but a heading goes down to the edge.
    let end = match rows.last() {
        Some(Row::Part { .. }) => 0.0,
        _ => IN_CARD,
    };
    let all = (0..rows.len()).map(|at| height(&rows, at)).sum::<f32>() + end;
    let most = most - ABOVE - UNDER;
    let mut high = all;
    if all > most {
        // Ends with a whole line.
        high = 0.0;
        for at in 0..rows.len() {
            let more = height(&rows, at);
            if high + more > most {
                break;
            }
            high += more;
        }
    }
    let name = match rows.first() {
        Some(Row::Part { name, .. }) => *name,
        _ => "",
    };
    let list = col()
        .key(LIST)
        .label(name)
        .w_full()
        .h(high)
        .focusable(true)
        .no_focus_ring()
        .on_key(Window::below_key)
        .scroll(ScrollSpec::default())
        .child(col().w_full().px(IN_CARD).pb(end).child(arranged(s, rows)))
        .scroll_bar(&l.kit);
    // Like a terminal's pane. In a dark window that lets something through, the two are too much
    // alike, and it is a shade lighter instead.
    let fill = match s.dark && l.pane.a < 1.0 {
        true => l.hover,
        false => l.pane,
    };
    let card = col()
        .w_full()
        .h(high)
        .radius(RADIUS)
        .clip_rounded(RADIUS)
        .fill(fill)
        .border(1.0, l.line)
        .child(list);
    let out = col().key("below-files").w_full().h(high + ABOVE + UNDER);
    Some(out.pt(ABOVE).pb(UNDER).px(8.0).child(card))
}

impl Window {
    pub fn fold_part(&mut self, part: Part) {
        let closed = match part {
            Part::Sessions => &mut self.settings.sessions_closed,
            Part::Containers => &mut self.settings.containers_closed,
        };
        *closed = !*closed;
        self.save_settings();
        self.drop_gone_picks();
    }

    pub fn below_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        self.drop_gone_picks();
        let rows = lines(self);
        let cursor = self.sidebar.below.cursor();
        let at = rows.iter().position(|row| Some(&row.selects()) == cursor);
        if self.step_key(&rows, at, event, tx) {
            return true;
        }
        match event.key {
            Key::Enter | Key::Left | Key::Right => {
                match (at.map(|at| &rows[at]), &event.key) {
                    (Some(Row::Part { part, open, .. }), key)
                        if *key == Key::Enter || (*key == Key::Right) != *open =>
                    {
                        self.fold_part(*part);
                    }
                    (Some(row), Key::Enter) if row.selects().opens() => {
                        self.open_line(&row.selects(), tx);
                    }
                    (Some(Row::Mux { .. }), Key::Left) => {
                        self.sidebar.below.only(Selected::Part(Part::Sessions));
                    }
                    (Some(Row::Guest { .. }), Key::Left) => {
                        self.sidebar.below.only(Selected::Part(Part::Containers));
                    }
                    _ => {}
                }
                true
            }
            _ => false,
        }
    }
}
