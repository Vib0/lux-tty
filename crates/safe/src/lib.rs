//! Accounts and their passwords, in one encrypted file.
//!
//! The file is a header and one sealed block. The master password goes through Argon2id
//! (RFC 9106) to become the key, and XChaCha20-Poly1305 seals everything else as a whole:
//! passwords, user names, account names and the servers they belong to. The header is sealed in
//! as well, so no part of the file can be changed, swapped or weakened without it failing to
//! open. Nothing here is a cipher of the app's own.
//!
//! While the safe is open, memory holds the key and the names. A password is unsealed when it is
//! needed and wiped after. What this can't do is in `SECURITY.md`.

mod file;
mod guard;
mod lend;
mod master;
mod parcel;
mod remember;

use std::fmt;
use std::path::{Path, PathBuf};
use tty_lang::{t, tf};

pub use guard::{is_readable, session_locked, shield_process};
pub use lend::{Lent, lend, take_all_back};
pub use master::{suggest, weakness};
pub use parcel::{Counts, Parcel};
pub use remember::Memory;
pub use zeroize::Zeroizing;

use file::{Header, Record};
use guard::Key;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AccountId(u64);

impl AccountId {
    pub fn number(self) -> u64 {
        self.0
    }
}

/// A server an account signs in to. The address is part of it, so a host list that was changed
/// behind the app's back does not get a password sent somewhere else.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// The number of the host in the host list, 0 for one that is not in it.
    pub host: u64,
    pub address: String,
    pub port: u16,
}

/// An account as it is listed: everything but its password.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub id: AccountId,
    pub name: String,
    pub user: String,
    pub places: Vec<Place>,
}

#[derive(Debug)]
pub enum Error {
    /// The wrong master password, or a file that was changed. The two can't be told apart.
    Sealed,
    NotASafe,
    /// Made by a later version of the app.
    TooNew,
    /// Already there, so it is not replaced.
    Exists,
    /// Another the app window saved it since it was opened here.
    ChangedElsewhere,
    NoSuchAccount,
    TooLong,
    /// Too little memory for the key, for example.
    System(String),
    Io(std::io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Sealed => f.write_str(t("Wrong master password")),
            Error::NotASafe => f.write_str(t("Not a password safe, or damaged")),
            Error::TooNew => f.write_str(t("Safe is from a newer version")),
            Error::Exists => f.write_str(t("A safe already exists")),
            Error::ChangedElsewhere => {
                f.write_str(t("Safe changed in another window. Lock, unlock and retry"))
            }
            Error::NoSuchAccount => f.write_str(t("Identity no longer exists")),
            Error::TooLong => f.write_str(t("Too long for the safe")),
            Error::System(e) => f.write_str(e),
            Error::Io(e) => f.write_str(&tf!("The safe file: {e}", e)),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Error {
        Error::Io(e)
    }
}

/// An open safe. Dropping it locks it.
pub struct Safe {
    path: PathBuf,
    header: Header,
    key: Key,
    /// The file as it was last read or written.
    bytes: Vec<u8>,
    accounts: Vec<Account>,
    changed: Vec<AccountId>,
}

impl fmt::Debug for Safe {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Safe(open)")
    }
}

impl Safe {
    pub fn exists(path: &Path) -> bool {
        // One that can't be looked at counts as there, so it is never written over.
        path.try_exists().unwrap_or(true)
    }

    /// Makes an empty safe. Takes about a second.
    pub fn create(path: &Path, master: &str) -> Result<Safe, Error> {
        if Safe::exists(path) {
            return Err(Error::Exists);
        }
        let header = Header::new(file::SAFE)?;
        let key = header.key(master)?;
        let mut safe = Safe {
            path: path.to_owned(),
            header,
            key,
            bytes: Vec::new(),
            accounts: Vec::new(),
            changed: Vec::new(),
        };
        let bytes = file::seal(&safe.header, &safe.key, &[])?;
        file::write(path, &bytes, true)?;
        safe.bytes = bytes;
        Ok(safe)
    }

    /// Takes about a second, whether the password is right or not.
    pub fn open(path: &Path, master: &str) -> Result<Safe, Error> {
        let bytes = file::read(path)?;
        let key = Header::read(file::SAFE, &bytes)?.key(master)?;
        Safe::unsealed(path, bytes, key)
    }

    /// Opens it with the key itself, which is quick.
    fn open_with(path: &Path, key: Key) -> Result<Safe, Error> {
        Safe::unsealed(path, file::read(path)?, key)
    }

    fn unsealed(path: &Path, bytes: Vec<u8>, key: Key) -> Result<Safe, Error> {
        let header = Header::read(file::SAFE, &bytes)?;
        let accounts = names(&file::unseal(&bytes, &key)?);
        Ok(Safe {
            path: path.to_owned(),
            header,
            key,
            bytes,
            accounts,
            changed: Vec::new(),
        })
    }

    /// Reads it again if another window saved it. [`Error::Sealed`]: with another master password.
    pub fn refresh(&mut self) -> Result<(), Error> {
        let bytes = file::read(&self.path)?;
        if bytes != self.bytes {
            let header = Header::read(file::SAFE, &bytes)?;
            let records = file::unseal(&bytes, &self.key)?;
            let changed = self.changed_in(&records);
            self.changed.extend(changed);
            self.accounts = names(&records);
            (self.header, self.bytes) = (header, bytes);
        }
        Ok(())
    }

    /// In the order of their names.
    pub fn accounts(&self) -> &[Account] {
        &self.accounts
    }

    pub fn account(&self, id: AccountId) -> Option<&Account> {
        self.accounts.iter().find(|a| a.id == id)
    }

    /// The account that signs in at a place.
    pub fn account_at(&self, place: &Place) -> Option<&Account> {
        self.accounts.iter().find(|a| a.places.contains(place))
    }

    pub fn password(&self, id: AccountId) -> Result<Zeroizing<String>, Error> {
        let records = file::unseal(&self.bytes, &self.key)?;
        let record = records.into_iter().find(|r| r.account.id == id);
        record.map(|r| r.password).ok_or(Error::NoSuchAccount)
    }

    /// Those that got another password since this was last asked, here or in another window.
    pub fn take_changed(&mut self) -> Vec<AccountId> {
        std::mem::take(&mut self.changed)
    }

    /// The accounts with another password than now.
    fn changed_in(&self, records: &[Record]) -> Vec<AccountId> {
        let old = file::unseal(&self.bytes, &self.key).unwrap_or_default();
        let differs = |new: &&Record| {
            let mut old = old.iter().filter(|o| o.account.id == new.account.id);
            old.any(|o| *o.password != *new.password)
        };
        let changed = records.iter().filter(differs);
        changed.map(|r| r.account.id).collect()
    }

    /// The account with exactly this user name and password.
    pub fn same(&self, user: &str, password: &str) -> Result<Option<AccountId>, Error> {
        let records = file::unseal(&self.bytes, &self.key)?;
        let same = |r: &&Record| r.account.user == user && *r.password == password;
        Ok(records.iter().find(same).map(|r| r.account.id))
    }

    pub fn add(&mut self, name: &str, user: &str, password: &str) -> Result<AccountId, Error> {
        let id = AccountId(u64::from_le_bytes(file::random()?));
        self.change(|records| {
            records.push(Record {
                account: Account {
                    id,
                    name: name.into(),
                    user: user.into(),
                    places: Vec::new(),
                },
                password: Zeroizing::new(password.into()),
            });
            Ok(())
        })?;
        Ok(id)
    }

    /// Without a password, it stays as it is.
    pub fn edit(
        &mut self,
        id: AccountId,
        name: &str,
        user: &str,
        password: Option<&str>,
    ) -> Result<(), Error> {
        self.change(|records| {
            let record = records.iter_mut().find(|r| r.account.id == id);
            let record = record.ok_or(Error::NoSuchAccount)?;
            record.account.name = name.into();
            record.account.user = user.into();
            if let Some(password) = password {
                record.password = Zeroizing::new(password.into());
            }
            Ok(())
        })
    }

    pub fn remove(&mut self, id: AccountId) -> Result<(), Error> {
        self.change(|records| {
            records.retain(|r| r.account.id != id);
            Ok(())
        })
    }

    /// Sets which account signs in at these places, or that none does.
    pub fn assign(&mut self, at: &[Place], id: Option<AccountId>) -> Result<(), Error> {
        self.change(|records| {
            for record in records.iter_mut() {
                // An address the host had before goes too.
                let same = |p: &Place, new: &Place| p == new || (p.host != 0 && p.host == new.host);
                let places = &mut record.account.places;
                places.retain(|p| !at.iter().any(|new| same(p, new)));
            }
            let Some(id) = id else { return Ok(()) };
            let record = records.iter_mut().find(|r| r.account.id == id);
            let record = record.ok_or(Error::NoSuchAccount)?;
            record.account.places.extend_from_slice(at);
            Ok(())
        })
    }

    /// Seals everything again with a key from another master password. Takes about two seconds.
    pub fn set_master(&mut self, old: &str, new: &str) -> Result<(), Error> {
        if !self.header.key(old)?.same(&self.key) {
            return Err(Error::Sealed);
        }
        let header = Header::new(file::SAFE)?;
        let key = header.key(new)?;
        let records = file::unseal(&self.bytes, &self.key)?;
        let bytes = file::seal(&header, &key, &records)?;
        self.store(bytes)?;
        self.header = header;
        self.key = key;
        Ok(())
    }

    /// Changes the accounts and saves. When anything fails, all is as it was.
    fn change(
        &mut self,
        f: impl FnOnce(&mut Vec<Record>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let mut records = file::unseal(&self.bytes, &self.key)?;
        f(&mut records)?;
        let bytes = file::seal(&self.header, &self.key, &records)?;
        let changed = self.changed_in(&records);
        self.store(bytes)?;
        self.changed.extend(changed);
        self.accounts = names(&records);
        Ok(())
    }

    fn store(&mut self, bytes: Vec<u8>) -> Result<(), Error> {
        if file::read(&self.path)? != self.bytes {
            return Err(Error::ChangedElsewhere);
        }
        file::write(&self.path, &bytes, false)?;
        self.bytes = bytes;
        Ok(())
    }
}

fn names(records: &[Record]) -> Vec<Account> {
    let mut accounts: Vec<Account> = records.iter().map(|r| r.account.clone()).collect();
    accounts.sort_by_key(|a| (a.name.to_lowercase(), a.id.0));
    accounts
}
