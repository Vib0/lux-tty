//! A copy that the installer put there (`installer/lux.iss`) is in Windows' list of installed apps, with its
//! version. An update changes the program only, so the list is told here.

use std::path::Path;

/// The installer's `AppId`, under which Inno Setup lists it.
#[cfg(windows)]
const ENTRY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{DA0928B8-B317-4DB8-BD54-CFDD50003356}_is1";

/// Writes `version` into the list of installed apps, if `program` is the one that is listed there. A portable
/// copy changes nothing. A failure is left at that: only the list would show an older version.
#[cfg(windows)]
pub fn note_version(program: &Path, version: &str) {
    note_in(ENTRY, program, version);
}

#[cfg(not(windows))]
pub fn note_version(_program: &Path, _version: &str) {}

#[cfg(windows)]
fn note_in(entry: &str, program: &Path, version: &str) {
    use std::ptr::null_mut;

    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegGetValueW, RegSetKeyValueW,
    };

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    let key = wide(entry);
    let read = |name: &str| {
        let mut text = [0u16; 1024];
        let mut bytes = size_of_val(&text) as u32;
        // SAFETY: the names end in a zero, and `bytes` is the size of `text`, which RegGetValueW keeps to.
        let code = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                wide(name).as_ptr(),
                RRF_RT_REG_SZ,
                null_mut(),
                text.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        let end = text.iter().position(|&c| c == 0)?;
        (code == 0).then(|| String::from_utf16_lossy(&text[..end]))
    };

    let (Some(folder), Some(listed)) = (program.parent(), read("InstallLocation")) else {
        return;
    };
    // The same folder, however each of the two writes it.
    let same = match (folder.canonicalize(), Path::new(&listed).canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    };
    if !same || read("DisplayVersion").as_deref() == Some(version) {
        return;
    }
    let value = wide(version);
    // SAFETY: the names and the value end in a zero, and the size is that of the value.
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            wide("DisplayVersion").as_ptr(),
            REG_SZ,
            value.as_ptr().cast(),
            (value.len() * 2) as u32,
        );
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::process::Command;

    use super::*;

    #[test]
    fn only_the_listed_copy_changes_the_list() {
        let dir = tempfile::tempdir().unwrap();
        let entry = format!(r"Software\tty-update-test-{}", std::process::id());
        let full = format!(r"HKCU\{entry}");
        let reg = |args: &[&str]| Command::new("reg").args(args).output().unwrap();
        let folder = format!(r"{}\", dir.path().display());
        for (name, value) in [
            ("InstallLocation", folder.as_str()),
            ("DisplayVersion", "1.0.0"),
        ] {
            reg(&["add", &full, "/v", name, "/d", value, "/f"]);
        }
        let listed = || {
            String::from_utf8_lossy(&reg(&["query", &full, "/v", "DisplayVersion"]).stdout)
                .into_owned()
        };

        let elsewhere = tempfile::tempdir().unwrap();
        note_in(&entry, &elsewhere.path().join("Lux.exe"), "2.0.0");
        assert!(listed().contains("1.0.0"));
        note_in(&entry, &dir.path().join("Lux.exe"), "2.0.0-alpha.3");
        assert!(listed().contains("2.0.0-alpha.3"));
        reg(&["delete", &full, "/f"]);
        // Not listed at all.
        note_in(&entry, &dir.path().join("Lux.exe"), "3.0.0");
        assert!(!reg(&["query", &full]).status.success());
    }
}
