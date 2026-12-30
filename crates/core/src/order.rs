//! The order that hosts and folders were put in by hand. A folder where nothing was moved is
//! sorted by name, and what is new in one that has an order comes last.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::Hash;

use serde::{Serialize, Serializer};
use toml::Value;

use crate::hosts::{by_name, by_title, name_of, parent, within};
use crate::{Host, HostId, Library, TreeRow};

/// One thing in a folder.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Item {
    Host(HostId),
    /// By name, without the folders it is in.
    Folder(String),
    /// The shells of this computer, which are first at the top level until they are moved.
    Local,
}

/// `Local` is a 0, which no host has for an id.
impl Serialize for Item {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        match self {
            Item::Host(id) => id.serialize(to),
            Item::Folder(name) => name.serialize(to),
            Item::Local => HostId(0).serialize(to),
        }
    }
}

/// Where something is put.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Spot {
    /// In a folder, wherever its order has it.
    Into(String),
    /// In a folder, or at the top level if that is empty: before `next`, or last.
    Before { folder: String, next: Option<Item> },
    /// Among the pinned hosts: before `next`, or last.
    Pinned { next: Option<HostId> },
}

pub(crate) enum Entry<'a> {
    Folder(&'a str),
    Host(&'a Host),
}

impl Entry<'_> {
    fn item(&self) -> Item {
        match self {
            Entry::Folder(path) => Item::Folder(name_of(path).to_owned()),
            Entry::Host(host) => Item::Host(host.id),
        }
    }
}

/// An `[[order]]` of `hosts.toml`.
#[derive(Serialize)]
pub(crate) struct Written<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    folder: Option<&'a str>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pinned: bool,
    items: Vec<Item>,
}

fn ranks<T: Eq + Hash>(order: &[T]) -> HashMap<&T, usize> {
    order
        .iter()
        .enumerate()
        .map(|(at, one)| (one, at))
        .collect()
}

/// Puts `moved` where `next` is, or last. Folders that were joined are there twice.
fn insert<T: PartialEq>(list: &mut Vec<T>, moved: Vec<T>, next: Option<&T>) {
    let at = next.and_then(|next| list.iter().position(|one| one == next));
    let above = &list[..at.unwrap_or(list.len())];
    let at = above.iter().filter(|one| !moved.contains(one)).count();
    list.retain(|one| !moved.contains(one));
    let mut once = Vec::with_capacity(moved.len());
    for one in moved {
        if !once.contains(&one) {
            once.push(one);
        }
    }
    list.splice(at..at, once);
}

impl Library {
    /// What is in the folder `at`, in the order it is listed.
    pub(crate) fn arrange<'a>(
        &self,
        at: &str,
        mut folders: Vec<&'a str>,
        mut hosts: Vec<&'a Host>,
    ) -> Vec<Entry<'a>> {
        folders.sort_by(|a, b| by_name(a, b));
        hosts.sort_by(|a, b| by_title(a, b));
        let folders = folders.into_iter().map(Entry::Folder);
        let mut all: Vec<_> = folders.chain(hosts.into_iter().map(Entry::Host)).collect();
        if let Some(order) = self.order.get(at) {
            let ranks = ranks(order);
            all.sort_by_cached_key(|one| ranks.get(&one.item()).copied().unwrap_or(usize::MAX));
        }
        all
    }

    pub(crate) fn sort_pinned(&self, hosts: &mut [&Host]) {
        let ranks = ranks(&self.pinned);
        let rank = |h: &Host| ranks.get(&h.id).copied().unwrap_or(usize::MAX);
        hosts.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| by_title(a, b)));
    }

    /// Everything in a folder, with the hosts that are pinned, as they come back when they no
    /// longer are.
    fn items(&self, folder: &str) -> Vec<Item> {
        let folders = self.folders().filter(|path| parent(path) == folder);
        let hosts = self.hosts.iter().filter(|h| h.folder == folder);
        let all = self.arrange(folder, folders.collect(), hosts.collect());
        let mut all: Vec<Item> = all.iter().map(Entry::item).collect();
        if folder.is_empty() {
            let order = self.order.get("").map_or(&[][..], Vec::as_slice);
            let at = order.iter().position(|item| *item == Item::Local);
            let above = &order[..at.unwrap_or(0)];
            let at = all.iter().take_while(|item| above.contains(item)).count();
            all.insert(at, Item::Local);
        }
        all
    }

    fn is_pinned(&self, item: &Item) -> bool {
        matches!(item, Item::Host(id) if self.host(*id).is_some_and(|h| h.pinned))
    }

    /// What is listed right below the shells of this computer, or `None` if they are last.
    pub fn below_local(&self) -> Option<Item> {
        let items = self.items("").into_iter();
        let mut below = items.skip_while(|item| *item != Item::Local).skip(1);
        below.find(|item| !self.is_pinned(item))
    }

    /// Puts the shells of this computer before `next`, or last.
    pub fn place_local(&mut self, next: Option<&Item>) {
        let mut all = self.items("");
        insert(&mut all, vec![Item::Local], next);
        self.set_order("", all);
    }

    fn pinned_ids(&self) -> Vec<HostId> {
        let mut pinned: Vec<&Host> = self.hosts.iter().filter(|h| h.pinned).collect();
        self.sort_pinned(&mut pinned);
        pinned.iter().map(|h| h.id).collect()
    }

    /// Keeps an order, unless it is the one by name.
    fn set_order(&mut self, folder: &str, mut items: Vec<Item>) {
        self.order.remove(folder);
        // Pinned hosts are above it anyway.
        let local = items.iter().position(|item| *item == Item::Local);
        if let Some(at) = local
            && items[..at].iter().all(|item| self.is_pinned(item))
        {
            items.remove(at);
            items.insert(0, Item::Local);
        }
        if self.items(folder) != items {
            if items.first() == Some(&Item::Local) {
                items.remove(0);
            }
            self.order.insert(folder.to_owned(), items);
        }
    }

    pub fn has_order(&self, folder: &str) -> bool {
        self.order.contains_key(folder) || (folder.is_empty() && !self.pinned.is_empty())
    }

    /// Sorts what is in a folder by name again. The pinned hosts are at the top level.
    pub fn sort_by_name(&mut self, folder: &str) {
        self.order.remove(folder);
        if folder.is_empty() {
            self.pinned.clear();
        }
    }

    /// Puts hosts and folders at a place, in the order they are listed. Returns how many of them
    /// were in another folder before, or were not pinned and now are.
    pub fn place(&mut self, hosts: &[HostId], folders: &[String], spot: &Spot) -> usize {
        match spot {
            Spot::Into(folder) => {
                if folders.iter().any(|f| within(folder, f)) {
                    return 0;
                }
                self.pin(hosts, false);
                self.move_all(hosts, folders, folder)
            }
            Spot::Before { folder, next } => {
                if folders.iter().any(|f| within(folder, f)) {
                    return 0;
                }
                let items = self.listed(hosts, folders);
                self.pin(hosts, false);
                let moved = self.move_all(hosts, folders, folder);
                let mut all = self.items(folder);
                insert(&mut all, items, next.as_ref());
                self.set_order(folder, all);
                moved
            }
            Spot::Pinned { next } => {
                let new = |h: &&Host| hosts.contains(&h.id) && !h.pinned;
                let moved = self.hosts.iter().filter(new).count();
                let items = self.listed(hosts, &[]).into_iter();
                let ids = items.filter_map(|item| match item {
                    Item::Host(id) => Some(id),
                    _ => None,
                });
                let ids: Vec<HostId> = ids.collect();
                self.pin(hosts, true);
                let mut all = self.pinned_ids();
                insert(&mut all, ids, next.as_ref());
                self.pinned.clear();
                if self.pinned_ids() != all {
                    self.pinned = all;
                }
                moved
            }
        }
    }

    /// These from top to bottom, without what is in one of the folders.
    fn listed(&self, hosts: &[HostId], folders: &[String]) -> Vec<Item> {
        let mut open = self.clone();
        open.closed.clear();
        let inside = |path: &str| folders.iter().any(|f| within(path, f));
        let rows = open.tree("").into_iter();
        let items = rows.filter_map(|row| match row {
            TreeRow::Folder { path, name, .. } => {
                let on_its_own = folders.contains(&path) && !inside(parent(&path));
                on_its_own.then_some(Item::Folder(name))
            }
            TreeRow::Host { id, .. } => {
                let loose = hosts.contains(&id) && !inside(&self.host(id)?.folder);
                loose.then_some(Item::Host(id))
            }
        });
        items.collect()
    }

    pub(crate) fn placed_ids(&self) -> impl Iterator<Item = HostId> {
        let items = self.order.values().flatten();
        let ids = items.filter_map(|item| match item {
            Item::Host(id) => Some(*id),
            _ => None,
        });
        ids.chain(self.pinned.iter().copied())
    }

    /// Forgets what is no longer where the order has it. A host that can't be read stays, as it
    /// comes back once it is mended.
    pub(crate) fn tidy_order(&mut self) {
        if self.order.is_empty() && self.pinned.is_empty() {
            return;
        }
        let broken = |id: &HostId| {
            let ids = self.broken.iter().filter_map(|h| h.get("id")?.as_integer());
            ids.into_iter()
                .any(|other| u64::try_from(other) == Ok(id.0))
        };
        let hosts: HashMap<HostId, &Host> = self.hosts.iter().map(|h| (h.id, h)).collect();
        let folders = &self.folders;
        self.order.retain(|folder, items| {
            let mut seen = HashSet::new();
            items.retain(|item| {
                let there = match item {
                    Item::Host(id) => match hosts.get(id) {
                        Some(host) => host.folder == *folder,
                        None => broken(id),
                    },
                    Item::Local => folder.is_empty(),
                    Item::Folder(name) if folder.is_empty() => folders.contains(name),
                    Item::Folder(name) => folders.contains(&format!("{folder}/{name}")),
                };
                there && seen.insert(item.clone())
            });
            !items.is_empty() && (folder.is_empty() || folders.contains(folder))
        });
        let mut seen = HashSet::new();
        self.pinned.retain(|id| {
            let there = hosts.get(id).map_or_else(|| broken(id), |h| h.pinned);
            there && seen.insert(*id)
        });
    }

    /// Gives the orders of folders another path. Where there is one already, it goes first.
    fn rekey(&mut self, new: impl Fn(&str) -> String) {
        let (stay, go): (BTreeMap<_, _>, BTreeMap<_, _>) = std::mem::take(&mut self.order)
            .into_iter()
            .partition(|(path, _)| new(path) == *path);
        self.order = stay;
        for (path, items) in go {
            self.order.entry(new(&path)).or_default().extend(items);
        }
    }

    /// After the folder `from` became `to`.
    pub(crate) fn move_order(&mut self, from: &str, to: &str) {
        self.rekey(|path| match within(path, from) {
            true => format!("{to}{}", &path[from.len()..]),
            false => path.to_owned(),
        });
        if parent(from) == parent(to)
            && let Some(items) = self.order.get_mut(parent(to))
        {
            let (old, new) = (name_of(from), name_of(to));
            for item in items {
                if *item == Item::Folder(old.to_owned()) {
                    *item = Item::Folder(new.to_owned());
                }
            }
        }
        self.tidy_order();
    }

    /// Before the folder `path` goes away, and what is in it moves up to where it was.
    pub(crate) fn dissolve_order(&mut self, path: &str) {
        let (up, inside) = (parent(path).to_owned(), self.items(path));
        self.order.remove(path);
        if let Some(items) = self.order.get_mut(&up) {
            let gone = Item::Folder(name_of(path).to_owned());
            if let Some(at) = items.iter().position(|item| *item == gone) {
                items.splice(at..=at, inside);
            }
        }
        self.rekey(|other| match within(other, path) {
            true => format!("{up}{}", &other[path.len()..])
                .trim_start_matches('/')
                .to_owned(),
            false => other.to_owned(),
        });
    }

    /// What makes no sense is left out.
    pub(crate) fn read_order(&mut self, orders: &Value) {
        let id = |value: &Value| {
            let id = value.as_integer()?;
            u64::try_from(id).ok().map(HostId)
        };
        for order in orders.as_array().into_iter().flatten() {
            let items = order.get("items").and_then(Value::as_array);
            let items = items.into_iter().flatten();
            if order.get("pinned").and_then(Value::as_bool) == Some(true) {
                self.pinned.extend(items.filter_map(id));
                continue;
            }
            let folder = order.get("folder").and_then(Value::as_str).unwrap_or("");
            let items = items.filter_map(|item| match item {
                Value::String(name) => Some(Item::Folder(name.clone())),
                Value::Integer(0) => Some(Item::Local),
                other => id(other).map(Item::Host),
            });
            let all = self.order.entry(folder.to_owned()).or_default();
            all.extend(items);
        }
    }

    pub(crate) fn written_order(&self) -> Vec<Written<'_>> {
        let pinned = (!self.pinned.is_empty()).then(|| Written {
            folder: None,
            pinned: true,
            items: self.pinned.iter().copied().map(Item::Host).collect(),
        });
        let folders = self.order.iter().map(|(folder, items)| Written {
            folder: Some(folder),
            pinned: false,
            items: items.clone(),
        });
        pinned.into_iter().chain(folders).collect()
    }

    /// Takes over the orders of another list, whose hosts are `ids` here, for the folders that
    /// were not here `before`.
    pub(crate) fn merge_order(
        &mut self,
        other: &Library,
        before: &Library,
        ids: &HashMap<HostId, HostId>,
    ) {
        for (folder, items) in &other.order {
            let was_here = match folder.as_str() {
                "" => !before.is_empty(),
                path => before.folders.contains(path),
            };
            if was_here {
                continue;
            }
            let items = items.iter().filter_map(|item| match item {
                Item::Host(id) => ids.get(id).copied().map(Item::Host),
                _ => Some(item.clone()),
            });
            self.order.insert(folder.clone(), items.collect());
        }
        if !before.hosts.iter().any(|h| h.pinned) {
            let ids = other.pinned.iter().filter_map(|id| ids.get(id));
            self.pinned = ids.copied().collect();
        }
        self.tidy_order();
    }
}
