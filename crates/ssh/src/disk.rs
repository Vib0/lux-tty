//! The files of this computer, for the terminals on it.

use std::ffi::OsStr;
use std::fs::{self, Metadata};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use tty_lang::{later, t};

use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::way::{Meta, Open};
use crate::{Error, Kind, RemotePath};

const CHUNK: usize = 256 * 1024;
/// How long a drive may take to say whether it is there. One in the network can be gone.
#[cfg(windows)]
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(2);

const STAYS: &str = later("Drives, home folders and mount points stay");

#[derive(Default)]
pub struct Disk {
    /// The Linux distribution under Windows that the paths are of.
    pub linux: Option<String>,
}

pub struct Reader(File);

pub struct Writer {
    file: File,
    /// The content has to be safe on the disk before it is done.
    sync: bool,
}

impl From<&Metadata> for Meta {
    fn from(meta: &Metadata) -> Meta {
        let modified = meta.modified().ok();
        let modified = modified.and_then(|m| m.duration_since(UNIX_EPOCH).ok());
        #[cfg(unix)]
        let (mode, owner) = {
            use std::os::unix::fs::MetadataExt;
            (Some(meta.mode() & 0o7777), Some((meta.uid(), meta.gid())))
        };
        #[cfg(not(unix))]
        let (mode, owner) = (None, None);
        Meta {
            kind: match meta {
                m if m.is_dir() => Kind::Folder,
                m if m.is_file() => Kind::File,
                _ => Kind::Other,
            },
            link: meta.is_symlink(),
            size: meta.len(),
            modified: modified.and_then(|m| u32::try_from(m.as_secs()).ok()),
            nanos: modified.map_or(0, |m| m.subsec_nanos()),
            mode,
            owner,
        }
    }
}

/// The system's own words come in its language, so what matters elsewhere has words of Lux.
fn failed(e: io::Error) -> Error {
    const IN_USE: i32 = 32;
    Error::Files(match e.kind() {
        ErrorKind::NotFound => later("No such file or folder").into(),
        ErrorKind::PermissionDenied => later("Permission denied").into(),
        ErrorKind::StorageFull => t("Disk full").into(),
        _ if cfg!(windows) && e.raw_os_error() == Some(IN_USE) => {
            t("In use by another program").into()
        }
        _ => e.to_string(),
    })
}

/// Runs what may have to wait for the disk.
async fn on_disk<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> Result<T, Error> {
    let done = tokio::task::spawn_blocking(work).await;
    done.map_err(|e| Error::Files(e.to_string()))?
        .map_err(failed)
}

/// A name as it is in a [`RemotePath`]. Windows has some that no text can hold. They show, but
/// nothing is found under them.
pub fn bytes(name: &OsStr) -> Vec<u8> {
    #[cfg(unix)]
    return std::os::unix::ffi::OsStrExt::as_bytes(name).to_vec();
    #[cfg(not(unix))]
    return name.to_string_lossy().into_owned().into_bytes();
}

impl Disk {
    /// Whether this is what holds the drives of Windows, which is no folder there.
    pub fn is_top(&self, path: &RemotePath) -> bool {
        cfg!(windows) && self.linux.is_none() && path.0 == b"/"
    }

    /// Where the system has it.
    pub fn at(&self, path: &RemotePath) -> Result<PathBuf, Error> {
        if let Some(name) = &self.linux {
            return under_windows(name, path).ok_or_else(|| failed(ErrorKind::NotFound.into()));
        }
        #[cfg(unix)]
        return Ok(<OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(&path.0).into());
        #[cfg(not(unix))]
        match path.0.starts_with(b"/") {
            true => Err(Error::Files(t("Only drives are here").into())),
            false => Ok(verbatim(&path.to_string()).into()),
        }
    }

    /// Refuses to delete or rename what holds a whole drive, a home folder or another disk.
    pub async fn guard(&self, path: &RemotePath, home: &RemotePath) -> Result<(), Error> {
        let refused = || Error::Files(STAYS.into());
        let mounts = self.linux.is_some() && is_mount_of_wsl(&path.to_string());
        if path.parent().is_none() || path.is_drive() || home.is_in(path) || mounts {
            return Err(refused());
        }
        let (path, home) = (self.at(path)?, self.at(home).ok());
        match on_disk(move || is_apart(&path, home.as_deref())).await? {
            true => Err(refused()),
            false => Ok(()),
        }
    }

    pub async fn list(&self, folder: &RemotePath) -> Result<Vec<(Vec<u8>, Meta)>, Error> {
        if self.is_top(folder) {
            return Ok(drives().await);
        }
        let folder = self.at(folder)?;
        let read = move || {
            let mut entries = Vec::new();
            for entry in fs::read_dir(folder)? {
                let entry = entry?;
                let meta = match entry.metadata() {
                    Ok(own) if own.is_symlink() => match fs::metadata(entry.path()) {
                        Ok(target) => Meta {
                            link: true,
                            ..Meta::from(&target)
                        },
                        Err(_) => Meta::from(&own),
                    },
                    Ok(own) => Meta::from(&own),
                    // It went just now, or may not be looked at.
                    Err(_) => Meta {
                        kind: Kind::Other,
                        link: false,
                        size: 0,
                        modified: None,
                        nanos: 0,
                        mode: None,
                        owner: None,
                    },
                };
                entries.push((bytes(&entry.file_name()), meta));
            }
            Ok(entries)
        };
        on_disk(read).await
    }

    pub async fn look(&self, path: &RemotePath, follow: bool) -> Result<Meta, Error> {
        if self.is_top(path) {
            return Ok(DRIVE);
        }
        let path = self.at(path)?;
        on_disk(move || match follow {
            true => fs::metadata(path).map(|m| Meta::from(&m)),
            false => fs::symlink_metadata(path).map(|m| Meta::from(&m)),
        })
        .await
    }

    /// Makes a folder. With `mode` nobody gets more rights in it than that.
    pub async fn create_folder(&self, path: &RemotePath, mode: Option<u32>) -> Result<(), Error> {
        let path = self.at(path)?;
        let mut how = fs::DirBuilder::new();
        #[cfg(unix)]
        if let Some(mode) = mode {
            // It still has to be filled.
            std::os::unix::fs::DirBuilderExt::mode(&mut how, mode & 0o777 | 0o700);
        }
        #[cfg(not(unix))]
        let _ = (mode, &mut how);
        on_disk(move || how.create(path)).await
    }

    /// Renames or moves, and never replaces anything.
    pub async fn rename(&self, from: &RemotePath, to: &RemotePath) -> Result<(), Error> {
        let same = self.is_same_name(from, to).await;
        let (old, new) = (self.at(from)?, self.at(to)?);
        let done = tokio::task::spawn_blocking(move || match same {
            true => fs::rename(old, new),
            false => rename_new(&old, &new),
        });
        match done.await.map_err(|e| Error::Files(e.to_string()))? {
            Err(e) if e.kind() == ErrorKind::AlreadyExists => Err(Error::Exists(vec![to.name()])),
            done => done.map_err(failed),
        }
    }

    /// Whether `to` only is `from` in other letters, where the system takes these for the same.
    async fn is_same_name(&self, from: &RemotePath, to: &RemotePath) -> bool {
        let same = |path: &RemotePath| path.to_string().to_lowercase();
        if same(from) != same(to) {
            return false;
        }
        let name = to.name();
        let Some(folder) = to.parent() else {
            return false;
        };
        let there = self.list(&folder).await;
        there.is_ok_and(|all| all.iter().all(|(n, _)| *n != name.as_bytes()))
    }

    pub async fn set_mode(&self, path: &RemotePath, mode: u32) -> Result<(), Error> {
        let path = self.at(path)?;
        on_disk(move || set_mode(&path, mode)).await
    }

    /// Deletes a file, or a link and not what it leads to.
    pub async fn remove_file(&self, path: &RemotePath) -> Result<(), Error> {
        let path = self.at(path)?;
        let remove = move || {
            #[cfg(windows)]
            {
                use std::os::windows::fs::FileTypeExt;
                // Such a link is a kind of folder there.
                if fs::symlink_metadata(&path)?.file_type().is_symlink_dir() {
                    if is_apart(&path, None)? {
                        return Err(io::Error::other(STAYS));
                    }
                    return fs::remove_dir(path);
                }
            }
            fs::remove_file(path)
        };
        on_disk(remove).await
    }

    /// Deletes an empty folder.
    pub async fn remove_folder(&self, path: &RemotePath) -> Result<(), Error> {
        let path = self.at(path)?;
        on_disk(move || fs::remove_dir(path)).await
    }

    pub async fn read(&self, path: &RemotePath) -> Result<Reader, Error> {
        let file = File::open(self.at(path)?).await;
        Ok(Reader(file.map_err(failed)?))
    }

    pub async fn write(&self, path: &RemotePath, open: Open) -> Result<Writer, Error> {
        let mut how = File::options();
        how.write(true);
        match open {
            Open::New | Open::Like(_) | Open::Copy => how.create_new(true),
            Open::Refill => how.truncate(true),
        };
        #[cfg(unix)]
        match open {
            Open::Copy => _ = how.mode(0o600),
            Open::Like(mode) => _ = how.mode(mode & 0o777),
            Open::New | Open::Refill => {}
        }
        let file = how.open(self.at(path)?).await.map_err(failed)?;
        Ok(Writer {
            file,
            sync: matches!(open, Open::Copy | Open::Refill),
        })
    }

    /// Says why `item` can't be copied into `folder`: it is that folder, or holds it.
    pub async fn holds(&self, item: &Path, folder: &RemotePath) -> Result<(), Error> {
        let (item, folder) = (item.to_owned(), self.at(folder)?);
        let found = on_disk(move || Ok((fs::canonicalize(item)?, fs::canonicalize(folder)?)));
        match found.await {
            Ok((item, folder)) if folder.starts_with(&item) => Err(Error::Files(
                t("A folder can't be copied into itself").into(),
            )),
            // What can't be found fails when it is copied.
            _ => Ok(()),
        }
    }

    /// Whether `item` is in `folder` already.
    pub async fn has(&self, folder: &RemotePath, item: &Path) -> Result<(), Error> {
        let (item, folder) = (item.to_owned(), self.at(folder)?);
        let found = on_disk(move || Ok((fs::canonicalize(item)?, fs::canonicalize(folder)?)));
        match found.await {
            Ok((item, folder)) if item.parent() == Some(&folder) => {
                Err(Error::Files(t("Already in this folder").into()))
            }
            _ => Ok(()),
        }
    }
}

impl Reader {
    /// The next piece, or `None` at the end.
    pub async fn next(&mut self) -> Result<Option<Vec<u8>>, Error> {
        let mut piece = vec![0; CHUNK];
        let length = self.0.read(&mut piece).await.map_err(failed)?;
        piece.truncate(length);
        Ok((length > 0).then_some(piece))
    }
}

impl Writer {
    pub async fn push(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.file.write_all(bytes).await.map_err(failed)
    }

    /// Gives a copy of `from` the owner and rights of `like`, if `from` still has them. Someone
    /// who can't give files away keeps one that only they can read.
    pub async fn dress(&mut self, from: &Reader, like: &Meta) {
        #[cfg(unix)]
        {
            let Ok(now) = from.0.metadata().await else {
                return;
            };
            let now = Meta::from(&now);
            let Ok(file) = self.file.try_clone().await else {
                return;
            };
            let (Some((user, group)), Some(mode)) = (like.owner, like.mode) else {
                return;
            };
            if (now.owner, now.mode) != (like.owner, like.mode) {
                return;
            }
            let file = file.into_std().await;
            let dressed = on_disk(move || {
                std::os::unix::fs::fchown(&file, Some(user), Some(group))?;
                file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(mode))
            });
            let _ = dressed.await;
        }
        #[cfg(not(unix))]
        let _ = (from, like);
    }

    pub async fn finish(mut self) -> Result<(), Error> {
        self.file.flush().await.map_err(failed)?;
        match self.sync {
            true => self.file.sync_all().await.map_err(failed),
            false => Ok(()),
        }
    }
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(mode))
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) -> io::Result<()> {
    Err(ErrorKind::Unsupported.into())
}

/// Whether a folder is the root of another disk, or `home` under another name.
#[cfg(unix)]
fn is_apart(path: &Path, home: Option<&Path>) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;

    let own = fs::symlink_metadata(path)?;
    if !own.is_dir() {
        return Ok(false);
    }
    let id = |m: &Metadata| (m.dev(), m.ino());
    let home = home.and_then(|home| fs::metadata(home).ok());
    let above = fs::metadata(path.parent().unwrap_or(path))?;
    let apart = own.dev() != above.dev() || home.is_some_and(|home| id(&home) == id(&own));
    Ok(apart || is_mounted(path))
}

/// Whether something is mounted there, also a folder of the same disk.
#[cfg(target_os = "linux")]
fn is_mounted(path: &Path) -> bool {
    use rustix::fs::{AtFlags, CWD, StatxAttributes, StatxFlags, statx};

    // Older kernels don't say, and then the number of the disk has to do.
    let said = statx(
        CWD,
        path,
        AtFlags::SYMLINK_NOFOLLOW,
        StatxFlags::BASIC_STATS,
    );
    said.is_ok_and(|s| s.stx_attributes.contains(StatxAttributes::MOUNT_ROOT))
}

#[cfg(all(unix, not(target_os = "linux")))]
fn is_mounted(_path: &Path) -> bool {
    false
}

/// A disk in a folder is a kind of link on Windows.
#[cfg(windows)]
fn is_apart(path: &Path, _home: Option<&Path>) -> io::Result<bool> {
    let link = fs::symlink_metadata(path)?.is_symlink();
    let to = fs::read_link(path).ok().filter(|_| link);
    Ok(to.is_some_and(|to| to.to_string_lossy().contains("Volume{")))
}

/// Where WSL has the drives of Windows, unless it is set up otherwise. From outside, nothing tells
/// them from other folders.
fn is_mount_of_wsl(path: &str) -> bool {
    match path.strip_prefix("/mnt") {
        Some("") | Some("/wsl") | Some("/wslg") => true,
        Some(rest) => rest.len() == 2 && rest.starts_with('/'),
        None => false,
    }
}

/// Renames if nothing has the new name, in one step where the disk can do that.
#[cfg(unix)]
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    use rustix::io::Errno;

    // Not every disk can.
    let cannot = [Errno::INVAL, Errno::NOSYS, Errno::NOTSUP, Errno::OPNOTSUPP];
    match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
        Err(e) if cannot.contains(&e) => match fs::symlink_metadata(to) {
            Ok(_) => Err(ErrorKind::AlreadyExists.into()),
            Err(_) => fs::rename(from, to),
        },
        done => done.map_err(io::Error::from),
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;

    let wide = |path: &Path| -> Vec<u16> { path.as_os_str().encode_wide().chain([0]).collect() };
    let (from, to) = (wide(from), wide(to));
    // SAFETY: both end with a zero and live until it is done.
    match unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

/// A path that Windows takes as it is. Of others it cuts dots and spaces off the end, so `foo.`
/// would be `foo`.
#[cfg_attr(not(windows), allow(dead_code))]
fn verbatim(path: &str) -> String {
    match path.strip_prefix(r"\\") {
        Some(share) => format!(r"\\?\UNC\{share}"),
        None => format!(r"\\?\{path}"),
    }
}

/// A path as all programs know it, unless it would mean another file that way.
pub fn usual(path: PathBuf) -> PathBuf {
    let Some(text) = path.to_str().and_then(|p| p.strip_prefix(r"\\?\")) else {
        return path;
    };
    let share = text.strip_prefix(r"UNC\");
    let mut names = share.unwrap_or(text).split('\\');
    // `C:`, which is no name.
    if share.is_none() {
        names.next();
    }
    if !names.all(crate::files::is_name_on_windows) {
        return path;
    }
    match share {
        Some(share) => format!(r"\\{share}").into(),
        None => text.into(),
    }
}

const DRIVE: Meta = Meta {
    kind: Kind::Folder,
    link: false,
    size: 0,
    modified: None,
    nanos: 0,
    mode: None,
    owner: None,
};

/// The drives that are there, such as `C:`.
#[cfg(windows)]
async fn drives() -> Vec<(Vec<u8>, Meta)> {
    use futures_util::StreamExt;
    use futures_util::stream::FuturesOrdered;

    let look = |letter: char| async move {
        let there = tokio::fs::metadata(format!(r"{letter}:\"));
        let there = tokio::time::timeout(PATIENCE, there)
            .await
            .is_ok_and(|m| m.is_ok());
        there.then(|| (format!("{letter}:").into_bytes(), DRIVE))
    };
    let all: FuturesOrdered<_> = ('A'..='Z').map(look).collect();
    all.filter_map(std::future::ready).collect().await
}

#[cfg(not(windows))]
async fn drives() -> Vec<(Vec<u8>, Meta)> {
    Vec::new()
}

/// Where Windows has a file of a Linux distribution. `None` for a name that would lead elsewhere
/// there.
fn under_windows(name: &str, path: &RemotePath) -> Option<PathBuf> {
    let path = std::str::from_utf8(&path.0).ok()?;
    let safe = !path.contains(['\\', ':']);
    let parts = crate::files::plain(path.split('/')).join("\\");
    safe.then(|| verbatim(&format!(r"\\wsl.localhost\{name}\{parts}")).into())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    #[test]
    fn other_programs_get_paths_they_know() {
        let usual = |path: &str| usual(path.into()).to_str().unwrap().to_owned();
        assert_eq!(usual(&verbatim(r"C:\a b\x.txt")), r"C:\a b\x.txt");
        assert_eq!(usual(&verbatim(r"\\wsl\U\x")), r"\\wsl\U\x");
        for odd in [r"C:\a\foo.", r"C:\nul", r"C:\con\x.txt"] {
            assert_eq!(usual(&verbatim(odd)), verbatim(odd));
        }
        assert_eq!(usual("/home/me"), "/home/me");
    }

    #[test]
    fn files_of_a_linux_are_where_windows_has_them() {
        let at = |path| {
            let path = under_windows("Ubuntu", &RemotePath::absolute(path).unwrap());
            path.map(|p| p.to_string_lossy().into_owned())
        };
        let home = r"\\?\UNC\wsl.localhost\Ubuntu\home\me";
        assert_eq!(at("/home/me").as_deref(), Some(home));
        assert_eq!(at("/home/./x/../me/").as_deref(), Some(home));
        // Never another server.
        assert_eq!(at("//home/me").as_deref(), Some(home));
        assert_eq!(at("/../../home/me").as_deref(), Some(home));
        let top = r"\\?\UNC\wsl.localhost\Ubuntu\";
        assert_eq!(at("/").as_deref(), Some(top));
        assert_eq!(at("/foo.").unwrap(), format!("{top}foo."));
        assert_eq!(verbatim(r"C:\foo."), r"\\?\C:\foo.");
        assert_eq!(at(r"/srv/..\..\x"), None);
    }

    /// A Mac's temporary folder is behind a link. Windows would answer with `\\?\`.
    pub fn real(folder: &Path) -> PathBuf {
        match cfg!(windows) {
            true => folder.into(),
            false => folder.canonicalize().unwrap(),
        }
    }

    /// Only the check is asked here. It changes nothing.
    #[tokio::test]
    async fn drives_and_home_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let home = real(dir.path()).join("home");
        fs::create_dir_all(home.join("docs")).unwrap();
        let (disk, home) = (Disk::default(), RemotePath::here(&home).unwrap());
        let above = home.parent().unwrap();
        let top = RemotePath::absolute("/").unwrap();
        let drives = ["C:", r"\\nas\data"].map(|d| RemotePath::windows(d).unwrap());
        for path in [&home, &above, &top, &drives[0], &drives[1]] {
            assert!(disk.guard(path, &home).await.is_err(), "{path}");
        }
        assert!(disk.guard(&home.join(b"docs"), &home).await.is_ok());
        #[cfg(unix)]
        {
            // The same folder under another name.
            std::os::unix::fs::symlink(at_here(&above), at_here(&above.join(b"link"))).unwrap();
            let other = above.join(b"link").join(b"home");
            assert!(disk.guard(&other, &home).await.is_err());
        }
    }

    #[cfg(unix)]
    fn at_here(path: &RemotePath) -> PathBuf {
        Disk::default().at(path).unwrap()
    }

    /// The one that comes second loses, however close they are.
    #[test]
    fn a_new_name_never_replaces_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        for _ in 0..200 {
            fs::write(at("a"), "a").unwrap();
            fs::write(at("b"), "b").unwrap();
            let made = std::thread::scope(|scope| {
                let all = ["a", "b"].map(|name| {
                    let (from, to) = (at(name), at("to"));
                    scope.spawn(move || rename_new(&from, &to))
                });
                all.into_iter()
                    .map(|t| t.join().unwrap())
                    .filter(|r| r.is_ok())
                    .count()
            });
            assert_eq!(made, 1);
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
            fs::remove_file(at("to")).unwrap();
        }
    }

    #[test]
    fn drives_in_a_linux_are_known_by_their_place() {
        for path in ["/mnt", "/mnt/c", "/mnt/wslg"] {
            assert!(is_mount_of_wsl(path), "{path}");
        }
        for path in ["/mnt/c/x", "/mnt/data", "/mnta", "/home"] {
            assert!(!is_mount_of_wsl(path), "{path}");
        }
    }
}
