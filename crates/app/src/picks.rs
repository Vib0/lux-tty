//! What is selected in the list of hosts: one line, or several with Ctrl and Shift.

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

    /// Whether it can be moved, deleted or marked with others. What runs on a host goes where the
    /// host goes, and this computer's shells stay where they are.
    fn joins(&self) -> bool {
        matches!(self, Selected::Host(_) | Selected::Folder(_))
    }
}

/// Hosts and folders to move or delete together.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Batch {
    pub hosts: Vec<HostId>,
    pub folders: Vec<String>,
}

impl Batch {
    pub fn len(&self) -> usize {
        self.hosts.len() + self.folders.len()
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

    /// Selects as a press on `one` does, in a list that shows `order`.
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
                let range = range.iter().filter(|s| s.joins());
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

    /// Selects every host and folder of `order`.
    pub fn every(&mut self, order: &[Selected]) {
        let all = order.iter().filter(|s| s.joins());
        self.all = all.cloned().collect();
    }

    pub fn batch(&self) -> Batch {
        let mut batch = Batch::default();
        for one in &self.all {
            match one {
                Selected::Host(id) => batch.hosts.push(*id),
                Selected::Folder(path) => batch.folders.push(path.clone()),
                Selected::Guest(_) | Selected::Mux(_) => {}
                Selected::Shell(_) | Selected::Shells | Selected::Part(_) => {}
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

    #[test]
    fn a_batch_is_said_in_words() {
        let mut batch = Batch {
            hosts: vec![HostId(1); 3],
            folders: vec!["Work".into()],
        };
        assert_eq!(batch.describe(), "3 hosts and 1 folder");
        batch.hosts.clear();
        assert_eq!(batch.describe(), "1 folder");
    }
}
