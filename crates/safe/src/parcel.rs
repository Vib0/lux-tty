//! Accounts on their way to another computer, in a file sealed like the safe, with a password of
//! its own. The app's text goes in with them, so the file does not even say which hosts there are.

use std::fmt;

use zeroize::Zeroizing;

use crate::file::{self, Header, Record};
use crate::{Account, Error, Place, Safe};

/// What such a file has in it. The passwords are wiped when it is dropped.
pub struct Parcel {
    text: Zeroizing<String>,
    records: Vec<Record>,
    left_out: usize,
}

/// More accounts and places than anyone has. A safe with too many could not be saved any more.
const MOST: usize = 20_000;
/// The longest password taken, in bytes.
const LONGEST: usize = 1024;

impl fmt::Debug for Parcel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Parcel(open)")
    }
}

/// How the accounts of a parcel compare to those in a safe.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub new: usize,
    /// There, but with another password, user or name.
    pub other: usize,
    pub same: usize,
}

impl Parcel {
    /// Whether a file is one, going by how it begins.
    pub fn is_one(bytes: &[u8]) -> bool {
        bytes.starts_with(file::SETUP)
    }

    /// Takes about a second.
    pub fn seal(&self, password: &str) -> Result<Vec<u8>, Error> {
        let header = Header::new(file::SETUP)?;
        let key = header.key(password)?;
        file::seal_setup(&header, &key, &self.text, &self.records)
    }

    /// Takes about a second, whether the password is right or not. Accounts with a name, user or
    /// address that is not `fine` are left out.
    pub fn open(
        bytes: &[u8],
        password: &str,
        fine: impl Fn(&str) -> bool,
    ) -> Result<Parcel, Error> {
        let key = Header::read(file::SETUP, bytes)?.key(password)?;
        let (text, mut records) = file::unseal_setup(bytes, &key)?;
        let places = records.iter().map(|r| r.account.places.len());
        if records.len() + places.sum::<usize>() > MOST {
            return Err(Error::TooLong);
        }
        let all = records.len();
        records.retain(|r| {
            let Account {
                name, user, places, ..
            } = &r.account;
            let words = [name, user].into_iter();
            r.password.len() <= LONGEST
                && words
                    .chain(places.iter().map(|p| &p.address))
                    .all(|w| fine(w))
        });
        Ok(Parcel {
            text,
            left_out: all - records.len(),
            records,
        })
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// How many accounts were not taken from the file.
    pub fn left_out(&self) -> usize {
        self.left_out
    }

    /// How many accounts there are.
    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
}

/// Where the account is that `new` stands for: the same one, or one that is called the same.
fn find(records: &[Record], new: &Account) -> Option<usize> {
    let same = records.iter().position(|r| r.account.id == new.id);
    same.or_else(|| {
        let called = |r: &Record| r.account.name == new.name && r.account.user == new.user;
        records.iter().position(called)
    })
}

fn is_same(a: &Record, b: &Record) -> bool {
    a.account.name == b.account.name && a.account.user == b.account.user && a.password == b.password
}

impl Safe {
    /// All accounts and `text`, to be sealed with another password.
    pub fn pack(&self, text: String) -> Result<Parcel, Error> {
        Ok(Parcel {
            text: Zeroizing::new(text),
            records: file::unseal(&self.bytes, &self.key)?,
            left_out: 0,
        })
    }

    pub fn compare(&self, parcel: &Parcel) -> Result<Counts, Error> {
        let mine = file::unseal(&self.bytes, &self.key)?;
        let mut counts = Counts::default();
        for record in &parcel.records {
            match find(&mine, &record.account) {
                None => counts.new += 1,
                Some(at) if is_same(&mine[at], record) => counts.same += 1,
                Some(_) => counts.other += 1,
            }
        }
        Ok(counts)
    }

    /// Adds the accounts of a parcel. Those that are here but differ stay as they are, unless
    /// `replace` is set. `place` says where a place of the parcel is on this computer. Returns the
    /// places that have an account now because of this.
    ///
    /// An account that stays as it is gets no places either: whoever made the file could have named
    /// a server of theirs, which would then be sent the password that is here.
    pub fn unpack(
        &mut self,
        parcel: &Parcel,
        replace: bool,
        place: impl Fn(&Place) -> Option<Place>,
    ) -> Result<Vec<Place>, Error> {
        let mut given = Vec::new();
        self.change(|records| {
            for new in &parcel.records {
                let at = match find(records, &new.account) {
                    Some(at) if is_same(&records[at], new) => at,
                    Some(at) if replace => {
                        records[at].account.name.clone_from(&new.account.name);
                        records[at].account.user.clone_from(&new.account.user);
                        records[at].password.clone_from(&new.password);
                        at
                    }
                    Some(_) => continue,
                    None => {
                        records.push(Record {
                            account: Account {
                                places: Vec::new(),
                                ..new.account.clone()
                            },
                            password: new.password.clone(),
                        });
                        records.len() - 1
                    }
                };
                for to in new.account.places.iter().filter_map(&place) {
                    let mut others = records.iter().enumerate().filter(|(i, _)| *i != at);
                    let taken = others.any(|(_, r)| r.account.places.contains(&to));
                    if taken && !replace {
                        continue;
                    }
                    for record in records.iter_mut() {
                        record.account.places.retain(|p| *p != to);
                    }
                    records[at].account.places.push(to.clone());
                    given.push(to);
                }
            }
            Ok(())
        })?;
        Ok(given)
    }
}
