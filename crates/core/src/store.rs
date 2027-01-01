//! TOML files that survive a crash: a save writes a temporary file, then renames it into place.

use std::fmt;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use tty_lang::tf;

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::NAME;

/// What the program was called before.
const FORMER: [&str; 1] = ["Berth"];

#[derive(Debug)]
pub enum StoreError {
    Io(PathBuf, std::io::Error),
    Parse(PathBuf, String),
    /// Someone else has written it since it was read here.
    Changed(PathBuf),
    /// It is there and could not be read, so writing would lose what is in it.
    Unread(PathBuf),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Io(path, e) => write!(f, "{}: {e}", path.display()),
            StoreError::Parse(path, e) => write!(f, "{}: {e}", path.display()),
            StoreError::Changed(path) => {
                f.write_str(&tf!("{path} was changed elsewhere", path = path.display()))
            }
            StoreError::Unread(path) => {
                f.write_str(&tf!("{path} could not be read", path = path.display()))
            }
        }
    }
}

impl std::error::Error for StoreError {}

/// Where the app keeps its files.
#[derive(Clone, Debug)]
pub struct Paths {
    pub hosts: PathBuf,
    pub settings: PathBuf,
    pub found: PathBuf,
    /// The tabs that are open.
    pub open: PathBuf,
    /// The same as a note for the one start after an update.
    pub reopen: PathBuf,
    /// How large the window was.
    pub window: PathBuf,
    /// The version whose "What's new" was put away.
    pub news: PathBuf,
    /// Encrypted, and only `tty-safe` reads it.
    pub safe: PathBuf,
    /// What opens the safe by itself, encrypted by Windows. Only `tty-safe` reads it.
    pub safe_key: PathBuf,
    /// The sign-in to GitHub that updates needed up to alpha 13. It is deleted if it is still there.
    pub login: PathBuf,
    /// The folder of the user's own themes.
    pub themes: PathBuf,
    /// Where the X server that comes with the app is unpacked. Nothing in it is worth keeping.
    pub x11: PathBuf,
    /// Copies of files that are open in another program, for as long as they are.
    pub edits: PathBuf,
}

impl Paths {
    /// The user's configuration folder, or `TTY_CONFIG_DIR`.
    pub fn user() -> Option<Paths> {
        if let Some(dir) = std::env::var_os("TTY_CONFIG_DIR") {
            return Some(Paths::in_dir(Path::new(&dir)));
        }
        let folder = |name| {
            let dirs = directories::ProjectDirs::from("", "", name)?;
            Some(dirs.config_dir().to_owned())
        };
        let ours = folder(NAME)?;
        for name in FORMER {
            // Without it the program starts empty, and the next start tries again.
            if let Some(theirs) = folder(name)
                && take_over(&theirs, &ours).unwrap_or(false)
            {
                break;
            }
        }
        let mut paths = Paths::in_dir(&ours);
        // Programs don't belong in a folder that companies copy from PC to PC.
        if let Some(dirs) = directories::ProjectDirs::from("", "", NAME) {
            paths.x11 = dirs.cache_dir().join("x11");
            paths.edits = dirs.cache_dir().join("edits");
            // Apart from the safe, so a copy of the one folder does not have both.
            paths.safe_key = dirs.data_local_dir().join("safe.key");
        }
        Some(paths)
    }

    pub fn in_dir(dir: &Path) -> Paths {
        Paths {
            hosts: dir.join("hosts.toml"),
            settings: dir.join("settings.toml"),
            found: dir.join("found.toml"),
            open: dir.join("open.toml"),
            reopen: dir.join("reopen.toml"),
            window: dir.join("window.toml"),
            news: dir.join("news"),
            safe: dir.join("passwords.safe"),
            safe_key: dir.join("safe.key"),
            login: dir.join("github.login"),
            themes: dir.join("themes"),
            x11: dir.join("x11"),
            edits: dir.join("edits"),
        }
    }
}

/// Copies the files of an earlier name, once: when there are none yet. The old ones stay as they
/// are.
fn take_over(theirs: &Path, ours: &Path) -> std::io::Result<bool> {
    let (from, to) = (Paths::in_dir(theirs), Paths::in_dir(ours));
    let all = |p: &Paths| [&p.hosts, &p.settings, &p.found, &p.safe].map(Clone::clone);
    if all(&to).iter().any(|f| f.exists()) || !all(&from).iter().any(|f| f.exists()) {
        return Ok(false);
    }
    // Written beside it first, so a copy that breaks off is not taken for a whole one.
    let mut part = ours.as_os_str().to_owned();
    part.push(".new");
    let part = PathBuf::from(part);
    if part.exists() {
        fs::remove_dir_all(&part)?;
    }
    fs::create_dir_all(&part)?;
    for file in all(&from).iter().filter(|f| f.exists()) {
        if let Some(name) = file.file_name() {
            fs::copy(file, part.join(name))?;
        }
    }
    // An empty folder may be there already.
    let _ = fs::remove_dir(ours);
    fs::rename(&part, ours)?;
    Ok(true)
}

/// A file that a second window, or the user with an editor, may write too.
#[derive(Clone, Debug)]
pub struct Shared {
    path: PathBuf,
    /// The file as it was last read or written here. The inner `None` is a file that is not there.
    seen: Option<Option<String>>,
    /// What is in it made sense, or there is nothing in it.
    good: bool,
}

impl Shared {
    pub fn new(path: PathBuf) -> Shared {
        Shared {
            path,
            seen: None,
            good: false,
        }
    }

    /// False when saving would write over something that could not be read.
    pub fn is_good(&self) -> bool {
        self.good
    }

    fn text(&self) -> Result<Option<String>, StoreError> {
        match fs::read_to_string(&self.path) {
            Ok(text) => Ok(Some(text)),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(StoreError::Io(self.path.clone(), e)),
        }
    }

    /// Reads the file. `None` when it is still as it was last seen here.
    pub fn load<T: DeserializeOwned + Default>(&mut self) -> Result<Option<T>, StoreError> {
        let text = self.text()?;
        if self.seen.as_ref() == Some(&text) {
            return Ok(None);
        }
        self.good = false;
        let read = toml::from_str(text.as_deref().unwrap_or_default());
        self.seen = Some(text);
        let value = read.map_err(|e| StoreError::Parse(self.path.clone(), e.to_string()))?;
        self.good = true;
        Ok(Some(value))
    }

    /// Writes the file, unless that would lose what someone else wrote.
    pub fn save<T: Serialize>(&mut self, value: &T) -> Result<(), StoreError> {
        if !self.good {
            return Err(StoreError::Unread(self.path.clone()));
        }
        if self.seen.as_ref() != Some(&self.text()?) {
            return Err(StoreError::Changed(self.path.clone()));
        }
        let text = toml::to_string_pretty(value)
            .map_err(|e| StoreError::Parse(self.path.clone(), e.to_string()))?;
        write_atomic(&self.path, text.as_bytes())
            .map_err(|e| StoreError::Io(self.path.clone(), e))?;
        self.seen = Some(Some(text));
        Ok(())
    }

    /// Copies a file that makes no sense beside itself, so that a new one can take its place.
    /// Gives the copy's name.
    pub fn set_aside(&mut self) -> Result<PathBuf, StoreError> {
        let error = |e| StoreError::Io(self.path.clone(), e);
        let mut from = fs::File::open(&self.path).map_err(error)?;
        let mut number = 1;
        let copy = loop {
            let copy = match number {
                1 => self.path.with_added_extension("bad"),
                _ => self.path.with_added_extension(format!("bad{number}")),
            };
            match fs::File::create_new(&copy) {
                Ok(mut to) => {
                    std::io::copy(&mut from, &mut to).map_err(error)?;
                    break copy;
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists && number < 100 => number += 1,
                Err(e) => return Err(error(e)),
            }
        };
        self.good = true;
        Ok(copy)
    }
}

/// Reads a file. One that does not exist yet is the default.
pub fn load<T: DeserializeOwned + Default>(path: &Path) -> Result<T, StoreError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(T::default()),
        Err(e) => return Err(StoreError::Io(path.to_owned(), e)),
    };
    toml::from_str(&text).map_err(|e| StoreError::Parse(path.to_owned(), e.to_string()))
}

pub fn save<T: Serialize>(path: &Path, value: &T) -> Result<(), StoreError> {
    let text = toml::to_string_pretty(value)
        .map_err(|e| StoreError::Parse(path.to_owned(), e.to_string()))?;
    write_atomic(path, text.as_bytes()).map_err(|e| StoreError::Io(path.to_owned(), e))
}

/// Writes a file of the user's choice, whole or not at all.
pub fn write(path: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    write_atomic(path, bytes).map_err(|e| StoreError::Io(path.to_owned(), e))
}

/// The same for a file with a secret. On Unix only the user can read it, on Windows whoever may
/// read the folder.
pub fn write_secret(path: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    write_with(path, bytes, true).map_err(|e| StoreError::Io(path.to_owned(), e))
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_with(path, bytes, false)
}

fn write_with(path: &Path, bytes: &[u8], secret: bool) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    // Another window may save at the same moment.
    let id = std::process::id();
    let temp = match secret {
        true => path.with_added_extension(format!("new{id}")),
        false => path.with_extension(format!("toml.new{id}")),
    };
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    if secret {
        // One that is there already would keep its own permissions.
        _ = fs::remove_file(&temp);
        options.create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    }
    let mut file = options.open(&temp)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let done = written.and_then(|()| fs::rename(&temp, path));
    if secret && done.is_err() {
        _ = fs::remove_file(&temp);
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    type Table = std::collections::BTreeMap<String, u32>;

    fn table(name: &str) -> Table {
        Table::from([(name.into(), 1)])
    }

    #[cfg(unix)]
    #[test]
    fn a_secret_is_only_for_the_user_even_in_place_of_another_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("password.txt");
        fs::write(&path, "old").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        write_secret(&path, b"new").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // Nothing with the password stays behind when it could not be saved.
        let folder = dir.path().join("folder");
        fs::create_dir(&folder).unwrap();
        assert!(write_secret(&folder, b"new").is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn two_windows_do_not_write_over_each_other() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hosts.toml");
        let mut one = Shared::new(path.clone());
        let mut two = Shared::new(path);
        assert_eq!(one.load::<Table>().unwrap(), Some(Table::new()));
        assert_eq!(two.load::<Table>().unwrap(), Some(Table::new()));
        two.save(&table("two")).unwrap();
        let lost = one.save(&table("one"));
        assert!(matches!(lost, Err(StoreError::Changed(_))));
        assert_eq!(one.load().unwrap(), Some(table("two")));
        assert_eq!(one.load::<Table>().unwrap(), None);
        one.save(&table("one")).unwrap();
        assert_eq!(two.load().unwrap(), Some(table("one")));
    }

    #[test]
    fn a_file_that_makes_no_sense_is_not_lost() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        fs::write(&path, "a = 1\na = 2").unwrap();
        fs::write(dir.path().join("settings.toml.bad"), "older").unwrap();
        let mut file = Shared::new(path.clone());
        assert!(matches!(file.load::<Table>(), Err(StoreError::Parse(..))));
        assert!(matches!(
            file.save(&table("new")),
            Err(StoreError::Unread(_))
        ));
        let copy = file.set_aside().unwrap();
        assert_eq!(copy, dir.path().join("settings.toml.bad2"));
        assert_eq!(fs::read_to_string(copy).unwrap(), "a = 1\na = 2");
        file.save(&table("new")).unwrap();
        assert_eq!(load::<Table>(&path).unwrap(), table("new"));
    }

    #[test]
    fn a_file_that_was_mended_is_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hosts.toml");
        fs::write(&path, "?").unwrap();
        let mut file = Shared::new(path.clone());
        assert!(file.load::<Table>().is_err());
        assert_eq!(file.load::<Table>().unwrap(), None);
        assert!(!file.is_good());
        fs::write(&path, "a = 1").unwrap();
        assert_eq!(file.load().unwrap(), Some(table("a")));
        assert!(file.is_good());
    }

    #[test]
    fn files_of_the_former_name_come_along_once() {
        let dir = tempfile::tempdir().unwrap();
        let (old, new) = (dir.path().join("old/config"), dir.path().join("new/config"));
        assert!(!take_over(&old, &new).unwrap());
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("hosts.toml"), "hosts").unwrap();
        fs::write(old.join("passwords.safe"), "sealed").unwrap();
        assert!(take_over(&old, &new).unwrap());
        assert_eq!(fs::read(new.join("passwords.safe")).unwrap(), b"sealed");
        fs::write(new.join("hosts.toml"), "newer").unwrap();
        assert!(!take_over(&old, &new).unwrap());
        assert_eq!(fs::read(new.join("hosts.toml")).unwrap(), b"newer");
        assert_eq!(fs::read(old.join("hosts.toml")).unwrap(), b"hosts");
    }
}
