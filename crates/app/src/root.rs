//! Files that follow the shell to root and back, as "Files follow sudo" says.
//!
//! What counts is whose shell it is, which the server's list of programs tells
//! ([`tty_ssh::Finder::find_shell`]). Nothing that is printed can bring this about. The files open
//! the way the shield button does it, except that nobody is ever asked, and that sudo is tried
//! once for each connection. After that, only a press on the button tries it.

use std::sync::{Arc, Weak};
use std::time::Duration;

use rune::Tx;
use tty_ssh::{Connection, Files, RemotePath, Shell, Zeroizing};

use crate::layout::PaneId;
use crate::state::{Pane, Window};

/// How soon to look again when the user is in the middle of something.
const LATER: Duration = Duration::from_millis(400);
/// How often to look whether the shell is still root's, while the files in sight are.
const WATCH: Duration = Duration::from_secs(4);
/// So many of these looks in a row that can't tell, as in `tmux`, and the files go back.
const UNTOLD: u32 = 3;

/// Who wants the files as root.
pub enum Sudo {
    /// The shell became root's.
    Follow,
    Pressed,
    Typed(Zeroizing<String>),
}

/// What is known about root on a connection, or in a container that is reached through it.
pub struct Access {
    connection: Weak<Connection>,
    inside: Option<String>,
    /// Open until the connection ends, so that sudo is asked once. Only with the setting.
    pub files: Option<Files>,
    /// An answer is still to come, so nothing else asks.
    pub busy: bool,
    /// It was tried without a press.
    pub tried: bool,
}

/// The shell of a terminal, as last seen.
#[derive(Default)]
pub struct Seen {
    pub root: Option<bool>,
    pub by_sudo: bool,
    /// Its folder, and the link that leads there for root.
    folder: Option<RemotePath>,
    pub link: Option<RemotePath>,
    /// The button was pressed since it last changed hands. That holds until it does again.
    pub by_hand: bool,
    /// Something was typed into other sessions, too. It holds until the shell stops being root's,
    /// as that may be what made it so.
    pub together: bool,
    /// The files are to be turned once the user is done with something.
    waits: bool,
    /// The next look is due by itself.
    watched: bool,
    /// How many of those there were since one could tell whose shell it is.
    pub untold: u32,
}

impl Access {
    pub fn is_for(&self, connection: &Weak<Connection>, inside: &Option<String>) -> bool {
        self.connection.ptr_eq(connection) && self.inside == *inside
    }
}

impl Window {
    /// What is known about root where a pane is.
    pub fn access(&mut self, id: PaneId) -> Option<&mut Access> {
        let pane = self.panes.get(&id)?;
        let connection = Arc::downgrade(pane.connection.as_ref()?);
        let inside = pane.inside();
        let mut known = self.access.iter();
        let at = known
            .position(|a| a.is_for(&connection, &inside))
            .unwrap_or_else(|| {
                self.access.push(Access {
                    connection,
                    inside,
                    files: None,
                    busy: false,
                    tried: false,
                });
                self.access.len() - 1
            });
        self.access.get_mut(at)
    }

    /// Lets go of root where no terminal is connected any more.
    pub fn close_unused_access(&mut self) {
        let panes = &self.panes;
        self.access.retain(|access| {
            let mut used = panes.values().filter_map(|p| p.connection.as_ref());
            used.any(|c| access.connection.as_ptr() == Arc::as_ptr(c))
        });
    }

    /// After the setting changed.
    pub fn settle_sudo(&mut self) {
        if self.settings.files_follow_sudo {
            if let Some(id) = self.files_pane() {
                self.look_for_root(id);
            }
            return;
        }
        self.access.iter_mut().for_each(|a| a.files = None);
        let places = self.panes.values_mut().map(|p| &mut p.place);
        places.for_each(|place| {
            let seen = &place.seen;
            place.seen = Seen {
                together: seen.together,
                waits: seen.waits,
                watched: seen.watched,
                ..Seen::default()
            };
        });
    }

    /// A look at a terminal found this shell. True when the files are not its user's yet.
    pub fn shell_is(
        &mut self,
        id: PaneId,
        shell: Shell,
        link: RemotePath,
        folder: Option<&RemotePath>,
    ) -> bool {
        if !self.settings.files_follow_sudo {
            return false;
        }
        let Some(pane) = self.panes.get_mut(&id) else {
            return false;
        };
        let seen = &mut pane.place.seen;
        if seen.root.unwrap_or(false) != shell.root {
            seen.by_hand = false;
            seen.together &= shell.root;
        }
        (seen.root, seen.by_sudo) = (Some(shell.root), shell.by_sudo);
        (seen.link, seen.folder) = (Some(link), folder.cloned());
        self.settle_root(id)
    }

    /// Turns the files to the user of the shell, unless someone has chosen otherwise. True when
    /// they still have to turn.
    pub fn settle_root(&mut self, id: PaneId) -> bool {
        let Some(root) = self.wants_other(id) else {
            return false;
        };
        let busy = self.access(id).is_some_and(|a| a.busy);
        if busy || self.is_in_use(id) {
            self.settle_later(id);
        } else if !root {
            self.leave_root(id);
        } else if self.shown_files().is_some_and(|(shown, _)| shown == id) {
            self.files_with_sudo(id, Sudo::Follow);
        }
        true
    }

    /// Whether the files should be root's, if they are not what they should be.
    pub fn wants_other(&self, id: PaneId) -> Option<bool> {
        let pane = self.panes.get(&id)?;
        let panel = pane.files.as_ref().filter(|p| p.opened().is_some())?;
        let seen = &pane.place.seen;
        let wanted = seen.root.filter(|root| *root != panel.is_root())?;
        (self.settings.files_follow_sudo && !seen.by_hand).then_some(wanted)
    }

    /// Whether something was begun with the files as they are. It ends with the rights that the
    /// user saw when it began.
    pub fn is_in_use(&self, id: PaneId) -> bool {
        let panel = self.panes.get(&id).and_then(|p| p.files.as_ref());
        self.dialog.is_some() || self.menu.is_some() || panel.is_some_and(|p| p.is_in_use())
    }

    pub fn settle_later(&mut self, id: PaneId) {
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        if std::mem::replace(&mut pane.place.seen.waits, true) {
            return;
        }
        self.later(id, LATER, move |s, _| {
            if let Some(pane) = s.panes.get_mut(&id) {
                pane.place.seen.waits = false;
            }
            s.settle_root(id);
            s.panes.get(&id).is_some_and(|p| !p.place.seen.waits)
        });
    }

    /// Does something after a while, if the pane still has the same connection then. It says
    /// whether that shows.
    fn later(
        &self,
        id: PaneId,
        wait: Duration,
        then: impl FnOnce(&mut Window, &mut Tx) -> bool + Send + 'static,
    ) {
        let start = self.panes.get(&id).map(Pane::start_count);
        let app = self.link.app.clone();
        self.link.runtime.spawn(async move {
            tokio::time::sleep(wait).await;
            app.update_if(move |s, tx| {
                start.is_some() && s.panes.get(&id).map(Pane::start_count) == start && then(s, tx)
            });
        });
    }

    /// Runs `then` once nothing is begun with the files. True when that was at once.
    pub fn once_free(
        &mut self,
        id: PaneId,
        tx: &mut Tx,
        then: impl FnOnce(&mut Window, &mut Tx) + Send + 'static,
    ) -> bool {
        let free = !self.is_in_use(id);
        match free {
            true => then(self, tx),
            false => self.later(id, LATER, move |s, tx| s.once_free(id, tx, then)),
        }
        free
    }

    /// Looks again and again while the files in sight are root's, and so was the shell. It can end
    /// long after the last line was sent.
    pub fn watch_root(&mut self, id: PaneId) {
        let is_shown = self.settings.files_follow_sudo && self.settings.sidebar_open;
        let shown = self
            .shown_files()
            .filter(|(shown, _)| is_shown && *shown == id);
        let root = shown.is_some_and(|(_, panel)| panel.is_some_and(|p| p.is_root()));
        let Some(pane) = self.panes.get_mut(&id).filter(|_| root) else {
            return;
        };
        let seen = &mut pane.place.seen;
        let chosen = seen.by_hand && seen.root != Some(true);
        if chosen || std::mem::replace(&mut seen.watched, true) {
            return;
        }
        self.later(id, WATCH, move |s, _| {
            if let Some(pane) = s.panes.get_mut(&id) {
                let seen = &mut pane.place.seen;
                seen.watched = false;
                if seen.untold >= UNTOLD {
                    // As if it was the user's. What is open for root stays open.
                    (seen.root, seen.by_hand) = (Some(false), false);
                    (seen.folder, seen.link, seen.untold) = (None, None, 0);
                    s.settle_root(id);
                    return true;
                }
                seen.untold += 1;
            }
            // That comes back here.
            s.look_at_shell(id, false, [Duration::ZERO]);
            false
        });
    }

    /// Back to the user's own files, where the shell is or where they were before.
    fn leave_root(&mut self, id: PaneId) {
        let follow = self.settings.files_follow;
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        let shell = pane.place.seen.folder.clone().filter(|_| follow);
        let before = pane.files.as_mut().and_then(|p| p.leave());
        let there = shell.or(before);
        if let Some(there) = &there {
            pane.place.is_at(there);
        }
        self.open_files(id, there);
    }
}

/// The shield of a pane's files: whether to draw attention to it. `None` where it has no use.
pub fn shield(pane: &Pane) -> Option<bool> {
    let shell = pane.place.seen.root == Some(true);
    let open = pane.files.as_ref().is_some_and(|p| p.is_root());
    let has_use = match pane.is_guest() {
        // Most containers run everything as root. Only a shell shows that this one doesn't.
        true => pane.inside_as_root().is_some() && (shell || open),
        false => pane.connection.as_ref().is_some_and(|c| c.user() != "root"),
    };
    // Example pictures have no connection.
    let has_use = has_use || cfg!(feature = "demo") && (shell || open);
    has_use.then_some(shell && !open)
}

/// Against a real server and its sudo. `TTY_TEST_SUDO=1` says that the account of the password
/// tests may use sudo with its password, and `TTY_TEST_SUDO=free` that it needs none.
#[cfg(all(test, unix, feature = "demo"))]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::time::Instant;

    use rune::{App, AppSpec, Env, Runtime};
    use tty_core::{Host, NAME};
    use tty_ghostty::{Key, KeyPress, Mods};
    use tty_safe::Safe;
    use tty_session::Size;
    use tty_ssh::Ask;

    use super::*;
    use crate::layout::Layout;
    use crate::place::Place;
    use crate::state::{Link, Source, mark};

    const SIZE: (f32, f32) = (1180.0, 760.0);

    struct Desk {
        run: Runtime<Window>,
        id: PaneId,
        password: String,
        server: Child,
        dir: tempfile::TempDir,
        threads: tokio::runtime::Runtime,
    }

    impl Drop for Desk {
        fn drop(&mut self) {
            let _ = self.server.kill();
            let _ = self.server.wait();
        }
    }

    fn tool(name: &str, args: &[&str], at: &Path) {
        let done = Command::new(name).args(args).arg(at).status().unwrap();
        assert!(done.success(), "{name}");
    }

    /// A window with one terminal and its files. Every call of sudo is written down.
    fn desk(kind: &str) -> Option<Desk> {
        let set = |name: &str| std::env::var(name).ok();
        let user = set("TTY_TEST_USER");
        let wanted = set("TTY_TEST_SUDO").filter(|k| k == kind);
        let (Some(user), Some(password), Some(_)) = (user, set("TTY_TEST_PASSWORD"), wanted) else {
            eprintln!("skipped: no account with this kind of sudo");
            return None;
        };
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        let open = |path: PathBuf, mode| {
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        };
        open(dir.path().into(), 0o755);
        for key in ["host_key", "key"] {
            tool("ssh-keygen", &["-qt", "ed25519", "-N", "", "-f"], &at(key));
        }
        let d = dir.path().display();
        fs::write(at("calls"), "").unwrap();
        open(at("calls"), 0o666);
        fs::create_dir(at("bin")).unwrap();
        let sudo = format!("#!/bin/sh\necho \"$*\" >> {d}/calls\nexec /usr/bin/sudo \"$@\"\n");
        fs::write(at("bin/sudo"), sudo).unwrap();
        open(at("bin/sudo"), 0o755);
        // Free again once the port is known.
        let free = std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr());
        let port = free.unwrap().port();
        let config = format!(
            "ListenAddress 127.0.0.1:{port}\nHostKey {d}/host_key\nAuthorizedKeysFile {d}/key.pub\n\
             PidFile none\nStrictModes no\nUsePAM no\nSubsystem sftp internal-sftp\n\
             SetEnv PATH={d}/bin:/usr/bin:/bin:/usr/sbin:/sbin\n"
        );
        fs::write(at("config"), config).unwrap();
        let _ = fs::create_dir_all("/run/sshd");
        let server = Command::new("/usr/sbin/sshd")
            .args(["-D", "-e", "-f"])
            .arg(at("config"))
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
            std::thread::sleep(Duration::from_millis(20));
        }
        let host = Host {
            name: "one".into(),
            address: "127.0.0.1".into(),
            port,
            user,
            key_file: at("key").display().to_string(),
            ..Host::default()
        };

        let threads = tokio::runtime::Runtime::new().unwrap();
        let app = App::new(AppSpec::without_init(NAME, SIZE, crate::view::view));
        let link = Link {
            app: app.handle(),
            runtime: threads.handle().clone(),
        };
        let mut s = Window::new(link, None);
        s.settings.files_follow_sudo = true;
        let connection = connect(&threads, &host, &at("known_hosts"));
        let id = terminal(&mut s, &threads, &host, &connection);
        let run = app.with_state(s).headless_runtime(SIZE, Env::default());
        let mut desk = Desk {
            run,
            id,
            password,
            server,
            dir,
            threads,
        };
        desk.until("the user's files", |s, id| root(s, id) == Some(false));
        Some(desk)
    }

    fn connect(threads: &tokio::runtime::Runtime, host: &Host, known: &Path) -> Arc<Connection> {
        let ask = |ask| match ask {
            Ask::NewHost { answer, .. } => _ = answer.send(true),
            Ask::Account { answer, .. } => _ = answer.send(None),
            Ask::Secrets { .. } | Ask::Notice { .. } | Ask::NoticeNow(_) => {}
        };
        let opening = Connection::open(vec![host.clone()], known.into(), None, ask);
        Arc::new(threads.block_on(opening).unwrap())
    }

    fn terminal(
        s: &mut Window,
        threads: &tokio::runtime::Runtime,
        host: &Host,
        connection: &Arc<Connection>,
    ) -> PaneId {
        let size = Size {
            cols: 80,
            rows: 24,
            cell_width: 8,
            cell_height: 16,
        };
        let id = s.add_pane(Source::Remote(Box::new(host.clone())));
        let tab = s.new_tab(Layout::Pane(id), id);
        s.tabs.push(tab);
        s.active = s.tabs.len() - 1;
        let (wire, number) = threads.block_on(connection.terminal(None, size)).unwrap();
        let pane = s.panes.get_mut(&id).unwrap();
        pane.size = Some(size);
        pane.place = Place::new(&pane.source, connection, number, &mark(id, 0));
        pane.connection = Some(connection.clone());
        s.attach(id, wire);
        s.bring_files(id);
        id
    }

    /// Whether the files are root's, once they are open and nothing is under way.
    fn root(s: &Window, id: PaneId) -> Option<bool> {
        let panel = s.panes[&id].files.as_ref()?;
        let still = panel.is_in_use() || panel.folder().is_none();
        (panel.opened().is_some() && !still).then_some(panel.is_root())
    }

    fn calls_out(s: &Window, id: PaneId) -> bool {
        shield(&s.panes[&id]) == Some(true) && root(s, id) == Some(false)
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
            for _ in 0..millis.div_ceil(10) {
                self.run.frame(0.01);
                std::thread::sleep(Duration::from_millis(10));
            }
        }

        fn key(&mut self, key: Key, ctrl: bool) {
            let press = KeyPress {
                key,
                mods: Mods {
                    ctrl,
                    ..Mods::default()
                },
                text: None,
            };
            let s = &mut self.run.state;
            assert!(!s.before_key(self.id, &press));
            for id in s.typed_into(self.id) {
                s.panes[&id].session.as_ref().unwrap().key(press.clone());
            }
        }

        fn line(&mut self, text: &str) {
            let s = &self.run.state;
            for id in s.typed_into(self.id) {
                let session = s.panes[&id].session.as_ref().unwrap();
                session.text(text.into());
            }
            self.wait(200);
            self.key(Key::Enter, false);
        }

        fn sees(&mut self, text: &str) {
            self.until(text, |s, id| {
                let rows = s.panes[&id].screen.iter().flat_map(|s| &s.rows);
                rows.map(|r| r.text.trim_end()).any(|r| r.contains(text))
            });
        }

        /// Becomes root in the terminal. The question is quoted so that the line itself, which the
        /// terminal shows, does not read like it.
        fn sudo(&mut self) {
            self.line("clear; sudo -k; sudo -p 'word ''please' -i");
            self.sees("word please");
            let password = self.password.clone();
            self.line(&password);
        }

        fn has(&mut self, password: &str) {
            let path = self.dir.path().join("safe");
            let _ = fs::remove_file(&path);
            let mut safe = Safe::create(&path, "correct horse battery staple 9").unwrap();
            let host = self.run.state.panes[&self.id].host().unwrap().clone();
            let id = safe.add("Work", &host.user, password).unwrap();
            safe.assign(&[crate::safe::place(&host)], Some(id)).unwrap();
            self.run.state.safe.open_for_test(safe);
        }

        /// How often Lux tried without a password, and how often it sent one.
        fn tries(&self) -> (usize, usize) {
            let calls = fs::read_to_string(self.dir.path().join("calls")).unwrap();
            let count = |how: &str| calls.lines().filter(|l| l.starts_with(how)).count();
            (count("-n -- /bin/sh"), count("-S -p  -- /bin/sh"))
        }

        fn is_quiet(&self) {
            let s = &self.run.state;
            assert!(s.dialog.is_none() && s.notice.is_none(), "{:?}", s.notice);
        }

        fn folder(&self) -> String {
            let panel = self.run.state.panes[&self.id].files.as_ref();
            panel.unwrap().folder().unwrap().to_string()
        }

        /// Another terminal, on a connection of its own.
        fn another(&mut self) -> PaneId {
            let host = self.run.state.panes[&self.id].host().unwrap().clone();
            let known = self.dir.path().join("known_hosts");
            let connection = connect(&self.threads, &host, &known);
            terminal(&mut self.run.state, &self.threads, &host, &connection)
        }

        fn focus(&mut self, id: PaneId) {
            let app = self.run.state.link.app.clone();
            app.update(move |s, tx| s.focus_pane(id, tx));
            self.id = id;
            self.run.frame(0.01);
        }

        fn is_root(&self) -> bool {
            self.run.state.panes[&self.id]
                .files
                .as_ref()
                .unwrap()
                .is_root()
        }

        fn opens_dialog(&mut self) {
            let dialog = crate::dialogs::Dialog::message("Wait", String::new());
            self.run.state.dialog = Some(dialog);
        }

        fn press(&mut self) {
            let id = self.id;
            self.run.state.turn_root(id);
        }
    }

    #[test]
    fn the_saved_password_opens_root_once_and_the_files_go_back() {
        let Some(mut desk) = desk("1") else { return };
        let password = desk.password.clone();
        desk.has(&password);
        // Whatever a program prints, it is not root.
        desk.line(r"printf '\033]0;root@one: ~\007\033]7;file://one/root\007root@one:~# '; exec -a -bash bash --norc");
        desk.wait(4500);
        assert_eq!(root(&desk.run.state, desk.id), Some(false));
        assert_eq!(desk.tries(), (0, 0));
        desk.line("cd /tmp");
        desk.until("the shell's folder", |s, id| {
            s.panes[&id].files.as_ref().unwrap().folder() == RemotePath::absolute("/tmp").as_ref()
        });
        // Nor is a script with root's rights a shell that somebody is in.
        desk.line(
            "clear; echo 'sleep 5' > /tmp/lux-script; sudo -p 'word ''please' sh /tmp/lux-script",
        );
        desk.sees("word please");
        desk.line(&password);
        desk.wait(4000);
        assert_eq!(root(&desk.run.state, desk.id), Some(false));
        assert_eq!(desk.tries(), (0, 0));
        desk.wait(2000);

        desk.sudo();
        desk.until("root's files", |s, id| root(s, id) == Some(true));
        assert_eq!((desk.folder().as_str(), desk.tries()), ("/root", (1, 1)));
        // A report does not move what root reads. The shell itself does.
        desk.line(r"printf '\033]7;file://one/etc\007'");
        desk.wait(3500);
        assert_eq!(desk.folder(), "/root");
        desk.line("cd /etc/ssl");
        desk.until("root's folder", |s, id| {
            let panel = s.panes[&id].files.as_ref().unwrap();
            panel.folder() == RemotePath::absolute("/etc/ssl").as_ref()
        });

        // A file that was opened as root is saved as root, also after the files went back.
        let (id, at) = (desk.id, desk.dir.path().join("roots"));
        fs::write(&at, "old\n").unwrap();
        fs::set_permissions(&at, fs::Permissions::from_mode(0o600)).unwrap();
        let path = RemotePath::absolute(&at.display().to_string()).unwrap();
        let files = desk.run.state.panes[&id].files.as_ref().unwrap();
        let files = files.root_files().unwrap();
        let app = desk.run.state.link.app.clone();
        app.update(move |s, tx| s.edit_file(id, files, path, true, tx));
        desk.until("the editor", |s, _| {
            s.panes.values().any(|p| p.editor.is_some())
        });
        app.update(move |s, tx| s.focus_pane(id, tx));
        desk.wait(100);

        // While a question is open, the files stay whose they are.
        app.update(move |s, tx| {
            s.show(crate::dialogs::Dialog::message("Wait", String::new()), tx);
        });
        desk.wait(50);
        desk.line("exit");
        desk.wait(2500);
        assert!(desk.run.state.panes[&id].files.as_ref().unwrap().is_root());
        app.update(|s, tx| s.close_dialog(tx));
        desk.until("the user's files", |s, id| root(s, id) == Some(false));
        assert_eq!(desk.folder(), "/tmp");
        let editors = desk.run.state.panes.iter();
        let mut editors = editors.filter(|(_, p)| p.editor.is_some());
        let editor = *editors.next().unwrap().0;
        desk.run.state.picture_typing(editor);
        desk.run.state.save_file(editor, None);
        desk.until("the saved file", |s, _| !s.panes[&editor].is_unsaved());
        assert_eq!(fs::read_to_string(&at).unwrap(), "# old\n");

        // Again, through what is still open.
        desk.sudo();
        desk.until("root's files", |s, id| root(s, id) == Some(true));
        // Turned back by hand, they stay so until the shell changes hands.
        desk.press();
        desk.until("the user's files", |s, id| root(s, id) == Some(false));
        desk.line("true");
        desk.wait(4000);
        assert!(calls_out(&desk.run.state, desk.id));
        desk.key(Key::Char('d'), true);
        desk.until("a plain shield", |s, id| {
            shield(&s.panes[&id]) == Some(false)
        });
        assert_eq!(desk.tries(), (1, 1));
        desk.is_quiet();

        // Another terminal of the connection takes what is open.
        let s = &mut desk.run.state;
        let pane = &s.panes[&id];
        let (host, connection) = (pane.host().unwrap().clone(), pane.connection.clone());
        desk.id = terminal(s, &desk.threads, &host, &connection.unwrap());
        desk.until("the user's files", |s, id| root(s, id) == Some(false));
        desk.sudo();
        desk.until("root's files", |s, id| root(s, id) == Some(true));
        assert_eq!(desk.tries(), (1, 1));
        // Nothing stays open with nobody there.
        desk.run
            .state
            .panes
            .values_mut()
            .for_each(|p| p.connection = None);
        desk.run.state.close_unused();
        assert!(desk.run.state.access.is_empty());
    }

    #[test]
    fn a_wrong_password_is_sent_once_and_a_typed_one_opens_until_the_end() {
        let Some(mut desk) = desk("1") else { return };
        desk.has("not it");
        for _ in 0..2 {
            desk.sudo();
            desk.until("a shield that calls out", calls_out);
            desk.line("true");
            desk.wait(4000);
            assert_eq!(desk.tries(), (1, 1));
            desk.line("exit");
            desk.until("a plain shield", |s, id| {
                shield(&s.panes[&id]) == Some(false)
            });
        }
        desk.is_quiet();
        desk.sudo();
        desk.until("a shield that calls out", calls_out);
        // Pressed, it asks, and does not send the saved one again.
        desk.press();
        desk.until("the question", |s, _| s.dialog.is_some());
        assert_eq!(desk.tries(), (2, 1));
        desk.run.state.dialog = None;
        let typed = Zeroizing::new(desk.password.clone());
        desk.run.state.files_with_sudo(desk.id, Sudo::Typed(typed));
        desk.until("root's files", |s, id| root(s, id) == Some(true));
        desk.line("exit");
        desk.until("the user's files", |s, id| root(s, id) == Some(false));
        desk.sudo();
        desk.until("root's files", |s, id| root(s, id) == Some(true));
        assert_eq!(desk.tries(), (2, 2));
        desk.is_quiet();
        // Turned off, nothing stays open.
        desk.run.state.settings.files_follow_sudo = false;
        desk.run.state.settle_sudo();
        assert!(desk.run.state.access.iter().all(|a| a.files.is_none()));
    }

    #[test]
    fn without_a_password_or_the_setting_nothing_is_sent() {
        let Some(mut desk) = desk("1") else { return };
        let password = desk.password.clone();
        desk.run.state.settings.files_follow_sudo = false;
        desk.sudo();
        desk.wait(4500);
        assert_eq!(shield(&desk.run.state.panes[&desk.id]), Some(false));
        assert_eq!(desk.tries(), (0, 0));
        desk.line("exit");
        desk.sees("logout");
        // What is typed while sudo lets go of the terminal is lost.
        desk.wait(1000);
        desk.run.state.settings.files_follow_sudo = true;
        // The safe is closed, and stays so.
        desk.sudo();
        desk.until("a shield that calls out", calls_out);
        desk.wait(3500);
        assert_eq!(desk.tries(), (1, 0));
        desk.is_quiet();

        // Typed into several sessions, no password goes out, also not later.
        let Some(mut desk) = self::desk("1") else {
            return;
        };
        desk.has(&password);
        let first = desk.id;
        let s = &mut desk.run.state;
        let pane = &s.panes[&first];
        let (host, connection) = (pane.host().unwrap().clone(), pane.connection.clone());
        desk.id = terminal(s, &desk.threads, &host, &connection.unwrap());
        let s = &mut desk.run.state;
        let at = s.active;
        s.tabs[at].together = Some([first, desk.id].into());
        desk.sudo();
        desk.until("a shield that calls out", calls_out);
        desk.run.state.tabs[at].together = None;
        desk.line("true");
        desk.wait(4000);
        desk.id = first;
        desk.run.state.active = 0;
        desk.run.state.look_for_root(first);
        desk.until("a shield that calls out", calls_out);
        assert_eq!(desk.tries(), (1, 0));
        // Neither does one for root through `su` alone.
        desk.run.state.access.clear();
        let shell = Shell {
            root: true,
            by_sudo: false,
        };
        let s = &mut desk.run.state;
        s.panes.get_mut(&first).unwrap().place.seen = Seen::default();
        s.shell_is(first, shell, RemotePath::absolute("/").unwrap(), None);
        desk.wait(2000);
        assert_eq!(desk.tries(), (2, 0));
        desk.is_quiet();
    }

    #[test]
    fn sudo_without_a_password_needs_none() {
        let Some(mut desk) = desk("free") else { return };
        for _ in 0..2 {
            desk.line("sudo su");
            desk.until("root's files", |s, id| root(s, id) == Some(true));
            desk.line("exit");
            desk.until("the user's files", |s, id| root(s, id) == Some(false));
        }
        assert_eq!(desk.tries(), (1, 0));
        desk.is_quiet();
    }

    /// Without "Files follow sudo", as at first.
    #[test]
    fn a_press_goes_where_roots_shell_is() {
        let Some(mut desk) = desk("free") else { return };
        desk.run.state.settings.files_follow_sudo = false;
        // The user's own shell leaves the folder in sight as it is.
        let usr = RemotePath::absolute("/usr").unwrap();
        desk.run.state.show_folder(desk.id, usr);
        desk.until("the folder", |s, id| {
            let panel = s.panes[&id].files.as_ref();
            panel
                .and_then(|p| p.folder())
                .is_some_and(|f| f.to_string() == "/usr")
                && root(s, id).is_some()
        });
        desk.press();
        desk.until("root's files", |s, id| root(s, id) == Some(true));
        assert_eq!(desk.folder(), "/usr");
        desk.press();
        desk.until("the user's files", |s, id| root(s, id) == Some(false));

        // A program is no shell.
        desk.line("sudo sh -c 'cd /var; sleep 6'");
        desk.wait(1500);
        desk.press();
        desk.until("root's files", |s, id| root(s, id) == Some(true));
        assert_eq!(desk.folder(), "/usr");
        desk.press();
        desk.until("the user's files", |s, id| root(s, id) == Some(false));
        desk.wait(5000);

        desk.line("sudo -i");
        desk.wait(2000);
        assert_eq!(desk.folder(), "/usr");
        desk.press();
        desk.until("root's files", |s, id| root(s, id) == Some(true));
        assert_eq!(desk.folder(), "/root");
        desk.line("cd /etc/ssh");
        desk.wait(3000);
        assert_eq!(desk.folder(), "/etc/ssh");
    }

    #[test]
    fn a_wrong_password_is_not_sent_over_another_connection() {
        let Some(mut desk) = desk("1") else { return };
        desk.has("not it");
        // As a startup command does it: no key is pressed.
        let becomes_root = |desk: &mut Desk, id| {
            desk.focus(id);
            let session = desk.run.state.panes[&id].session.as_ref().unwrap();
            session.text("clear; sudo -k; sudo -p 'word ''please' -i\r".into());
            desk.sees("word please");
            let password = desk.password.clone();
            let session = desk.run.state.panes[&id].session.as_ref().unwrap();
            session.text(format!("{password}\r"));
            desk.sees("root@");
        };
        let (first, second) = (desk.id, desk.another());
        for id in [second, first] {
            desk.focus(id);
            desk.until("the user's files", |s, id| root(s, id) == Some(false));
        }
        // Until they were looked at.
        desk.wait(4000);
        // Both at once, before either has an answer.
        for id in [first, second] {
            let shell = Shell {
                root: true,
                by_sudo: true,
            };
            let s = &mut desk.run.state;
            s.active = s.tabs.iter().position(|t| t.focus == id).unwrap();
            assert!(s.shell_is(id, shell, RemotePath::absolute("/").unwrap(), None));
        }
        desk.wait(8000);
        assert_eq!(desk.tries(), (2, 1));

        // Every connection is a new one.
        for _ in 0..2 {
            let panes = desk.run.state.panes.values_mut();
            panes.for_each(|p| p.connection = None);
            let s = &mut desk.run.state;
            s.close_unused();
            assert!(s.access.is_empty());
            // The host is asked for from a pane that is still there.
            let id = desk.another();
            becomes_root(&mut desk, id);
            desk.until("a shield that calls out", calls_out);
            desk.wait(1000);
            assert_eq!(desk.tries().1, 1);
        }
        desk.is_quiet();
        desk.press();
        desk.until("the question", |s, _| s.dialog.is_some());
        assert_eq!(desk.tries().1, 1);
        desk.run.state.dialog = None;

        // Another name for the same password changes nothing. Another password does.
        let password = desk.password.clone();
        let s = &mut desk.run.state;
        let of = s.safe.opened_safe().unwrap().accounts()[0].clone();
        s.change_safe(|safe| safe.edit(of.id, "Other", &of.user, Some("not it")));
        desk.press();
        desk.until("the question", |s, _| s.dialog.is_some());
        assert_eq!(desk.tries().1, 1);
        desk.run.state.dialog = None;
        let s = &mut desk.run.state;
        s.change_safe(|safe| safe.edit(of.id, "Other", &of.user, Some(&password)));
        desk.press();
        desk.until("root's files", |s, id| root(s, id) == Some(true));
        assert_eq!(desk.tries().1, 2);
    }

    #[test]
    fn a_script_that_sudo_reads_gets_no_password() {
        let Some(mut desk) = desk("1") else { return };
        let password = desk.password.clone();
        desk.has(&password);
        let file = desk.dir.path().join("script").display().to_string();
        // Busy, and waiting for an answer, as an installer does.
        for script in ["sleep 60", "read x < /dev/tty"] {
            fs::write(&file, format!("{script}\n")).unwrap();
            for (before, after) in [
                (format!("cat {file} | "), String::new()),
                ("sleep 60 | ".into(), String::new()),
                (String::new(), format!(" < {file}")),
            ] {
                desk.line(&format!(
                    "clear; sudo -k; {before}sudo -p 'word ''please' bash{after}"
                ));
                desk.sees("word please");
                desk.line(&password);
                desk.wait(4000);
                assert_eq!(desk.run.state.panes[&desk.id].place.seen.root, Some(false));
                assert_eq!(desk.tries(), (0, 0), "{before}{script}{after}");
                desk.key(Key::Char('c'), true);
                desk.wait(700);
            }
        }
        desk.is_quiet();
        desk.sudo();
        desk.until("root's files", |s, id| root(s, id) == Some(true));
    }

    #[test]
    fn a_line_for_several_sends_nothing_later() {
        let Some(mut desk) = desk("1") else { return };
        let password = desk.password.clone();
        desk.has(&password);
        let (first, second) = (desk.id, desk.another());
        desk.focus(second);
        desk.until("the user's files", |s, id| root(s, id) == Some(false));
        desk.focus(first);
        let at = desk.run.state.active;
        desk.run.state.tabs[at].together = Some([first, second].into());
        desk.sudo();
        desk.until("a shield that calls out", calls_out);
        desk.run.state.tabs[at].together = None;
        // Enter, before anything could look at the second one.
        desk.focus(second);
        desk.key(Key::Enter, false);
        desk.until("a shield that calls out", calls_out);
        desk.line("true");
        desk.wait(4000);
        assert_eq!(desk.tries().1, 0);
        desk.line("exit");
        desk.until("a plain shield", |s, id| {
            shield(&s.panes[&id]) == Some(false)
        });
        assert!(!desk.run.state.panes[&second].place.seen.together);
    }

    #[test]
    fn root_ends_with_a_shell_that_ends_late() {
        let Some(mut desk) = desk("1") else { return };
        let password = desk.password.clone();
        desk.has(&password);
        let id = desk.id;
        desk.sudo();
        desk.until("root's files", |s, id| root(s, id) == Some(true));
        // Longer than the looks after Enter.
        desk.line("sleep 5; exit");
        desk.wait(4000);
        assert!(desk.is_root());
        desk.until("the user's files", |s, id| root(s, id) == Some(false));

        // Opened with a press while the shell is root's, they go back just as well.
        desk.sudo();
        desk.until("root's files", |s, id| root(s, id) == Some(true));
        for is_root in [false, true] {
            desk.press();
            desk.until("the other files", |s, id| root(s, id) == Some(is_root));
        }
        desk.line("sleep 5; exit");
        desk.until("the user's files", |s, id| root(s, id) == Some(false));

        // With the hosts in front nothing looks. `lux name` still opens as the user.
        desk.sudo();
        desk.until("root's files", |s, id| root(s, id) == Some(true));
        desk.run.state.settings.sidebar_files = false;
        desk.line("exit");
        desk.wait(6000);
        assert!(desk.is_root());
        let at = desk.dir.path().join("secret");
        fs::write(&at, "only root\n").unwrap();
        fs::set_permissions(&at, fs::Permissions::from_mode(0o600)).unwrap();
        desk.line("clear");
        desk.wait(500);
        for name in ["secret", "calls"] {
            let text = format!("lux {}", desk.dir.path().join(name).display());
            for c in text.chars() {
                let press = KeyPress {
                    key: Key::Char(c),
                    mods: Mods::default(),
                    text: Some(c.to_string()),
                };
                let s = &mut desk.run.state;
                s.before_key(id, &press);
                let session = s.panes[&id].session.as_ref().unwrap();
                session.text(c.to_string());
                desk.wait(20);
            }
            desk.wait(300);
            let enter = KeyPress {
                key: Key::Enter,
                mods: Mods::default(),
                text: None,
            };
            assert!(desk.run.state.before_key(id, &enter));
            desk.wait(1500);
            let mut editors = desk
                .run
                .state
                .panes
                .values()
                .filter_map(|p| p.editor.as_ref());
            assert_eq!(editors.next().is_some(), name == "calls", "{name}");
            desk.focus(id);
        }
        // They turn when they are shown again.
        desk.run.state.settings.sidebar_files = true;
        desk.focus(id);
        desk.until("the user's files", |s, id| root(s, id) == Some(false));
    }

    #[test]
    fn the_files_keep_their_user_under_a_dialog() {
        let Some(mut desk) = desk("1") else { return };
        let password = desk.password.clone();
        desk.has(&password);
        // Opened while sudo still answers to the button.
        desk.press();
        desk.opens_dialog();
        desk.wait(4000);
        assert!(!desk.is_root() && desk.tries() == (1, 1));
        desk.run.state.dialog = None;
        desk.until("root's files", |s, id| root(s, id) == Some(true));
        // And on the way back.
        desk.press();
        desk.opens_dialog();
        desk.wait(3000);
        assert!(desk.is_root());
        desk.run.state.dialog = None;
        desk.until("the user's files", |s, id| root(s, id) == Some(false));
        // The question for a password waits as well.
        desk.run.state.settings.files_follow_sudo = false;
        desk.run.state.settle_sudo();
        desk.has("not it");
        desk.press();
        desk.opens_dialog();
        desk.wait(4000);
        let is_question = |s: &Window| matches!(s.dialog, Some(crate::dialogs::Dialog::Sudo(_)));
        assert!(desk.run.state.dialog.is_some() && !is_question(&desk.run.state));
        desk.run.state.dialog = None;
        desk.until("the question", |s, _| is_question(s));
    }

    #[test]
    fn a_save_in_another_program_goes_to_the_server() {
        let Some(mut desk) = desk("1") else { return };
        let (id, at) = (desk.id, desk.dir.path().to_owned());
        desk.run.state.paths = Some(tty_core::Paths::in_dir(&at.join("lux")));
        // Writes down what it is to open.
        let program = at.join("my editor");
        let script = format!("#!/bin/sh\nprintf %s \"$1\" > {}/asked\n", at.display());
        fs::write(&program, script).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        desk.run.state.settings.external_editor = program.display().to_string();
        let password = desk.password.clone();
        desk.has(&password);
        desk.sudo();
        desk.until("root's files", |s, id| root(s, id) == Some(true));

        // A name that a shell would take apart.
        let there = at.join("-a $(id) b.conf");
        fs::write(&there, "old\r\n").unwrap();
        fs::set_permissions(&there, fs::Permissions::from_mode(0o600)).unwrap();
        let path = RemotePath::absolute(there.to_str().unwrap()).unwrap();
        let files = desk.run.state.panes[&id].files.as_ref().unwrap();
        let files = files.root_files().unwrap();
        let open = |desk: &Desk, path: &RemotePath, files: &Arc<tty_ssh::Files>| {
            let (path, files) = (path.clone(), files.clone());
            let app = desk.run.state.link.app.clone();
            app.update(move |s, tx| s.open_file(id, files, path, true, tx));
        };
        let editors = |s: &Window| {
            let all = s.panes.iter().filter(|(_, p)| p.editor.is_some());
            all.map(|(id, _)| *id).collect::<Vec<_>>()
        };
        let asked =
            |_: &Window, _| fs::read_to_string(at.join("asked")).is_ok_and(|a| !a.is_empty());
        open(&desk, &path, &files);
        desk.until("the program", asked);
        let copy = PathBuf::from(fs::read_to_string(at.join("asked")).unwrap());
        assert_eq!(copy.file_name(), there.file_name());
        assert_eq!(fs::read(&copy).unwrap(), b"old\r\n");
        assert_eq!(desk.run.state.focused(), Some(id), "the terminal stays");
        let editor = editors(&desk.run.state)[0];

        // Autosaves stay here until someone asks for the upload, and are told about once.
        let card = |desk: &Desk| {
            let link = desk.run.state.look();
            crate::outside::card(&desk.run.state, link).is_some()
        };
        assert!(!card(&desk));
        fs::write(&copy, "ne").unwrap();
        // Closing it right away would lose that.
        assert!(desk.run.state.panes[&editor].is_unsaved());
        desk.wait(1500);
        assert!(card(&desk) && desk.run.state.dialog.is_none());
        desk.run.update(|s, _| s.dismiss_outside(editor));
        fs::write(&copy, "new").unwrap();
        desk.wait(1500);
        assert!(!card(&desk));
        assert!(desk.run.state.panes[&editor].is_unsaved());
        assert_eq!(fs::read(&there).unwrap(), b"old\r\n");
        desk.run.update(|s, tx| s.close_pane(editor, tx));
        assert!(desk.run.state.dialog.is_some(), "it asks first");
        desk.run.update(|s, tx| s.close_dialog(tx));
        assert_eq!(editors(&desk.run.state), [editor]);

        // What was saved right before the upload goes with it.
        fs::write(&copy, "new\r\n").unwrap();
        desk.run.update(|s, _| s.save_file(editor, None));
        desk.until("the upload", |_, _| {
            fs::read(&there).is_ok_and(|now| now == b"new\r\n")
        });
        desk.until("a saved file", |s, _| !s.panes[&editor].is_unsaved());
        assert_eq!(
            fs::metadata(&there).unwrap().permissions().mode() & 0o777,
            0o600
        );

        // A second time it is the same copy.
        fs::remove_file(at.join("asked")).unwrap();
        open(&desk, &path, &files);
        desk.until("the program again", asked);
        assert_eq!(
            fs::read_to_string(at.join("asked")).unwrap(),
            copy.to_str().unwrap()
        );
        assert_eq!(editors(&desk.run.state), [editor]);

        // After an upload the next change is told about again, but not over the file's own tab.
        desk.run.update(|s, tx| s.focus_pane(id, tx));
        fs::write(&copy, "newer").unwrap();
        desk.until("the card", |s, _| {
            crate::outside::card(s, s.look()).is_some()
        });
        desk.run.update(|s, _| s.save_file(editor, None));
        desk.until("a saved file", |s, _| !s.panes[&editor].is_unsaved());
        assert!(!card(&desk));

        // The rest is with an upload on every save.
        desk.run.state.settings.expert = true;
        desk.run.state.settings.auto_upload = true;
        // Someone else changes it. Saves ask once, and nothing is lost until the answer.
        desk.wait(500);
        fs::write(&there, "somebody else's\n").unwrap();
        for text in ["mine\n", "mine again\n"] {
            fs::write(&copy, text).unwrap();
            desk.wait(2000);
            assert_eq!(fs::read(&there).unwrap(), b"somebody else's\n");
        }
        assert!(desk.run.state.dialog.is_some() && desk.run.state.later.is_empty());
        assert!(desk.run.state.panes[&editor].is_unsaved());
        desk.run.update(|s, tx| s.answer_sure(tx));
        desk.until("the upload over it", |_, _| {
            fs::read(&there).is_ok_and(|now| now == b"mine again\n")
        });
        desk.until("a saved file", |s, _| !s.panes[&editor].is_unsaved());

        // What is no text is not uploaded, and counts as not saved.
        fs::write(&copy, [0xff, 0xfe, 0]).unwrap();
        desk.until("the refusal", |s, _| s.dialog.is_some());
        assert!(desk.run.state.panes[&editor].is_unsaved());
        assert_eq!(fs::read(&there).unwrap(), b"mine again\n");
        desk.run.update(|s, tx| s.close_dialog(tx));
        fs::write(&copy, "text\n").unwrap();
        desk.until("the last upload", |s, _| {
            let same = fs::read(&there).is_ok_and(|now| now == b"text\n");
            same && !s.panes[&editor].is_unsaved()
        });

        desk.run.update(|s, tx| s.close_pane(editor, tx));
        desk.wait(100);
        assert!(editors(&desk.run.state).is_empty());
        assert_eq!(fs::read_dir(at.join("lux/edits")).unwrap().count(), 0);

        // A file of this computer needs no copy.
        fs::remove_file(at.join("asked")).unwrap();
        open(&desk, &path, &Arc::new(tty_ssh::Files::local()));
        desk.until("the local file", asked);
        assert_eq!(
            fs::read_to_string(at.join("asked")).unwrap(),
            there.to_str().unwrap()
        );
        assert!(editors(&desk.run.state).is_empty());

        // Without the program it opens here.
        desk.run.state.settings.external_editor = at.join("gone").display().to_string();
        open(&desk, &path, &files);
        desk.until("the editor", |s, _| {
            s.focused_pane().is_some_and(|p| {
                let editor = p.editor.as_ref();
                editor.is_some_and(|e| e.outside.is_none())
            })
        });
        assert_eq!(fs::read_dir(at.join("lux/edits")).unwrap().count(), 0);

        // Asked for there after all, a saved file moves over.
        fs::remove_file(at.join("asked")).unwrap();
        desk.run.state.settings.external_editor = program.display().to_string();
        open(&desk, &path, &files);
        desk.until("the program once more", asked);
        let all = editors(&desk.run.state);
        assert_eq!(all.len(), 1);
        let editor = desk.run.state.panes[&all[0]].editor.as_ref().unwrap();
        assert!(editor.outside.is_some());
    }

    #[test]
    fn root_ends_behind_a_tab_with_an_open_file() {
        let Some(mut desk) = desk("1") else { return };
        let password = desk.password.clone();
        desk.has(&password);
        let first = desk.id;
        let calls = desk.dir.path().join("calls").display().to_string();
        let files = desk.run.state.panes[&first].files.as_ref().unwrap();
        let (files, path) = (files.opened().unwrap(), RemotePath::absolute(&calls));
        let app = desk.run.state.link.app.clone();
        app.update(move |s, tx| s.edit_file(first, files, path.unwrap(), false, tx));
        let editor = |s: &Window| {
            let mut panes = s.panes.iter();
            panes.find(|(_, p)| p.editor.is_some()).map(|(id, _)| *id)
        };
        desk.until("the editor", |s, _| editor(s).is_some());
        let editor = editor(&desk.run.state).unwrap();
        desk.focus(first);
        desk.sudo();
        desk.until("root's files", |s, id| root(s, id) == Some(true));
        let second = desk.another();
        desk.focus(first);
        desk.line("sleep 5; exit");
        desk.focus(second);
        desk.wait(8000);
        desk.focus(editor);
        desk.id = first;
        assert!(desk.is_root());
        desk.until("the user's files", |s, id| root(s, id) == Some(false));
    }

    #[test]
    fn the_files_go_back_when_nobody_can_tell() {
        let Some(mut desk) = desk("1") else { return };
        // Only its name counts.
        let tmux = desk.dir.path().join("tmux");
        fs::write(&tmux, "#!/bin/sh\nread x\n").unwrap();
        fs::set_permissions(&tmux, fs::Permissions::from_mode(0o755)).unwrap();
        let line = "clear; sudo -k; sudo -p 'word ''please' -i";
        desk.line(&format!("{line}; {}", tmux.display()));
        desk.sees("word please");
        let password = desk.password.clone();
        desk.line(&password);
        desk.until("a shield that calls out", calls_out);
        desk.press();
        desk.until("the question", |s, _| s.dialog.is_some());
        desk.run.state.dialog = None;
        let typed = Zeroizing::new(password);
        desk.run.state.files_with_sudo(desk.id, Sudo::Typed(typed));
        desk.until("root's files", |s, id| root(s, id) == Some(true));
        // Only looks in a row count.
        let id = desk.id;
        let pane = desk.run.state.panes.get_mut(&id).unwrap();
        pane.place.seen.untold = UNTOLD - 1;
        desk.until("a look that tells", |s, id| {
            s.panes[&id].place.seen.untold == 0
        });
        assert_eq!(root(&desk.run.state, id), Some(true));

        desk.line("exit");
        desk.wait(8000);
        assert!(desk.is_root());
        desk.until("the user's files", |s, id| root(s, id) == Some(false));
        assert_ne!(desk.folder(), "/root");
        // It ends, and the next root shell needs no password.
        desk.key(Key::Enter, false);
        desk.wait(500);
        desk.sudo();
        desk.until("root's files", |s, id| root(s, id) == Some(true));
        assert_eq!(desk.tries(), (2, 1));
        desk.is_quiet();
    }

    #[test]
    fn all_text_for_several_is_remembered() {
        let Some(mut desk) = desk("1") else { return };
        let (first, second) = (desk.id, desk.another());
        let s = &mut desk.run.state;
        let sends: [fn(&mut Window); 2] = [
            |s| s.type_command("true"),
            |s| assert!(s.ime(&rune::Ime::Commit("true".into()))),
        ];
        for send in sends {
            for together in [false, true] {
                s.tabs[s.active].together = together.then(|| [first, second].into());
                s.typing = Some(second);
                send(s);
                for id in [first, second] {
                    let seen = &mut s.panes.get_mut(&id).unwrap().place.seen;
                    assert_eq!(std::mem::take(&mut seen.together), together);
                }
            }
        }
    }

    /// The name of a folder is the server's word, or that of anyone who may make one there.
    #[test]
    fn a_copy_of_a_tab_begins_in_its_folder_and_runs_nothing() {
        let kind = std::env::var("TTY_TEST_SUDO").unwrap_or_default();
        let Some(mut desk) = desk(&kind) else { return };
        let (first, tab) = (desk.id, desk.run.state.tabs[0].id);
        desk.run.state.known_hosts_file = Some(desk.dir.path().join("known_hosts"));
        desk.line("D=$(mktemp -d); cd $D; echo at $PWD.");
        let found = |s: &Window| s.menu.as_ref().and_then(|m| m.found.clone());
        let menu = |desk: &mut Desk| {
            desk.wait(500);
            let at = rune::PointerPress { x: 9.0, y: 9.0 };
            let about = crate::menus::About::Tab(tab);
            desk.run.update(move |s, _| s.open_menu(about, at));
        };
        for bad in [
            r"x\047; touch ran; \047",
            r"x\ntouch ran\n",
            r"x\041\041",
            r"\303\251",
            "gone",
        ] {
            desk.line(&format!("cd $D; N=$(printf '{bad}.'); mkdir \"${{N%.}}\""));
            desk.line("cd \"${N%.}\"; pwd");
            if bad == "gone" {
                desk.line("rmdir $D/gone");
            }
            menu(&mut desk);
            desk.wait(1500);
            assert_eq!(found(&desk.run.state), None, "{bad}");
        }
        desk.line("mkdir \"$D/a b;\\$(touch ran)\"; cd \"$D/a b;\\$(touch ran)\"");
        menu(&mut desk);
        desk.until("the folder", |s, _| found(s).is_some());
        let at = found(&desk.run.state).unwrap();
        let folder = at.folder.clone();
        assert!(folder.ends_with("/a b;$(touch ran)"), "{folder}");
        // A startup command would lead elsewhere, and a folder of another session is refused.
        let pane = desk.run.state.panes.get_mut(&first).unwrap();
        let Source::Remote(host) = &mut pane.source else {
            panic!("not a host");
        };
        host.start = "cd /; touch ran".into();
        desk.run.update(move |s, tx| {
            let old = crate::menus::At {
                start: at.start + 1,
                ..at.clone()
            };
            s.duplicate_tab_in(tab, &old, tx);
            assert_eq!(s.tabs.len(), 1);
            s.duplicate_tab_in(tab, &at, tx);
        });
        desk.id = desk.run.state.focused().unwrap();
        assert_ne!(desk.id, first);
        desk.until("the copy", |s, id| s.panes[&id].is_live());
        desk.wait(500);
        desk.line("pwd | sed 's/^/in /'; ls -a | wc -l | sed 's/$/ files/'");
        desk.sees("$(touch ran)");
        desk.sees("2 files");
        let wanted = folder.clone();
        desk.until("its files", move |s, id| {
            let panel = s.panes[&id].files.as_ref();
            panel.is_some_and(|p| p.folder().is_some_and(|f| f.to_string() == wanted))
        });
        let parent = Path::new(&folder).parent().unwrap();
        assert!(!parent.join("ran").exists());
        let _ = fs::remove_dir_all(parent);
    }

    /// `TTY_TEST_ROOT_CONTAINER` has the name of one that runs, and that only root sees.
    #[test]
    fn containers_of_root_show_while_its_files_do() {
        let Ok(name) = std::env::var("TTY_TEST_ROOT_CONTAINER") else {
            eprintln!("skipped: no container of root");
            return;
        };
        let kind = std::env::var("TTY_TEST_SUDO").unwrap_or_default();
        let Some(mut desk) = desk(&kind) else { return };
        let first = desk.id;
        let s = &mut desk.run.state;
        s.settings.files_follow_sudo = false;
        s.library.put(s.panes[&first].host().unwrap().clone());
        let host = s.library.by_title("one").unwrap().clone();
        s.panes.get_mut(&first).unwrap().source = Source::Remote(Box::new(host.clone()));
        let of_root = |s: &Window| {
            let found = s.finds.of(s.library.by_title("one")?)?;
            let guest = found.guests.iter().find(|g| g.root && g.name == name)?;
            Some((guest.clone(), s.is_fresh(&host, found, guest)))
        };
        let fresh = |s: &Window| of_root(s).map(|(_, fresh)| fresh);
        let calls = |desk: &Desk| {
            let calls = fs::read_to_string(desk.dir.path().join("calls")).unwrap();
            calls.lines().map(str::to_owned).collect::<Vec<_>>()
        };
        // The script has more than one line.
        let sudos = |desk: &Desk| {
            let calls = calls(desk);
            let starts = |l: &&String| ["-n ", "-S ", "podman "].iter().any(|b| l.starts_with(b));
            calls.iter().filter(starts).count()
        };
        s.look_after_sign_in(&host);
        desk.until("a look", |s, _| s.finds.of(&host).is_some_and(|f| f.fresh));
        assert_eq!((fresh(&desk.run.state), sudos(&desk)), (None, 0));

        let asks = kind != "free";
        if asks {
            // Refused, root shows nothing.
            desk.has("not it");
            desk.press();
            desk.until("the question", |s, _| s.dialog.is_some());
            desk.run.state.dialog = None;
            desk.wait(1500);
            assert_eq!(fresh(&desk.run.state), None);
            let password = desk.password.clone();
            desk.has(&password);
        }
        desk.press();
        desk.until("root's container", |s, _| fresh(s) == Some(true));
        let once = sudos(&desk);
        assert_eq!(once, if asks { 4 } else { 1 });
        // Looked at again, with the same sudo.
        for _ in 0..2 {
            desk.run.state.finds.forget(host.id);
            desk.run.state.look_with_root(first);
            desk.until("root's container", |s, _| fresh(s) == Some(true));
        }
        assert_eq!(sudos(&desk), once);

        let (guest, _) = of_root(&desk.run.state).unwrap();
        let line = crate::picks::Selected::Guest(crate::guests::GuestId::new(host.id, &guest));
        let app = desk.run.state.link.app.clone();
        app.update(move |s, tx| s.open_line(&line, tx));
        desk.wait(100);
        desk.id = desk.run.state.focused().unwrap();
        assert_ne!(desk.id, first);
        if asks {
            desk.sees("password for");
            desk.wait(1000);
            let password = desk.password.clone();
            desk.line(&password);
        }
        desk.sees("built-in commands");
        desk.line("echo $((40 + 2)) in $LUX_TERMINAL");
        desk.sees("42 in ");
        // No command goes there but the one that was asked for.
        assert_eq!(sudos(&desk), once + 1);
        let pane = &desk.run.state.panes[&desk.id];
        assert!(!pane.gets_files() && shield(pane).is_none());

        desk.id = first;
        desk.press();
        desk.until("the user's files", |s, id| root(s, id) == Some(false));
        assert_eq!(fresh(&desk.run.state), Some(false));
        desk.run.state.look_after_sign_in(&host);
        desk.wait(3000);
        assert_eq!(fresh(&desk.run.state), Some(false));
        assert_eq!(sudos(&desk), once + 1);
    }
}
