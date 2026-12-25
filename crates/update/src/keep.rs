//! Keeping something secret on this computer, for this Windows account only.

use zeroize::Zeroizing;

/// Encrypts for this Windows account on this PC, with Windows' own data protection (DPAPI).
#[cfg(windows)]
pub fn protect(bytes: &[u8]) -> std::io::Result<Vec<u8>> {
    dpapi::call(bytes, true).map(|sealed| sealed.to_vec())
}

#[cfg(windows)]
pub fn unprotect(bytes: &[u8]) -> std::io::Result<Zeroizing<Vec<u8>>> {
    dpapi::call(bytes, false)
}

#[cfg(not(windows))]
pub fn protect(_: &[u8]) -> std::io::Result<Vec<u8>> {
    Err(std::io::ErrorKind::Unsupported.into())
}

#[cfg(not(windows))]
pub fn unprotect(_: &[u8]) -> std::io::Result<Zeroizing<Vec<u8>>> {
    Err(std::io::ErrorKind::Unsupported.into())
}

#[cfg(windows)]
mod dpapi {
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };
    use zeroize::{Zeroize, Zeroizing};

    pub fn call(bytes: &[u8], seal: bool) -> std::io::Result<Zeroizing<Vec<u8>>> {
        let size = u32::try_from(bytes.len()).map_err(std::io::Error::other)?;
        let input = CRYPT_INTEGER_BLOB {
            cbData: size,
            pbData: bytes.as_ptr().cast_mut(),
        };
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: null_mut(),
        };
        let flags = CRYPTPROTECT_UI_FORBIDDEN;
        // SAFETY: the input is only read. The output is the system's own allocation, copied within
        // its size, wiped, and freed once.
        unsafe {
            let done = match seal {
                true => {
                    CryptProtectData(&input, null(), null(), null(), null(), flags, &mut output)
                }
                false => CryptUnprotectData(
                    &input,
                    null_mut(),
                    null(),
                    null(),
                    null(),
                    flags,
                    &mut output,
                ),
            };
            if done == 0 {
                return Err(std::io::Error::last_os_error());
            }
            let result = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
            let copy = Zeroizing::new(result.to_vec());
            result.zeroize();
            LocalFree(output.pbData.cast());
            Ok(copy)
        }
    }
}
