//! How a tab's panes share its space: a tree of splits.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PaneId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Up,
    Down,
}

/// Where something comes into a tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    /// It gets half of this pane's space.
    Beside(PaneId, Side),
    /// Along a whole side of the tab.
    Edge(Side),
}

/// Left, top, width and height.
pub type Area = [f32; 4];

#[derive(Clone, Debug, PartialEq)]
pub enum Layout {
    Pane(PaneId),
    Split(Box<Split>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Split {
    /// Side by side, or one above the other.
    pub across: bool,
    /// The first part's share.
    pub ratio: f32,
    pub parts: [Layout; 2],
}

/// Shares the space evenly.
fn line(mut parts: Vec<Layout>, across: bool) -> Option<Layout> {
    let mut line = parts.pop()?;
    let mut behind = 1.0;
    while let Some(part) = parts.pop() {
        behind += 1.0;
        line = Layout::Split(Box::new(Split {
            across,
            ratio: 1.0 / behind,
            parts: [part, line],
        }));
    }
    Some(line)
}

impl Layout {
    /// All of them at about the same size, in reading order. There must be at least one.
    pub fn grid(panes: &[PaneId]) -> Layout {
        let count = panes.len();
        let across = (1..).find(|n| n * n >= count).unwrap_or(1).max(1);
        // Eight are four and four, not three, three and two.
        let even = count > 6 && !count.is_multiple_of(across) && count.is_multiple_of(across + 1);
        let across = if even { across + 1 } else { across };
        let rows = panes.chunks(across).filter_map(|row| {
            let row = row.iter().copied().map(Layout::Pane).collect();
            line(row, true)
        });
        line(rows.collect(), false).expect("a tab has a pane")
    }

    pub fn panes(&self) -> Vec<PaneId> {
        match self {
            Layout::Pane(id) => vec![*id],
            Layout::Split(split) => split.parts.iter().flat_map(Layout::panes).collect(),
        }
    }

    /// Puts `new` to the right of `at`, or below it.
    pub fn split(&mut self, at: PaneId, new: PaneId, across: bool) {
        let side = if across { Side::Right } else { Side::Down };
        self.put(Layout::Pane(new), Spot::Beside(at, side));
    }

    /// False when the pane it should go beside is not there.
    pub fn put(&mut self, new: Layout, spot: Spot) -> bool {
        let (Spot::Beside(_, side) | Spot::Edge(side)) = spot;
        let across = matches!(side, Side::Left | Side::Right);
        let first = matches!(side, Side::Left | Side::Up);
        let (place, share) = match spot {
            Spot::Beside(at, _) => (self.find(at), 0.5),
            // As large as the columns or rows that are there.
            Spot::Edge(_) => {
                let (old, added) = (self.lines(across) as f32, new.lines(across) as f32);
                (Some(self), added / (old + added))
            }
        };
        let Some(place) = place else { return false };
        let old = std::mem::replace(place, Layout::Pane(PaneId(0)));
        let (ratio, parts) = match first {
            true => (share, [new, old]),
            false => (1.0 - share, [old, new]),
        };
        *place = Layout::Split(Box::new(Split {
            across,
            ratio,
            parts,
        }));
        true
    }

    fn find(&mut self, id: PaneId) -> Option<&mut Layout> {
        match self {
            Layout::Pane(here) if *here != id => None,
            Layout::Pane(_) => Some(self),
            Layout::Split(split) => split.parts.iter_mut().find_map(|p| p.find(id)),
        }
    }

    /// The same shape with other panes. One that `other` has nothing for leaves its space to its neighbour.
    pub fn with_others(&self, other: &mut impl FnMut(PaneId) -> Option<PaneId>) -> Option<Layout> {
        let split = match self {
            Layout::Pane(id) => return other(*id).map(Layout::Pane),
            Layout::Split(split) => split,
        };
        match split.parts.each_ref().map(|part| part.with_others(other)) {
            [Some(first), Some(second)] => Some(Layout::Split(Box::new(Split {
                across: split.across,
                ratio: split.ratio,
                parts: [first, second],
            }))),
            [first, second] => first.or(second),
        }
    }

    /// How many columns it has, or rows.
    fn lines(&self, across: bool) -> usize {
        match self {
            Layout::Split(split) if split.across == across => {
                split.parts.iter().map(|p| p.lines(across)).sum()
            }
            _ => 1,
        }
    }

    /// What is left without `gone`; its neighbour takes its space. `None` when it was the last.
    pub fn without(self, gone: PaneId) -> Option<Layout> {
        match self {
            Layout::Pane(id) => (id != gone).then_some(self),
            Layout::Split(split) => {
                let Split {
                    across,
                    ratio,
                    parts: [first, second],
                } = *split;
                match (first.without(gone), second.without(gone)) {
                    (Some(a), Some(b)) => Some(Layout::Split(Box::new(Split {
                        across,
                        ratio,
                        parts: [a, b],
                    }))),
                    (rest, None) | (None, rest) => rest,
                }
            }
        }
    }

    /// The split reached by following `path`, `false` for a first part and `true` for a second.
    pub fn split_at(&mut self, path: &[bool]) -> Option<&mut Split> {
        let Layout::Split(split) = self else {
            return None;
        };
        match path {
            [] => Some(split),
            [second, rest @ ..] => split.parts[usize::from(*second)].split_at(rest),
        }
    }

    /// Where each pane is, with `gap` between them.
    pub fn places(&self, [x, y, w, h]: Area, gap: f32) -> Vec<(PaneId, Area)> {
        let split = match self {
            Layout::Pane(id) => return vec![(*id, [x, y, w, h])],
            Layout::Split(split) => split,
        };
        let whole = if split.across { w } else { h };
        let first = (whole - gap) * split.ratio;
        let (next, second) = (first + gap, whole - gap - first);
        let areas = match split.across {
            true => [[x, y, first, h], [x + next, y, second, h]],
            false => [[x, y, w, first], [x, y + next, w, second]],
        };
        let parts = split.parts.iter().zip(areas);
        parts
            .flat_map(|(part, area)| part.places(area, gap))
            .collect()
    }

    /// The nearest pane on that side of `from`.
    pub fn neighbour(&self, from: PaneId, side: Side) -> Option<PaneId> {
        let places = self.places([0.0, 0.0, 1.0, 1.0], 0.0);
        let [x, y, w, h] = places.iter().find(|(id, _)| *id == from)?.1;
        let (middle_x, middle_y) = (x + w / 2.0, y + h / 2.0);
        let distance = |[ox, oy, ow, oh]: [f32; 4]| {
            const NEAR: f32 = 0.001;
            let (gap, aside) = match side {
                Side::Left => (x - (ox + ow), middle_y - (oy + oh / 2.0)),
                Side::Right => (ox - (x + w), middle_y - (oy + oh / 2.0)),
                Side::Up => (y - (oy + oh), middle_x - (ox + ow / 2.0)),
                Side::Down => (oy - (y + h), middle_x - (ox + ow / 2.0)),
            };
            (gap > -NEAR).then_some(gap.max(0.0) * 10.0 + aside.abs())
        };
        let others = places.iter().filter(|(id, _)| *id != from);
        let near = others.filter_map(|(id, place)| Some((*id, distance(*place)?)));
        near.min_by(|a, b| a.1.total_cmp(&b.1)).map(|(id, _)| id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One on the left; two above three on the right.
    fn three() -> Layout {
        let mut layout = Layout::Pane(PaneId(1));
        layout.split(PaneId(1), PaneId(2), true);
        layout.split(PaneId(2), PaneId(3), false);
        layout
    }

    #[test]
    fn a_closed_pane_leaves_its_space_to_its_neighbour() {
        assert_eq!(three().panes(), [PaneId(1), PaneId(2), PaneId(3)]);
        let rest = three().without(PaneId(2)).unwrap();
        assert_eq!(rest.panes(), [PaneId(1), PaneId(3)]);
        let rest = rest.without(PaneId(1)).unwrap();
        assert_eq!(rest, Layout::Pane(PaneId(3)));
        assert_eq!(rest.without(PaneId(3)), None);
    }

    #[test]
    fn a_copy_has_the_same_shape() {
        let mut from = three();
        from.split_at(&[]).unwrap().ratio = 0.25;
        let copy = from.with_others(&mut |id| Some(PaneId(id.0 + 10))).unwrap();
        assert_eq!(copy.panes(), [PaneId(11), PaneId(12), PaneId(13)]);
        let shape = |l: &Layout| l.places([0.0, 0.0, 1.0, 1.0], 0.0).into_iter().map(|p| p.1);
        assert!(shape(&copy).eq(shape(&from)));
        let less = from.with_others(&mut |id| (id != PaneId(2)).then_some(id));
        assert_eq!(less, from.without(PaneId(2)));
        assert_eq!(three().with_others(&mut |_| None), None);
    }

    #[test]
    fn a_path_leads_to_a_split() {
        let mut layout = three();
        layout.split_at(&[true]).unwrap().ratio = 0.25;
        assert!(!layout.split_at(&[true]).unwrap().across);
        assert_eq!(layout.split_at(&[]).unwrap().ratio, 0.5);
        assert!(layout.split_at(&[false]).is_none());
    }

    #[test]
    fn a_grid_shares_the_space_evenly() {
        let ids: Vec<PaneId> = (1..=9).map(PaneId).collect();
        let places = Layout::grid(&ids).places([0.0, 0.0, 1.0, 1.0], 0.0);
        assert_eq!(places.iter().map(|(id, _)| *id).collect::<Vec<_>>(), ids);
        for (_, [_, _, w, h]) in places {
            assert!((w - 1.0 / 3.0).abs() < 0.001 && (h - 1.0 / 3.0).abs() < 0.001);
        }
        let two = Layout::grid(&ids[..2]);
        assert_eq!(two.neighbour(ids[0], Side::Right), Some(ids[1]));
        assert_eq!(Layout::grid(&ids[..1]), Layout::Pane(ids[0]));
        let eight = Layout::grid(&ids[..8]).places([0.0, 0.0, 1.0, 1.0], 0.0);
        for (_, [_, _, w, h]) in eight {
            assert!((w - 0.25).abs() < 0.001 && (h - 0.5).abs() < 0.001);
        }
        // The last row has fewer, which are wider.
        assert_eq!(Layout::grid(&ids[..5]).panes(), ids[..5]);
    }

    #[test]
    fn a_pane_goes_to_any_side() {
        let two = || Layout::grid(&[PaneId(1), PaneId(2)]);
        let put = |spot| {
            let mut layout = two();
            assert!(layout.put(Layout::Pane(PaneId(3)), spot));
            layout.places([0.0, 0.0, 306.0, 100.0], 0.0)
        };
        let all = |x, w| [x, 0.0, w, 100.0];
        let beside = put(Spot::Beside(PaneId(2), Side::Left));
        assert_eq!(beside[1], (PaneId(3), all(153.0, 76.5)));
        let above = put(Spot::Beside(PaneId(1), Side::Up));
        assert_eq!(above[0], (PaneId(3), [0.0, 0.0, 153.0, 50.0]));
        // Three columns, equally wide.
        for (_, [_, _, w, h]) in put(Spot::Edge(Side::Right)) {
            assert!((w - 102.0).abs() < 0.01 && h == 100.0);
        }
        let below = put(Spot::Edge(Side::Down));
        assert_eq!(below[2], (PaneId(3), [0.0, 50.0, 306.0, 50.0]));

        let mut layout = two();
        assert!(!layout.put(Layout::Pane(PaneId(3)), Spot::Beside(PaneId(9), Side::Left)));
        assert_eq!(layout, two());
    }

    #[test]
    fn neighbours_are_the_panes_beside() {
        let layout = three();
        assert_eq!(layout.neighbour(PaneId(3), Side::Up), Some(PaneId(2)));
        assert_eq!(layout.neighbour(PaneId(3), Side::Left), Some(PaneId(1)));
        assert_eq!(layout.neighbour(PaneId(2), Side::Right), None);
        assert!(layout.neighbour(PaneId(1), Side::Right).is_some());
    }
}
