//! Files on the server, in a container on it, or on this computer.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use tty_lang::{later, t, tf};

use futures_util::StreamExt;
use futures_util::stream::{self, FuturesUnordered};
use tokio::fs;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::disk::{self, Disk};
use crate::way::{Meta, Open, Rest, Way};
use crate::{Connection, Error};

const CHUNK: usize = 256 * 1024;

/// An absolute path, mostly on a server. It need not be UTF-8.
///
/// It begins with `/`, unless it is one of Windows on this computer: `C:\Users`, or
/// `\\server\share`. There `/` is what holds the drives.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct RemotePath(pub(crate) Vec<u8>);

impl RemotePath {
    /// A path the user typed, or the terminal reported. `None` when it isn't absolute.
    pub fn absolute(text: &str) -> Option<RemotePath> {
        let text = text.trim();
        let rest = text.strip_prefix('/')?.trim_end_matches('/');
        Some(RemotePath(format!("/{rest}").into_bytes()))
    }

    pub fn join(&self, name: &[u8]) -> RemotePath {
        let mut path = self.0.clone();
        let between = if path.starts_with(b"/") { b'/' } else { b'\\' };
        if path.last() != Some(&between) {
            path.push(between);
        }
        path.extend_from_slice(name);
        RemotePath(path)
    }

    /// The same for a path of Windows, in all the ways it is written: `C:\Users`, `C:/Users`,
    /// `/C:/Users` in an address, `/c/Users` in Git Bash.
    pub fn windows(text: &str) -> Option<RemotePath> {
        let text = text.trim().replace('/', "\\");
        if text == "\\" {
            return Some(RemotePath(b"/".to_vec()));
        }
        if let Some(share) = text.strip_prefix(r"\\") {
            let mut parts = share.split('\\');
            // `.` and `?` stand for devices.
            let mut name = || {
                parts
                    .next()
                    .filter(|s| !matches!(*s, "" | "." | ".." | "?"))
            };
            let mut whole = vec![name()?, name()?];
            whole.extend(plain(parts));
            return Some(RemotePath(format!(r"\\{}", whole.join("\\")).into_bytes()));
        }
        let (led, text) = match text.strip_prefix('\\') {
            Some(rest) => (true, rest),
            None => (false, text.as_str()),
        };
        let letter = text.chars().next().filter(char::is_ascii_alphabetic)?;
        let rest = match text[1..].strip_prefix(':') {
            Some(rest) => rest,
            None if led => &text[1..],
            None => return None,
        };
        if !(rest.is_empty() || rest.starts_with('\\')) {
            return None;
        }
        let letter = letter.to_ascii_uppercase();
        let rest = plain(rest.split('\\')).join("\\");
        Some(RemotePath(format!(r"{letter}:\{rest}").into_bytes()))
    }

    /// A path of this computer.
    pub fn here(path: &Path) -> Option<RemotePath> {
        let path = disk::bytes(path.as_os_str());
        match cfg!(windows) {
            true => RemotePath::windows(&String::from_utf8_lossy(&path)),
            false => path.starts_with(b"/").then_some(RemotePath(path)),
        }
    }

    /// Whether it is a whole drive or share of Windows.
    pub fn is_drive(&self) -> bool {
        !self.0.starts_with(b"/") && self.0.len() <= self.drive()
    }

    /// Whether it is on another computer that Windows would sign in to.
    pub fn is_share(&self) -> bool {
        self.0.starts_with(br"\\")
    }

    /// Whether it is `folder` or in it, as this computer takes names.
    pub(crate) fn is_in(&self, folder: &RemotePath) -> bool {
        let one = |path: &RemotePath| match cfg!(any(windows, target_os = "macos")) {
            true => path.join(b"").to_string().to_lowercase().into_bytes(),
            false => path.join(b"").0,
        };
        one(self).starts_with(&one(folder))
    }

    /// How much of a path of Windows is its drive or share.
    fn drive(&self) -> usize {
        if !self.0.starts_with(br"\\") {
            return r"C:\".len();
        }
        let ends = self.0.iter().enumerate().skip(2);
        let mut ends = ends.filter(|(_, b)| **b == b'\\').map(|(at, _)| at);
        ends.nth(1).unwrap_or(self.0.len())
    }

    /// The folder this is in. `None` at the top.
    pub fn parent(&self) -> Option<RemotePath> {
        if !self.0.starts_with(b"/") {
            let drive = self.drive();
            if self.0.len() <= drive {
                return Some(RemotePath(b"/".to_vec()));
            }
            let at = self.0.iter().rposition(|&b| b == b'\\')?;
            return Some(RemotePath(self.0[..at.max(drive)].to_vec()));
        }
        let at = self.0.iter().rposition(|&b| b == b'/')?;
        match &self.0[..at] {
            _ if self.0.len() == 1 => None,
            [] => Some(RemotePath(b"/".to_vec())),
            parent => Some(RemotePath(parent.to_vec())),
        }
    }

    pub fn name(&self) -> String {
        if self.0 == b"/" {
            return "/".into();
        }
        if !self.0.starts_with(b"/") {
            let drive = self.drive();
            let name = match self.0.len() <= drive {
                true => self.0.strip_suffix(b"\\").unwrap_or(&self.0),
                false => self.0.rsplit(|&b| b == b'\\').next().unwrap_or_default(),
            };
            return String::from_utf8_lossy(name).into_owned();
        }
        let name = self.0.rsplit(|&b| b == b'/').next().unwrap_or_default();
        String::from_utf8_lossy(name).into_owned()
    }
}

impl RemotePath {
    /// The path to read, not to use: without line breaks and the like, which could make it pass
    /// for something else.
    pub fn shown(&self) -> String {
        shown(&self.0)
    }

    /// The name a copy gets on this computer.
    pub fn local_name(&self) -> String {
        local_name(&self.name())
    }
}

/// The parts of a path without `.` and `..`. Windows is given paths as they are, and would look for
/// folders of that name.
pub(crate) fn plain<'a>(parts: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut out = Vec::new();
    for part in parts {
        match part {
            "" | "." => {}
            ".." => _ = out.pop(),
            name => out.push(name),
        }
    }
    out
}

impl fmt::Display for RemotePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&String::from_utf8_lossy(&self.0))
    }
}

impl fmt::Debug for RemotePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.to_string())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Folder,
    File,
    /// A device, a socket or a link to nothing.
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub path: RemotePath,
    pub name: String,
    /// Of what a link leads to.
    pub kind: Kind,
    pub link: bool,
    pub size: u64,
    /// Seconds since 1970.
    pub modified: Option<u32>,
    /// Unix permission bits.
    pub mode: Option<u32>,
}

/// How far a transfer is, in bytes. `total` grows while folders are still being read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub done: u64,
    pub total: u64,
    /// The file being copied.
    pub name: String,
}

type Report<'a> = &'a (dyn Fn(Progress) + Send + Sync);

/// The progress of files that are copied at the same time.
struct Tally<'a> {
    progress: Mutex<Progress>,
    report: Report<'a>,
}

impl Tally<'_> {
    fn change(&self, change: impl FnOnce(&mut Progress)) {
        let mut progress = self.progress.lock().unwrap_or_else(PoisonError::into_inner);
        change(&mut progress);
        // Told while it is held, so that no older one is told later.
        (self.report)(progress.clone());
    }

    fn starts(&self, name: &str) {
        self.change(|p| p.name = name.into());
    }

    fn comes(&self, bytes: usize) {
        self.change(|p| p.done += bytes as u64);
    }
}

/// Does all work there is, some of it at the same time. Work can lead to more of it. After an
/// error nothing new begins, and what is under way comes to its end, so no file is left half
/// written.
async fn each<T, F>(first: Vec<T>, at_once: usize, work: impl Fn(T) -> F) -> Result<(), Error>
where
    F: Future<Output = Result<Vec<T>, Error>>,
{
    let mut queue = VecDeque::from(first);
    let mut running = FuturesUnordered::new();
    let mut result = Ok(());
    loop {
        while running.len() < at_once
            && result.is_ok()
            && let Some(next) = queue.pop_front()
        {
            running.push(work(next));
        }
        match running.next().await {
            Some(Ok(more)) => queue.extend(more),
            Some(Err(e)) => result = result.and(Err(e)),
            None => return result,
        }
    }
}

const LINK: &str = later("links to folders are not copied");
/// After this many failures something is wrong with all of it, such as a full disk.
const MOST_FAILURES: usize = 100;

/// Keeps count of a job that goes on past what fails.
#[derive(Default)]
struct Ledger {
    done: AtomicUsize,
    failed: Mutex<Vec<(String, Error)>>,
}

impl Ledger {
    fn failed(&self) -> std::sync::MutexGuard<'_, Vec<(String, Error)>> {
        self.failed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn did(&self) {
        self.done.fetch_add(1, Ordering::Relaxed);
    }

    /// Notes what did not work with `what`. An error when there is no use in going on.
    fn note(&self, what: impl fmt::Display, error: Error) -> Result<(), Error> {
        let mut failed = self.failed();
        let lost = !matches!(
            error,
            Error::Files(_) | Error::Exists(_) | Error::Changed | Error::Endless
        );
        failed.push((what.to_string(), error));
        match lost || failed.len() >= MOST_FAILURES {
            true => Err(Error::Cancelled),
            false => Ok(()),
        }
    }

    /// How it all went, after [`each`] came back with `result`.
    fn close(self, result: Result<(), Error>) -> Result<(), Error> {
        let done = self.done.into_inner();
        let mut failed = self
            .failed
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner);
        match (result.is_err(), failed.len()) {
            (stopped, 0) if !stopped => Ok(()),
            // One thing was asked for, and it did not work.
            (_, 1) if done == 0 => Err(failed.remove(0).1),
            (stopped, _) => Err(Error::Partly {
                done,
                failed: failed
                    .into_iter()
                    // Names, and often the reasons too, are the server's words.
                    .map(|(what, e)| (shown(what.as_bytes()), shown(e.to_string().as_bytes())))
                    .collect(),
                stopped,
            }),
        }
    }
}

/// What an upload does about names that are taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Replace {
    /// Nothing is copied at all.
    Never,
    /// Files get the new content, and keep their owner and rights.
    Yes,
    /// The same, with the old content kept beside each as `name.bak`.
    Keep,
}

/// A file as it was when it was read, to notice a change by someone else.
#[derive(Clone, Copy, Debug)]
pub struct Stamp {
    size: u64,
    modified: Option<u32>,
    nanos: u32,
}

/// Right after a change the system can tell the time finer than the disk keeps it. So two times are
/// the same if the coarser one is what is left of the other.
impl PartialEq for Stamp {
    fn eq(&self, other: &Stamp) -> bool {
        // Seconds, and the steps of file systems and servers: 10 ms to 100 ns.
        let steps = [1_000_000_000, 10_000_000, 1_000_000, 1000, 100, 1];
        let kept = |s: &u32| self.nanos.is_multiple_of(*s) || other.nanos.is_multiple_of(*s);
        let step = steps.into_iter().find(kept).unwrap_or(1);
        (self.size, self.modified) == (other.size, other.modified)
            && self.nanos / step == other.nanos / step
    }
}

impl From<Meta> for Stamp {
    fn from(meta: Meta) -> Stamp {
        Stamp {
            size: meta.size,
            modified: meta.modified,
            nanos: meta.nanos,
        }
    }
}

/// An upload's unfinished file that is still on the server.
#[derive(Clone, Debug)]
pub struct Leftover {
    pub path: RemotePath,
    /// The file on this computer that it was being filled from.
    from: PathBuf,
}

/// The files of a server, a container or this computer, as one user sees them.
#[derive(Clone)]
pub struct Files {
    way: Arc<Way>,
    home: RemotePath,
    /// The unfinished files of uploads, until they have their name or are removed.
    left: Arc<Mutex<Vec<Leftover>>>,
    /// `None` for this computer.
    connection: Option<Arc<Connection>>,
}

impl Files {
    /// Those of this computer.
    pub fn local() -> Files {
        let home = std::env::home_dir().and_then(|home| RemotePath::here(&home));
        Files::on(Disk::default(), home)
    }

    /// Those of a Linux distribution under Windows.
    pub fn of_linux(name: &str, home: Option<&str>) -> Files {
        let linux = Some(name.to_owned());
        Files::on(Disk { linux }, home.and_then(RemotePath::absolute))
    }

    fn on(disk: Disk, home: Option<RemotePath>) -> Files {
        Files {
            way: Arc::new(Way::Local(disk)),
            home: home.unwrap_or_else(|| RemotePath(b"/".to_vec())),
            left: Arc::default(),
            connection: None,
        }
    }

    pub(crate) fn new(connection: Arc<Connection>, way: Arc<Way>, home: RemotePath) -> Files {
        Files {
            way,
            home,
            left: Arc::default(),
            connection: Some(connection),
        }
    }

    pub(crate) fn way(&self) -> &Arc<Way> {
        &self.way
    }

    /// Where a file is for other programs, if it is on this computer.
    pub fn on_disk(&self, path: &RemotePath) -> Option<PathBuf> {
        let Way::Local(disk) = &*self.way else {
            return None;
        };
        let at = disk.at(path).ok()?;
        Some(if cfg!(windows) { disk::usual(at) } else { at })
    }

    /// The same for another list, which has uploads of its own.
    pub fn again(&self) -> Files {
        Files {
            left: Arc::default(),
            ..self.clone()
        }
    }

    pub fn can_look_as_root(&self) -> bool {
        matches!(&*self.way, Way::Sftp(sftp) if sftp.can_look_as_root())
    }

    /// Looks what runs on the server as root, if these are root's files through sudo. Nothing is
    /// asked for that again. `None` while it is looking already. The answer is for [`tty_core::read_look`].
    pub async fn look_as_root(&self) -> Result<Option<String>, Error> {
        match &*self.way {
            Way::Sftp(sftp) => sftp.look_as_root().await,
            Way::Shell(_) | Way::Local(_) => Ok(None),
        }
    }

    /// Where the user's shell starts.
    pub fn home(&self) -> &RemotePath {
        &self.home
    }

    /// A folder's entries, folders first, then by name.
    pub async fn list(&self, folder: &RemotePath) -> Result<Vec<Entry>, Error> {
        let mut entries = Vec::new();
        for (name, meta) in self.way.list(folder).await? {
            // A server is not to be trusted with names that lead elsewhere.
            if name.contains(&b'/') || matches!(&name[..], b"" | b"." | b"..") {
                continue;
            }
            let path = match &*self.way {
                Way::Local(disk) if disk.is_top(folder) => {
                    RemotePath::windows(&String::from_utf8_lossy(&name))
                }
                _ => Some(folder.join(&name)),
            };
            let Some(path) = path else { continue };
            entries.push(Entry {
                path,
                name: shown(&name),
                kind: meta.kind,
                link: meta.link,
                size: meta.size,
                modified: meta.modified,
                mode: meta.mode,
            });
        }
        entries.sort_by_cached_key(|e| (e.kind != Kind::Folder, e.name.to_lowercase()));
        Ok(entries)
    }

    /// The path without links and `..` in it. The last part need not be there.
    pub async fn resolve(&self, path: &RemotePath) -> Result<RemotePath, Error> {
        self.way.resolve(path).await
    }

    /// What a path leads to. `None` when there is nothing.
    pub async fn kind(&self, path: &RemotePath) -> Result<Option<Kind>, Error> {
        match self.way.look(path, true).await {
            Ok(meta) => Ok(Some(meta.kind)),
            Err(Error::Files(reason)) if reason.starts_with("No such file") => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Makes a new file. It is an error if there is one.
    pub async fn create(&self, path: &RemotePath, content: &[u8]) -> Result<Stamp, Error> {
        self.free(path).await?;
        let mut to = self.way.write(path, Open::New).await?;
        let fill = async {
            for bytes in content.chunks(CHUNK) {
                to.push(bytes).await?;
            }
            to.finish().await
        };
        if let Err(e) = fill.await {
            // Made here just now. A server is left as it is, as it may not be reached any more.
            if let Way::Local(disk) = &*self.way {
                let _ = disk.remove_file(path).await;
            }
            return Err(e);
        }
        Ok(self.way.look(path, true).await?.into())
    }

    pub async fn create_folder(&self, path: &RemotePath) -> Result<(), Error> {
        self.free(path).await?;
        self.way.create_folder(path, None).await
    }

    /// Renames or moves. Never replaces anything.
    pub async fn rename(&self, from: &RemotePath, to: &RemotePath) -> Result<(), Error> {
        if let Way::Local(disk) = &*self.way {
            disk.guard(from, &self.home).await?;
            return disk.rename(from, to).await;
        }
        self.free(to).await?;
        self.way.rename(from, to).await
    }

    /// Sets the permission bits of files and folders, but not of what is in them. Goes on after
    /// one that can't be changed, and names it.
    pub async fn set_mode(&self, paths: &[RemotePath], mode: u32) -> Result<(), Error> {
        let mut failed = Vec::new();
        for path in paths {
            match self.way.set_mode(path, mode & 0o7777).await {
                Ok(()) => {}
                Err(Error::Files(reason)) => {
                    failed.push(format!("{}: {}", shown(path.name().as_bytes()), t(&reason)))
                }
                Err(e) => return Err(e),
            }
        }
        match failed.as_slice() {
            [] => Ok(()),
            [one] => Err(Error::Files(one.clone())),
            [first, ..] => Err(Error::Files(tf!(
                "{n} of {all} were not changed. {first}",
                n = failed.len(),
                all = paths.len(),
                first
            ))),
        }
    }

    /// Whether nothing has this name, not even a broken link.
    async fn free(&self, path: &RemotePath) -> Result<(), Error> {
        match self.way.look(path, false).await {
            Ok(_) => Err(Error::Exists(vec![path.name()])),
            Err(_) => Ok(()),
        }
    }

    /// Deletes for good. Links go, not what they lead to. What can't be deleted stays, and the
    /// rest goes.
    pub async fn remove(&self, paths: Vec<RemotePath>) -> Result<(), Error> {
        let ledger = Ledger::default();
        let result = each(paths, self.way.at_once(), async |path: RemotePath| {
            match self.remove_one(&path, &ledger).await {
                Err(e) if !matches!(e, Error::Cancelled) => ledger.note(&path, e)?,
                other => other?,
            }
            Ok(Vec::new())
        })
        .await;
        ledger.close(result)
    }

    async fn remove_file(&self, path: &RemotePath, ledger: &Ledger) -> Result<(), Error> {
        match self.way.remove_file(path).await {
            Ok(()) => ledger.did(),
            Err(e) => ledger.note(path, e)?,
        }
        Ok(())
    }

    /// Refuses what must stay on this computer.
    async fn guard(&self, path: &RemotePath) -> Result<(), Error> {
        match &*self.way {
            Way::Local(disk) => disk.guard(path, &self.home).await,
            _ => Ok(()),
        }
    }

    async fn remove_one(&self, path: &RemotePath, ledger: &Ledger) -> Result<(), Error> {
        self.guard(path).await?;
        if self.way.look(path, false).await?.kind != Kind::Folder {
            return self.remove_file(path, ledger).await;
        }
        if let Some(removed) = self.way.remove_all(path).await {
            return removed.map(|()| ledger.did());
        }
        // Folders are emptied before they are removed, so they are gone through in reverse.
        let at_once = self.way.at_once();
        let mut levels = vec![vec![path.clone()]];
        while let Some(level) = levels.last().filter(|l| !l.is_empty()) {
            let below = Mutex::new(Vec::new());
            let empty = async |folder: RemotePath| {
                let mut files = Vec::new();
                let inside = async {
                    self.guard(&folder).await?;
                    self.way.list(&folder).await
                };
                let inside = match inside.await {
                    Ok(inside) => inside,
                    Err(e) => return ledger.note(&folder, e).map(|()| Vec::new()),
                };
                for (name, meta) in inside {
                    if name.contains(&b'/') || matches!(&name[..], b"" | b"." | b"..") {
                        continue;
                    }
                    let path = folder.join(&name);
                    if meta.kind == Kind::Folder && !meta.link {
                        let mut below = below.lock().unwrap_or_else(PoisonError::into_inner);
                        below.push(path);
                    } else {
                        files.push(path);
                    }
                }
                each(files, at_once, async |file: RemotePath| {
                    self.remove_file(&file, ledger).await.map(|()| Vec::new())
                })
                .await
                .map(|()| Vec::new())
            };
            each(level.clone(), at_once, empty).await?;
            levels.push(below.into_inner().unwrap_or_else(PoisonError::into_inner));
        }
        for level in levels.into_iter().rev() {
            each(level, at_once, async |folder: RemotePath| {
                // Something in it is still there, which was said already.
                let within = folder.join(b"").to_string();
                let holds = |(what, _): &(String, Error)| what.starts_with(&within);
                if ledger.failed().iter().any(holds) {
                    return Ok(Vec::new());
                }
                let remove = async {
                    self.guard(&folder).await?;
                    self.way.remove_folder(&folder).await
                };
                match remove.await {
                    Ok(()) => ledger.did(),
                    // That it could not be read was said, and is why it is not empty.
                    Err(_)
                        if ledger
                            .failed()
                            .iter()
                            .any(|(w, _)| *w == folder.to_string()) => {}
                    Err(e) => ledger.note(&folder, e)?,
                }
                Ok(Vec::new())
            })
            .await?;
        }
        Ok(())
    }

    /// Reads a whole file of at most `most` bytes.
    pub async fn read(&self, path: &RemotePath, most: u64) -> Result<(Vec<u8>, Stamp), Error> {
        let meta = self.way.look(path, true).await?;
        if meta.kind != Kind::File {
            return Err(Error::Files(t("Not a file").into()));
        }
        let too_big = || Error::Files(t("File too large to edit").into());
        if meta.size > most {
            return Err(too_big());
        }
        let out = self.way.read_whole(path, most).await?.ok_or_else(too_big)?;
        Ok((out, meta.into()))
    }

    /// Gives a file new content. Its owner and rights stay. When it is no longer as it was at
    /// `stamp`, nothing happens and the error is [`Error::Changed`].
    ///
    /// With `keep` the old content stays beside it, under the path that comes back. Without, one
    /// only comes back if the copy could not be deleted.
    pub async fn save(
        &self,
        path: &RemotePath,
        content: &[u8],
        stamp: Option<Stamp>,
        keep: bool,
    ) -> Result<(Stamp, Option<RemotePath>), Error> {
        let now = self.way.look(path, true).await?;
        if stamp.is_some_and(|s| s != now.into()) {
            return Err(Error::Changed);
        }
        let refill = self.refill(path, now, keep);
        for bytes in content.chunks(CHUNK) {
            if !refill.push(bytes).await {
                break;
            }
        }
        refill.finish().await
    }

    /// Starts to give a file new content, in a task of its own: if the one who sends it is
    /// stopped or fails, the task still puts the old content back.
    ///
    /// The file is filled in place, as only that keeps its owner, rights and labels. So its old
    /// content is copied beside it first, and goes when the new one is there in full.
    fn refill(&self, path: &RemotePath, meta: Meta, keep: bool) -> Refill {
        let (pieces, coming) = mpsc::channel(2);
        let (files, path) = (self.clone(), path.clone());
        let task = tokio::spawn(async move { files.refill_from(coming, &path, &meta, keep).await });
        Refill { pieces, task }
    }

    async fn refill_from(
        &self,
        mut pieces: Pieces,
        path: &RemotePath,
        meta: &Meta,
        keep: bool,
    ) -> Result<(Stamp, Option<RemotePath>), Error> {
        let copy = self.copy_beside(path, meta, &pieces).await?;
        if pieces.is_closed() {
            let _ = self.way.remove_file(&copy).await;
            return Err(Error::Cancelled);
        }
        let mut size = 0;
        let fill = async {
            let mut to = self.way.write(path, Open::Refill).await?;
            let sent = loop {
                match pieces.recv().await {
                    Some(Some(bytes)) => {
                        size += bytes.len() as u64;
                        if let Err(e) = to.push(&bytes).await {
                            break Err(e);
                        }
                    }
                    Some(None) => break Ok(()),
                    None => break Err(Error::Cancelled),
                }
            };
            // Also after an error, or something on its way could arrive after the old content.
            let ended = to.finish().await;
            sent.and(ended)?;
            self.way.look(path, true).await
        };
        match fill.await {
            Ok(now) => {
                let whole = now.size == size;
                let gone = !keep && whole && self.way.remove_file(&copy).await.is_ok();
                Ok((now.into(), (!gone).then_some(copy)))
            }
            Err(e) => Err(self.put_back(path, meta, copy, &e).await),
        }
    }

    /// Gives a file its old content again and deletes the copy of it.
    async fn put_back(&self, path: &RemotePath, meta: &Meta, copy: RemotePath, e: &Error) -> Error {
        let back = async {
            let mut from = self.way.read(&copy, meta.size).await?;
            let mut to = self.way.write(path, Open::Refill).await?;
            while let Some(bytes) = from.next().await? {
                to.push(&bytes).await?;
            }
            to.finish().await?;
            self.way.look(path, true).await
        };
        let now = match back.await {
            Ok(now) => Some(now).filter(|n| n.size == meta.size),
            // It may not be written to at all, and then it is as it always was.
            Err(_) => {
                let now = self.way.look(path, true).await.ok();
                now.filter(|n| Stamp::from(*n) == Stamp::from(*meta))
            }
        };
        let Some(now) = now else {
            return Error::Unsaved {
                why: tf!("{e}. Old file kept as {copy}", e, copy = copy.name()),
                now: None,
                left: Some(copy),
            };
        };
        let gone = self.way.remove_file(&copy).await.is_ok();
        Error::Unsaved {
            why: match gone {
                true => tf!("{e}. File unchanged", e),
                false => tf!("{e}. File unchanged, copy: {copy}", e, copy = copy.name()),
            },
            now: Some(now.into()),
            left: (!gone).then_some(copy),
        }
    }

    /// Copies a file to a free name beside it, with the same owner and rights. Ends early when
    /// nobody sends pieces any more.
    async fn copy_beside(
        &self,
        path: &RemotePath,
        meta: &Meta,
        pieces: &Pieces,
    ) -> Result<RemotePath, Error> {
        let mut copy = path.clone();
        copy.0.extend_from_slice(b".bak");
        let mut number = 2;
        while self.free(&copy).await.is_err() {
            copy = path.clone();
            copy.0.extend_from_slice(format!(".bak{number}").as_bytes());
            number += 1;
        }
        let stopped = || pieces.is_closed();
        let Err((e, rest)) = self.way.copy(path, &copy, meta, stopped).await else {
            return Ok(copy);
        };
        let name = path.name();
        let beside = match rest {
            Rest::Nothing => String::new(),
            _ => tf!(". {copy} may still be beside it", copy = copy.name()),
        };
        Err(Error::Unsaved {
            why: tf!(
                "{name} unchanged: safety copy failed: {e}{beside}",
                name,
                e,
                beside
            ),
            now: Some((*meta).into()),
            left: (rest == Rest::Ours).then_some(copy),
        })
    }

    /// Whether the connection to them is gone, so nothing more will come of them.
    pub fn is_closed(&self) -> bool {
        self.connection.as_ref().is_some_and(|c| c.is_closed())
    }

    /// The unfinished files of uploads that are under way, or that broke off and could not be
    /// removed.
    pub fn left(&self) -> Vec<Leftover> {
        self.left
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn forget(&self, path: &RemotePath) {
        let mut left = self.left.lock().unwrap_or_else(PoisonError::into_inner);
        left.retain(|l| l.path != *path);
    }

    /// Removes what an upload left behind, if it is surely that: a file no longer than the one it
    /// was filled from, which begins the same. An error says why it stays.
    pub async fn clear_leftover(&self, left: &Leftover) -> Result<(), Error> {
        let other = || Error::Files(t("it is not what was being uploaded").into());
        let folder = left.path.parent().ok_or_else(other)?;
        let there = self.list(&folder).await?;
        let Some(there) = there.into_iter().find(|e| e.path == left.path) else {
            return Ok(());
        };
        let from = &left.from;
        let mut mine = fs::File::open(from).await.map_err(|e| local(from, &e))?;
        let size = mine.metadata().await.map_err(|e| local(from, &e))?.len();
        if there.kind != Kind::File || there.link || there.size > size {
            return Err(other());
        }
        let mut start = vec![0; there.size.min(CHUNK as u64) as usize];
        mine.read_exact(&mut start)
            .await
            .map_err(|e| local(from, &e))?;
        let mut theirs = self.way.read(&left.path, there.size).await?;
        let mut seen = 0;
        while seen < start.len() {
            let Some(bytes) = theirs.next().await? else {
                return Err(other());
            };
            let n = bytes.len().min(start.len() - seen);
            if bytes[..n] != start[seen..seen + n] {
                return Err(other());
            }
            seen += n;
        }
        self.way.remove_file(&left.path).await
    }

    /// Copies files and folders into `folder` on this computer. What can't be copied is left out,
    /// and named in [`Error::Partly`]. Unless `replace` is set, nothing
    /// is copied when a name is taken there.
    pub async fn download(
        &self,
        items: &[Entry],
        folder: &Path,
        replace: bool,
        report: Report<'_>,
    ) -> Result<(), Error> {
        let named = named_here(items.to_vec(), folder);
        let taken = named.iter().filter(|(_, to)| to.exists());
        let taken: Vec<_> = taken.map(|(i, _)| i.name.clone()).collect();
        if !replace && !taken.is_empty() {
            return Err(Error::Exists(taken));
        }
        let files = items.iter().filter(|i| i.kind == Kind::File);
        let progress = Progress {
            total: files.map(|i| i.size).sum(),
            ..Progress::default()
        };
        let tally = &Tally {
            progress: Mutex::new(progress),
            report,
        };
        let ledger = Ledger::default();
        let result = each(named, self.way.at_once(), async |(item, to)| {
            let copied = self.download_one(&item, &to, tally, &ledger).await;
            copied.or_else(|e| ledger.note(&item.path, e).map(|()| Vec::new()))
        })
        .await;
        ledger.close(result)
    }

    /// Copies a file, or makes a folder and returns what goes into it.
    async fn download_one(
        &self,
        item: &Entry,
        to: &Path,
        tally: &Tally<'_>,
        ledger: &Ledger,
    ) -> Result<Vec<(Entry, PathBuf)>, Error> {
        match item.kind {
            Kind::Folder => {
                fs::create_dir_all(to).await.map_err(|e| local(to, &e))?;
                let mut inside = self.list(&item.path).await?;
                // A link to a folder may lead back up and never end.
                let links = inside.extract_if(.., |i| i.kind == Kind::Folder && i.link);
                for link in links {
                    ledger.note(&link.path, Error::Files(t(LINK).into()))?;
                }
                let files = inside.iter().filter(|i| i.kind == Kind::File);
                let size: u64 = files.map(|i| i.size).sum();
                tally.change(|p| p.total += size);
                Ok(named_here(inside, to))
            }
            Kind::File => {
                self.download_file(item, to, tally).await?;
                ledger.did();
                Ok(Vec::new())
            }
            Kind::Other => Err(Error::Files(t("it is not a file or a folder").into())),
        }
    }

    async fn download_file(&self, item: &Entry, to: &Path, tally: &Tally<'_>) -> Result<(), Error> {
        tally.starts(&item.name);
        let mut from = self.way.read(&item.path, item.size).await?;
        // Written beside its place and then moved there, so a broken transfer leaves no half
        // file under the real name.
        let (part, mut file) = unfinished(to).await?;
        while let Some(bytes) = from.next().await? {
            file.write_all(&bytes)
                .await
                .map_err(|e| local(&part.0, &e))?;
            tally.comes(bytes.len());
        }
        file.sync_all().await.map_err(|e| local(&part.0, &e))?;
        drop(file);
        fs::rename(&part.0, to).await.map_err(|e| local(to, &e))?;
        std::mem::forget(part);
        Ok(())
    }

    /// Copies files and folders from this computer into `folder`.
    pub async fn upload(
        &self,
        items: &[PathBuf],
        folder: &RemotePath,
        replace: Replace,
        report: Report<'_>,
    ) -> Result<(), Error> {
        let named = items.iter().filter_map(|item| {
            let name = item.file_name()?;
            let to = folder.join(&disk::bytes(name));
            Some((item.clone(), to))
        });
        let named: Vec<_> = named.collect();
        let at_once = self.way.at_once();
        if let Way::Local(disk) = &*self.way {
            for (item, _) in &named {
                disk.holds(item, folder).await?;
                disk.has(folder, item).await?;
            }
        }
        if replace == Replace::Never {
            let free = async |(_, to): &(PathBuf, RemotePath)| match self.free(to).await {
                Ok(()) => None,
                Err(_) => Some(to.name()),
            };
            let taken = stream::iter(&named).map(free).buffered(at_once);
            let taken: Vec<_> = taken.filter_map(std::future::ready).collect().await;
            if !taken.is_empty() {
                return Err(Error::Exists(taken));
            }
        }
        let mut progress = Progress::default();
        for item in items {
            progress.total += fs::metadata(item)
                .await
                .map_or(0, |m| if m.is_file() { m.len() } else { 0 });
        }
        let tally = &Tally {
            progress: Mutex::new(progress),
            report,
        };
        let ledger = Ledger::default();
        let result = each(named, at_once, async |(item, to)| {
            let copied = self.upload_one(&item, &to, replace, tally, &ledger).await;
            copied.or_else(|e| ledger.note(item.display(), e).map(|()| Vec::new()))
        })
        .await;
        ledger.close(result)
    }

    /// Copies a file, or makes a folder and returns what goes into it.
    async fn upload_one(
        &self,
        item: &Path,
        to: &RemotePath,
        replace: Replace,
        tally: &Tally<'_>,
        ledger: &Ledger,
    ) -> Result<Vec<(PathBuf, RemotePath)>, Error> {
        let mut inside = Vec::new();
        let meta = fs::metadata(item).await.map_err(|e| local(item, &e))?;
        if !meta.is_dir() && !meta.is_file() {
            // Reading a pipe could wait for ever.
            return Err(Error::Files(t("it is not a file or a folder").into()));
        }
        if !meta.is_dir() {
            self.upload_file(item, to, replace, tally).await?;
            ledger.did();
            return Ok(inside);
        }
        match &*self.way {
            _ if self.free(to).await.is_ok() => {
                self.way.create_folder(to, Meta::from(&meta).mode).await?;
            }
            // It can be a link into what is copied, which would never end.
            Way::Local(disk) => disk.holds(item, to).await?,
            _ => {}
        }
        let mut size = 0;
        let mut inner = fs::read_dir(item).await.map_err(|e| local(item, &e))?;
        while let Some(found) = inner.next_entry().await.map_err(|e| local(item, &e))? {
            let meta = match fs::metadata(found.path()).await {
                Ok(meta) => meta,
                Err(e) => {
                    ledger.note(found.path().display(), Error::Files(e.to_string()))?;
                    continue;
                }
            };
            let link = found.file_type().await.is_ok_and(|t| t.is_symlink());
            if meta.is_dir() && link {
                ledger.note(found.path().display(), Error::Files(t(LINK).into()))?;
                continue;
            }
            if meta.is_file() {
                size += meta.len();
            }
            let to = to.join(&disk::bytes(&found.file_name()));
            inside.push((found.path(), to));
        }
        tally.change(|p| p.total += size);
        Ok(inside)
    }

    async fn upload_file(
        &self,
        from: &Path,
        to: &RemotePath,
        replace: Replace,
        tally: &Tally<'_>,
    ) -> Result<(), Error> {
        tally.starts(&to.name());
        let from_path = from;
        let mut file = fs::File::open(from).await.map_err(|e| local(from, &e))?;
        // Without `replace`, a file that appeared in the meantime is an error, not a loss.
        let there = match replace {
            Replace::Never => None,
            _ => self.way.look(to, true).await.ok(),
        };
        if let Some(meta) = there {
            if meta.kind != Kind::File {
                let name = to.name();
                return Err(Error::Files(tf!("{name} is not a file", name)));
            }
            let size = file.metadata().await.map_err(|e| local(from, &e))?.len();
            let refill = self.refill(to, meta, replace == Replace::Keep);
            let mut buf = vec![0; CHUNK];
            let mut read = 0;
            loop {
                let n = file.read(&mut buf).await.map_err(|e| local(from, &e))?;
                read += n as u64;
                if n == 0 {
                    // On this computer both can be the same file under two names, which filling
                    // it has just emptied.
                    if read < size {
                        refill.stop().await;
                        let why = t("it became shorter while it was read");
                        return Err(Error::Files(why.into()));
                    }
                    break;
                }
                if !refill.push(&buf[..n]).await {
                    break;
                }
                tally.comes(n);
            }
            return match refill.finish().await? {
                (_, Some(copy)) if replace != Replace::Keep => Err(Error::Files(tf!(
                    "Copied. Old content remains as {copy}",
                    copy = copy.name()
                ))),
                _ => Ok(()),
            };
        }
        // A new file gets its name once it is whole, so a broken transfer leaves no half file under
        // it. What fits into one message is there or not, and many such files should go fast. On
        // this computer that is no matter.
        let meta = file.metadata().await.map_err(|e| local(from, &e))?;
        let disk = match &*self.way {
            Way::Local(disk) => Some(disk),
            _ => None,
        };
        let long = disk.is_some() || meta.len() > CHUNK as u64;
        let part = match long {
            true => self.part_of(to).await,
            false => None,
        };
        let into = part.clone().unwrap_or(to.clone());
        // Never open to more people than the one it is copied from.
        let open = match (disk, Meta::from(&meta).mode) {
            (Some(_), Some(mode)) => Open::Like(mode),
            _ => Open::New,
        };
        let mut remote = self.way.write(&into, open).await?;
        // From here on, the unfinished file is this upload's own.
        if let Some(path) = &part
            && self.connection.is_some()
        {
            let mut left = self.left.lock().unwrap_or_else(PoisonError::into_inner);
            left.push(Leftover {
                path: path.clone(),
                from: from_path.to_owned(),
            });
        }
        let part = part.map(|path| Part {
            files: self.clone(),
            path,
            named: false,
        });
        let fill = async {
            let mut buf = vec![0; CHUNK];
            loop {
                let n = file.read(&mut buf).await.map_err(|e| local(from, &e))?;
                if n == 0 {
                    return remote.finish().await;
                }
                remote.push(&buf[..n]).await?;
                tally.comes(n);
            }
        };
        let filled = fill.await;
        let Some(mut part) = part else {
            if let (Some(disk), Err(_)) = (disk, &filled) {
                let _ = disk.remove_file(&into).await;
            }
            return filled;
        };
        filled?;
        // `mv -n` may leave it where it is without a word, when the name was taken just now.
        self.rename(&part.path, to).await?;
        if self.free(&part.path).await.is_err() {
            return Err(Error::Exists(vec![to.name()]));
        }
        part.named = true;
        self.forget(&part.path);
        Ok(())
    }

    /// A free name for a file until it is whole. `None` when a longer name may not be allowed.
    async fn part_of(&self, path: &RemotePath) -> Option<RemotePath> {
        const LONGEST: usize = 240;
        if path.name().len() > LONGEST {
            return None;
        }
        for number in 1..100 {
            let mut part = path.clone();
            let end = match number {
                1 => ".part".to_owned(),
                _ => format!(".part{number}"),
            };
            part.0.extend_from_slice(end.as_bytes());
            if self.free(&part).await.is_ok() {
                return Some(part);
            }
        }
        None
    }
}

/// What comes for a file. `None` ends it. If that never comes, the sender was stopped.
type Pieces = mpsc::Receiver<Option<Vec<u8>>>;

/// A file on its way to new content.
struct Refill {
    pieces: mpsc::Sender<Option<Vec<u8>>>,
    task: JoinHandle<Result<(Stamp, Option<RemotePath>), Error>>,
}

impl Refill {
    /// False when it has failed, which `finish` explains.
    async fn push(&self, bytes: &[u8]) -> bool {
        self.pieces.send(Some(bytes.to_vec())).await.is_ok()
    }

    /// Gives it up, and waits until the old content is back.
    async fn stop(self) {
        drop(self.pieces);
        let _ = self.task.await;
    }

    async fn finish(self) -> Result<(Stamp, Option<RemotePath>), Error> {
        let _ = self.pieces.send(None).await;
        // `pieces` stays open until then, as closing it means to stop.
        let result = self.task.await;
        result.unwrap_or_else(|e| Err(Error::Files(e.to_string())))
    }
}

/// An unfinished file on the server. It is deleted when dropped without its name, also when the
/// upload is stopped.
struct Part {
    files: Files,
    path: RemotePath,
    named: bool,
}

impl Drop for Part {
    fn drop(&mut self) {
        if !self.named {
            let (files, path) = (self.files.clone(), self.path.clone());
            tokio::spawn(async move {
                // Without a connection it stays on record, to be removed over the next one.
                if files.way.remove_file(&path).await.is_ok() {
                    files.forget(&path);
                }
            });
        }
    }
}

/// Deletes the file it names when dropped, also when a transfer is cancelled.
struct Unfinished(PathBuf);

impl Drop for Unfinished {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Where each entry goes in `folder`. Names that this computer takes for the same, such as
/// `Makefile` and `makefile` on Windows, get a number, so that none replaces another.
fn named_here(entries: Vec<Entry>, folder: &Path) -> Vec<(Entry, PathBuf)> {
    let names = entries.iter().map(|e| local_name(&e.name));
    let names = apart(names, cfg!(any(windows, target_os = "macos")));
    let paths = names.into_iter().map(|name| folder.join(name));
    entries.into_iter().zip(paths).collect()
}

fn apart(names: impl Iterator<Item = String>, any_case: bool) -> Vec<String> {
    let same = |name: &str| match any_case {
        true => name.to_lowercase(),
        false => name.to_owned(),
    };
    let mut names: Vec<String> = names.collect();
    let mut taken: HashSet<String> = names.iter().map(|n| same(n)).collect();
    // All names are taken from the start, so a number never leads to one that comes later.
    let mut seen = HashSet::new();
    // Where to go on counting, as a server can send very many that are the same.
    let mut next: HashMap<(String, String), usize> = HashMap::new();
    for name in &mut names {
        if seen.insert(same(name)) {
            continue;
        }
        let (stem, end) = match name.rfind('.').filter(|at| *at > 0) {
            Some(at) => name.split_at(at),
            None => (name.as_str(), ""),
        };
        let number = next.entry((same(stem), same(end))).or_insert(2);
        *name = loop {
            let numbered = format!("{stem} ({number}){end}");
            *number += 1;
            if taken.insert(same(&numbered)) {
                break numbered;
            }
        };
    }
    names
}

/// In bytes, which is never less than the letters that Windows counts.
const LONGEST_STEM: usize = 240;

/// A new file beside `to`. One that is there already is someone's own, and stays as it is.
async fn unfinished(to: &Path) -> Result<(Unfinished, fs::File), Error> {
    // A name may be as long as a name can be, so the one beside it is made of less of it.
    let name = to.file_name().map(|n| n.to_string_lossy().into_owned());
    let mut stem = name.unwrap_or_default();
    while stem.len() > LONGEST_STEM {
        stem.pop();
    }
    let mut number = 1;
    loop {
        let path = match number {
            1 => to.with_file_name(format!("{stem}.part")),
            _ => to.with_file_name(format!("{stem}.part{number}")),
        };
        match fs::File::create_new(&path).await {
            Ok(file) => return Ok((Unfinished(path), file)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists && number < 100 => number += 1,
            Err(e) => return Err(local(&path, &e)),
        }
    }
}

fn local(path: &Path, e: &std::io::Error) -> Error {
    Error::Files(format!("{}: {e}", path.display()))
}

/// Whether a character makes the text around it read as something else, such as `exe.pdf` for a
/// program. Others that show nothing stay: some languages and emoji need them.
fn turns(c: char) -> bool {
    c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// A server's file name to show.
fn shown(name: &[u8]) -> String {
    let name = String::from_utf8_lossy(name);
    let one = |c| if turns(c) { '\u{fffd}' } else { c };
    name.chars().map(one).collect()
}

/// A server's file name as one this computer accepts, which can't lead out of its folder.
fn local_name(name: &str) -> String {
    name_on(cfg!(windows), name)
}

/// Whether this computer accepts it as the name of a file, and all its programs can use that.
pub fn is_name_here(name: &str) -> bool {
    local_name(name) == name
}

pub(crate) fn is_name_on_windows(name: &str) -> bool {
    name_on(true, name) == name
}

fn name_on(windows: bool, name: &str) -> String {
    let bad = |c: char| turns(c) || c == '/' || (windows && r#"<>:"\|?*"#.contains(c));
    let mut out: String = name.chars().map(|c| if bad(c) { '_' } else { c }).collect();
    if windows {
        out.truncate(out.trim_end_matches(['.', ' ']).len());
        let stem = out
            .split('.')
            .next()
            .unwrap_or_default()
            .to_ascii_uppercase();
        let stem = stem.trim_end();
        let port = |s: &str| {
            let mut digits = s.chars();
            // Windows takes these for digits too.
            let digit = |c: char| c.is_ascii_digit() || matches!(c, '¹' | '²' | '³');
            digits.next().is_some_and(digit) && digits.next().is_none()
        };
        let ported = stem.strip_prefix("COM").or(stem.strip_prefix("LPT"));
        let device = matches!(stem, "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
            || ported.is_some_and(port);
        if device {
            out.insert(0, '_');
        }
    }
    if matches!(out.as_str(), "" | "." | "..") {
        "_".into()
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_go_up_and_down() {
        let path = RemotePath::absolute(" /srv/www/ ").unwrap();
        assert_eq!(path.join(b"a").to_string(), "/srv/www/a");
        let up = |p: &RemotePath| p.parent().map(|p| p.to_string());
        assert_eq!(up(&path).as_deref(), Some("/srv"));
        let top = RemotePath::absolute("/").unwrap();
        assert_eq!(
            up(&RemotePath::absolute("/srv").unwrap()).as_deref(),
            Some("/")
        );
        assert_eq!(
            (up(&top), top.join(b"x").to_string().as_str()),
            (None, "/x")
        );
        assert!(RemotePath::absolute("srv").is_none());
    }

    #[test]
    fn paths_of_windows_go_up_and_down_too() {
        let at = |text: &str| RemotePath::windows(text).map(|p| p.to_string());
        for text in [
            r"C:\Users\me",
            r"c:\Users\me\",
            "C:/Users/me",
            "/C:/Users/me",
            "/c/Users/me",
        ] {
            assert_eq!(at(text).as_deref(), Some(r"C:\Users\me"), "{text}");
        }
        for text in ["C:", r"C:\", "/c", "/c/"] {
            assert_eq!(at(text).as_deref(), Some(r"C:\"), "{text}");
        }
        assert_eq!(at("//nas/data/x/").as_deref(), Some(r"\\nas\data\x"));
        for text in [
            "C:x",
            "c",
            "Users",
            "/home/me",
            "/etc",
            r"\\nas",
            r"\\?\C:\x",
            r"\\.\COM1",
            "",
        ] {
            assert_eq!(at(text), None, "{text}");
        }
        let ups = |text: &str| {
            let first = RemotePath::windows(text).unwrap();
            let ups = std::iter::successors(Some(first), RemotePath::parent);
            ups.map(|p| (p.to_string(), p.name())).collect::<Vec<_>>()
        };
        let pair = |path: &str, name: &str| (path.to_owned(), name.to_owned());
        let folders = [pair(r"C:\Users\me", "me"), pair(r"C:\Users", "Users")];
        assert_eq!(ups("C:/Users/me")[..2], folders);
        assert_eq!(
            ups("C:/Users/me")[2..],
            [pair(r"C:\", "C:"), pair("/", "/")]
        );
        let share = [
            pair(r"\\nas\data\x", "x"),
            pair(r"\\nas\data", r"\\nas\data"),
        ];
        assert_eq!(ups(r"\\nas\data\x")[..2], share);
        assert_eq!(ups(r"\\nas\data\x")[2..], [pair("/", "/")]);
        // Windows gets paths as they are, so nothing in them may lead elsewhere.
        assert_eq!(at(r"C:\a\.\b\..\..\..\c").as_deref(), Some(r"C:\c"));
        assert_eq!(at(r"\\nas\data\..\..\x").as_deref(), Some(r"\\nas\data\x"));
        assert_eq!(at(r"\\nas\.."), None);
        assert_eq!(at(r"C:\foo.").as_deref(), Some(r"C:\foo."));
        let is_drive = |text: &str| RemotePath::windows(text).unwrap().is_drive();
        assert!(is_drive("C:") && is_drive(r"\\nas\data") && !is_drive(r"C:\a"));
        assert!(!is_drive(r"\\nas\data\x") && !is_drive("/"));
        let drive = RemotePath::windows("C:").unwrap();
        assert_eq!(drive.join(b"a").join(b"b").to_string(), r"C:\a\b");
    }

    #[test]
    fn names_that_are_the_same_here_are_told_apart() {
        let of = |names: &[&str], any_case| apart(names.iter().map(|n| n.to_string()), any_case);
        let names = [
            "Makefile",
            "makefile",
            "a.txt",
            "A.TXT",
            "a (2).txt",
            ".x",
            ".X",
        ];
        let told = [
            "Makefile",
            "makefile (2)",
            "a.txt",
            "A (3).TXT",
            "a (2).txt",
            ".x",
            ".X (2)",
        ];
        assert_eq!(of(&names, true), told);
        assert_eq!(of(&names, false), names);
        // Two that became the same because of letters Windows does not take.
        assert_eq!(of(&["a_b", "a_b"], false), ["a_b", "a_b (2)"]);
        // A server that sends the same name over and over does not hold anything up.
        let begin = std::time::Instant::now();
        let many = of(&vec!["a.txt"; 40_000], true);
        assert_eq!(many.last().unwrap(), "a (40000).txt");
        assert!(begin.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn a_name_can_not_fake_a_line_of_what_went_wrong() {
        let ledger = Ledger::default();
        ledger.did();
        let path = RemotePath(b"/a\n/etc: fine\xe2\x80\xae".to_vec());
        ledger.note(&path, Error::Files("no\nyes".into())).unwrap();
        let Err(Error::Partly { failed, .. }) = ledger.close(Ok(())) else {
            panic!("it did not all work");
        };
        let told = (
            "/a\u{fffd}/etc: fine\u{fffd}".into(),
            "no\u{fffd}yes".into(),
        );
        assert_eq!(failed, [told]);
        assert_eq!(path.shown(), failed[0].0);
    }

    /// With a home made for the test.
    #[tokio::test]
    async fn a_home_folder_stays() {
        let dir = tempfile::tempdir().unwrap();
        let top = RemotePath::here(&disk::tests::real(dir.path())).unwrap();
        let home = top.join(b"home");
        let files = Files::on(Disk::default(), Some(home.clone()));
        files.create_folder(&home).await.unwrap();
        files.create(&home.join(b"x"), b"x").await.unwrap();
        files.remove(vec![home.clone()]).await.unwrap_err();
        files.rename(&home, &top.join(b"new")).await.unwrap_err();
        assert_eq!(files.list(&home).await.unwrap().len(), 1);
        files.remove(vec![home.join(b"x")]).await.unwrap();
        assert!(files.list(&home).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_download_leaves_a_file_of_the_same_name_alone() {
        let dir = tempfile::tempdir().unwrap();
        let mine = dir.path().join("a.iso.part");
        std::fs::write(&mine, "mine").unwrap();
        let (part, _file) = unfinished(&dir.path().join("a.iso")).await.unwrap();
        assert_ne!(part.0, mine);
        drop(part);
        assert_eq!(std::fs::read(&mine).unwrap(), b"mine");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn a_name_as_long_as_can_be_still_gets_its_unfinished_file() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a".repeat(255), "ä".repeat(127)] {
            let to = dir.path().join(&name);
            let (part, _file) = unfinished(&to).await.unwrap();
            assert!(part.0.file_name().unwrap().len() <= 255);
            std::fs::rename(&part.0, &to).unwrap();
            std::mem::forget(part);
        }
    }

    #[test]
    fn a_server_cannot_choose_where_a_download_goes() {
        assert_eq!(local_name(".."), "_");
        assert_eq!(local_name("../../x"), ".._.._x");
        assert_eq!(local_name("a\u{0}b"), "a_b");
        // Would show as "invoice_exe.pdf".
        let turned = "invoice_\u{202e}fdp.exe";
        assert_eq!(local_name(turned), "invoice__fdp.exe");
        assert_eq!(shown(turned.as_bytes()), "invoice_\u{fffd}fdp.exe");
        let windows = |name| name_on(true, name);
        assert_eq!(windows(r"..\x:y"), ".._x_y");
        assert_eq!(windows("nul.txt"), "_nul.txt");
        assert_eq!(windows("com¹ .txt"), "_com¹ .txt");
        assert_eq!(windows("common.txt"), "common.txt");
        assert_eq!(windows("a. ."), "a");
        assert_eq!(windows("con"), "_con");
    }

    #[test]
    fn a_time_that_the_disk_keeps_coarser_is_no_change() {
        let at = |nanos| Stamp {
            size: 1,
            modified: Some(7),
            nanos,
        };
        for kept in [0, 120_000_000, 123_000_000, 123_456_000, 123_456_700] {
            assert_eq!(at(123_456_789), at(kept));
            assert_eq!(at(kept), at(123_456_789));
        }
        for other in [123_456_788, 123_457_000, 124_000_000, 130_000_000] {
            assert_ne!(at(123_456_789), at(other));
        }
        let later = Stamp {
            modified: Some(8),
            ..at(0)
        };
        assert_ne!(at(0), later);
    }
}
