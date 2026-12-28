//! What runs on a host, below its files, in groups as the hosts are: sessions, then containers and
//! virtual machines. It only needs to know which host, and how high it may be.

use rune::{El, Key, KeyEvent, ScrollSpec, Tx, col, el};
use rune_kit::ScrollBar as _;
use tty_core::{Found, Guest, GuestKind, Host};
use tty_lang::t;

use crate::guests::{GuestId, MuxId};
use crate::look::Look;
use crate::picks::Selected;
use crate::sidebar::{Row, arranged, height};
use crate::state::Window;

pub const LIST: &str = "below";
/// How much of the place for the files it may take.
pub const SHARE: f32 = 0.36;
/// With less than this it is left to the files.
const LEAST: f32 = 100.0;
/// The line on top, and the room above and below the rows.
const AROUND: f32 = 1.0 + 2.0 * PAD;
const PAD: f32 = 4.0;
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

/// What is known to run on `host`, as long as it is where it was when it was connected to.
fn rows(s: &Window, host: &Host) -> Vec<Row> {
    let listed = s.library.host(host.id).and_then(|h| s.finds.of(h));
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
        fresh: found.fresh,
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

/// Those that run, and then the others if there is room for that.
fn guests(found: &Found) -> Vec<&Guest> {
    let short = found.sessions.len() + found.guests.len() <= SHORT;
    let (running, stopped): (Vec<_>, Vec<_>) = found.guests.iter().partition(|g| g.running);
    let stopped = stopped.into_iter().filter(|_| short);
    running.into_iter().chain(stopped).collect()
}

/// `None` where there is nothing to show, or no room for it.
pub fn view(s: &Window, l: &'static Look, host: &Host, most: f32) -> Option<El> {
    let rows = rows(s, host);
    if rows.is_empty() || most < LEAST {
        return None;
    }
    // Ends with a whole line.
    let mut room = AROUND;
    for at in 0..rows.len() {
        let more = height(&rows, at);
        if room + more > most {
            break;
        }
        room += more;
    }
    let name = match rows.first() {
        Some(Row::Part { name, .. }) => *name,
        _ => "",
    };
    let list = col()
        .key(LIST)
        .label(name)
        .w_full()
        .h(room - AROUND)
        .px(8.0)
        .focusable(true)
        .no_focus_ring()
        .on_key(Window::below_key)
        .scroll(ScrollSpec::default())
        .child(arranged(s, rows))
        .scroll_bar(&l.kit);
    let out = col().key("below-files").w_full().h(room);
    let line = el().w_full().h(1.0).fill(l.line);
    Some(out.child(line).child(el().h(PAD)).child(list))
}

impl Window {
    pub fn fold_part(&mut self, part: Part) {
        let closed = match part {
            Part::Sessions => &mut self.settings.sessions_closed,
            Part::Containers => &mut self.settings.containers_closed,
        };
        *closed = !*closed;
        self.save_settings();
    }

    pub fn below_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        let host = self.files_pane().and_then(|id| self.panes.get(&id)?.host());
        let rows = host.map_or_else(Vec::new, |host| rows(self, host));
        let cursor = self.sidebar.picks.cursor();
        let at = rows.iter().position(|row| Some(&row.selects()) == cursor);
        let step = match event.key {
            Key::Up => at.map_or(0, |at| at.saturating_sub(1)),
            Key::Down => at.map_or(0, |at| (at + 1).min(rows.len().saturating_sub(1))),
            Key::Enter | Key::Left | Key::Right => {
                match (at.map(|at| &rows[at]), &event.key) {
                    (Some(Row::Part { part, open, .. }), key)
                        if *key == Key::Enter || (*key == Key::Right) != *open =>
                    {
                        self.fold_part(*part);
                    }
                    (Some(Row::Mux { id, .. }), Key::Enter) => self.open_mux_session(id, tx),
                    (Some(Row::Guest { id, .. }), Key::Enter) => self.open_guest(id, tx),
                    (Some(Row::Mux { .. }), Key::Left) => {
                        self.sidebar.picks.only(Selected::Part(Part::Sessions));
                    }
                    (Some(Row::Guest { .. }), Key::Left) => {
                        self.sidebar.picks.only(Selected::Part(Part::Containers));
                    }
                    _ => {}
                }
                return true;
            }
            _ => return false,
        };
        if let Some(row) = rows.get(step) {
            self.sidebar.picks.only(row.selects());
            tx.scroll_into_view(row.key());
        }
        true
    }
}
