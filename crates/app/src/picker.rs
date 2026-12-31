//! The system's file dialogs.
//!
//! On Linux they belong to the desktop portal, which looks at a program before it answers it. Lux
//! keeps other programs away from its memory, the portal included, and so was refused. A second Lux
//! that holds nothing asks in its place.

use rune::{FileDialogError, FileDialogOptions, Tx};
use std::path::PathBuf;

use crate::state::{Link, Window};

type One = Result<Option<PathBuf>, FileDialogError>;
type Many = Result<Option<Vec<PathBuf>>, FileDialogError>;

macro_rules! dialog {
    ($name:ident, $kind:ident, $answer:ty, $pick:expr) => {
        pub fn $name(
            link: &Link,
            tx: &mut Tx,
            options: FileDialogOptions,
            then: impl FnOnce(&mut Window, $answer, &mut Tx) + Send + 'static,
        ) {
            #[cfg(target_os = "linux")]
            {
                let _ = tx;
                helper::ask(link, helper::Kind::$kind, options, move |s, picked, tx| {
                    then(s, picked.map($pick), tx)
                });
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = link;
                tx.$name(options, then);
            }
        }
    };
}

#[cfg(target_os = "linux")]
fn first(paths: Option<Vec<PathBuf>>) -> Option<PathBuf> {
    paths?.into_iter().next()
}

dialog!(open_file, File, One, first);
dialog!(open_files, Files, Many, std::convert::identity);
dialog!(open_folder, Folder, One, first);
dialog!(save_file, Save, One, first);

#[cfg(target_os = "linux")]
pub mod helper {
    use std::ffi::OsString;
    use std::io::{Read, Write};
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    use std::path::PathBuf;
    use std::process::Stdio;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tty_lang::t;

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

    /// One dialog at a time: a second press while one is open does nothing.
    static OPEN: AtomicBool = AtomicBool::new(false);

    pub fn ask(
        link: &Link,
        kind: Kind,
        options: FileDialogOptions,
        then: impl FnOnce(&mut Window, Answer, &mut Tx) + Send + 'static,
    ) {
        if OPEN.swap(true, Ordering::SeqCst) {
            let open = FileDialogError(t("A file dialog is already open").into());
            link.run(async { Err(open) }, then);
            return;
        }
        let question = question(kind, &options);
        link.run(start(question), move |s, answer, tx| {
            OPEN.store(false, Ordering::SeqCst);
            then(s, answer, tx)
        });
    }

    /// Runs the second Lux. It ends when its input does, so it never stays behind.
    async fn start(question: Vec<u8>) -> Answer {
        let failed = |e: std::io::Error| FileDialogError(e.to_string());
        // This program as it runs now, also after an update has replaced its file.
        let mut child = Command::new("/proc/self/exe")
            .arg(ARGUMENT)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(failed)?;
        let (Some(mut to), Some(mut from)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(FileDialogError("no pipe".into()));
        };
        let length = (question.len() as u32).to_le_bytes();
        to.write_all(&length).await.map_err(failed)?;
        to.write_all(&question).await.map_err(failed)?;
        let mut answer = Vec::new();
        from.read_to_end(&mut answer).await.map_err(failed)?;
        drop(to);
        // One that was killed may have written half a path.
        match child.wait().await.map_err(failed)?.success() {
            true => read_answer(&answer),
            false => read_answer(b""),
        }
    }

    /// The second Lux: asks the portal and prints what came back. It must not be shielded.
    pub fn run() {
        let mut input = std::io::stdin().lock();
        let mut length = [0; 4];
        if input.read_exact(&mut length).is_err() {
            return;
        }
        let mut bytes = Vec::new();
        let mut taken = input.take(u64::from(u32::from_le_bytes(length)));
        if taken.read_to_end(&mut bytes).is_err() {
            return;
        }
        drop(taken);
        let Some((kind, options)) = read_question(&bytes) else {
            return;
        };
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
