//! Making a file name from a remote peer safe to use in the chosen folder.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

static NEXT_PART: AtomicU64 = AtomicU64::new(0);

/// Linux allows 255 bytes in a name; keep to it on every platform.
const MAX_NAME: usize = 255;

fn floor_char_boundary(s: &str, mut at: usize) -> usize {
    if at >= s.len() {
        return s.len();
    }
    while at > 0 && !s.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// The last part of `name`, with unsafe bytes left out. `None` when nothing usable is left.
pub fn sanitize(name: &str) -> Option<String> {
    // Both separators, since a Linux sender may send either.
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    if base.is_empty() || base == "." || base == ".." {
        return None;
    }
    let mut out = String::new();
    for c in base.chars() {
        if c == '\0' || c.is_control() {
            return None;
        }
        #[cfg(windows)]
        match c {
            ':' | '*' | '?' | '"' | '<' | '>' | '|' => out.push('_'),
            _ => out.push(c),
        }
        #[cfg(not(windows))]
        out.push(c);
    }
    let mut out = out.trim_end_matches(['.']).to_owned();
    if out.is_empty() || out == "." || out == ".." {
        return None;
    }
    // Linux allows 255 bytes in a name; a long one is cut without breaking UTF-8.
    if out.len() > MAX_NAME {
        out.truncate(floor_char_boundary(&out, MAX_NAME));
    }
    #[cfg(windows)]
    {
        out = out.trim_end_matches([' ', '.']).to_owned();
        if out.is_empty() {
            return None;
        }
        let stem = out.split('.').next().unwrap_or("").to_ascii_uppercase();
        const RESERVED: &[&str] = &[
            "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7",
            "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
        ];
        if RESERVED.contains(&stem.as_str()) {
            out.insert(0, '_');
        }
    }
    Some(out)
}

/// `stem + suffix + ext`, cut to fit in a file name without breaking UTF-8.
fn with_suffix(stem: &str, suffix: &str, ext: &str) -> String {
    let mut out = String::with_capacity(stem.len() + suffix.len() + ext.len());
    let room = MAX_NAME.saturating_sub(suffix.len() + ext.len());
    out.push_str(&stem[..floor_char_boundary(stem, room)]);
    out.push_str(suffix);
    out.push_str(ext);
    if out.len() > MAX_NAME {
        out.truncate(floor_char_boundary(&out, MAX_NAME));
    }
    out
}

fn is_occupied(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

fn candidates<'a>(dir: &'a Path, name: &'a str) -> impl Iterator<Item = PathBuf> + 'a {
    let (stem, ext) = match name.rfind('.') {
        Some(at) if at > 0 => (&name[..at], &name[at..]),
        _ => (name, ""),
    };
    let first = std::iter::once(dir.join(name));
    let numbered =
        (1..10_000u32).map(move |n| dir.join(with_suffix(stem, &format!(" ({n})"), ext)));
    let fallback = std::iter::once_with(move || {
        let seq = NEXT_PART.fetch_add(1, Ordering::Relaxed);
        dir.join(with_suffix(
            stem,
            &format!(" ({}-{seq})", std::process::id()),
            ext,
        ))
    });
    first.chain(numbered).chain(fallback)
}

/// A free path in `dir` for `name`, adding ` (1)`, ` (2)` before its extension.
/// Uses `symlink_metadata` so dangling symlinks are treated as occupied.
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    candidates(dir, name)
        .find(|candidate| !is_occupied(candidate))
        .unwrap_or_else(|| dir.join(name))
}

/// Places a completed temporary file `part` at the first free target path in `dir`
/// without overwriting files or dangling symlinks that appeared while downloading.
///
/// Strategy by platform:
/// - Linux / macOS: atomic no-clobber rename (`renameat2(RENAME_NOREPLACE)` /
///   `renameatx_np(RENAME_EXCL)`) first so even hard-link-less filesystems (FAT/exFAT/FUSE)
///   commit atomically in O(1) without exposing partial files. Falls back to `hard_link` +
///   `remove_file`, and only as a last resort to exclusive `create_new` + copy.
/// - Other Unix: `hard_link` + `remove_file`, falling back to `create_new` + copy.
/// - Windows: `MoveFileExW(..., 0)` (no `MOVEFILE_REPLACE_EXISTING`) for atomic no-clobber move.
pub fn commit_part(part: &Path, dir: &Path, name: &str) -> io::Result<PathBuf> {
    let never = AtomicBool::new(false);
    commit_part_cancellable(part, dir, name, &never)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::Interrupted, "commit cancelled"))
}

/// Like [`commit_part`], checking `cancelled` while scanning conflicting candidates, right
/// before atomic publish, and between chunks of the copy fallback.
///
/// Returns `Ok(None)` if cancelled before atomic publication (cleaning up any partial fallback
/// target); once an atomic rename/link succeeds, returns `Ok(Some(path))`.
pub fn commit_part_cancellable(
    part: &Path,
    dir: &Path,
    name: &str,
    cancelled: &AtomicBool,
) -> io::Result<Option<PathBuf>> {
    if cancelled.load(Ordering::SeqCst) {
        return Ok(None);
    }
    #[cfg(unix)]
    {
        commit_part_unix(part, dir, name, cancelled)
    }
    #[cfg(windows)]
    {
        commit_part_windows(part, dir, name, cancelled)
    }
    #[cfg(not(any(unix, windows)))]
    {
        for candidate in candidates(dir, name) {
            if cancelled.load(Ordering::SeqCst) {
                return Ok(None);
            }
            if is_occupied(&candidate) {
                continue;
            }
            if cancelled.load(Ordering::SeqCst) {
                return Ok(None);
            }
            match std::fs::rename(part, &candidate) {
                Ok(()) => return Ok(Some(candidate)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not find a free target path",
        ))
    }
}

#[cfg(unix)]
fn commit_part_unix(
    part: &Path,
    dir: &Path,
    name: &str,
    cancelled: &AtomicBool,
) -> io::Result<Option<PathBuf>> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use rustix::fs::{CWD, RenameFlags, renameat_with};
        use rustix::io::Errno;

        let mut use_fallback = false;
        for candidate in candidates(dir, name) {
            if cancelled.load(Ordering::SeqCst) {
                return Ok(None);
            }
            if is_occupied(&candidate) {
                continue;
            }
            if cancelled.load(Ordering::SeqCst) {
                return Ok(None);
            }
            match renameat_with(CWD, part, CWD, &candidate, RenameFlags::NOREPLACE) {
                Ok(()) => return Ok(Some(candidate)),
                Err(Errno::EXIST) => continue,
                Err(e) if rename_noreplace_unsupported(e) => {
                    use_fallback = true;
                    break;
                }
                Err(e) => return Err(io::Error::from(e)),
            }
        }
        if !use_fallback {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "could not find a free target path",
            ));
        }
    }

    for candidate in candidates(dir, name) {
        if cancelled.load(Ordering::SeqCst) {
            return Ok(None);
        }
        if is_occupied(&candidate) {
            continue;
        }
        if cancelled.load(Ordering::SeqCst) {
            return Ok(None);
        }
        match std::fs::hard_link(part, &candidate) {
            Ok(()) => {
                let _ = std::fs::remove_file(part);
                return Ok(Some(candidate));
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) if hard_link_unsupported(&e) => {
                return commit_part_via_create_new(part, dir, name, cancelled);
            }
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not find a free target path",
    ))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[allow(unreachable_patterns)]
fn rename_noreplace_unsupported(e: rustix::io::Errno) -> bool {
    matches!(
        e,
        rustix::io::Errno::NOSYS
            | rustix::io::Errno::NOTSUP
            | rustix::io::Errno::OPNOTSUPP
            | rustix::io::Errno::INVAL
    )
}

#[cfg(windows)]
fn commit_part_windows(
    part: &Path,
    dir: &Path,
    name: &str,
    cancelled: &AtomicBool,
) -> io::Result<Option<PathBuf>> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS, GetLastError};
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;

    let src: Vec<u16> = part.as_os_str().encode_wide().chain(Some(0)).collect();
    for candidate in candidates(dir, name) {
        if cancelled.load(Ordering::SeqCst) {
            return Ok(None);
        }
        if is_occupied(&candidate) {
            continue;
        }
        let dst: Vec<u16> = candidate.as_os_str().encode_wide().chain(Some(0)).collect();
        if cancelled.load(Ordering::SeqCst) {
            return Ok(None);
        }
        // SAFETY: `src` and `dst` are valid NUL-terminated UTF-16 paths; dwFlags=0 forbids
        // replacing an existing target file (unlike std::fs::rename which sets
        // MOVEFILE_REPLACE_EXISTING).
        let ok = unsafe { MoveFileExW(src.as_ptr(), dst.as_ptr(), 0) };
        if ok != 0 {
            return Ok(Some(candidate));
        }
        let code = unsafe { GetLastError() };
        if code == ERROR_ALREADY_EXISTS || code == ERROR_FILE_EXISTS {
            continue;
        }
        return Err(io::Error::from_raw_os_error(code as i32));
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not find a free target path",
    ))
}

/// Fallback atomic no-clobber commit for filesystems without `renameat2(RENAME_NOREPLACE)`
/// or hard links: reserves a free target path with `create_new(true)` (`O_CREAT | O_EXCL`),
/// copies in chunks while polling `cancelled`, and removes the partial target if aborted.
#[cfg(unix)]
pub(crate) fn commit_part_via_create_new(
    part: &Path,
    dir: &Path,
    name: &str,
    cancelled: &AtomicBool,
) -> io::Result<Option<PathBuf>> {
    use std::fs::{File, OpenOptions};
    use std::io::{Read, Write};

    for candidate in candidates(dir, name) {
        if cancelled.load(Ordering::SeqCst) {
            return Ok(None);
        }
        if is_occupied(&candidate) {
            continue;
        }
        if cancelled.load(Ordering::SeqCst) {
            return Ok(None);
        }
        let mut dst = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        let copy = (|| -> io::Result<bool> {
            let mut src = File::open(part)?;
            let mut buf = [0u8; 64 * 1024];
            loop {
                if cancelled.load(Ordering::SeqCst) {
                    return Ok(false);
                }
                let n = match src.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                };
                if cancelled.load(Ordering::SeqCst) {
                    return Ok(false);
                }
                dst.write_all(&buf[..n])?;
            }
            dst.flush()?;
            Ok(!cancelled.load(Ordering::SeqCst))
        })();
        drop(dst);
        match copy {
            Ok(true) => {
                let _ = std::fs::remove_file(part);
                return Ok(Some(candidate));
            }
            Ok(false) => {
                let _ = std::fs::remove_file(&candidate);
                return Ok(None);
            }
            Err(e) => {
                let _ = std::fs::remove_file(&candidate);
                return Err(e);
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not find a free target path",
    ))
}

#[cfg(unix)]
fn hard_link_unsupported(e: &io::Error) -> bool {
    // True filesystem-not-supported errors (ENOSYS, EOPNOTSUPP/ENOTSUP, EXDEV, EMLINK,
    // plus EPERM which Linux vfat/exfat return for link(2)). Generic EACCES (13) is NOT
    // treated as unsupported so real permission errors surface directly.
    matches!(e.kind(), io::ErrorKind::Unsupported)
        || matches!(e.raw_os_error(), Some(1 | 18 | 31 | 38 | 45 | 95))
}

/// A hidden temporary path in `dir` for a download, removed until it is complete.
pub fn part_path(dir: &Path, name: &str) -> PathBuf {
    let seq = NEXT_PART.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let mut stem = name.to_owned();
    if stem.len() > 160 {
        let mut cut = 160;
        while !stem.is_char_boundary(cut) {
            cut -= 1;
        }
        stem.truncate(cut);
    }
    dir.join(format!(".{stem}.{pid}.{seq}.lux-zmodem.part"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_cannot_escape_the_folder() {
        assert_eq!(sanitize("../../.bashrc").as_deref(), Some(".bashrc"));
        assert_eq!(sanitize("a/b/c.txt").as_deref(), Some("c.txt"));
        assert_eq!(sanitize("a\\b\\c.txt").as_deref(), Some("c.txt"));
        assert_eq!(sanitize(".."), None);
        assert_eq!(sanitize("."), None);
        assert_eq!(sanitize(""), None);
        assert_eq!(sanitize("a\0b"), None);
        assert_eq!(sanitize("a\x1bb"), None);
        assert_eq!(sanitize("中文 文件.txt").as_deref(), Some("中文 文件.txt"));
    }

    #[test]
    fn conflicts_get_a_number() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), b"x").unwrap();
        assert_eq!(
            unique_path(dir.path(), "a.txt"),
            dir.path().join("a (1).txt")
        );
        std::fs::write(dir.path().join("a (1).txt"), b"x").unwrap();
        assert_eq!(
            unique_path(dir.path(), "a.txt"),
            dir.path().join("a (2).txt")
        );
        assert_eq!(unique_path(dir.path(), "b.txt"), dir.path().join("b.txt"));
    }

    #[test]
    fn commit_part_does_not_clobber_files_or_dangling_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let part = part_path(dir.path(), "a.txt");
        std::fs::write(&part, b"new").unwrap();
        // A file appears at the original name before the download finishes.
        std::fs::write(dir.path().join("a.txt"), b"existing").unwrap();
        let saved = commit_part(&part, dir.path(), "a.txt").unwrap();
        assert_eq!(saved, dir.path().join("a (1).txt"));
        assert_eq!(
            std::fs::read(dir.path().join("a.txt")).unwrap(),
            b"existing"
        );
        assert_eq!(std::fs::read(&saved).unwrap(), b"new");
        assert!(!part.exists());

        #[cfg(unix)]
        {
            let link = dir.path().join("dangling.txt");
            std::os::unix::fs::symlink(dir.path().join("missing-target"), &link).unwrap();
            let part2 = part_path(dir.path(), "dangling.txt");
            std::fs::write(&part2, b"safe").unwrap();
            let saved2 = commit_part(&part2, dir.path(), "dangling.txt").unwrap();
            assert_eq!(saved2, dir.path().join("dangling (1).txt"));
            assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
            assert_eq!(std::fs::read(&saved2).unwrap(), b"safe");
        }
    }

    #[test]
    fn commit_part_never_overwrites_under_concurrent_commits() {
        let dir = tempfile::tempdir().unwrap();
        let workers = 8usize;
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(workers));
        let mut handles = Vec::new();
        for i in 0..workers {
            let dir_path = dir.path().to_path_buf();
            let barrier = barrier.clone();
            handles.push(std::thread::spawn(move || {
                let part = part_path(&dir_path, "concurrent.bin");
                let payload = format!("commit-{i}").into_bytes();
                std::fs::write(&part, &payload).unwrap();
                barrier.wait();
                let saved = commit_part(&part, &dir_path, "concurrent.bin").unwrap();
                (saved, payload)
            }));
        }
        let mut paths = std::collections::HashSet::new();
        for handle in handles {
            let (saved, payload) = handle.join().unwrap();
            assert!(paths.insert(saved.clone()), "duplicate target {saved:?}");
            assert_eq!(std::fs::read(&saved).unwrap(), payload);
        }
        assert_eq!(paths.len(), workers);
    }

    #[cfg(unix)]
    #[test]
    fn create_new_fallback_never_overwrites_under_concurrent_commits() {
        let dir = tempfile::tempdir().unwrap();
        let workers = 8usize;
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(workers));
        let mut handles = Vec::new();
        for i in 0..workers {
            let dir_path = dir.path().to_path_buf();
            let barrier = barrier.clone();
            handles.push(std::thread::spawn(move || {
                let part = part_path(&dir_path, "race.bin");
                let payload = format!("payload-{i}").into_bytes();
                std::fs::write(&part, &payload).unwrap();
                barrier.wait();
                let never = AtomicBool::new(false);
                let saved = commit_part_via_create_new(&part, &dir_path, "race.bin", &never)
                    .unwrap()
                    .unwrap();
                (saved, payload)
            }));
        }
        let mut paths = std::collections::HashSet::new();
        for handle in handles {
            let (saved, payload) = handle.join().unwrap();
            assert!(paths.insert(saved.clone()), "duplicate target {saved:?}");
            assert_eq!(std::fs::read(&saved).unwrap(), payload);
        }
        assert_eq!(paths.len(), workers);
    }

    #[test]
    fn commit_part_cancellable_stops_before_publishing_when_cancelled() {
        let dir = tempfile::tempdir().unwrap();
        let part = part_path(dir.path(), "cancelled.bin");
        std::fs::write(&part, b"data").unwrap();
        let cancelled = AtomicBool::new(true);
        let result =
            commit_part_cancellable(&part, dir.path(), "cancelled.bin", &cancelled).unwrap();
        assert!(result.is_none());
        assert!(!dir.path().join("cancelled.bin").exists());
        #[cfg(unix)]
        {
            let fallback =
                commit_part_via_create_new(&part, dir.path(), "cancelled.bin", &cancelled).unwrap();
            assert!(fallback.is_none());
            assert!(!dir.path().join("cancelled.bin").exists());
        }
    }

    #[test]
    fn long_conflicting_names_stay_within_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let inner = dir.path();

        let plain = "a".repeat(255);
        std::fs::write(inner.join(&plain), b"x").unwrap();
        let next = unique_path(inner, &plain);
        let name = next.file_name().unwrap().to_str().unwrap();
        assert!(name.len() <= MAX_NAME, "{} bytes", name.len());
        assert!(name.ends_with(" (1)"), "{name}");

        let with_ext = format!("{}.txt", "a".repeat(250));
        assert!(with_ext.len() <= MAX_NAME);
        std::fs::write(inner.join(&with_ext), b"x").unwrap();
        let next = unique_path(inner, &with_ext);
        let name = next.file_name().unwrap().to_str().unwrap();
        assert!(name.len() <= MAX_NAME, "{} bytes", name.len());
        assert!(name.ends_with(" (1).txt"), "{name}");

        let unicode = "中".repeat(85);
        assert!(unicode.len() <= MAX_NAME && unicode.len() > MAX_NAME - 4);
        std::fs::write(inner.join(&unicode), b"x").unwrap();
        let next = unique_path(inner, &unicode);
        let name = next.file_name().unwrap().to_str().unwrap();
        assert!(name.len() <= MAX_NAME, "{} bytes", name.len());
        assert!(name.ends_with(" (1)"), "{name}");
    }
}
