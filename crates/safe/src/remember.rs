//! Keeping the key of a safe on this computer, under the system's own protection.
//!
//! Windows encrypts it for the user's account (DPAPI). On a Mac it is split in two: random bytes in
//! the login keychain, which gives them to this very program only, and the key combined with them
//! in a file. Neither says anything without the other. Elsewhere nothing is kept. It is always the
//! key, never the master password.

use std::path::{Path, PathBuf};

use crate::{Error, Safe};

/// Where the key of one safe is kept.
#[derive(Clone, Debug)]
pub struct Memory {
    safe: PathBuf,
    /// Without it, nothing opens the safe any more, whatever else is left.
    #[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
    file: PathBuf,
}

impl Memory {
    pub fn new(safe: PathBuf, file: PathBuf) -> Memory {
        Memory { safe, file }
    }

    /// Whether the system has a protection to keep a key under.
    pub const fn is_here() -> bool {
        cfg!(any(windows, target_os = "macos"))
    }

    /// Keeps the key of an open safe. False when the system does not, or does not give it back.
    /// Then nothing is left of an older one.
    pub fn keep(&self, safe: &Safe) -> bool {
        let kept = safe.path == self.safe
            && system::keep(self, &safe.key).is_some()
            && system::recall(self).is_some_and(|key| key.same(&safe.key));
        if !kept {
            self.forget();
        }
        kept
    }

    /// Opens the safe with the kept key. A key that does not fit any more is forgotten.
    pub fn open(&self) -> Option<Safe> {
        let key = system::recall(self)?;
        match Safe::open_with(&self.safe, key) {
            Ok(safe) => Some(safe),
            Err(Error::Sealed) => {
                self.forget();
                None
            }
            Err(_) => None,
        }
    }

    /// False when it is still there.
    pub fn forget(&self) -> bool {
        system::forget(self)
    }

    pub fn safe(&self) -> &Path {
        &self.safe
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn remove(file: &Path) -> bool {
    match std::fs::remove_file(file) {
        Ok(()) => true,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
        // An empty file opens nothing either.
        Err(_) => std::fs::write(file, []).is_ok(),
    }
}

#[cfg(windows)]
mod system {
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };
    use zeroize::Zeroize;

    use super::Memory;
    use crate::guard::Key;

    pub fn keep(memory: &Memory, key: &Key) -> Option<()> {
        let sealed = call(key.bytes(), true, |sealed| Some(sealed.to_vec()))?;
        crate::file::write(&memory.file, &sealed, false).ok()
    }

    pub fn recall(memory: &Memory) -> Option<Key> {
        let sealed = crate::file::read(&memory.file).ok()?;
        call(&sealed, false, to_key)
    }

    pub fn forget(memory: &Memory) -> bool {
        super::remove(&memory.file)
    }

    fn to_key(bytes: &[u8]) -> Option<Key> {
        let bytes: &[u8; 32] = bytes.try_into().ok()?;
        let mut key = Key::empty();
        key.bytes_mut().copy_from_slice(bytes);
        Some(key)
    }

    /// Encrypts for this Windows account, or decrypts. `take` sees the result before it is wiped.
    fn call<T>(bytes: &[u8], seal: bool, take: impl FnOnce(&[u8]) -> Option<T>) -> Option<T> {
        let input = CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(bytes.len()).ok()?,
            pbData: bytes.as_ptr().cast_mut(),
        };
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: null_mut(),
        };
        let (none, flags) = (null(), CRYPTPROTECT_UI_FORBIDDEN);
        // SAFETY: the input is only read. The output is the system's own allocation, used within
        // its size, wiped, and freed once.
        unsafe {
            let done = match seal {
                true => CryptProtectData(&input, null(), none, null(), null(), flags, &mut output),
                false => {
                    let name = null_mut();
                    CryptUnprotectData(&input, name, none, null(), null(), flags, &mut output)
                }
            };
            if done == 0 || output.pbData.is_null() {
                return None;
            }
            let result = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
            let taken = take(result);
            result.zeroize();
            LocalFree(output.pbData.cast());
            taken
        }
    }
}

#[cfg(target_os = "macos")]
mod system {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;
    use std::time::Duration;

    use security_framework::os::macos::keychain::SecKeychain;
    use security_framework::passwords::{
        delete_generic_password, get_generic_password, set_generic_password,
    };
    use zeroize::Zeroizing;

    use super::Memory;
    use crate::file;
    use crate::guard::Key;

    const SERVICE: &str = "Lux password safe";
    /// How long the name of the item is in the file, before the key's part.
    const NAME: usize = 16;

    /// The window waits for the keychain, so not for long. Tests may run on a slow Mac.
    const PATIENCE: Duration = Duration::from_secs(if cfg!(test) { 30 } else { 2 });

    /// Asks the keychain without a window of macOS coming up. An update is another program to it, and
    /// macOS would ask for the Mac's password then. It fails instead, and the master password is
    /// asked for once more. `None` as well if it takes too long, and from then on.
    fn ask<T: Send + 'static>(work: impl FnOnce() -> Option<T> + Send + 'static) -> Option<T> {
        // For the whole program, and never switched back: a call on another thread may be under way,
        // and nothing else in it needs such a window.
        static QUIET: OnceLock<bool> = OnceLock::new();
        static STUCK: AtomicBool = AtomicBool::new(false);
        if STUCK.load(Ordering::Relaxed) {
            return None;
        }
        let (tell, told) = mpsc::channel();
        let run = move || {
            let quiet = QUIET.get_or_init(|| {
                let lock = SecKeychain::disable_user_interaction();
                lock.map(std::mem::forget).is_ok()
            });
            let _ = tell.send(if *quiet { work() } else { None });
        };
        std::thread::Builder::new().spawn(run).ok()?;
        match told.recv_timeout(PATIENCE) {
            Ok(answer) => answer,
            Err(e) => {
                STUCK.fetch_or(e == mpsc::RecvTimeoutError::Timeout, Ordering::Relaxed);
                None
            }
        }
    }

    fn hex(name: &[u8]) -> String {
        name.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Always a new item: one of an earlier version can be neither changed nor removed.
    pub fn keep(memory: &Memory, key: &Key) -> Option<()> {
        forget(memory);
        let name: [u8; NAME] = file::random().ok()?;
        // As long as the key and used only once, so the file alone gives nothing away.
        // In a `Vec`, so no copy stays behind when it goes to the other thread.
        let mask = Zeroizing::new(file::random::<32>().ok()?.to_vec());
        let mut kept = name.to_vec();
        kept.extend(key.bytes().iter().zip(mask.iter()).map(|(k, m)| k ^ m));
        ask(move || set_generic_password(SERVICE, &hex(&name), &mask).ok())?;
        file::write(&memory.file, &kept, false).ok()
    }

    pub fn recall(memory: &Memory) -> Option<Key> {
        let kept = file::read(&memory.file).ok()?;
        let (name, part) = kept.split_at_checked(NAME)?;
        let name = hex(name);
        let mask = ask(move || {
            let mask = get_generic_password(SERVICE, &name).ok()?;
            Some(Zeroizing::new(mask))
        })?;
        if (part.len(), mask.len()) != (32, 32) {
            return None;
        }
        let mut key = Key::empty();
        for (out, (p, m)) in key.bytes_mut().iter_mut().zip(part.iter().zip(mask.iter())) {
            *out = p ^ m;
        }
        Some(key)
    }

    /// What counts is the file. The item goes too, unless an earlier version made it.
    pub fn forget(memory: &Memory) -> bool {
        if let Ok(kept) = file::read(&memory.file)
            && let Some(name) = kept.get(..NAME)
        {
            let name = hex(name);
            ask(move || delete_generic_password(SERVICE, &name).ok());
        }
        super::remove(&memory.file)
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod system {
    use super::Memory;
    use crate::guard::Key;

    pub fn keep(_: &Memory, _: &Key) -> Option<()> {
        None
    }

    pub fn recall(_: &Memory) -> Option<Key> {
        None
    }

    pub fn forget(_: &Memory) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MASTER: &str = "plum orbit candle 7 river";

    #[test]
    fn a_kept_key_opens_its_safe_until_it_is_forgotten_or_the_password_changes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("safe.key");
        let memory = Memory::new(dir.path().join("passwords.safe"), file.clone());
        let mut safe = Safe::create(memory.safe(), MASTER).unwrap();
        assert!(memory.open().is_none());
        if !memory.keep(&safe) {
            // No protection here, or a Mac without an unlocked keychain.
            assert!(!cfg!(windows) && memory.open().is_none());
            eprintln!("skipped: this system kept no key");
            return;
        }
        safe.add("a", "userx", "secret").unwrap();
        assert_eq!(memory.open().unwrap().accounts(), safe.accounts());
        if let Ok(kept) = std::fs::read(&file) {
            assert!(!kept.windows(8).any(|w| w == &safe.key.bytes()[..8]));
        }

        safe.set_master(MASTER, "another plum orbit candle 8")
            .unwrap();
        assert!(memory.open().is_none(), "the old key is of no use");
        assert!(memory.keep(&safe) && memory.open().is_some());
        assert!(memory.forget() && memory.open().is_none());
        assert!(memory.forget(), "twice is fine");
    }

    /// A window of the Mac's keychain once came up when several threads used it.
    #[test]
    fn many_at_once_do_not_disturb_each_other() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("passwords.safe");
        let safe = Safe::create(&path, MASTER).unwrap();
        std::thread::scope(|threads| {
            for n in 0..8 {
                let memory = Memory::new(path.clone(), dir.path().join(format!("{n}.key")));
                let safe = &safe;
                threads.spawn(move || {
                    for _ in 0..10 {
                        let kept = memory.keep(safe);
                        assert_eq!(memory.open().is_some(), kept);
                        assert!(memory.forget() && memory.open().is_none());
                    }
                });
            }
        });
    }

    /// Run it twice with the same `LUX_KEEP_DIR`, an empty folder at first. The second time may be
    /// another build, which on a Mac is another program to the keychain. No window may come up.
    #[test]
    #[ignore = "takes two runs"]
    fn a_later_run_finds_the_key_or_can_replace_it() {
        let dir = PathBuf::from(std::env::var_os("LUX_KEEP_DIR").expect("LUX_KEEP_DIR is not set"));
        let memory = Memory::new(dir.join("passwords.safe"), dir.join("safe.key"));
        if !Safe::exists(memory.safe()) {
            let safe = Safe::create(memory.safe(), MASTER).unwrap();
            assert!(memory.keep(&safe) && memory.open().is_some());
            eprintln!("first run: kept");
            return;
        }
        eprintln!("second run: opened by itself: {}", memory.open().is_some());
        let safe = Safe::open(memory.safe(), MASTER).unwrap();
        assert!(memory.keep(&safe), "the key could not be replaced");
        assert!(memory.open().is_some());
        assert!(memory.forget() && memory.open().is_none());
        eprintln!("second run: replaced, opened and forgotten");
    }
}
