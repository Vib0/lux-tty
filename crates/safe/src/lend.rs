//! Lends a password to Windows' own Remote Desktop, which takes one only from the credential store
//! of Windows. It is there for the moments a connection needs to start, as the kind that Windows
//! hands to its own sign-in but to no program that asks, and never past the end of the session.

use tty_lang::t;
use zeroize::Zeroizing;

use crate::Error;

/// A password in Windows' store. Dropping it takes the password out again.
#[must_use]
pub struct Lent {
    #[cfg_attr(not(windows), allow(dead_code))]
    target: String,
    #[cfg_attr(not(windows), allow(dead_code))]
    note: String,
}

impl Drop for Lent {
    fn drop(&mut self) {
        #[cfg(windows)]
        store::take_back(&self.target, &self.note);
    }
}

/// Begins the note on every password of ours, so that nobody else's is ever touched.
#[cfg_attr(not(windows), allow(dead_code))]
const NOTE: &str = "Lent by the password safe ";

/// Lends the password for the remote desktop at `address`. `None` when Windows has one of the
/// user's own for it, which stays as it is.
pub fn lend(address: &str, user: &str, password: &str) -> Result<Option<Lent>, Error> {
    // Windows would hand it to every computer that fits.
    if address.contains(['*', '?']) {
        return Err(Error::System(t("Invalid address").into()));
    }
    let target = format!("TERMSRV/{address}");
    let note = format!("{NOTE}{:016x}", u64::from_le_bytes(crate::file::random()?));
    let user = full_name(address, user);
    #[cfg(windows)]
    {
        let mut secret: Zeroizing<Vec<u16>> = Zeroizing::new(Vec::with_capacity(password.len()));
        secret.extend(password.encode_utf16());
        Ok(store::put(&target, &user, &secret, &note)?.then_some(Lent { target, note }))
    }
    #[cfg(not(windows))]
    {
        let _ = (target, note, user, Zeroizing::new(password.to_owned()));
        Err(Error::System(
            t("Passwords can be lent on Windows only").into(),
        ))
    }
}

/// Takes back what an earlier run could not, because it was ended.
pub fn take_all_back() {
    #[cfg(windows)]
    store::take_all_back();
}

/// The store wants to know whose user it is. Without a domain, it is one of that computer.
fn full_name(address: &str, user: &str) -> String {
    match user.contains(['\\', '@']) {
        true => user.to_owned(),
        false => format!("{address}\\{user}"),
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod store {
    use std::ptr::null_mut;

    use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, GetLastError};
    use windows_sys::Win32::Security::Credentials::{
        CRED_PERSIST_SESSION, CRED_TYPE_DOMAIN_PASSWORD, CREDENTIALW, CredDeleteW, CredEnumerateW,
        CredFree, CredReadW, CredWriteW,
    };

    use super::NOTE;
    use crate::Error;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    /// # Safety
    /// `at` is null or a zero-terminated text.
    unsafe fn text(at: *const u16) -> String {
        if at.is_null() {
            return String::new();
        }
        // SAFETY: the text ends with a zero, so everything before it can be read.
        unsafe {
            let long = (0..).take_while(|i| *at.add(*i) != 0).count();
            String::from_utf16_lossy(std::slice::from_raw_parts(at, long))
        }
    }

    fn failed() -> Error {
        Error::System(tty_lang::tf!(
            "Windows did not take the password. {e}",
            e = std::io::Error::last_os_error()
        ))
    }

    /// The note on what is kept for `target`, if anything is.
    fn note_on(target: &str) -> Result<Option<String>, Error> {
        let mut found = null_mut();
        // SAFETY: the answer is read before it is freed, once.
        unsafe {
            if CredReadW(
                wide(target).as_ptr(),
                CRED_TYPE_DOMAIN_PASSWORD,
                0,
                &mut found,
            ) == 0
            {
                return match GetLastError() {
                    ERROR_NOT_FOUND => Ok(None),
                    _ => Err(failed()),
                };
            }
            let note = text((*found).Comment);
            CredFree(found.cast());
            Ok(Some(note))
        }
    }

    /// False when there is one that is not ours.
    pub fn put(target: &str, user: &str, secret: &[u16], note: &str) -> Result<bool, Error> {
        if note_on(target)?.is_some_and(|note| !note.starts_with(NOTE)) {
            return Ok(false);
        }
        let (mut target, mut user, mut note) = (wide(target), wide(user), wide(note));
        let entry = CREDENTIALW {
            Type: CRED_TYPE_DOMAIN_PASSWORD,
            TargetName: target.as_mut_ptr(),
            Comment: note.as_mut_ptr(),
            CredentialBlobSize: size_of_val(secret) as u32,
            CredentialBlob: secret.as_ptr().cast_mut().cast(),
            Persist: CRED_PERSIST_SESSION,
            UserName: user.as_mut_ptr(),
            ..Default::default()
        };
        // SAFETY: every pointer in the entry outlives the call, which only reads them.
        match unsafe { CredWriteW(&entry, 0) } {
            0 => Err(failed()),
            _ => Ok(true),
        }
    }

    fn delete(target: &str) {
        // SAFETY: a plain call with a zero-terminated text.
        unsafe { CredDeleteW(wide(target).as_ptr(), CRED_TYPE_DOMAIN_PASSWORD, 0) };
    }

    pub fn take_back(target: &str, note: &str) {
        if note_on(target).is_ok_and(|found| found.as_deref() == Some(note)) {
            delete(target);
        }
    }

    pub fn take_all_back() {
        let (mut count, mut all) = (0, null_mut());
        let mut ours = Vec::new();
        // SAFETY: the answer is a list of `count` entries, read before it is freed, once.
        unsafe {
            if CredEnumerateW(wide("TERMSRV/*").as_ptr(), 0, &mut count, &mut all) == 0 {
                return;
            }
            for entry in std::slice::from_raw_parts(all, count as usize) {
                if text((**entry).Comment).starts_with(NOTE) {
                    ours.push(text((**entry).TargetName));
                }
            }
            CredFree(all.cast());
        }
        for target in ours {
            // The list calls them "Domain:target=TERMSRV/…".
            delete(
                target
                    .rsplit_once("target=")
                    .map_or(&target, |(_, name)| name),
            );
        }
    }

    #[cfg(test)]
    pub mod look {
        use super::*;

        /// The user and the size of the password, as any program can read them.
        pub fn see(target: &str) -> Option<(String, u32)> {
            let mut found = null_mut();
            // SAFETY: as in `note_on`.
            unsafe {
                if CredReadW(
                    wide(target).as_ptr(),
                    CRED_TYPE_DOMAIN_PASSWORD,
                    0,
                    &mut found,
                ) == 0
                {
                    return None;
                }
                let seen = (text((*found).UserName), (*found).CredentialBlobSize);
                CredFree(found.cast());
                Some(seen)
            }
        }

        pub fn put_other(target: &str) {
            put(target, "other\\user", &[0x78], "the user's own").unwrap();
        }

        pub fn remove(target: &str) {
            delete(target);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_user_belongs_to_a_domain_or_that_computer() {
        assert_eq!(full_name("10.0.0.5", "admin"), "10.0.0.5\\admin");
        assert_eq!(full_name("pc", "WORK\\anna"), "WORK\\anna");
        assert_eq!(full_name("pc", "anna@work.example"), "anna@work.example");
    }

    #[test]
    fn a_password_is_for_one_computer() {
        assert!(lend("*", "a", "b").is_err());
        assert!(lend("*.example", "a", "b").is_err());
    }

    /// In the real store of Windows, with addresses nobody has.
    #[cfg(windows)]
    #[test]
    fn a_password_is_lent_and_taken_back() {
        use store::look::{put_other, remove, see};
        let at = |name: &str| format!("TERMSRV/{name}");

        let lent = lend("lux-test-1.invalid", "admin", "secret")
            .unwrap()
            .unwrap();
        // The size of what another program gets to read is 0: Windows keeps the password back.
        let seen = see(&at("lux-test-1.invalid"));
        assert_eq!(seen, Some(("lux-test-1.invalid\\admin".into(), 0)));
        // Lent again before it was taken back: the first one leaves the second alone.
        let again = lend("lux-test-1.invalid", "admin", "secret")
            .unwrap()
            .unwrap();
        drop(lent);
        assert!(see(&at("lux-test-1.invalid")).is_some());
        drop(again);
        assert_eq!(see(&at("lux-test-1.invalid")), None);

        put_other(&at("lux-test-2.invalid"));
        assert!(lend("lux-test-2.invalid", "a", "b").unwrap().is_none());
        std::mem::forget(lend("lux-test-3.invalid", "a", "b").unwrap());
        take_all_back();
        assert_eq!(see(&at("lux-test-3.invalid")), None);
        assert!(see(&at("lux-test-2.invalid")).is_some());
        remove(&at("lux-test-2.invalid"));
    }
}
