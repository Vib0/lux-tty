//! The files of this computer, for the shells on it.
//!
//! Linux and macOS know the folder of every program, so nothing that is printed counts there: over
//! SSH in such a shell, that is about another computer. Windows knows it of few shells. There the
//! files follow what the shell shows: its report (OSC 7 or 9;9), the title that Git Bash and most
//! Linux distributions set, or the prompt of PowerShell and Command Prompt. What names another
//! computer is left out, and so is a folder that is not here.

use std::future::Future;
use std::time::Duration;
use tty_lang::t;

use tty_ghostty::Screen;
use tty_ssh::{Files, Kind, RemotePath};

use crate::layout::PaneId;
use crate::place::typed_line;
use crate::state::{Pane, Source, Window};

/// How long after Enter it is looked where the shell is: soon, and again for a slow one.
const LOOKS: [Duration; 2] = [Duration::from_millis(150), Duration::from_millis(900)];

impl Pane {
    /// A shell on this computer.
    pub fn is_local(&self) -> bool {
        matches!(self.source, Source::Local(_))
    }

    /// One whose files are those of Windows itself.
    pub fn is_native(&self) -> bool {
        cfg!(windows) && self.is_local() && self.inside().is_none()
    }

    /// Looks for the folder that its shell is in. That asks the system, so it is not for the
    /// thread of the window.
    fn finds(&self) -> impl FnOnce() -> Option<RemotePath> + Send + 'static {
        let linux = match &self.source {
            Source::Local(shell) => shell.linux().map(str::to_owned),
            _ => None,
        };
        let files = self.files.as_ref().and_then(|p| p.opened());
        let (process, directory) = (self.place.process, self.directory.clone());
        move || {
            let process = process?;
            if cfg!(unix) {
                return RemotePath::here(&tty_session::folder_of(process)?);
            }
            // WSL itself is the shell of a distribution, and says whose folder it reports.
            if linux.is_none() && tty_session::is_elsewhere(process) {
                return None;
            }
            reported(
                &directory,
                linux.as_deref(),
                files.as_ref().map(|f| f.home()),
            )
        }
    }

    /// The files of a shell on this computer, and the folder to begin in: `there`, or else the one
    /// its shell is in, if there is such a folder.
    pub fn files_here(
        &self,
        there: Option<RemotePath>,
    ) -> Option<impl Future<Output = (Files, Option<RemotePath>)> + Send + 'static> {
        let Source::Local(shell) = &self.source else {
            return None;
        };
        let linux = shell.linux().map(str::to_owned);
        let (find, process, directory) = (self.finds(), self.place.process, self.directory.clone());
        Some(async move {
            let files = match &linux {
                None => Files::local(),
                Some(name) => {
                    let asked = name.clone();
                    let home = tokio::task::spawn_blocking(move || tty_session::linux_home(&asked));
                    Files::of_linux(name, home.await.ok().flatten().as_deref())
                }
            };
            let there = match there {
                Some(there) => Some(there),
                None => match tokio::task::spawn_blocking(find).await.ok().flatten() {
                    // `~` is only known by now.
                    None if linux.is_some() && process.is_some() => {
                        reported(&directory, linux.as_deref(), Some(files.home()))
                    }
                    found => found,
                },
            };
            let there = match there {
                Some(folder) => is_folder(&files, &folder).await.then_some(folder),
                None => None,
            };
            (files, there)
        })
    }
}

impl Window {
    /// Opens the files for a shell on this computer.
    pub fn open_here(&mut self, id: PaneId, there: Option<RemotePath>) {
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        let start = pane.start_count();
        let Some(work) = pane.files_here(there) else {
            return;
        };
        self.link.run(work, move |s, (files, there), _| {
            if s.panes.get(&id).is_some_and(|p| p.start_count() == start) {
                s.show_opened(id, files, there, false);
            }
        });
    }

    /// Looks where a shell on this computer is after Enter.
    pub fn follow_here(&mut self, id: PaneId) {
        for wait in LOOKS {
            let work = async move { tokio::time::sleep(wait).await };
            self.link.run(work, move |s, (), _| s.look_here(id));
        }
    }

    /// Lets the files follow if the shell has moved.
    pub fn look_here(&mut self, id: PaneId) {
        let shown = self.shown_files().is_some_and(|(shown, _)| shown == id);
        let Some(pane) = self.panes.get_mut(&id).filter(|_| shown) else {
            return;
        };
        pane.place.looks += 1;
        let (look, start, find) = (pane.place.looks, pane.start_count(), pane.finds());
        let work = async move { tokio::task::spawn_blocking(find).await.ok().flatten() };
        self.link.run(work, move |s, folder, _| {
            let pane = s.panes.get(&id);
            let last = pane.is_some_and(|p| p.place.looks == look && p.start_count() == start);
            if let Some(folder) = folder.filter(|_| last) {
                s.moved(id, folder);
            }
        });
    }

    /// The button: shows the folder that the shell is in.
    pub fn go_here(&mut self, id: PaneId) {
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        let (start, find) = (pane.start_count(), pane.finds());
        let work = async move { tokio::task::spawn_blocking(find).await.ok().flatten() };
        self.link.run(work, move |s, folder, _| {
            if s.panes.get(&id).is_none_or(|p| p.start_count() != start) {
                return;
            }
            match folder {
                Some(folder) => s.show_folder(id, folder),
                None => s.say(t("Terminal folder unknown")),
            }
        });
    }

    /// A shell on this computer reports a folder, in the words of OSC 7 or OSC 9;9.
    pub fn reported_here(&mut self, id: PaneId, url: &str, folder: String) {
        let host = url
            .strip_prefix("file://")
            .and_then(|u| u.split('/').next());
        let linux = self.panes.get(&id).is_some_and(|p| p.inside().is_some());
        let ours = cfg!(unix) || is_ours(host, &folder, linux, is_me);
        self.shows_folder(id, ours.then_some(folder));
    }

    pub fn titled_here(&mut self, id: PaneId, title: &str) {
        self.shows_folder(id, in_title(title, is_me).filter(|_| cfg!(windows)));
    }

    /// A shell shows a folder, or something else. That is a good moment to look on Linux and
    /// macOS too.
    pub fn shows_folder(&mut self, id: PaneId, folder: Option<String>) {
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        match folder.filter(|folder| pane.directory != *folder) {
            Some(folder) => pane.directory = folder,
            None if cfg!(windows) => return,
            None => {}
        }
        self.look_here(id);
    }
}

/// The folder in the prompt that waits on this screen, where that is how to know it.
pub fn prompted(screen: &Screen) -> Option<String> {
    let line = cfg!(windows).then(|| typed_line(screen))??;
    in_prompt(&line)
}

/// Whether there is such a folder.
pub async fn is_folder(files: &Files, folder: &RemotePath) -> bool {
    matches!(files.kind(folder).await, Ok(Some(Kind::Folder)))
}

/// Whether a report is about this computer. `host` is `None` for OSC 9;9, which has none. Over SSH
/// in a distribution of WSL only a name tells that, and on Windows itself also what runs there.
fn is_ours(host: Option<&str>, folder: &str, linux: bool, is_me: impl Fn(&str) -> bool) -> bool {
    match host {
        Some("" | "localhost") => !linux,
        Some(host) => is_me(host),
        // With the name of the distribution in it, which is compared later.
        None => !linux || folder.trim_matches('"').starts_with(r"\\"),
    }
}

/// Whether a shell means this computer by that name. Windows cuts its own name at 15 letters.
fn is_me(host: &str) -> bool {
    let me = std::env::var("COMPUTERNAME").unwrap_or_default();
    let same = |host: &str| !me.is_empty() && host.eq_ignore_ascii_case(&me);
    same(host) || host.get(..15).is_some_and(same)
}

/// The folder in a title such as `MINGW64:/c/Users/me` or `me@pc: ~/src`.
fn in_title(title: &str, is_me: impl Fn(&str) -> bool) -> Option<String> {
    let (who, folder) = title.split_once(':')?;
    let folder = folder.trim();
    let here = match who.split_once('@') {
        Some((_, host)) => is_me(host),
        // What is `/` for Git Bash is its own folder, and not known.
        None => (who.starts_with("MINGW") || who.starts_with("MSYS")) && folder != "/",
    };
    (here && folder.starts_with(['/', '~'])).then(|| folder.to_owned())
}

/// The folder in the usual prompts of PowerShell and Command Prompt: `PS C:\x>` and `C:\x>`.
fn in_prompt(line: &str) -> Option<String> {
    let (start, _) = line.split_once('>')?;
    // Python and Conda put the name of an environment first.
    let start = match start.strip_prefix('(').and_then(|s| s.split_once(") ")) {
        Some((_, rest)) => rest,
        None => start,
    };
    let folder = start.strip_prefix("PS ").unwrap_or(start);
    let whole = folder.get(1..3) == Some(":\\");
    whole.then(|| folder.to_owned())
}

/// What a shell on Windows says of its folder, as a path. `linux` is the distribution it is in.
///
/// Never one on another computer: Windows would sign in there with the user's name and password
/// just for looking whether it exists, and any program can say so.
fn reported(text: &str, linux: Option<&str>, home: Option<&RemotePath>) -> Option<RemotePath> {
    let text = text.trim_matches('"');
    let Some(linux) = linux else {
        let path = RemotePath::windows(text)?;
        return (path.parent().is_some() && !path.is_share()).then_some(path);
    };
    if let Some(rest) = text.strip_prefix('~') {
        let rest = rest.trim_matches('/');
        return Some(match rest {
            "" => home?.clone(),
            _ => home?.join(rest.as_bytes()),
        });
    }
    // As `wslpath -w` writes it, which is what Windows Terminal wants to hear.
    if let Some(share) = text.strip_prefix(r"\\") {
        let mut parts = share.splitn(3, '\\');
        let server = parts.next()?;
        let ours = matches!(server, "wsl.localhost" | "wsl$") && parts.next()? == linux;
        let path = parts.next().unwrap_or("").replace('\\', "/");
        return RemotePath::absolute(&format!("/{path}")).filter(|_| ours);
    }
    RemotePath::absolute(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_names_a_folder_of_this_computer() {
        let of = |title| in_title(title, |host| host == "PC");
        assert_eq!(of("MINGW64:/c/Users/me").as_deref(), Some("/c/Users/me"));
        assert_eq!(of("me@PC: ~/src").as_deref(), Some("~/src"));
        for other in [
            "me@web-01: /etc",
            "MINGW64:/",
            r"C:\Windows\System32\cmd.exe",
            "vim: /etc/hosts",
            "me@PC: make",
            "Windows PowerShell",
        ] {
            assert_eq!(of(other), None, "{other}");
        }
    }

    #[test]
    fn a_prompt_names_a_folder_of_windows() {
        for (line, folder) in [
            (r"PS C:\Users\me> cd ..", r"C:\Users\me"),
            (r"C:\Program Files>", r"C:\Program Files"),
            (r"(base) PS D:\a> x > y", r"D:\a"),
        ] {
            assert_eq!(in_prompt(line).as_deref(), Some(folder), "{line}");
        }
        for other in [
            r"[web]: PS C:\x>",
            r"me@WEB C:\Users\me>",
            r"PS HKLM:\>",
            r"PS \\nas\data>",
            "$ echo > x",
            r"C:\x",
        ] {
            assert_eq!(in_prompt(other), None, "{other}");
        }
    }

    #[test]
    fn a_report_is_read_as_the_shell_means_it() {
        let home = RemotePath::absolute("/home/me");
        let of = |text, linux| reported(text, linux, home.as_ref()).map(|p| p.to_string());
        assert_eq!(of("/c/Users", None).as_deref(), Some(r"C:\Users"));
        assert_eq!(of("\"C:\\a b\"", None).as_deref(), Some(r"C:\a b"));
        assert_eq!(of("/home/me", None), None);
        assert_eq!(of("/", None), None);
        // Windows would sign in there.
        for share in [
            r"\\evil\share",
            "//evil/share",
            "\"\\\\evil\\share\"",
            r"\\?\UNC\evil\s",
        ] {
            assert_eq!(of(share, None), None, "{share}");
        }
        let ubuntu = |text| of(text, Some("Ubuntu"));
        assert_eq!(ubuntu("~/src").as_deref(), Some("/home/me/src"));
        assert_eq!(ubuntu("~").as_deref(), Some("/home/me"));
        assert_eq!(ubuntu("/etc").as_deref(), Some("/etc"));
        assert_eq!(
            ubuntu(r"\\wsl.localhost\Ubuntu\srv\x").as_deref(),
            Some("/srv/x")
        );
        assert_eq!(ubuntu(r"\\wsl.localhost\Debian\srv"), None);
        assert_eq!(ubuntu(r"C:\Users"), None);
        assert_eq!(ubuntu(r"\\evil\share"), None);
    }

    #[test]
    fn a_report_of_another_computer_is_left_out() {
        let ours = |host, folder, linux| is_ours(host, folder, linux, |h| h == "PC");
        assert!(ours(Some("PC"), "/srv", true) && ours(Some("PC"), "/C:/x", false));
        assert!(!ours(Some("web-01"), "/srv", true) && !ours(Some("web-01"), "/C:/x", false));
        // Without a name it can be anyone's in a Linux.
        assert!(!ours(Some(""), "/srv", true) && !ours(None, "/srv", true));
        assert!(ours(None, r"\\wsl.localhost\Ubuntu\srv", true));
        assert!(ours(None, r"C:\x", false));
    }
}

/// A real shell in the real window.
#[cfg(all(test, unix, feature = "demo"))]
mod shell {
    use std::fs;
    use std::path::Path;
    use std::time::Instant;

    use rune::{App, AppSpec, Env, Runtime};
    use tty_core::NAME;
    use tty_ghostty::{Key, KeyPress, Mods};
    use tty_session::Shell;
    use tty_ssh::Replace;

    use super::*;
    use crate::files::Copy;
    use crate::layout::Layout;
    use crate::state::Link;

    const SIZE: (f32, f32) = (1180.0, 760.0);

    struct Desk {
        run: Runtime<Window>,
        id: PaneId,
        dir: tempfile::TempDir,
        _threads: tokio::runtime::Runtime,
    }

    fn desk() -> Desk {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let app = App::new(AppSpec::without_init(NAME, SIZE, crate::view::view));
        let link = Link {
            app: app.handle(),
            runtime: threads.handle().clone(),
        };
        let mut s = Window::new(link, None);
        s.settings.sidebar_files = true;
        let id = s.add_pane(Source::Local(Shell::at("/bin/sh")));
        let tab = s.new_tab(Layout::Pane(id), id);
        s.tabs.push(tab);
        let mut desk = Desk {
            run: app.with_state(s).headless_runtime(SIZE, Env::default()),
            id,
            dir: tempfile::tempdir().unwrap(),
            _threads: threads,
        };
        desk.until("shell", |s, id| s.panes[&id].is_live());
        desk
    }

    impl Desk {
        fn until(&mut self, what: &str, is: impl Fn(&Window, PaneId) -> bool) {
            let begin = Instant::now();
            while !is(&self.run.state, self.id) {
                assert!(begin.elapsed() < Duration::from_secs(20), "no {what}");
                self.wait(20);
            }
        }

        fn wait(&mut self, millis: u64) {
            for _ in 0..millis / 10 {
                self.run.frame(0.01);
                std::thread::sleep(Duration::from_millis(10));
            }
        }

        fn line(&mut self, text: &str) {
            self.wait(100);
            let s = &mut self.run.state;
            let session = s.panes[&self.id].session.as_ref().unwrap();
            session.text(text.into());
            let enter = KeyPress {
                key: Key::Enter,
                mods: Mods::default(),
                text: None,
            };
            assert!(!s.before_key(self.id, &enter));
            s.panes[&self.id].session.as_ref().unwrap().key(enter);
        }

        fn is_in(&mut self, folder: &Path) {
            let folder = RemotePath::here(&folder.canonicalize().unwrap());
            self.until("such folder", |s, id| shown(s, id) == folder);
        }

        fn click(&mut self, key: &str, second: bool) {
            let ([left, top, w, h], _) = self.run.presented(key).unwrap_or_else(|| panic!("{key}"));
            let (x, y) = (left + w * 0.3, top + h / 2.0);
            self.run.pointer_move(x, y);
            if second {
                self.run.secondary_down(x, y);
                self.run.secondary_up(x, y);
            } else {
                self.run.pointer_down(x, y);
                self.run.pointer_up(x, y);
            }
            self.wait(300);
        }

        fn says(&self, words: &str) -> bool {
            let all = self.run.elements();
            all.iter().any(|e| e.text.as_deref() == Some(words))
        }
    }

    fn shown(s: &Window, id: PaneId) -> Option<RemotePath> {
        let (pane, panel) = s.shown_files()?;
        panel.filter(|_| pane == id)?.folder().cloned()
    }

    #[test]
    fn the_files_of_a_shell_here_follow_it_once_they_are_asked_for() {
        let mut desk = desk();
        // The hosts stay, although the sidebar was on files before.
        desk.wait(300);
        assert!(desk.run.state.shown_files().is_none());
        assert!(desk.run.state.panes[&desk.id].files.is_none());
        let dir = desk.dir.path().to_owned();
        fs::create_dir_all(dir.join("with space/ä")).unwrap();
        desk.line(&format!("cd {}", dir.display()));
        desk.wait(300);
        desk.click("show-Files", false);
        desk.is_in(&dir);
        desk.line("cd 'with space'/ä");
        desk.is_in(&dir.join("with space/ä"));
        // Another shell in it, and back.
        desk.line("sh");
        desk.wait(300);
        desk.line("cd ..");
        desk.is_in(&dir.join("with space"));
        desk.line("exit");
        desk.is_in(&dir.join("with space/ä"));
        // What another computer would print over SSH.
        desk.line("printf '\\033]7;file://web-01/usr\\033\\\\'");
        desk.wait(1200);
        desk.is_in(&dir.join("with space/ä"));
        // A folder that is gone leaves the files where they were.
        fs::create_dir(dir.join("gone")).unwrap();
        desk.line("cd ../..");
        desk.is_in(&dir);
        desk.line("cd gone && rmdir ../gone && sleep 2");
        desk.wait(1500);
        desk.is_in(&dir);
        // The next one begins with the hosts again.
        desk.click("show-Hosts", false);
        assert!(desk.run.state.shown_files().is_none());
    }

    #[test]
    fn a_copy_of_a_tab_begins_in_its_folder() {
        let mut desk = desk();
        let dir = desk
            .dir
            .path()
            .canonicalize()
            .unwrap()
            .join("with space; ä");
        fs::create_dir(&dir).unwrap();
        let tab = desk.run.state.tabs[0].id;
        let found = |s: &Window| s.menu.as_ref().and_then(|m| m.found.clone());
        desk.line(&format!("cd '{}'", dir.display()));
        desk.wait(300);
        desk.click(&crate::view::tab_key(tab), true);
        desk.until("the folder", |s, _| found(s).is_some());
        desk.wait(50);
        desk.click("duplicate-tab-in-folder", false);
        let copy = desk.run.state.focused().unwrap();
        assert_ne!(copy, desk.id);
        let process = |s: &Window| s.panes[&copy].place.process;
        desk.until("the copy", |s, _| process(s).is_some());
        let shell = process(&desk.run.state).unwrap();
        assert_eq!(tty_session::folder_of(shell), Some(dir.clone()));
        // It is the same shell in the list, so nothing else about it changes.
        let source = |id| desk.run.state.panes[&id].source.clone();
        assert!(source(copy) == source(desk.id));

        // One that is gone can't be picked.
        fs::remove_dir(&dir).unwrap();
        desk.click(&crate::view::tab_key(tab), true);
        desk.wait(500);
        assert_eq!(found(&desk.run.state), None);
        assert!(desk.says("Duplicate tab in same folder"));
        desk.click("duplicate-tab-in-folder", false);
        assert_eq!(desk.run.state.tabs.len(), 2);
    }

    /// Its shells are not below the one it was started in.
    #[test]
    fn the_folder_in_tmux_is_not_known() {
        if std::process::Command::new("tmux")
            .arg("-V")
            .output()
            .is_err()
        {
            eprintln!("skipped: no tmux");
            return;
        }
        let mut desk = desk();
        let process = desk.run.state.panes[&desk.id].place.process.unwrap();
        assert!(tty_session::folder_of(process).is_some());
        let socket = desk.dir.path().join("tmux");
        let tmux = format!("tmux -f /dev/null -S {}", socket.display());
        desk.line(&format!("{tmux} new-session 'cd /usr; exec sh'"));
        desk.until("tmux", |_, _| tty_session::folder_of(process).is_none());
        let run = format!("{tmux} kill-server");
        let ended = std::process::Command::new("sh").args(["-c", &run]).status();
        assert!(ended.unwrap().success());
        desk.until("the shell", |_, _| {
            tty_session::folder_of(process).is_some()
        });
    }

    /// Made-up drives. Nothing in the test could delete them, as no files are open.
    #[test]
    fn drives_can_only_be_opened() {
        let mut desk = desk();
        desk.click("show-Files", false);
        let drive = |name: &str| tty_ssh::Entry {
            path: RemotePath::windows(name).unwrap(),
            name: name.into(),
            kind: Kind::Folder,
            link: false,
            size: 0,
            modified: None,
            mode: None,
        };
        let drives = ["C:", "D:"].map(drive).to_vec();
        let id = desk.id;
        desk.run.update(move |s, _| {
            let panel = crate::files::FilesPanel::picture("/", drives);
            s.panes.get_mut(&id).unwrap().files = Some(panel);
        });
        desk.wait(100);
        desk.click("file-0", true);
        assert!(desk.says("Open") && desk.says("Copy path"));
        for not in ["Rename…", "Permissions…", "Delete…"] {
            assert!(!desk.says(not), "{not}");
        }
        desk.run.update(|s, _| s.menu = None);
        desk.click("file-0", false);
        for key in [rune::Key::Delete, rune::Key::Function(2)] {
            desk.run.key(rune::KeyEvent {
                key,
                mods: rune::Mods::NONE,
            });
            desk.wait(50);
            assert!(desk.run.state.dialog.is_none());
        }
    }

    #[test]
    fn files_here_are_edited_copied_and_deleted() {
        let mut desk = desk();
        let dir = desk.dir.path().canonicalize().unwrap();
        fs::create_dir(dir.join("docs")).unwrap();
        fs::write(dir.join("notes.txt"), "one\n").unwrap();
        desk.line(&format!("cd {}", dir.display()));
        desk.wait(300);
        desk.click("show-Files", false);
        desk.is_in(&dir);
        desk.until("rows", |s, id| {
            let panel = s.panes[&id].files.as_ref();
            panel.is_some_and(|p| !p.is_in_use())
        });
        desk.wait(100);
        assert!(!desk.says("Reopen with sudo"));
        assert!(
            desk.run
                .presented(&format!("files-upload-{}", desk.id.0))
                .is_none()
        );
        desk.click("file-1", true);
        for there in [
            "Edit",
            "Copy path",
            "Rename…",
            "Permissions…",
            "Delete…",
            "New folder…",
        ] {
            assert!(desk.says(there), "{there}");
        }
        for not in ["Download…", "Upload…"] {
            assert!(!desk.says(not), "{not}");
        }
        desk.run.update(|s, _| s.menu = None);
        desk.wait(100);

        let id = desk.id;
        desk.click("file-1", false);
        let enter = rune::KeyEvent {
            key: rune::Key::Enter,
            mods: rune::Mods::NONE,
        };
        desk.run.key(enter);
        desk.until("editor", |s, _| {
            s.focused_pane().is_some_and(|p| p.editor.is_some())
        });
        let editor = desk.run.state.focused().unwrap();
        desk.run.state.picture_typing(editor);
        desk.run.state.save_file(editor, None);
        desk.until("saved file", |s, _| !s.panes[&editor].is_unsaved());
        assert_eq!(
            fs::read_to_string(dir.join("notes.txt")).unwrap(),
            "# one\n"
        );
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);

        let items = vec![dir.join("notes.txt")];
        let to = RemotePath::here(&dir.join("docs")).unwrap();
        desk.run
            .state
            .copy(id, Copy::Up { items, to }, Replace::Never);
        desk.until("copy", |s, id| s.panes[&id].copies() == 0);
        assert!(dir.join("docs/notes.txt").exists());

        // The same question as for a server.
        desk.run.update(|s, tx| s.show_tab(0, tx));
        desk.wait(300);
        desk.click("file-0", false);
        let delete = rune::KeyEvent {
            key: rune::Key::Delete,
            mods: rune::Mods::NONE,
        };
        desk.run.key(delete);
        desk.wait(300);
        let words = format!(
            "{}/docs on this computer, with everything inside. This cannot be undone.",
            dir.display()
        );
        assert!(desk.says("Delete docs?") && desk.says(&words));
        desk.run.update(|s, tx| s.answer_sure(tx));
        desk.until("deleted folder", |_, _| !dir.join("docs").exists());
    }
}
