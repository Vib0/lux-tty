//! The X server's files, which are part of the program, and their place on the disk.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::{fs, process};

use flate2::read::GzDecoder;

/// Empty when the program was built without.
pub static BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/x11.tar.gz"));

/// Makes sure that the files in `bundle` are in a folder of their own in `home`, just as they
/// should be, and returns that folder. Folders of other versions go, unless they are in use.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn unpack(bundle: &[u8], home: &Path) -> io::Result<PathBuf> {
    // Only a name. That the files are right is checked one by one.
    let mut name = DefaultHasher::new();
    bundle.hash(&mut name);
    let name = format!("{:016x}", name.finish());
    let root = home.join(&name);
    fs::create_dir_all(home)?;
    for old in fs::read_dir(home)?.flatten() {
        if old.file_name() != name.as_str() && old.file_name() != crate::place::RUNNING {
            // Windows keeps programs that run. What is left of the folder goes another time.
            let _ = fs::remove_dir_all(old.path());
        }
    }
    let mut files = tar::Archive::new(GzDecoder::new(bundle));
    for file in files.entries()? {
        let mut file = file?;
        let path = file.path()?.into_owned();
        if !path
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
        {
            return Err(io::Error::other("a file that belongs elsewhere"));
        }
        let path = root.join(path);
        if file.header().entry_type().is_dir() {
            fs::create_dir_all(&path)?;
            continue;
        }
        if !file.header().entry_type().is_file() {
            return Err(io::Error::other("neither a file nor a folder"));
        }
        let mut wanted = Vec::new();
        file.read_to_end(&mut wanted)?;
        if fs::read(&path).is_ok_and(|there| there == wanted) {
            continue;
        }
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        // In one step, for another Lux that starts at the same time.
        let new = path.with_extension(format!("{}.new", process::id()));
        fs::write(&new, &wanted)?;
        fs::rename(&new, &path)?;
    }
    Ok(root)
}

#[cfg(test)]
mod tests {
    use flate2::{Compression, write::GzEncoder};

    use super::*;

    fn bundle(files: &[(&str, &str)]) -> Vec<u8> {
        let mut tar = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        for (name, text) in files {
            let mut header = tar::Header::new_gnu();
            header.as_gnu_mut().unwrap().name[..name.len()].copy_from_slice(name.as_bytes());
            header.set_size(text.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            tar.append(&header, text.as_bytes()).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn files_are_put_right_and_old_versions_go() {
        let dir = tempfile::tempdir().unwrap();
        let old = unpack(&bundle(&[("bin/a.exe", "one")]), dir.path()).unwrap();
        let new = bundle(&[("bin/a.exe", "two"), ("etc/b", "b")]);
        let running = dir.path().join(crate::place::RUNNING);
        fs::create_dir(&running).unwrap();
        let root = unpack(&new, dir.path()).unwrap();
        assert!(!old.exists() && running.exists());
        fs::write(root.join("bin/a.exe"), "something else").unwrap();
        fs::remove_file(root.join("etc/b")).unwrap();
        assert_eq!(unpack(&new, dir.path()).unwrap(), root);
        assert_eq!(fs::read_to_string(root.join("bin/a.exe")).unwrap(), "two");
        assert_eq!(fs::read_to_string(root.join("etc/b")).unwrap(), "b");
        assert_eq!(fs::read_dir(root.join("bin")).unwrap().count(), 1);
    }

    #[test]
    fn nothing_is_written_outside() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        assert!(unpack(&bundle(&[("../../out", "x")]), &home).is_err());
        assert!(unpack(&bundle(&[("/out", "x")]), &home).is_err());
        assert!(!dir.path().join("out").exists());
    }
}
