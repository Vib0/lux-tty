//! Blocking file I/O executor for ZMODEM transfers.
//!
//! [`crate::Host`] never touches the filesystem directly; it emits [`IoRequest`] values and
//! accepts [`IoResponse`] values. In `tty-session`, [`DiskIo`] runs on a dedicated OS thread
//! behind bounded channels so a hung network filesystem (NFS/SSHFS/USB) cannot block the
//! terminal loop, `Ctrl+C`, or the idle timeout.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tty_lang::t;

use crate::{Host, name};

/// A validated local file queued for upload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UploadEntry {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
    pub mtime: u64,
    pub mode: u32,
}

/// A filesystem operation requested by [`Host`].
#[derive(Debug)]
pub enum IoRequest {
    CheckDir {
        dir: PathBuf,
    },
    CreatePart {
        part: PathBuf,
    },
    WritePart {
        data: Vec<u8>,
    },
    CommitPart {
        dir: PathBuf,
        name: String,
        part: PathBuf,
    },
    /// Publish a finished download at an exact path chosen by the user (overwrites).
    CommitTarget {
        part: PathBuf,
        target: PathBuf,
    },
    /// Shorten the open partial download before committing (strips XMODEM padding).
    TrimPart {
        len: u64,
    },
    AbortDownload,
    PrepareUploads {
        paths: Vec<PathBuf>,
    },
    OpenUpload {
        path: PathBuf,
    },
    ReadUpload {
        offset: u64,
        len: usize,
    },
    CloseUpload,
}

/// The result of an [`IoRequest`], fed back into [`Host::handle_io_response`].
#[derive(Debug)]
pub enum IoResponse {
    DirChecked {
        dir: PathBuf,
        ok: bool,
    },
    PartCreated(Result<(), String>),
    PartWritten(Result<usize, String>),
    PartCommitted(Result<PathBuf, String>),
    PartTrimmed(Result<(), String>),
    UploadsPrepared {
        files: Vec<UploadEntry>,
        skipped: Vec<(String, String)>,
        too_large: bool,
    },
    UploadOpened(Result<(), String>),
    UploadRead {
        offset: u64,
        result: Result<Vec<u8>, String>,
    },
}

/// Executes [`IoRequest`] operations sequentially on real files and cleans up any
/// unfinished `.part` file when dropped or when the shared cancellation flag is set.
#[derive(Default)]
pub struct DiskIo {
    recv: Option<(PathBuf, File)>,
    send: Option<(File, u64)>,
    cancelled: Arc<AtomicBool>,
}

impl DiskIo {
    pub fn new() -> DiskIo {
        DiskIo::default()
    }

    /// Creates an executor linked to a [`Host`]'s cancellation flag so queued commits are
    /// aborted even if cancellation happened after the request was dispatched.
    pub fn with_cancel(cancelled: Arc<AtomicBool>) -> DiskIo {
        DiskIo {
            recv: None,
            send: None,
            cancelled,
        }
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Executes one request. Cleanup requests (`AbortDownload`, `CloseUpload`) and
    /// requests aborted by the shared cancellation flag return `None`.
    pub fn execute(&mut self, req: IoRequest) -> Option<IoResponse> {
        match req {
            IoRequest::CheckDir { dir } => {
                if self.is_cancelled() {
                    return None;
                }
                let ok = dir.is_dir();
                Some(IoResponse::DirChecked { dir, ok })
            }
            IoRequest::CreatePart { part } => {
                if self.is_cancelled() {
                    self.cleanup_recv();
                    return None;
                }
                self.cleanup_recv();
                let res = OpenOptions::new().write(true).create_new(true).open(&part);
                match res {
                    Ok(file) => {
                        self.recv = Some((part, file));
                        Some(IoResponse::PartCreated(Ok(())))
                    }
                    Err(e) => Some(IoResponse::PartCreated(Err(format!(
                        "{}: {e}",
                        t("Could not create the downloaded file")
                    )))),
                }
            }
            IoRequest::WritePart { data } => {
                if self.is_cancelled() {
                    self.cleanup_recv();
                    return None;
                }
                let Some((_, file)) = &mut self.recv else {
                    return Some(IoResponse::PartWritten(Err(t(
                        "Could not write the downloaded file",
                    )
                    .into())));
                };
                match file.write_all(&data) {
                    Ok(()) => Some(IoResponse::PartWritten(Ok(data.len()))),
                    Err(e) => {
                        self.cleanup_recv();
                        Some(IoResponse::PartWritten(Err(format!(
                            "{}: {e}",
                            t("Could not write the downloaded file")
                        ))))
                    }
                }
            }
            IoRequest::CommitPart { dir, name, part } => {
                if self.is_cancelled() {
                    self.cleanup_recv();
                    let _ = std::fs::remove_file(&part);
                    return None;
                }
                let Some((open_part, mut file)) = self.recv.take() else {
                    let _ = std::fs::remove_file(&part);
                    return Some(IoResponse::PartCommitted(Err(t(
                        "Could not save the downloaded file",
                    )
                    .into())));
                };
                if let Err(e) = file.flush() {
                    drop(file);
                    let _ = std::fs::remove_file(&open_part);
                    return Some(IoResponse::PartCommitted(Err(format!(
                        "{}: {e}",
                        t("Could not write the downloaded file")
                    ))));
                }
                drop(file);
                // Re-check cancellation right before publishing the target file.
                if self.is_cancelled() {
                    let _ = std::fs::remove_file(&open_part);
                    return None;
                }
                match name::commit_part_cancellable(&open_part, &dir, &name, &self.cancelled) {
                    Ok(Some(target)) => Some(IoResponse::PartCommitted(Ok(target))),
                    Ok(None) => {
                        let _ = std::fs::remove_file(&open_part);
                        None
                    }
                    Err(e) => {
                        let _ = std::fs::remove_file(&open_part);
                        Some(IoResponse::PartCommitted(Err(format!(
                            "{}: {e}",
                            t("Could not save the downloaded file")
                        ))))
                    }
                }
            }
            IoRequest::CommitTarget { part, target } => {
                if self.is_cancelled() {
                    self.cleanup_recv();
                    let _ = std::fs::remove_file(&part);
                    return None;
                }
                let Some((open_part, mut file)) = self.recv.take() else {
                    let _ = std::fs::remove_file(&part);
                    return Some(IoResponse::PartCommitted(Err(t(
                        "Could not save the downloaded file",
                    )
                    .into())));
                };
                if let Err(e) = file.flush() {
                    drop(file);
                    let _ = std::fs::remove_file(&open_part);
                    return Some(IoResponse::PartCommitted(Err(format!(
                        "{}: {e}",
                        t("Could not write the downloaded file")
                    ))));
                }
                drop(file);
                if self.is_cancelled() {
                    let _ = std::fs::remove_file(&open_part);
                    return None;
                }
                match std::fs::rename(&open_part, &target) {
                    Ok(()) => Some(IoResponse::PartCommitted(Ok(target))),
                    Err(e) => {
                        let _ = std::fs::remove_file(&open_part);
                        Some(IoResponse::PartCommitted(Err(format!(
                            "{}: {e}",
                            t("Could not save the downloaded file")
                        ))))
                    }
                }
            }
            IoRequest::TrimPart { len } => {
                if self.is_cancelled() {
                    self.cleanup_recv();
                    return None;
                }
                let Some((_, file)) = &mut self.recv else {
                    return Some(IoResponse::PartTrimmed(Err(t(
                        "Could not write the downloaded file",
                    )
                    .into())));
                };
                match file.set_len(len) {
                    Ok(()) => Some(IoResponse::PartTrimmed(Ok(()))),
                    Err(e) => {
                        self.cleanup_recv();
                        Some(IoResponse::PartTrimmed(Err(format!(
                            "{}: {e}",
                            t("Could not write the downloaded file")
                        ))))
                    }
                }
            }
            IoRequest::AbortDownload => {
                self.cleanup_recv();
                None
            }
            IoRequest::PrepareUploads { paths } => {
                let mut files = Vec::new();
                let mut skipped = Vec::new();
                let mut too_large = false;
                for path in paths {
                    let label = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .map(str::to_owned)
                        .unwrap_or_else(|| path.display().to_string());
                    let meta = match std::fs::metadata(&path) {
                        Ok(meta) => meta,
                        Err(e) => {
                            skipped.push((label, e.to_string()));
                            continue;
                        }
                    };
                    if !meta.is_file() {
                        skipped.push((label, t("Not a regular file").into()));
                        continue;
                    }
                    let size = meta.len();
                    if size >= 1 << 32 {
                        too_large = true;
                        break;
                    }
                    let name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .and_then(name::sanitize)
                        .unwrap_or_else(|| "file".into());
                    files.push(UploadEntry {
                        path,
                        name,
                        size,
                        mtime: mtime_of(&meta),
                        mode: mode_of(&meta),
                    });
                }
                Some(IoResponse::UploadsPrepared {
                    files,
                    skipped,
                    too_large,
                })
            }
            IoRequest::OpenUpload { path } => {
                self.send = None;
                match File::open(&path) {
                    Ok(file) => {
                        self.send = Some((file, 0));
                        Some(IoResponse::UploadOpened(Ok(())))
                    }
                    Err(e) => Some(IoResponse::UploadOpened(Err(format!(
                        "{}: {e}",
                        t("Could not read the file")
                    )))),
                }
            }
            IoRequest::ReadUpload { offset, len } => {
                let Some((file, cur)) = &mut self.send else {
                    return Some(IoResponse::UploadRead {
                        offset,
                        result: Err(t("Could not read the file").into()),
                    });
                };
                if *cur != offset {
                    if let Err(e) = file.seek(SeekFrom::Start(offset)) {
                        return Some(IoResponse::UploadRead {
                            offset,
                            result: Err(format!("{}: {e}", t("Could not read the file"))),
                        });
                    }
                    *cur = offset;
                }
                let mut data = vec![0u8; len];
                let mut got = 0;
                while got < len {
                    match file.read(&mut data[got..]) {
                        Ok(0) => break,
                        Ok(n) => got += n,
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(e) => {
                            return Some(IoResponse::UploadRead {
                                offset,
                                result: Err(format!("{}: {e}", t("Could not read the file"))),
                            });
                        }
                    }
                }
                *cur += got as u64;
                if got < len {
                    return Some(IoResponse::UploadRead {
                        offset,
                        result: Err(format!(
                            "{}: {}",
                            t("Could not read the file"),
                            t("The file ended before its expected size")
                        )),
                    });
                }
                Some(IoResponse::UploadRead {
                    offset,
                    result: Ok(data),
                })
            }
            IoRequest::CloseUpload => {
                self.send = None;
                None
            }
        }
    }

    /// Synchronously drains all pending [`IoRequest`] items from `host`. Intended for tests
    /// and fuzzers; production code runs [`DiskIo`] on a separate I/O thread.
    pub fn drive_sync(&mut self, host: &mut Host, now: std::time::Instant) {
        self.cancelled = host.cancel_flag();
        loop {
            host.pump(now, host.pump_budget());
            let reqs = host.take_io_requests();
            if reqs.is_empty() {
                break;
            }
            for req in reqs {
                if let Some(resp) = self.execute(req) {
                    host.handle_io_response(resp, now);
                }
            }
        }
    }

    fn cleanup_recv(&mut self) {
        if let Some((part, file)) = self.recv.take() {
            drop(file);
            let _ = std::fs::remove_file(&part);
        }
    }
}

impl Drop for DiskIo {
    fn drop(&mut self) {
        self.cleanup_recv();
    }
}

#[cfg(unix)]
fn mtime_of(meta: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    meta.mtime().max(0) as u64
}

#[cfg(not(unix))]
fn mtime_of(meta: &std::fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}

#[cfg(unix)]
fn mode_of(meta: &std::fs::Metadata) -> u32 {
    use std::os::unix::fs::MetadataExt;
    meta.mode() & 0o7777
}

#[cfg(not(unix))]
fn mode_of(_meta: &std::fs::Metadata) -> u32 {
    0o644
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trim_part_respects_cancellation_and_removes_part() {
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("trim.part");
        let cancel = Arc::new(AtomicBool::new(false));
        let mut io = DiskIo::with_cancel(cancel.clone());
        assert!(
            io.execute(IoRequest::CreatePart { part: part.clone() })
                .is_some()
        );
        assert!(
            io.execute(IoRequest::WritePart {
                data: b"abc".to_vec()
            })
            .is_some()
        );
        cancel.store(true, Ordering::SeqCst);
        assert!(io.execute(IoRequest::TrimPart { len: 1 }).is_none());
        assert!(
            !part.exists(),
            "cancelled trim must clean up the partial file"
        );
    }

    #[test]
    fn commit_target_respects_cancellation_and_preserves_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("existing.bin");
        std::fs::write(&target, b"original").unwrap();
        let part = dir.path().join("existing.part");
        let cancel = Arc::new(AtomicBool::new(false));
        let mut io = DiskIo::with_cancel(cancel.clone());
        assert!(
            io.execute(IoRequest::CreatePart { part: part.clone() })
                .is_some()
        );
        assert!(
            io.execute(IoRequest::WritePart {
                data: b"replacement".to_vec()
            })
            .is_some()
        );
        cancel.store(true, Ordering::SeqCst);
        assert!(
            io.execute(IoRequest::CommitTarget {
                part: part.clone(),
                target: target.clone(),
            })
            .is_none()
        );
        assert!(!part.exists(), "cancelled commit must remove .part");
        assert_eq!(std::fs::read(&target).unwrap(), b"original");
    }
}
