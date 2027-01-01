//! The system's file dialogs.
//!
//! On Linux they belong to the desktop portal, which looks at a program before it answers it. Lux
//! keeps other programs away from its memory, the portal included, and so was refused. A second Lux
//! that holds nothing asks in its place. Over SSH X11 forwarding that second Lux opens the dialog
//! with zenity on the forwarded display instead, because a portal window would appear on the
//! desktop session's own display.

use rune::{FileDialogError, FileDialogOptions, Tx};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(not(target_os = "linux"))]
use tty_lang::t;

use crate::state::{Link, Window};

type One = Result<Option<PathBuf>, FileDialogError>;
type Many = Result<Option<Vec<PathBuf>>, FileDialogError>;

/// One dialog at a time across the window: a second request while one is open fails fast
/// instead of stacking native pickers, and cancelling a handle releases the slot immediately.
static OPEN: AtomicBool = AtomicBool::new(false);

struct OpenGuard;

impl Drop for OpenGuard {
    fn drop(&mut self) {
        OPEN.store(false, Ordering::SeqCst);
    }
}

/// A handle to a running native file dialog. Dropping it leaves the dialog open;
/// calling [`DialogHandle::cancel`] aborts the dialog task and closes the native picker
/// on Linux (helper stdin close), Windows (`WM_CLOSE` via Rune `DialogFuture::drop`),
/// and macOS (`NSSavePanel::cancel` via Rune `MacPanelFuture::drop`).
#[derive(Debug, Default)]
pub struct DialogHandle {
    abort: Option<tokio::task::AbortHandle>,
}

impl DialogHandle {
    pub fn cancel(&mut self) {
        if let Some(abort) = self.abort.take() {
            abort.abort();
        }
    }
}

macro_rules! dialog {
    ($name:ident, $kind:ident, $native:ident, $answer:ty, $pick:expr) => {
        pub fn $name(
            link: &Link,
            tx: &mut Tx,
            options: FileDialogOptions,
            then: impl FnOnce(&mut Window, $answer, &mut Tx) + Send + 'static,
        ) -> DialogHandle {
            let _ = tx;
            #[cfg(target_os = "linux")]
            {
                helper::ask(link, helper::Kind::$kind, options, move |s, picked, tx| {
                    then(s, picked.map($pick), tx)
                })
            }
            #[cfg(not(target_os = "linux"))]
            {
                if OPEN.swap(true, Ordering::SeqCst) {
                    let open = FileDialogError(t("A file dialog is already open").into());
                    link.run(async { Err(open) }, then);
                    return DialogHandle::default();
                }
                let guard = OpenGuard;
                let work = async move {
                    let _guard = guard;
                    rune::FileDialogs::native().$native(options).await
                };
                let abort = link.run(work, then);
                DialogHandle { abort: Some(abort) }
            }
        }
    };
}

#[cfg(target_os = "linux")]
fn first(paths: Option<Vec<PathBuf>>) -> Option<PathBuf> {
    paths?.into_iter().next()
}

dialog!(open_file, File, open, One, first);
dialog!(open_files, Files, open_files, Many, std::convert::identity);
dialog!(open_folder, Folder, open_folder, One, first);
dialog!(save_file, Save, save, One, first);

#[cfg(target_os = "linux")]
pub mod helper {
    use std::ffi::OsString;
    use std::io::{Read, Write};
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    use std::path::PathBuf;
    use std::process::Stdio;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tty_lang::{t, tf};

    use rune::{FileDialogError, FileDialogOptions, FileDialogs, Tx};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::process::Command;

    use crate::state::{Link, Window};

    pub const ARGUMENT: &str = "--file-dialog";

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Kind {
        File,
        Files,
        Folder,
        Save,
    }

    const KINDS: [Kind; 4] = [Kind::File, Kind::Files, Kind::Folder, Kind::Save];

    type Answer = Result<Option<Vec<PathBuf>>, FileDialogError>;

    struct ChildReaper(Option<tokio::process::Child>);

    impl Drop for ChildReaper {
        fn drop(&mut self) {
            if let Some(mut child) = self.0.take() {
                // Reap the helper after stdin closes so cancelling never leaves a zombie.
                tokio::spawn(async move {
                    let _ = child.wait().await;
                });
            }
        }
    }

    pub fn ask(
        link: &Link,
        kind: Kind,
        options: FileDialogOptions,
        then: impl FnOnce(&mut Window, Answer, &mut Tx) + Send + 'static,
    ) -> super::DialogHandle {
        if super::OPEN.swap(true, Ordering::SeqCst) {
            let open = FileDialogError(t("A file dialog is already open").into());
            link.run(async { Err(open) }, then);
            return super::DialogHandle::default();
        }
        let question = question(kind, &options);
        let abort = link.run(start(question, super::OpenGuard), then);
        super::DialogHandle { abort: Some(abort) }
    }

    /// Runs the second Lux. It ends when its input does, so it never stays behind.
    async fn start(question: Vec<u8>, _guard: super::OpenGuard) -> Answer {
        let failed = |e: std::io::Error| FileDialogError(e.to_string());
        // This program as it runs now, also after an update has replaced its file.
        // Closing stdin ends it, after it has closed its own dialog; a zenity child must be
        // told before the helper exits, so it is not killed outright from here.
        let child = Command::new("/proc/self/exe")
            .arg(ARGUMENT)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(failed)?;
        let mut reaper = ChildReaper(Some(child));
        let (Some(mut to), Some(mut from)) = (
            reaper.0.as_mut().and_then(|c| c.stdin.take()),
            reaper.0.as_mut().and_then(|c| c.stdout.take()),
        ) else {
            return Err(FileDialogError("no pipe".into()));
        };
        let length = (question.len() as u32).to_le_bytes();
        to.write_all(&length).await.map_err(failed)?;
        to.write_all(&question).await.map_err(failed)?;
        let mut answer = Vec::new();
        from.read_to_end(&mut answer).await.map_err(failed)?;
        drop(to);
        let mut child = reaper
            .0
            .take()
            .ok_or_else(|| FileDialogError("no child".into()))?;
        // One that was killed may have written half a path.
        match child.wait().await.map_err(failed)?.success() {
            true => read_answer(&answer),
            false => read_answer(b""),
        }
    }

    /// The second Lux: asks the portal (or zenity on a forwarded X11 display) and prints what
    /// came back. It must not be shielded.
    pub fn run() {
        let Some((kind, options)) = read_request() else {
            return;
        };
        if let Some(answer) = zenity_answer(kind, &options) {
            let _ = std::io::stdout().write_all(&written(&answer));
            return;
        }
        // For the portal, ending this process closes the D-Bus connection and cancels the dialog.
        std::thread::spawn(|| {
            let _ = std::io::stdin().read_to_end(&mut Vec::new());
            std::process::exit(0);
        });
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread().build() else {
            return;
        };
        let dialogs = FileDialogs::native();
        let one = |path: Option<PathBuf>| path.map(|p| vec![p]);
        let answer = runtime.block_on(async {
            match kind {
                Kind::File => dialogs.open(options).await.map(one),
                Kind::Files => dialogs.open_files(options).await,
                Kind::Folder => dialogs.open_folder(options).await.map(one),
                Kind::Save => dialogs.save(options).await.map(one),
            }
        });
        let _ = std::io::stdout().write_all(&written(&answer));
    }

    /// Reads the length and fields that the parent wrote to stdin, releasing the lock before a
    /// watcher thread reads stdin to its end.
    fn read_request() -> Option<(Kind, FileDialogOptions)> {
        let mut input = std::io::stdin().lock();
        let mut length = [0; 4];
        input.read_exact(&mut length).ok()?;
        let mut bytes = Vec::new();
        let mut taken = input.take(u64::from(u32::from_le_bytes(length)));
        taken.read_to_end(&mut bytes).ok()?;
        read_question(&bytes)
    }

    /// Over SSH X11 forwarding the desktop portal opens its windows on the desktop
    /// session's display, not this one. zenity runs here and can be seen.
    fn forwarded_x11() -> bool {
        let display = std::env::var_os("DISPLAY").unwrap_or_default();
        let wayland = std::env::var_os("WAYLAND_DISPLAY").unwrap_or_default();
        if display.is_empty() || !wayland.is_empty() {
            return false;
        }
        let display = display.to_string_lossy();
        display.starts_with("localhost:")
            || display.starts_with("127.0.0.1:")
            || std::env::var_os("SSH_CONNECTION").is_some()
    }

    fn zenity_args(kind: Kind, options: &FileDialogOptions) -> Vec<OsString> {
        let mut args: Vec<OsString> = vec!["--file-selection".into()];
        if !options.title.is_empty() {
            let mut arg = OsString::from("--title=");
            arg.push(&options.title);
            args.push(arg);
        }
        let start = match (&options.directory, &options.file_name) {
            (Some(dir), Some(name)) => Some(dir.join(name)),
            (Some(dir), None) => {
                let mut dir = dir.as_os_str().to_os_string();
                if !dir.as_bytes().ends_with(b"/") {
                    dir.push("/");
                }
                Some(PathBuf::from(dir))
            }
            (None, Some(name)) => Some(PathBuf::from(name)),
            (None, None) => None,
        };
        if let Some(path) = start {
            let mut arg = OsString::from("--filename=");
            arg.push(path);
            args.push(arg);
        }
        match kind {
            Kind::Folder => args.push("--directory".into()),
            Kind::Files => {
                args.push("--multiple".into());
                args.push("--separator=\x1f".into());
            }
            Kind::Save => args.push("--save".into()),
            Kind::File => {}
        }
        for (name, endings) in &options.filters {
            if endings.is_empty() {
                continue;
            }
            let patterns: Vec<String> = endings
                .iter()
                .map(|ending| match ending.starts_with('*') {
                    true => ending.clone(),
                    false => format!("*.{}", ending.trim_start_matches('.')),
                })
                .collect();
            let mut arg = OsString::from("--file-filter=");
            arg.push(name);
            arg.push(" | ");
            arg.push(patterns.join(" "));
            args.push(arg);
        }
        args
    }

    fn zenity_answer(kind: Kind, options: &FileDialogOptions) -> Option<Answer> {
        if !forwarded_x11() {
            return None;
        }
        let mut child = match std::process::Command::new("zenity")
            .args(zenity_args(kind, options))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(e) => {
                let why = format!("zenity: {e}");
                return Some(Err(FileDialogError(tf!(
                    "The file dialog did not open. {e}",
                    e = why
                ))));
            }
        };
        // When the parent closes stdin (Lux closed or lost the dialog task), stop the
        // zenity child instead of leaving its window behind.
        let closed = Arc::new(AtomicBool::new(false));
        let flag = closed.clone();
        std::thread::spawn(move || {
            let mut sink = Vec::new();
            let _ = std::io::stdin().read_to_end(&mut sink);
            flag.store(true, Ordering::SeqCst);
        });
        let Some(mut stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Some(Err(FileDialogError("no zenity stdout".into())));
        };
        let Some(mut stderr) = child.stderr.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Some(Err(FileDialogError("no zenity stderr".into())));
        };
        let out = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = stdout.read_to_end(&mut bytes);
            bytes
        });
        let err = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = stderr.read_to_end(&mut bytes);
            bytes
        });
        let mut status = None;
        loop {
            match child.try_wait() {
                Ok(Some(found)) => {
                    status = Some(found);
                    break;
                }
                Ok(None) if closed.load(Ordering::SeqCst) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
                Ok(None) => std::thread::sleep(std::time::Duration::from_millis(50)),
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
            }
        }
        let stdout = out.join().unwrap_or_default();
        let stderr = err.join().unwrap_or_default();
        let Some(status) = status else {
            return Some(Ok(None));
        };
        match status.code() {
            Some(0) => {
                let paths = stdout_paths(kind, &stdout);
                Some(match paths.is_empty() {
                    true => Ok(None),
                    false => Ok(Some(paths)),
                })
            }
            Some(1) => Some(Ok(None)),
            _ => {
                let message = String::from_utf8_lossy(&stderr).trim().to_owned();
                let message = match message.is_empty() {
                    true => format!("zenity failed ({status})"),
                    false => message,
                };
                Some(Err(FileDialogError(message)))
            }
        }
    }

    fn stdout_paths(kind: Kind, bytes: &[u8]) -> Vec<PathBuf> {
        let bytes = bytes.strip_suffix(b"\n").unwrap_or(bytes);
        let bytes = bytes.strip_suffix(b"\r").unwrap_or(bytes);
        let parts: Vec<&[u8]> = match kind {
            Kind::Files => bytes
                .split(|&b| b == 0x1f)
                .filter(|part| !part.is_empty())
                .collect(),
            _ if bytes.is_empty() => Vec::new(),
            _ => vec![bytes],
        };
        parts
            .into_iter()
            .map(|part| PathBuf::from(OsString::from_vec(part.to_vec())))
            .collect()
    }

    /// Fields with a zero byte between them, which no path or text has in it: kind, title,
    /// folder, file name, then the name and the endings of each filter.
    fn question(kind: Kind, options: &FileDialogOptions) -> Vec<u8> {
        let mut fields = vec![
            vec![KINDS.iter().position(|k| *k == kind).unwrap_or(0) as u8 + b'0'],
            options.title.clone().into_bytes(),
            options
                .directory
                .as_ref()
                .map_or_else(Vec::new, |d| d.as_os_str().as_bytes().to_vec()),
            options.file_name.clone().unwrap_or_default().into_bytes(),
        ];
        for (name, endings) in &options.filters {
            fields.push(name.clone().into_bytes());
            fields.push(endings.join(",").into_bytes());
        }
        fields.join(&0)
    }

    fn read_question(bytes: &[u8]) -> Option<(Kind, FileDialogOptions)> {
        let mut fields = bytes.split(|&b| b == 0);
        let kind = *KINDS.get(usize::from(fields.next()?.first()?.checked_sub(b'0')?))?;
        let text = |field: &[u8]| String::from_utf8_lossy(field).into_owned();
        let title = text(fields.next()?);
        let directory = Some(fields.next()?).filter(|d| !d.is_empty());
        let directory = directory.map(|d| PathBuf::from(OsString::from_vec(d.to_vec())));
        let file_name = Some(text(fields.next()?)).filter(|n| !n.is_empty());
        let mut filters = Vec::new();
        while let (Some(name), Some(endings)) = (fields.next(), fields.next()) {
            let endings = text(endings).split(',').map(str::to_owned).collect();
            filters.push((text(name), endings));
        }
        let options = FileDialogOptions {
            title,
            directory,
            file_name,
            filters,
            ..Default::default()
        };
        Some((kind, options))
    }

    /// `P` and the paths, `C` for a closed dialog, or `E` and why there was none.
    fn written(answer: &Answer) -> Vec<u8> {
        match answer {
            Ok(Some(paths)) => {
                let paths: Vec<_> = paths.iter().map(|p| p.as_os_str().as_bytes()).collect();
                [b"P".as_slice(), &paths.join(&0)].concat()
            }
            Ok(None) => b"C".to_vec(),
            Err(e) => [b"E".as_slice(), e.0.as_bytes()].concat(),
        }
    }

    fn read_answer(bytes: &[u8]) -> Answer {
        match bytes.split_first() {
            Some((b'P', paths)) => {
                let paths = paths.split(|&b| b == 0).filter(|p| !p.is_empty());
                let paths = paths.map(|p| PathBuf::from(OsString::from_vec(p.to_vec())));
                Ok(Some(paths.collect()))
            }
            Some((b'C', [])) => Ok(None),
            Some((b'E', why)) => Err(FileDialogError(String::from_utf8_lossy(why).into_owned())),
            _ => Err(FileDialogError("the file dialog ended early".into())),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn cancelling_a_dialog_handle_releases_the_open_slot_for_next_transfer() {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .unwrap();
            runtime.block_on(async {
                assert!(!super::super::OPEN.swap(true, Ordering::SeqCst));
                let guard = super::super::OpenGuard;
                let task = tokio::spawn(async move {
                    let _guard = guard;
                    std::future::pending::<()>().await;
                });
                let mut handle = super::super::DialogHandle {
                    abort: Some(task.abort_handle()),
                };
                assert!(super::super::OPEN.load(Ordering::SeqCst));
                handle.cancel();
                let _ = task.await;
                assert!(!super::super::OPEN.load(Ordering::SeqCst));
            });
        }

        #[test]
        fn zenity_arguments_match_the_dialog() {
            let upload = FileDialogOptions {
                title: "Select files to upload (ZMODEM)".into(),
                directory: Some("/srv/keys".into()),
                filters: vec![("Images".into(), vec!["png".into(), "jpg".into()])],
                ..Default::default()
            };
            let args: Vec<String> = zenity_args(Kind::Files, &upload)
                .iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect();
            assert!(
                args.iter()
                    .any(|a| a == "--title=Select files to upload (ZMODEM)")
            );
            assert!(args.iter().any(|a| a == "--filename=/srv/keys/"));
            assert!(
                args.iter()
                    .any(|a| a == "--file-filter=Images | *.png *.jpg")
            );
            assert!(args.iter().any(|a| a == "--multiple"));
            assert!(args.iter().any(|a| a == "--separator=\x1f"));
            let save = FileDialogOptions {
                title: "Save".into(),
                directory: Some("/srv".into()),
                file_name: Some("notes.txt".into()),
                ..Default::default()
            };
            let args: Vec<String> = zenity_args(Kind::Save, &save)
                .iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect();
            assert!(args.iter().any(|a| a == "--filename=/srv/notes.txt"));
            assert!(args.iter().any(|a| a == "--save"));
            let folder: Vec<String> = zenity_args(Kind::Folder, &FileDialogOptions::default())
                .iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect();
            assert!(folder.iter().any(|a| a == "--directory"));
        }

        #[test]
        fn zenity_paths_and_cancel_are_read() {
            let picked = stdout_paths(Kind::Files, b"/tmp/a b\x1f/tmp/c\n");
            assert_eq!(
                picked,
                vec![PathBuf::from("/tmp/a b"), PathBuf::from("/tmp/c")]
            );
            assert_eq!(
                stdout_paths(Kind::File, b"/tmp/a b\n"),
                vec![PathBuf::from("/tmp/a b")]
            );
            assert!(stdout_paths(Kind::File, b"").is_empty());
        }

        #[test]
        fn a_question_and_its_answer_arrive_as_they_were() {
            let asked = FileDialogOptions {
                title: "Background image".into(),
                directory: Some("/srv/keys".into()),
                file_name: Some("hosts.csv".into()),
                filters: vec![("Images".into(), vec!["png".into(), "jpg".into()])],
                ..Default::default()
            };
            for kind in KINDS {
                let came = read_question(&question(kind, &asked));
                assert_eq!(came, Some((kind, asked.clone())));
            }
            let bare = FileDialogOptions::default();
            let came = read_question(&question(Kind::Save, &bare));
            assert_eq!(came, Some((Kind::Save, bare)));

            let odd = PathBuf::from(OsString::from_vec(b"/tmp/a b\n\xff".to_vec()));
            for answer in [
                Ok(Some(vec![odd, "/tmp/c".into()])),
                Ok(None),
                Err(FileDialogError("no portal".into())),
            ] {
                assert_eq!(read_answer(&written(&answer)), answer);
            }
            assert!(read_answer(b"").is_err(), "it ended without an answer");
        }
    }
}
