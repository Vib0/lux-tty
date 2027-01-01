//! Files of a server that are open in another program on this computer.
//!
//! That program gets a copy in a folder that only this user can read. Each save in it is taken over by
//! the editor pane the copy belongs to, as if it was typed there. Many programs save by themselves, so
//! it is only uploaded when asked for, unless the settings say otherwise. The same checks apply: a
//! change by someone else asks first, and what was not uploaded counts as not saved.
//! Files of this computer are opened where they are.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::task::AbortHandle;
use tty_lang::{t, tf};

use rune::{El, FileDialogOptions, Tx, col, icon, row, text};
use rune_kit::{Button, ButtonVariant};
use tty_core::NAME;
use tty_ssh::{Files, RemotePath};

use crate::confirms::Sure;
use crate::dialogs::Dialog;
use crate::editor::{Editor, LARGEST};
use crate::icons;
use crate::layout::PaneId;
use crate::look::{BODY, Look, SMALL, STRONG};
use crate::settings::Line;
use crate::state::{Link, Window};
use crate::view::icon_button;

const PROBLEMS: &str = "https://github.com/Vib0/lux-tty/issues/new?template=bug.yml";
/// How often a copy is looked at.
const STEP: Duration = Duration::from_millis(400);
/// For how many looks an emptied copy has to stay so. Some programs empty a file before they fill it.
const EMPTY: u32 = 8;

/// The folder with the copies of this run. A lock beside it tells other runs that it is in use.
pub struct Folder {
    at: PathBuf,
    lock: PathBuf,
    _held: File,
    last: AtomicU64,
}

impl Folder {
    fn new(all: &Path) -> io::Result<Folder> {
        make_private(all)?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let now = now.map_or(0, |d| d.as_nanos());
        let name = format!("{}-{now}", std::process::id());
        let (at, lock) = (all.join(&name), all.join(format!("{name}.lock")));
        // Held before there is a folder, so nobody ever sees one that seems left behind.
        let held = File::create_new(&lock)?;
        held.try_lock()?;
        make_private(&at)?;
        Ok(Folder {
            at,
            lock,
            _held: held,
            last: AtomicU64::new(0),
        })
    }

    /// Each copy has a folder of its own, so it can have the name of its file.
    fn copy(&self, name: &str, bytes: &[u8]) -> io::Result<PathBuf> {
        let number = self.last.fetch_add(1, Ordering::Relaxed);
        let folder = self.at.join(number.to_string());
        make_private(&folder)?;
        let file = folder.join(name);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let made = options.open(&file).and_then(|mut f| f.write_all(bytes));
        if made.is_err() {
            let _ = fs::remove_dir_all(&folder);
        }
        made.map(|()| file)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        if fs::remove_dir_all(&self.at).is_ok() {
            let _ = fs::remove_file(&self.lock);
        }
    }
}

fn make_private(folder: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(folder)
}

/// Deletes the copies of runs that ended without doing so.
fn sweep(all: &Path) {
    let Ok(entries) = fs::read_dir(all) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let at = entry.path();
        let lock = all.join(format!("{}.lock", entry.file_name().to_string_lossy()));
        // Windows locks no file that is only open to append.
        let mut open = OpenOptions::new();
        open.read(true).write(true).create(true).truncate(false);
        let Ok(held) = open.open(&lock) else {
            continue;
        };
        if held.try_lock().is_ok() && fs::remove_dir_all(&at).is_ok() {
            drop(held);
            let _ = fs::remove_file(&lock);
        }
    }
}

/// How a copy was when it was last looked at.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Mark {
    size: u64,
    modified: SystemTime,
}

impl Mark {
    fn of(file: &Path) -> Option<Mark> {
        let meta = fs::metadata(file).ok().filter(|m| m.is_file())?;
        let (size, modified) = (meta.len(), meta.modified().ok()?);
        Some(Mark { size, modified })
    }
}

/// The state of a copy that has been taken over, shared with the task that looks at it.
type Seen = Arc<Mutex<Taken>>;

#[derive(Default)]
struct Taken {
    mark: Option<Mark>,
    /// It was read, and is on its way to the editor.
    coming: bool,
}

impl Taken {
    fn of(file: &Path) -> Seen {
        let mark = Mark::of(file);
        Arc::new(Mutex::new(Taken {
            mark,
            coming: false,
        }))
    }
}

struct Watch {
    file: PathBuf,
    seen: Seen,
    last: Option<Mark>,
    /// For how many looks it has been like that.
    still: u32,
}

impl Watch {
    /// What was saved, once the other program is done with it. `None` inside is a file too large.
    fn look(&mut self) -> Option<Option<Vec<u8>>> {
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        // It may be gone for a moment while a new one takes its place.
        let now = Mark::of(&self.file).filter(|now| Some(*now) != seen.mark);
        if now.is_none() || now != self.last {
            (self.last, self.still) = (now, 0);
            return None;
        }
        let now = now?;
        self.still += 1;
        if now.size == 0 && self.still < EMPTY {
            return None;
        }
        let mut bytes = Vec::new();
        let file = File::open(&self.file).ok()?;
        file.take(LARGEST + 1).read_to_end(&mut bytes).ok()?;
        if Mark::of(&self.file) != Some(now) {
            return None;
        }
        *seen = Taken {
            mark: Some(now),
            coming: true,
        };
        Some((bytes.len() as u64 <= LARGEST).then_some(bytes))
    }
}

/// Whether a card says that the other program changed the file.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Told {
    Nothing,
    Shown,
    /// Put away until the file is uploaded, or each autosave would bring it back.
    Dismissed,
}

/// A file of an editor pane that another program has open.
pub struct Outside {
    program: String,
    file: PathBuf,
    seen: Seen,
    /// What was saved last can't be uploaded.
    pub refused: bool,
    told: Told,
    /// An upload was asked for while the last save was still on its way here.
    /// Inside is whether to go over what someone else did, as in `save_file`.
    wanted: Option<Option<bool>>,
    task: Option<AbortHandle>,
    /// Goes after the last copy.
    _folder: Arc<Folder>,
}

impl Outside {
    /// Brings the copy to what the server has. False if the other program has saved something
    /// that is not taken over yet.
    pub fn refill(&self, bytes: &[u8]) -> bool {
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        if seen.coming || Mark::of(&self.file) != seen.mark {
            return false;
        }
        let done = fs::write(&self.file, bytes).is_ok();
        seen.mark = Mark::of(&self.file);
        done
    }

    /// Puts an upload off until the last save has come, or it would be an older one that goes.
    pub fn waits_for_last(&mut self, over: Option<bool>) -> bool {
        self.wanted = self.is_ahead().then_some(over);
        self.wanted.is_some()
    }

    /// Starts over with the card. With `more` there already is something newer.
    pub fn uploaded(&mut self, more: bool) {
        self.told = if more { Told::Shown } else { Told::Nothing };
    }

    fn has_come(&self) {
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        seen.coming = false;
    }

    /// Whether the other program has saved something that is not taken over yet.
    pub fn is_ahead(&self) -> bool {
        let seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        // One that was deleted holds nothing more.
        seen.coming || Mark::of(&self.file).is_some_and(|now| Some(now) != seen.mark)
    }

    fn watch(&mut self, id: PaneId, link: &Link) {
        let mut watch = Watch {
            file: self.file.clone(),
            seen: self.seen.clone(),
            last: None,
            still: 0,
        };
        let app = link.app.clone();
        let task = link.runtime.spawn(async move {
            loop {
                tokio::time::sleep(STEP).await;
                let look = tokio::task::spawn_blocking(move || (watch.look(), watch));
                let Ok((saved, same)) = look.await else {
                    return;
                };
                watch = same;
                if let Some(bytes) = saved {
                    app.update(move |s, _| s.saved_outside(id, bytes));
                }
            }
        });
        self.task = Some(task.abort_handle());
    }
}

impl Drop for Outside {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.abort();
        }
        if let Some(folder) = self.file.parent() {
            let _ = fs::remove_dir_all(folder);
        }
    }
}

/// What a program is called.
pub fn name(program: &str) -> String {
    let stem = Path::new(program).file_stem();
    let name = stem.map_or_else(|| program.into(), |s| s.to_string_lossy());
    match name.to_lowercase().as_str() {
        "code" | "visual studio code" => "VS Code".into(),
        _ => name.into_owned(),
    }
}

/// Opens a file in a program. The path is one argument and never goes through a shell.
fn start(program: &str, file: &Path) -> io::Result<()> {
    let bundle = cfg!(target_os = "macos") && program.trim_end_matches('/').ends_with(".app");
    let mut command = match bundle {
        true => {
            let mut open = Command::new("/usr/bin/open");
            open.arg("-a").arg(program);
            open
        }
        false => Command::new(program),
    };
    command.arg(file).stdin(Stdio::null());
    command.stdout(Stdio::null()).stderr(Stdio::null());
    if let Some(folder) = Path::new(program).parent().filter(|p| p.is_absolute()) {
        // Not the folder of the copy, which could not be deleted on Windows then.
        command.current_dir(folder);
    }
    let mut child = command.spawn()?;
    if bundle {
        // It ends at once, and only then says that there is no such program.
        return match child.wait()?.success() {
            true => Ok(()),
            false => Err(io::ErrorKind::NotFound.into()),
        };
    }
    // Takes note of its end, or it would stay in the list of processes.
    std::thread::spawn(move || child.wait());
    Ok(())
}

impl Window {
    /// Deletes copies that an earlier run left.
    pub fn sweep_copies(&self) {
        if let Some(all) = self.paths.as_ref().map(|p| p.edits.clone()) {
            self.link.runtime.spawn_blocking(move || sweep(&all));
        }
    }

    /// Deletes the copies when the app closes, as nothing of the window is dropped then.
    pub fn drop_copies(&mut self) {
        let editors = self.panes.values_mut().filter_map(|p| p.editor.as_mut());
        editors.for_each(|editor| editor.outside = None);
    }

    /// Opens a file in the program that is set for that, or else in the editor.
    pub fn open_file(
        &mut self,
        from: PaneId,
        files: Arc<Files>,
        path: RemotePath,
        root: bool,
        tx: &mut Tx,
    ) {
        let program = self.settings.external_editor.clone();
        if program.is_empty() {
            return self.edit_file(from, files, path, root, tx);
        }
        let Some(file) = files.on_disk(&path) else {
            return self.edit_outside(from, files, path, root, program, tx);
        };
        let used = program.clone();
        self.start_outside(program, file, move |s, e, tx| {
            s.say(not_started(&used, &e));
            s.edit_file(from, files, path, root, tx);
        });
    }

    fn start_outside(
        &self,
        program: String,
        file: PathBuf,
        failed: impl FnOnce(&mut Window, io::Error, &mut Tx) + Send + 'static,
    ) {
        let work = tokio::task::spawn_blocking;
        let work = async move { work(move || start(&program, &file)).await };
        self.link.run(work, move |s, started, tx| {
            if let Err(e) = started.unwrap_or_else(|e| Err(io::Error::other(e))) {
                failed(s, e, tx);
            }
        });
    }

    /// Gives an editor that is not shown yet to another program. If that fails it opens here.
    pub fn hand_out(&mut self, mut editor: Editor, program: String, tx: &mut Tx) {
        let made = self.copies_folder().and_then(|folder| {
            let file = folder.copy(&editor.path.local_name(), &editor.bytes())?;
            Ok((folder, file))
        });
        let (folder, file) = match made {
            Ok(made) => made,
            Err(e) => {
                self.say(not_started(&program, &e));
                self.open_editor(editor, true, tx);
                return;
            }
        };
        editor.outside = Some(Outside {
            program,
            seen: Taken::of(&file),
            file,
            refused: false,
            told: Told::Nothing,
            wanted: None,
            task: None,
            _folder: folder,
        });
        let id = self.open_editor(editor, false, tx);
        let link = self.link.clone();
        if let Some(outside) = self.editor(id).and_then(|e| e.outside.as_mut()) {
            outside.watch(id, &link);
        }
        self.open_again(id);
    }

    fn copies_folder(&mut self) -> io::Result<Arc<Folder>> {
        if let Some(folder) = self.copies.upgrade() {
            return Ok(folder);
        }
        let all = self.paths.as_ref().map(|p| p.edits.as_path());
        let folder = Arc::new(Folder::new(all.ok_or(io::ErrorKind::NotFound)?)?);
        self.copies = Arc::downgrade(&folder);
        Ok(folder)
    }

    /// Shows the copy in the other program, which may have closed it.
    pub fn open_again(&mut self, id: PaneId) {
        let Some(outside) = self.editor(id).and_then(|e| e.outside.as_ref()) else {
            return;
        };
        let (program, file) = (outside.program.clone(), outside.file.clone());
        self.start_outside(program.clone(), file, move |s, e, tx| {
            s.say(not_started(&program, &e));
            s.edit_here(id, tx);
        });
    }

    /// Goes on in the editor of Lux. The copy is deleted.
    fn edit_here(&mut self, id: PaneId, tx: &mut Tx) {
        let Some(editor) = self.editor(id) else {
            return;
        };
        if editor.outside.as_ref().is_some_and(Outside::is_ahead) {
            return self.say(t("Last save not taken over yet. Try again"));
        }
        if editor.outside.as_ref().is_some_and(|o| o.refused) {
            return self.save_file(id, None);
        }
        editor.outside = None;
        self.focus_pane(id, tx);
        self.refocus(tx);
    }

    /// Takes over what the other program saved, and uploads it if that was asked for.
    fn saved_outside(&mut self, id: PaneId, bytes: Option<Vec<u8>>) {
        let every = self.settings.uploads_at_once();
        let Some(editor) = self.editor(id) else {
            return;
        };
        let Some(outside) = &mut editor.outside else {
            return;
        };
        outside.has_come();
        let wanted = outside.wanted.take();
        editor.take(bytes);
        if let Some(outside) = &mut editor.outside {
            outside.told = match (editor.unsaved, outside.told) {
                (false, _) => Told::Nothing,
                (true, Told::Dismissed) => Told::Dismissed,
                (true, _) => Told::Shown,
            };
        }
        if every || wanted.is_some() {
            // Once the upload under way is done, it goes on with this.
            self.save_file(id, wanted.flatten());
        }
    }

    /// The file the card is about.
    fn changed_outside(&self) -> Option<PaneId> {
        let waits = |p: &crate::state::Pane| {
            let editor = p.editor.as_ref().filter(|e| e.unsaved && !e.is_saving());
            let outside = editor.and_then(|e| e.outside.as_ref());
            outside.is_some_and(|o| o.told == Told::Shown)
        };
        // Its own tab says the same.
        let panes = self.panes.iter().filter(|(id, _)| !self.is_shown(**id));
        panes
            .filter(|(_, p)| waits(p))
            .map(|(id, _)| *id)
            .min_by_key(|id| id.0)
    }

    pub fn dismiss_outside(&mut self, id: PaneId) {
        if let Some(outside) = self.editor(id).and_then(|e| e.outside.as_mut()) {
            outside.told = Told::Dismissed;
        }
    }

    /// Asks what to do about a file that changed on the server, once.
    pub fn ask_outside(&mut self, id: PaneId, dialog: Dialog, tx: &mut Tx) {
        let asks = |d: &Dialog| matches!(d, Dialog::Confirm(c) if matches!(c.sure, Sure::Overwrite(at) if at == id));
        if !self.dialog.iter().chain(&self.later).any(asks) {
            self.show_in_turn(dialog, tx);
        }
    }

    /// Says that a save failed. Who saved in another program may not look at Lux just now, so there
    /// it stays until it was read.
    pub fn not_saved(&mut self, id: PaneId, words: String) {
        let Some(editor) = self.editor(id).filter(|e| e.outside.is_some()) else {
            return self.say(words);
        };
        let title = tf!(
            "{name} on {host} was not uploaded",
            name = editor.path.name(),
            host = editor.host_name()
        );
        let same = |d: &Dialog| matches!(d, Dialog::Message { title: t, .. } if *t == title);
        if self.dialog.iter().chain(&self.later).any(same) {
            return;
        }
        let dialog = Dialog::message(&title, words);
        let app = self.link.app.clone();
        app.update(move |s, tx| s.show_in_turn(dialog, tx));
    }

    fn choose_editor(&mut self, tx: &mut Tx) {
        let options = FileDialogOptions::new().add_to_recent(false);
        let options = match cfg!(windows) {
            true => options.filter(t("Programs"), &["exe"]),
            false => options,
        };
        let options = FileDialogOptions {
            title: t("External editor").into(),
            directory: cfg!(target_os = "macos").then(|| "/Applications".into()),
            ..options
        };
        crate::picker::open_file(
            &self.link,
            tx,
            options,
            |s: &mut Window, picked, _| match picked {
                Ok(Some(path)) => match path.to_str() {
                    Some(path) => {
                        s.settings.external_editor = path.to_owned();
                        s.save_settings();
                    }
                    None => s.say(t("This program can't be used")),
                },
                Ok(None) => {}
                Err(e) => s.say(tf!("File dialog failed. {e}", e)),
            },
        );
    }
}

fn not_started(program: &str, e: &io::Error) -> String {
    let program = name(program);
    tf!("{program} did not open the file. {e}", program, e)
}

/// The line in the settings, with where to say what goes wrong.
pub fn setting(s: &Window, l: &'static Look) -> Line {
    let (label, about) = (
        t("External editor (preview)"),
        match s.settings.external_editor_in_menu {
            true => "",
            false => t("Opens files on double click"),
        },
    );
    let report = text(t("Report a problem"))
        .font(SMALL)
        .color(l.accent)
        .role("link")
        .on_press(|s: &mut Window, tx: &mut Tx| s.visit(PROBLEMS, tx));
    let line = crate::dialogs::setting(l, label, about, choice(s, l));
    let line = col().w_full().gap(2.0).child(line).child(report);
    Line::plain(format!("{label} {about}"), line)
}

fn choice(s: &Window, l: &'static Look) -> El {
    let program = s.settings.external_editor.as_str();
    let chosen = !program.is_empty();
    let shown = match chosen {
        true => name(program),
        false => t("Choose…").into(),
    };
    let choose = row()
        .key("external-editor")
        .h(28.0)
        .px(12.0)
        .items_center()
        .radius(14.0)
        .fill(l.hover)
        .hover_fill(l.active)
        .role("button")
        .label(t("External editor"))
        .child(
            text(shown)
                .font(BODY)
                .color(l.text)
                .truncate_middle()
                .max_w(220.0),
        )
        .on_press(Window::choose_editor);
    let remove = chosen.then(|| {
        let help = t("Use built-in editor");
        icon_button(l, "external-editor-remove", &icons::CLOSE, help).on_press(|s: &mut Window| {
            s.settings.external_editor.clear();
            s.save_settings();
        })
    });
    row().gap(4.0).items_center().children(remove).child(choose)
}

/// Says that a file was changed in the other program. It takes no keys, as an autosave can bring it
/// at any time.
pub fn card(s: &Window, l: &'static Look) -> Option<El> {
    let id = s.changed_outside()?;
    let editor = s.panes.get(&id)?.editor.as_ref()?;
    let program = name(&editor.outside.as_ref()?.program);
    let words = tf!(
        "{name} on {host} changed in {program}",
        name = editor.path.name(),
        host = editor.host_name(),
        program
    );
    let later = Button::new(t("Later"))
        .variant(ButtonVariant::Ghost)
        .on_press(move |s: &mut Window| s.dismiss_outside(id))
        .build(&l.kit);
    let upload = Button::new(t("Upload"))
        .variant(ButtonVariant::Contrast)
        .on_press(move |s: &mut Window| s.save_file(id, None))
        .build(&l.kit)
        .key(format!("outside-upload-{}", id.0));
    Some(crate::visits::corner(
        l,
        format!("outside-card-{}", id.0),
        &words,
        [later, upload],
    ))
}

/// What a pane shows while its file is open in another program.
pub fn view(s: &Window, l: &'static Look, id: PaneId, editor: &Editor, outside: &Outside) -> El {
    let program = name(&outside.program);
    let button = |label: String, variant| Button::new(&label).variant(variant);
    let again = button(t("Open again").into(), ButtonVariant::Neutral)
        .on_press(move |s: &mut Window| s.open_again(id))
        .build(&l.kit)
        .key("outside-again");
    let here = button(tf!("Edit in {name}", name = NAME), ButtonVariant::Neutral)
        .on_press(move |s: &mut Window, tx: &mut Tx| s.edit_here(id, tx))
        .build(&l.kit)
        .key("outside-here");
    let waits = editor.unsaved && !editor.is_saving();
    let upload = waits.then(|| {
        button(t("Upload").into(), ButtonVariant::Contrast)
            .on_press(move |s: &mut Window| s.save_file(id, None))
            .build(&l.kit)
            .key("outside-upload")
    });
    let words = match (s.settings.uploads_at_once(), editor.unsaved) {
        (_, true) => t("Changes not uploaded"),
        (true, _) => t("Saved changes are uploaded until this tab is closed"),
        (false, _) => t("Saved changes can be uploaded here"),
    };
    col()
        .key(format!("outside-{}", id.0))
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .px(24.0)
        .gap(8.0)
        .center()
        .child(icon(&icons::PENCIL, 20.0).color(l.faint))
        .child(
            text(tf!("Open in {program}", program))
                .font(STRONG)
                .color(l.text),
        )
        .child(text(words).font(SMALL).color(l.muted).wrap())
        .child(
            row()
                .pt(8.0)
                .gap(8.0)
                .children(upload)
                .child(again)
                .child(here),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn watch(file: &Path) -> Watch {
        Watch {
            file: file.to_owned(),
            seen: Taken::of(file),
            last: None,
            still: 0,
        }
    }

    #[test]
    fn a_save_is_taken_once_it_is_whole() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.conf");
        fs::write(&file, "old").unwrap();
        let mut watch = watch(&file);
        assert_eq!(watch.look(), None);

        fs::write(&file, "half").unwrap();
        assert_eq!(watch.look(), None, "it may still be written to");
        fs::write(&file, "half and half").unwrap();
        assert_eq!(watch.look(), None);
        assert_eq!(watch.look(), Some(Some(b"half and half".to_vec())));
        assert_eq!(watch.look(), None, "only once");

        // Gone for a moment, then another file in its place.
        fs::remove_file(&file).unwrap();
        assert_eq!(watch.look(), None);
        fs::write(dir.path().join("new"), "renamed").unwrap();
        fs::rename(dir.path().join("new"), &file).unwrap();
        assert_eq!(watch.look(), None);
        assert_eq!(watch.look(), Some(Some(b"renamed".to_vec())));
    }

    #[test]
    fn a_save_that_is_not_here_yet_is_never_written_over() {
        let dir = tempfile::tempdir().unwrap();
        let all = Arc::new(Folder::new(dir.path()).unwrap());
        let file = all.copy("a.conf", b"old").unwrap();
        let mut watch = watch(&file);
        let outside = Outside {
            program: "code".into(),
            file: file.clone(),
            seen: watch.seen.clone(),
            refused: false,
            told: Told::Nothing,
            wanted: None,
            task: None,
            _folder: all,
        };
        assert!(outside.refill(b"reloaded") && !outside.is_ahead());
        fs::write(&file, "saved").unwrap();
        assert!(outside.is_ahead() && !outside.refill(b"no"));
        // Read, and on its way to the window.
        assert!(watch.look().is_none() && watch.look().is_some());
        assert!(outside.is_ahead() && !outside.refill(b"no"));
        assert_eq!(fs::read(&file).unwrap(), b"saved");
        outside.has_come();
        assert!(!outside.is_ahead());
        fs::remove_file(&file).unwrap();
        assert!(!outside.is_ahead() && !outside.refill(b"no"));
    }

    #[test]
    fn an_emptied_file_has_to_stay_empty() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.conf");
        fs::write(&file, "old").unwrap();
        let mut watch = watch(&file);
        fs::write(&file, "").unwrap();
        for _ in 0..EMPTY {
            assert_eq!(watch.look(), None);
        }
        assert_eq!(watch.look(), Some(Some(Vec::new())));
    }

    #[test]
    fn a_file_that_grew_too_large_is_not_taken() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.log");
        fs::write(&file, "old").unwrap();
        let mut watch = watch(&file);
        fs::write(&file, vec![b'a'; LARGEST as usize + 1]).unwrap();
        assert_eq!(watch.look(), None);
        assert_eq!(watch.look(), Some(None));
    }

    #[test]
    fn copies_are_private_and_go_with_their_run() {
        let dir = tempfile::tempdir().unwrap();
        let all = dir.path().join("edits");
        let (mine, crashed) = (Folder::new(&all).unwrap(), all.join("1-1"));
        let file = mine.copy("shadow", b"root").unwrap();
        assert_ne!(file, mine.copy("shadow", b"other").unwrap());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |at: &Path| fs::metadata(at).unwrap().permissions().mode() & 0o777;
            assert_eq!((mode(&all), mode(&file)), (0o700, 0o600));
        }
        fs::create_dir_all(crashed.join("0")).unwrap();
        fs::write(crashed.join("0/secret"), "left").unwrap();
        sweep(&all);
        assert!(!crashed.exists());
        assert_eq!(fs::read(&file).unwrap(), b"root", "still in use");
        drop(mine);
        assert_eq!(fs::read_dir(&all).unwrap().count(), 0);
    }

    #[test]
    fn programs_are_called_by_their_name() {
        assert_eq!(name("/Applications/Visual Studio Code.app"), "VS Code");
        assert_eq!(name("/usr/bin/code"), "VS Code");
        assert_eq!(name("kate"), "kate");
        #[cfg(windows)]
        assert_eq!(
            name(r"C:\Program Files\Notepad++\notepad++.exe"),
            "notepad++"
        );
    }
}
