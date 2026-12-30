//! Dragging hosts and folders along the list. The lines step aside where something would go, and
//! the middle of a folder takes it in.

use std::time::Duration;
use tty_lang::{t, tf};

use rune::{Curve, DragPayload, Easing, El, PayloadHover, Tx, row, text};
use tty_core::{HostId, Item, Library, Spot, TreeRow};

use crate::look::{BODY, Look};
use crate::picks::{Batch, Selected};
use crate::sidebar::{LIST, ROW, Row, UNDO, height, rows, shown_width};
use crate::state::Window;

/// How long something is held over a closed folder until that opens.
const REST: Duration = Duration::from_millis(600);
/// The part of a folder's line, at its top and at its bottom, that is beside it and not in it.
const RIM: f32 = 0.25;
/// How far what is dragged is from where it was taken.
const BESIDE: [f32; 2] = [52.0, 14.0];
const STEP_ASIDE: f32 = 0.18;

/// Hosts and folders on their way.
pub struct Moving {
    batch: Batch,
    /// The one that is shown where they would go.
    one: Selected,
    /// Where that is, or `None` for where it was.
    gap: Option<Spot>,
    /// The folder they are held over.
    into: Option<String>,
    /// Counts those folders, to tell an old wait from the last one.
    rests: u64,
    /// The folders that opened on the way.
    opened: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
enum Aim {
    /// Over the gap, where nothing changes.
    Gap,
    Into(String),
    At(Spot),
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn within(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

fn is_pinned(library: &Library, id: HostId) -> bool {
    library.host(id).is_some_and(|h| h.pinned)
}

/// Whether this line is the first below the pinned hosts.
fn ends_pinned(library: &Library, row: &Row) -> bool {
    match row {
        Row::Tree(TreeRow::Host { id, .. }) => !is_pinned(library, *id),
        Row::Guest { .. } | Row::Mux { .. } => false,
        _ => true,
    }
}

/// Where the folder, host or group of shells that begins at `at` ends, with everything in it or on it.
fn end_of(rows: &[Row], at: usize) -> usize {
    let own = match &rows[at] {
        Row::Tree(TreeRow::Folder { depth, .. }) => Some(*depth),
        _ => None,
    };
    let ends = |row: &Row| match row {
        Row::Tree(TreeRow::Folder { depth, .. } | TreeRow::Host { depth, .. }) => {
            own.is_none_or(|own| *depth <= own)
        }
        Row::Guest { .. } | Row::Mux { .. } | Row::Shell(_) => false,
        _ => true,
    };
    let rest = rows[at + 1..].iter().position(ends);
    rest.map_or(rows.len(), |n| at + 1 + n)
}

impl Moving {
    /// The lines while this is on its way: without what is dragged, but for one line in the gap.
    /// Returns where that is.
    fn lines(&self, library: &Library, rows: Vec<Row>) -> (Vec<Row>, Option<usize>) {
        let mut left = Vec::with_capacity(rows.len());
        let mut gap: Option<(usize, Row)> = None;
        let mut taken = 0;
        let ends: Vec<Option<usize>> = (0..rows.len())
            .map(|at| {
                let is_taken = match &rows[at] {
                    Row::Tree(TreeRow::Host { id, .. }) => self.batch.hosts.contains(id),
                    Row::Tree(TreeRow::Folder { path, .. }) => self.batch.folders.contains(path),
                    Row::Shells { .. } => self.batch.local,
                    _ => false,
                };
                is_taken.then(|| end_of(&rows, at))
            })
            .collect();
        for (at, row) in rows.into_iter().enumerate() {
            if at < taken {
                continue;
            }
            let Some(end) = ends[at] else {
                left.push(row);
                continue;
            };
            taken = end;
            if gap.is_none() || row.selects() == self.one {
                gap = Some((left.len(), row));
            }
        }
        let Some((home, mut one)) = gap else {
            return (left, None);
        };
        let place = self.gap.as_ref().and_then(|s| place(library, &left, s));
        if let Row::Tree(TreeRow::Folder { open, .. }) | Row::Shells { open, .. } = &mut one {
            *open = false;
        }
        let at = match place {
            Some((at, new)) => {
                if let Row::Tree(TreeRow::Host { depth, .. } | TreeRow::Folder { depth, .. }) =
                    &mut one
                {
                    *depth = new;
                }
                at
            }
            None => home,
        };
        left.insert(at, one);
        (left, Some(at))
    }

    /// What `y` in these lines means.
    fn aim(&self, library: &Library, rows: &[Row], gap: Option<usize>, y: f32) -> Aim {
        let mut top = 0.0;
        let tops: Vec<f32> = (0..=rows.len())
            .map(|at| {
                let this = top;
                if at < rows.len() {
                    top += height(rows, at);
                }
                this
            })
            .collect();
        let Some(at) = (0..rows.len()).find(|at| y < tops[at + 1]) else {
            return Aim::At(Spot::Before {
                folder: String::new(),
                next: None,
            });
        };
        if gap == Some(at) {
            return Aim::Gap;
        }
        // The first line at or after `from` that is not dragged, if it is still in `folder`.
        let next = |from: usize, folder: &str| {
            let from = if gap == Some(from) { from + 1 } else { from };
            match rows.get(from)? {
                Row::Tree(TreeRow::Folder { path, name, .. }) => {
                    (parent(path) == folder).then(|| Item::Folder(name.clone()))
                }
                Row::Tree(TreeRow::Host { id, .. }) => {
                    let host = library.host(*id)?;
                    (!host.pinned && host.folder == folder).then_some(Item::Host(*id))
                }
                Row::Shells { .. } => folder.is_empty().then_some(Item::Local),
                _ => None,
            }
        };
        let before = |folder: &str, next: Option<Item>| {
            Aim::At(Spot::Before {
                folder: folder.to_owned(),
                next,
            })
        };
        // Below the pinned hosts.
        let first = || {
            let mut all = 0..rows.len();
            let at = all.find(|at| gap != Some(*at) && ends_pinned(library, &rows[*at]));
            before("", at.and_then(|at| next(at, "")))
        };
        // Before or after what begins at `start`, whichever is nearer.
        let beside = |start: usize, folder: &str| {
            let end = end_of(rows, start);
            match y < (tops[start + 1] - ROW + tops[end]) / 2.0 {
                true => before(folder, next(start, folder)),
                false => before(folder, next(end, folder)),
            }
        };
        if self.batch.local {
            // Only at the top level, so beside whole folders.
            let starts = |at: &usize| match &rows[*at] {
                Row::Tree(TreeRow::Folder { depth, .. } | TreeRow::Host { depth, .. }) => {
                    *depth == 0 && gap != Some(*at)
                }
                _ => false,
            };
            return match (0..=at).rev().find(starts) {
                Some(start) if ends_pinned(library, &rows[start]) => beside(start, ""),
                _ => first(),
            };
        }
        let fits_pinned = self.batch.folders.is_empty();
        if let Row::Tree(TreeRow::Folder { path, open, .. }) = &rows[at] {
            let part = (y - (tops[at + 1] - ROW)) / ROW;
            let up = parent(path);
            return if part < RIM {
                before(up, Some(Item::Folder(name_of(path).to_owned())))
            } else if part < 1.0 - RIM {
                Aim::Into(path.clone())
            } else if *open {
                before(path, next(at + 1, path))
            } else {
                before(up, next(at + 1, up))
            };
        }
        // What runs on a host is a part of it, and a shell one of its group.
        let begins = |row: &Row| {
            let host = matches!(row, Row::Tree(TreeRow::Host { .. }));
            host || matches!(row, Row::Shells { .. })
        };
        let start = (0..=at).rev().find(|at| begins(&rows[*at])).unwrap_or(at);
        let Row::Tree(TreeRow::Host { id, .. }) = &rows[start] else {
            return beside(start, "");
        };
        if is_pinned(library, *id) {
            if !fits_pinned {
                return first();
            }
            let end = end_of(rows, start);
            let after = y >= (tops[start + 1] - ROW + tops[end]) / 2.0;
            let below = if gap == Some(end) { end + 1 } else { end };
            let next = match after {
                false => Some(*id),
                true => match rows.get(below) {
                    Some(Row::Tree(TreeRow::Host { id, .. })) => {
                        is_pinned(library, *id).then_some(*id)
                    }
                    _ => None,
                },
            };
            return Aim::At(Spot::Pinned { next });
        }
        let folder = library.host(*id).map_or("", |h| h.folder.as_str());
        beside(start, folder)
    }
}

/// The line that a spot is above, and how deep it is there. `None` if the list no longer has it.
fn place(library: &Library, rows: &[Row], spot: &Spot) -> Option<(usize, usize)> {
    let host = |wanted: HostId| {
        let is = |row: &Row| matches!(row, Row::Tree(TreeRow::Host { id, .. }) if *id == wanted);
        rows.iter().position(is)
    };
    let folder_at = |wanted: &str| {
        let is = |r: &Row| matches!(r, Row::Tree(TreeRow::Folder { path, .. }) if path == wanted);
        rows.iter().position(is)
    };
    match spot {
        Spot::Into(_) => None,
        Spot::Pinned { next: Some(id) } => Some((host(*id)?, 0)),
        Spot::Pinned { next: None } => {
            let end = rows.iter().position(|row| ends_pinned(library, row));
            Some((end.unwrap_or(rows.len()), 0))
        }
        Spot::Before { folder, next } => {
            let depth = match folder.as_str() {
                "" => 0,
                path => path.matches('/').count() + 1,
            };
            let at = match next {
                Some(Item::Host(id)) => host(*id)?,
                Some(Item::Local) => {
                    let is = |row: &Row| matches!(row, Row::Shells { .. });
                    rows.iter().position(is)?
                }
                Some(Item::Folder(name)) if folder.is_empty() => folder_at(name)?,
                Some(Item::Folder(name)) => folder_at(&format!("{folder}/{name}"))?,
                None if folder.is_empty() => rows.len(),
                None => end_of(rows, folder_at(folder)?),
            };
            Some((at, depth))
        }
    }
}

/// The lines go to their places as the mark between Hosts and Files does.
fn step_aside(tx: &mut Tx) {
    tx.animated();
    tx.motion_curve(Curve::tween(STEP_ASIDE, Easing::EASE_OUT));
}

impl Window {
    /// The lines of the list as they are shown.
    pub fn shown_rows(&self) -> Vec<Row> {
        self.moving_rows().0
    }

    fn moving_rows(&self) -> (Vec<Row>, Option<usize>) {
        let rows = rows(self);
        match &self.sidebar.moving {
            // What was searched for has no order of its own.
            Some(moving) if self.sidebar.filter.text.trim().is_empty() => {
                moving.lines(&self.library, rows)
            }
            _ => (rows, None),
        }
    }

    fn start_move(&mut self, one: Selected, batch: Batch) {
        self.close_card();
        if !self.sidebar.picks.has(&one) {
            self.pick_line(one.clone());
        }
        self.sidebar.moving = Some(Moving {
            batch,
            one,
            gap: None,
            into: None,
            rests: 0,
            opened: Vec::new(),
        });
    }

    fn move_over(&mut self, y: f32, tx: &mut Tx) {
        let (rows, gap) = self.moving_rows();
        let searching = !self.sidebar.filter.text.trim().is_empty();
        let Some(moving) = &self.sidebar.moving else {
            return;
        };
        let aim = match searching {
            true if moving.batch.local => Aim::Gap,
            true => Aim::Into(self.folder_at(&rows, y)),
            false => moving.aim(&self.library, &rows, gap, y),
        };
        let (gap, into) = match aim {
            Aim::Gap => (moving.gap.clone(), None),
            Aim::Into(path) => (moving.gap.clone(), Some(path)),
            Aim::At(spot) => (Some(spot), None),
        };
        if gap == moving.gap && into == moving.into {
            // Nothing to draw anew.
            tx.live_only();
            return;
        }
        let rests_on = into.clone().filter(|_| into != moving.into);
        let rests_on = rests_on.filter(|path| self.library.is_closed(path));
        if let Some(moving) = &mut self.sidebar.moving {
            moving.gap = gap;
            moving.into = into;
            moving.rests += 1;
        }
        step_aside(tx);
        if let Some(path) = rests_on
            && !searching
        {
            self.open_soon(path);
        }
    }

    /// The folder of the line at `y`, while the list shows what was searched for.
    fn folder_at(&self, rows: &[Row], y: f32) -> String {
        let mut bottom = 0.0;
        let at = (0..rows.len()).find(|at| {
            bottom += height(rows, *at);
            y < bottom
        });
        match at.map(|at| &rows[at]) {
            Some(Row::Tree(TreeRow::Folder { path, .. })) => path.clone(),
            Some(Row::Tree(TreeRow::Host { id, .. })) => {
                let host = self.library.host(*id).filter(|h| !h.pinned);
                host.map_or_else(String::new, |h| h.folder.clone())
            }
            _ => String::new(),
        }
    }

    /// Opens a folder if it is still the one that something is held over after a moment.
    fn open_soon(&mut self, path: String) {
        let Some(rests) = self.sidebar.moving.as_ref().map(|m| m.rests) else {
            return;
        };
        let wait = async { tokio::time::sleep(REST).await };
        self.link.run(wait, move |s, (), tx| {
            let Some(moving) = &mut s.sidebar.moving else {
                return;
            };
            if moving.rests == rests && s.library.is_closed(&path) {
                s.library.toggle_folder(&path);
                moving.opened.push(path);
                step_aside(tx);
            }
        });
    }

    /// Beside the lines, but still over the sidebar, the gap stays. Further away everything is
    /// where it was.
    fn move_away(&mut self, tx: &mut Tx) {
        let at = tx.active_app_drag().and_then(|drag| drag.pointer());
        let is_near = at.is_some_and(|[x, _]| x < shown_width(self));
        if let Some(moving) = &mut self.sidebar.moving {
            moving.into = None;
            moving.rests += 1;
            if !is_near {
                moving.gap = None;
            }
            step_aside(tx);
        }
    }

    /// Ends it, and closes the folders again that opened on the way, but not one that has what was
    /// dropped.
    fn end_move(&mut self, spot: Option<&Spot>, tx: &mut Tx) -> Option<Moving> {
        let moving = self.sidebar.moving.take()?;
        let folder = match spot {
            Some(Spot::Into(folder) | Spot::Before { folder, .. }) => folder.as_str(),
            _ => "",
        };
        for path in &moving.opened {
            if !within(folder, path) && !self.library.is_closed(path) {
                self.library.toggle_folder(path);
            }
        }
        step_aside(tx);
        Some(moving)
    }

    fn drop_move(&mut self, tx: &mut Tx) {
        let Some(moving) = &self.sidebar.moving else {
            return;
        };
        let spot = match &moving.into {
            Some(folder) => Some(Spot::Into(folder.clone())),
            None => moving.gap.clone(),
        };
        let moving = self.end_move(spot.as_ref(), tx);
        if let Some((moving, spot)) = moving.zip(spot) {
            self.place_batch(&moving.batch, &spot, tx);
        }
    }

    fn place_batch(&mut self, batch: &Batch, spot: &Spot, tx: &mut Tx) {
        tx.focus(LIST, false);
        let mut after = self.library.clone();
        let moved = match (batch.local, spot) {
            (false, spot) => after.place(&batch.hosts, &batch.folders, spot),
            (true, Spot::Before { next, .. }) => {
                after.place_local(next.as_ref());
                0
            }
            (true, _) => 0,
        };
        if after == self.library {
            return;
        }
        let saved = self.change_hosts(|l| *l = after);
        // Folders may have other names now.
        if !batch.folders.is_empty() {
            self.sidebar.picks.clear();
        }
        // The list shows the rest itself.
        if let Spot::Into(folder) | Spot::Before { folder, .. } = spot
            && moved > 0
            && saved
        {
            self.say_moved(batch, moved, folder);
        }
    }

    pub fn say_moved(&mut self, batch: &Batch, moved: usize, to: &str) {
        let what = match (moved, batch.len()) {
            (_, all) if all == moved => batch.describe(),
            (1, _) => t("1 item").into(),
            (n, _) => tf!("{n} items", n),
        };
        let place = match to {
            "" => t("the top level"),
            path => name_of(path),
        };
        self.say(tf!(
            "Moved {what} to {place}. {UNDO} in the list takes it back",
            what,
            place,
            UNDO
        ));
    }

    /// Whether something is held over this folder.
    pub fn is_held_over(&self, folder: &str) -> bool {
        let moving = self.sidebar.moving.as_ref();
        moving.is_some_and(|m| m.into.as_deref() == Some(folder))
    }

    /// Whether this line is the gap for what is dragged.
    pub fn is_gap(&self, row: &Row) -> bool {
        let Some(moving) = &self.sidebar.moving else {
            return false;
        };
        match row {
            Row::Tree(TreeRow::Host { id, .. }) => moving.batch.hosts.contains(id),
            Row::Tree(TreeRow::Folder { path, .. }) => moving.batch.folders.contains(path),
            Row::Shells { .. } => moving.batch.local,
            _ => false,
        }
    }
}

/// Makes `list`, which has the lines at its top, the place to drop hosts and folders.
pub fn takes_drops(list: El) -> El {
    list.on_payload_hover(
        |s: &mut Window, hover: &PayloadHover, tx| match hover.point() {
            Some(at) if hover.downcast_ref::<Batch>().is_some() => s.move_over(at.y, tx),
            _ => s.move_away(tx),
        },
    )
    .on_payload_drop_as(|s: &mut Window, _: &Batch, _, tx| s.drop_move(tx))
}

/// The rest of the sidebar, so that it need not be let go exactly on the list.
pub fn is_near_lines(sidebar: El) -> El {
    sidebar
        .on_payload_hover(
            |s: &mut Window, hover: &PayloadHover, tx| match hover.left() {
                true => s.move_away(tx),
                false => tx.live_only(),
            },
        )
        .on_payload_drop_as(|s: &mut Window, _: &Batch, _, tx| s.drop_move(tx))
}

/// What is dragged by the line of `one`.
fn batch_of(s: &Window, one: &Selected) -> Batch {
    match one {
        Selected::Shells => Batch {
            local: true,
            ..Batch::default()
        },
        one => s.sidebar.picks.batch_with(one),
    }
}

/// Lets `line` be dragged, with everything else that is selected.
pub fn can_be_dragged(line: El, l: &'static Look, one: Selected) -> El {
    let (taken, shown) = (one.clone(), one.clone());
    line.draggable(move |s: &Window| {
        let batch = batch_of(s, &taken);
        (batch.len() > 0).then(|| DragPayload::new(batch))
    })
    .drag_preview(move |s: &Window| {
        let batch = batch_of(s, &shown);
        let name = match (batch.hosts.as_slice(), batch.folders.as_slice()) {
            ([id], []) => s.library.host(*id).map(|h| h.title().to_owned()),
            ([], [path]) => Some(name_of(path).to_owned()),
            _ if batch.local => Some(t("Local").to_owned()),
            _ => None,
        };
        row()
            .h(ROW)
            .px(10.0)
            .items_center()
            .radius(7.0)
            .fill(l.kit.c.layer_02)
            .border(1.0, l.text.alpha(0.12))
            .child(
                text(name.unwrap_or_else(|| batch.describe()))
                    .font(BODY)
                    .color(l.text),
            )
    })
    // Beside the pointer, so that the name of what is below stays readable.
    .drag_ghost_offset(BESIDE[0], BESIDE[1])
    .on_payload_drag_start(move |s: &mut Window, payload, tx| {
        if let Some(batch) = payload.downcast_ref::<Batch>() {
            s.start_move(one.clone(), batch.clone());
            step_aside(tx);
        }
    })
    .on_payload_drag_end(|s: &mut Window, _, tx| _ = s.end_move(None, tx))
}
