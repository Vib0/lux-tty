//! What is selected in a list of the sidebar: one line, or several with Ctrl and Shift.

use std::collections::BTreeSet;
use tty_lang::{t, tf};

use rune::Mods;
use tty_core::HostId;

use crate::below::Part;
use crate::guests::{GuestId, MuxId};
use crate::keys::main;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Selected {
    Host(HostId),
    Guest(GuestId),
    Mux(MuxId),
    Folder(String),
    /// A shell of this computer, by name.
    Shell(String),
    /// The line above those shells.
    Shells,
    /// The line above a part of what runs on a host, below its files.
    Part(Part),
}

impl Selected {
    /// Whether it is something to connect to, and not a folder or a heading.
    pub fn opens(&self) -> bool {
        matches!(
            self,
            Selected::Host(_) | Selected::Guest(_) | Selected::Mux(_) | Selected::Shell(_)
        )
    }

    /// Whether it can be selected with others, which only headings can't.
    pub fn joins(&self) -> bool {
        self.moves() || self.opens()
    }

    /// Whether it can be moved, deleted or marked. What runs on a host goes where the host goes,
    /// and this computer's shells stay where they are.
    fn moves(&self) -> bool {
        matches!(self, Selected::Host(_) | Selected::Folder(_))
    }
}

/// Hosts and folders to move or delete together.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Batch {
    pub hosts: Vec<HostId>,
    pub folders: Vec<String>,
    /// This computer's shells, which are only dragged, and alone.
    pub local: bool,
}

impl Batch {
    pub fn len(&self) -> usize {
        self.hosts.len() + self.folders.len() + usize::from(self.local)
    }

    /// `3 hosts and 1 folder`
    pub fn describe(&self) -> String {
        let hosts = match self.hosts.len() {
            0 => None,
            1 => Some(t("1 host").to_owned()),
            n => Some(tf!("{n} hosts", n)),
        };
        let folders = match self.folders.len() {
            0 => None,
            1 => Some(t("1 folder").to_owned()),
            n => Some(tf!("{n} folders", n)),
        };
        let parts = [hosts, folders];
        let parts: Vec<String> = parts.into_iter().flatten().collect();
        parts.join(t(" and "))
    }
}

#[derive(Default)]
pub struct Picks {
    /// Where the keyboard is.
    cursor: Option<Selected>,
    /// Where a range with Shift begins.
    anchor: Option<Selected>,
    all: BTreeSet<Selected>,
}

impl Picks {
    pub fn cursor(&self) -> Option<&Selected> {
        self.cursor.as_ref()
    }

    pub fn has(&self, one: &Selected) -> bool {
        self.all.contains(one)
    }

    pub fn all(&self) -> &BTreeSet<Selected> {
        &self.all
    }

    /// Leaves out what is not there any more.
    pub fn keep(&mut self, is_there: impl Fn(&Selected) -> bool) {
        self.all.retain(is_there);
    }

    pub fn count(&self) -> usize {
        self.all.len()
    }

    pub fn only(&mut self, one: Selected) {
        self.all = BTreeSet::from([one.clone()]);
        self.anchor = Some(one.clone());
        self.cursor = Some(one);
    }

    pub fn clear(&mut self) {
        *self = Picks::default();
    }

    /// Selects as a press on `one` does, in a list that shows `order`. A range from one host to
    /// another leaves out what runs on them, so that it can still be moved, and one from a
    /// container to another leaves out the hosts between.
    pub fn press(&mut self, one: Selected, mods: Mods, order: &[Selected]) {
        let place = |s: &Selected| order.iter().position(|o| o == s);
        let alone = !one.joins();
        let range = match (&self.anchor, mods.shift) {
            (Some(anchor), true) => place(anchor).zip(place(&one)),
            _ => None,
        };
        match range {
            Some((from, to)) if !alone => {
                if !main(mods) {
                    self.all.clear();
                }
                let range = &order[from.min(to)..=from.max(to)];
                let ends = [self.anchor.as_ref(), Some(&one)];
                let ends: Vec<bool> = ends.into_iter().flatten().map(Selected::moves).collect();
                let range = range.iter().filter(|s| s.joins());
                let range = range.filter(|s| ends.contains(&s.moves()));
                self.all.extend(range.cloned());
                self.cursor = Some(one);
            }
            _ if main(mods) && !alone => {
                self.all.retain(Selected::joins);
                if !self.all.remove(&one) {
                    self.all.insert(one.clone());
                }
                self.anchor = Some(one.clone());
                self.cursor = Some(one);
            }
            _ => self.only(one),
        }
    }

    /// Selects every host and folder of `order`, or everything else if the keyboard is on such a
    /// line or there are no hosts.
    pub fn every(&mut self, order: &[Selected]) {
        let cursor = self.cursor.as_ref();
        let on_other = cursor.is_some_and(|c| c.opens() && !c.moves());
        let moves = !on_other && order.iter().any(Selected::moves);
        let all = order.iter().filter(|s| s.joins() && s.moves() == moves);
        self.all = all.cloned().collect();
    }

    /// What is selected, to move, delete or mark it. Empty with anything among it that can't be, so
    /// that nothing happens to a host because of a container on it.
    pub fn batch(&self) -> Batch {
        let mut batch = Batch::default();
        if !self.all.iter().all(Selected::moves) {
            return batch;
        }
        for one in &self.all {
            match one {
                Selected::Host(id) => batch.hosts.push(*id),
                Selected::Folder(path) => batch.folders.push(path.clone()),
                _ => {}
            }
        }
        batch
    }

    /// The batch `one` is moved with: all that is selected if it is part of that, or else itself.
    pub fn batch_with(&self, one: &Selected) -> Batch {
        if self.has(one) {
            return self.batch();
        }
        let mut picks = Picks::default();
        picks.only(one.clone());
        picks.batch()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(id: u64) -> Selected {
        Selected::Host(HostId(id))
    }

    fn hosts(picks: &Picks) -> Vec<u64> {
        picks.batch().hosts.iter().map(|h| h.0).collect()
    }

    #[test]
    fn ctrl_and_shift_select_as_in_a_file_manager() {
        let order: Vec<Selected> = (1..=6).map(host).collect();
        let shift = Mods {
            shift: true,
            ..Mods::NONE
        };
        let ctrl = Mods {
            ctrl: true,
            cmd: true,
            ..Mods::NONE
        };
        let mut picks = Picks::default();
        picks.press(host(2), Mods::NONE, &order);
        picks.press(host(4), shift, &order);
        assert_eq!(hosts(&picks), [2, 3, 4]);
        picks.press(host(1), shift, &order);
        assert_eq!(hosts(&picks), [1, 2], "from the same start");
        picks.press(host(5), ctrl, &order);
        picks.press(host(1), ctrl, &order);
        assert_eq!(hosts(&picks), [2, 5]);
        assert_eq!(picks.batch_with(&host(5)).len(), 2);
        assert_eq!(picks.batch_with(&host(6)).hosts, [HostId(6)]);
        picks.press(host(3), Mods::NONE, &order);
        assert_eq!(hosts(&picks), [3]);
    }

    fn guest(host: u64, id: &str) -> Selected {
        let look =
            format!("==look 1\n==docker\n0123456789a{id}|db|postgres|Up 2 days\n==end 0\n==done\n");
        let found = tty_core::read_look(&look).unwrap();
        Selected::Guest(GuestId::new(HostId(host), &found.guests[0]))
    }

    #[test]
    fn a_range_takes_the_kinds_of_its_ends() {
        let (a, b) = (guest(1, "a"), guest(1, "b"));
        let bash = Selected::Shell("bash".into());
        let order = [
            Selected::Shells,
            bash.clone(),
            host(1),
            a.clone(),
            b.clone(),
            host(2),
            guest(2, "c"),
        ];
        let shift = Mods {
            shift: true,
            ..Mods::NONE
        };
        let select = |from: &Selected, to: &Selected| {
            let mut picks = Picks::default();
            picks.press(from.clone(), Mods::NONE, &order);
            picks.press(to.clone(), shift, &order);
            picks
        };
        let picks = select(&host(1), &host(2));
        assert_eq!(hosts(&picks), [1, 2]);
        assert_eq!(picks.count(), 2);
        let picks = select(&a, &order[6]);
        assert_eq!(picks.count(), 3);
        assert!(!picks.has(&host(2)));
        assert_eq!(select(&host(1), &b).count(), 3);
        assert_eq!(select(&bash, &b).count(), 3);
        // A heading is only ever selected alone.
        let picks = select(&a, &Selected::Shells);
        assert_eq!((picks.count(), picks.has(&Selected::Shells)), (1, true));

        let mut picks = Picks::default();
        picks.every(&order);
        assert_eq!(hosts(&picks), [1, 2]);
        picks.only(a.clone());
        picks.every(&order);
        assert_eq!(picks.count(), 4);
        assert!(!picks.has(&host(1)));
        picks.keep(|one| *one != a);
        assert_eq!(picks.count(), 3);
    }

    #[test]
    fn a_container_never_stands_for_its_host() {
        let mut picks = Picks::default();
        for one in [
            guest(1, "a"),
            Selected::Shell("bash".into()),
            Selected::Shells,
        ] {
            picks.only(one.clone());
            assert_eq!(picks.batch().len(), 0);
            assert_eq!(picks.batch_with(&one).len(), 0);
        }
        // Nor does it leave the others to be deleted alone.
        let ctrl = Mods {
            ctrl: true,
            cmd: true,
            ..Mods::NONE
        };
        picks.only(host(1));
        picks.press(Selected::Folder("Work".into()), ctrl, &[]);
        assert_eq!(picks.batch().len(), 2);
        picks.press(guest(1, "a"), ctrl, &[]);
        assert_eq!((picks.count(), picks.batch().len()), (3, 0));
        assert_eq!(picks.batch_with(&host(1)).len(), 0);
        assert_eq!(picks.batch_with(&host(2)).hosts, [HostId(2)]);
    }

    #[test]
    fn a_batch_is_said_in_words() {
        let mut batch = Batch {
            hosts: vec![HostId(1); 3],
            folders: vec!["Work".into()],
            local: false,
        };
        assert_eq!(batch.describe(), "3 hosts and 1 folder");
        batch.hosts.clear();
        assert_eq!(batch.describe(), "1 folder");
    }
}
