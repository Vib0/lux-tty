//! Where a terminal is: the files that follow it, and files opened by typing `lux name` in it.
//!
//! `lux name` is read off the screen when the user presses Enter, so nothing a server prints can
//! open a file by itself, and what is opened only ever comes from that same server.
//!
//! The list of files is different: a program can move it by reporting a folder, as shells do. All
//! that shows is another folder of the same server. While the files are open as root, reports
//! don't count, and only a look at the terminal's own programs moves it.

use std::sync::Arc;
use std::time::Duration;
use tty_lang::{t, tf};

use rune::Tx;
use tty_core::{GuestKind, MARK, NAME};
use tty_ghostty::{Key, KeyPress, Mods, Screen};
use tty_ssh::{Connection, Error, Files, Finder, InFront, Kind, RemotePath};

use crate::layout::PaneId;
use crate::root::Seen;
use crate::state::{Source, Window};

/// How long after Enter the shell is looked at: soon, and again for a slow one.
const LOOKS: [Duration; 2] = [Duration::from_millis(150), Duration::from_millis(900)];
/// And once more for sudo, which can take its time with a password.
const SLOW_SUDO: Duration = Duration::from_secs(3);
/// Enter waits at most this long for an answer.
const HELD: Duration = Duration::from_secs(3);
/// Files that one command opens at most.
const MOST: usize = 10;

/// What is known about where a terminal is.
#[derive(Default)]
pub struct Place {
    finder: Option<Arc<Finder>>,
    /// The folder that was found last, to notice that the terminal has moved.
    folder: Option<RemotePath>,
    /// Counts lines, so that only the look after the last one counts.
    line: u64,
    /// What was on the line before the user typed in it.
    prompt: Option<String>,
    /// Enter is held back until it is known what is in front.
    held: bool,
    /// The shell is a new one, and the files stay where they were. So where it is first found
    /// is where it began, and no move to follow.
    anew: bool,
    /// The number of a shell on this computer.
    pub process: Option<u32>,
    /// Counts the looks for its folder, so that only the last one counts.
    pub looks: u64,
    /// Whose shell it is, for files that follow that.
    pub seen: Seen,
}

impl Place {
    pub fn new(source: &Source, connection: &Arc<Connection>, number: u64, mark: &str) -> Place {
        let finder = match source {
            Source::Remote(_) => Some(connection.finder(number)),
            Source::Guest(_, guest) => match guest.kind {
                // Its programs are among those of its host.
                GuestKind::Lxc => Some(connection.finder_through(number)),
                GuestKind::Podman | GuestKind::Docker => {
                    let inside = guest.inside();
                    inside.map(|inside| connection.finder_in(&inside, &format!("{MARK}={mark}")))
                }
                GuestKind::Vm => None,
            },
            // What is in front there is a child of the session's server, not of this terminal.
            Source::Mux(..) => None,
            Source::Local(_) | Source::File(_) | Source::Desktop(_) => None,
        };
        Place {
            finder: finder.map(Arc::new),
            ..Place::default()
        }
    }

    pub fn finder(&self) -> Option<Arc<Finder>> {
        self.finder.clone()
    }

    pub fn begin_anew(&mut self) {
        self.anew = true;
    }

    pub fn is_still_at(&self, folder: &RemotePath) -> bool {
        self.folder.as_ref() == Some(folder)
    }

    pub fn is_at(&mut self, folder: &RemotePath) {
        self.folder = Some(folder.clone());
    }
}

/// The folder of what is in front, looked up as root if that is what the files are open as.
pub async fn folder_of(front: InFront, root: Option<Arc<Files>>) -> Option<RemotePath> {
    match (front.folder, root) {
        (Some(folder), _) => Some(folder),
        (None, Some(files)) => files.resolve(&front.link).await.ok(),
        (None, None) => None,
    }
}

impl Window {
    /// The button: shows the folder the terminal is in now.
    pub fn go_to_terminal(&mut self, id: PaneId) {
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        if pane.is_local() {
            return self.go_here(id);
        }
        let told = RemotePath::absolute(&pane.directory);
        let root = self.root_files(id);
        let Some(finder) = pane.place.finder() else {
            return match told {
                Some(folder) => self.show_folder(id, folder),
                None => self.say(t("Terminal folder unknown")),
            };
        };
        let work = async move {
            let front = finder.find().await?;
            let program = front.as_ref().map(|f| f.program.clone());
            let folder = match front {
                Some(front) => folder_of(front, root).await,
                None => None,
            };
            Ok::<_, Error>((program, folder))
        };
        self.link.run(work, move |s, result, _| match result {
            Ok((_, Some(folder))) => {
                if let Some(pane) = s.panes.get_mut(&id) {
                    pane.place.is_at(&folder);
                }
                s.show_folder(id, folder);
            }
            other => match (told, other) {
                (Some(folder), _) => s.show_folder(id, folder),
                (None, Ok((Some(_), _))) => {
                    s.say(t("Terminal user changed. Reopen files with sudo"))
                }
                (None, Ok(_)) => s.say(t("Terminal folder unknown")),
                (None, Err(e)) => s.say(tf!("Terminal folder not found. {e}", e)),
            },
        });
    }

    fn root_files(&self, id: PaneId) -> Option<Arc<Files>> {
        let panel = self.panes.get(&id)?.files.as_ref()?;
        panel.root_files()
    }

    /// Looks where the terminal is, and lets the files follow if it has moved.
    pub fn follow(&mut self, id: PaneId) {
        if self.panes.get(&id).is_some_and(|p| p.is_local()) {
            return self.follow_here(id);
        }
        let sudo = self.settings.files_follow_sudo;
        let waits = LOOKS.into_iter().chain(sudo.then_some(SLOW_SUDO));
        self.look_at_shell(id, self.settings.files_follow, waits);
    }

    /// Looks whose shell it is, and lets only that count.
    pub fn look_for_root(&mut self, id: PaneId) {
        self.look_at_shell(id, false, [Duration::ZERO, SLOW_SUDO]);
    }

    pub fn look_at_shell(
        &mut self,
        id: PaneId,
        folders: bool,
        waits: impl IntoIterator<Item = Duration>,
    ) {
        let shown = self.shown_files().is_some_and(|(shown, _)| shown == id);
        let sudo = self.settings.files_follow_sudo;
        if !(folders || sudo) || !shown {
            return;
        }
        let root = self.root_files(id);
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        let (line, start) = (pane.place.line, pane.start_count());
        let Some(finder) = pane.place.finder() else {
            return;
        };
        for wait in waits {
            let (finder, root) = (finder.clone(), root.clone());
            let work = async move {
                tokio::time::sleep(wait).await;
                let (front, shell) = match sudo {
                    true => finder.find_shell().await.ok()??,
                    false => (finder.find().await.ok()??, None),
                };
                let link = front.link.clone();
                Some((shell, link, folder_of(front, root).await))
            };
            self.link.run(work, move |s, found, _| {
                // Also an answer that is too late to turn the files.
                if found.as_ref().is_some_and(|(shell, ..)| shell.is_some())
                    && let Some(pane) = s.panes.get_mut(&id)
                {
                    pane.place.seen.untold = 0;
                }
                s.watch_root(id);
                let pane = s.panes.get(&id);
                let Some((shell, link, folder)) = found.filter(|_| {
                    pane.is_some_and(|p| p.place.line == line && p.start_count() == start)
                }) else {
                    return;
                };
                // The files of the one user don't go where the other one is.
                let turns = shell.is_some_and(|sh| s.shell_is(id, sh, link, folder.as_ref()));
                if let Some(folder) = folder.filter(|_| folders && !turns) {
                    s.moved(id, folder);
                }
            });
        }
    }

    /// The terminal is in `folder`. The files only move when that is news, so one can look
    /// around in them meanwhile.
    pub fn moved(&mut self, id: PaneId, folder: RemotePath) {
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        if pane.place.folder.as_ref() == Some(&folder) {
            return;
        }
        let began = pane.place.anew && pane.place.folder.is_none();
        pane.place.is_at(&folder);
        if !began && self.settings.files_follow {
            self.follow_to(id, folder);
        }
    }

    /// Called before a key goes to a terminal. True when Enter is held back.
    pub fn before_key(&mut self, id: PaneId, press: &KeyPress) -> bool {
        let alone = self.send_into(id) == [id];
        // What is typed at once may not be drawn yet.
        let enter = press.key == Key::Enter && press.mods == Mods::default();
        let Some(pane) = self.panes.get_mut(&id) else {
            return false;
        };
        if pane.place.finder.is_none() {
            let ends = press.mods.ctrl && press.key == Key::Char('d');
            if pane.is_local() && (enter || ends) {
                self.follow(id);
            }
            return false;
        }
        let line = pane.screen.as_ref().and_then(typed_line);
        if !enter {
            // Ends a shell as `exit` does.
            let ends = press.mods.ctrl && press.key == Key::Char('d');
            if ends && self.settings.files_follow_sudo {
                self.line_sent(id);
                return false;
            }
            let stops = press.mods.ctrl && press.key == Key::Char('c');
            match (stops, &pane.place.prompt) {
                (true, _) => pane.place.prompt = None,
                (false, None) => pane.place.prompt = line,
                (false, Some(_)) => {}
            }
            return false;
        }
        if pane.place.held {
            return true;
        }
        let command = line.and_then(|l| command(&l, pane.place.prompt.as_deref()));
        if alone && command.is_some() {
            pane.place.held = true;
            self.open_typed(id);
            return true;
        }
        pane.place.prompt = None;
        self.line_sent(id);
        false
    }

    /// The shell may do something now, so the files look where it is and whose.
    fn line_sent(&mut self, id: PaneId) {
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.place.line += 1;
        }
        self.follow(id);
    }

    /// Remembers of sessions that something was typed into several of them.
    pub fn note_together(&mut self, panes: &[PaneId]) {
        for id in panes.iter().filter(|_| panes.len() > 1) {
            if let Some(pane) = self.panes.get_mut(id) {
                pane.place.seen.together = true;
            }
        }
    }

    /// `lux name` was typed. Opens it if a shell is waiting for a command, and is Enter as ever
    /// if not. With "Files follow sudo", root's files are only for a shell that is root's.
    fn open_typed(&mut self, id: PaneId) {
        let root = self.root_files(id);
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        let (Some(finder), Some(connection)) = (pane.place.finder(), pane.connection.clone())
        else {
            return;
        };
        let start = pane.start_count();
        let sudo = self.settings.files_follow_sudo;
        let open = pane.files.as_ref().and_then(|p| p.opened());
        let inside = match &pane.source {
            Source::Guest(_, guest) => guest.inside(),
            _ => None,
        };
        let work = async move {
            let find = async {
                match sudo {
                    true => finder.find_shell().await,
                    false => Ok(finder.find().await?.map(|front| (front, None))),
                }
            };
            let find = tokio::time::timeout(HELD, find).await;
            let (front, shell) = find.ok()?.ok()??;
            if !front.is_shell() {
                return None;
            }
            let is_root = !sudo || shell.is_some_and(|s| s.root);
            let as_root = root.is_some() && is_root;
            let open = open.filter(|_| as_root || root.is_none());
            let link = front.link.clone();
            let folder = folder_of(front, root.filter(|_| as_root)).await;
            let files = match (open, inside) {
                (Some(files), _) => Ok(files),
                (None, Some(inside)) => connection.files_in(&inside).await.map(Arc::new),
                (None, None) => connection.files().await.map(Arc::new),
            };
            Some((folder, files, as_root, shell.map(|s| (s, link))))
        };
        self.link.run(work, move |s, found, _| {
            // By now the last letters are there too.
            s.take_screen(id);
            let Some(pane) = s.panes.get_mut(&id).filter(|p| p.start_count() == start) else {
                return;
            };
            pane.place.held = false;
            let line = pane.screen.as_ref().and_then(typed_line);
            let names = line.and_then(|l| command(&l, pane.place.prompt.as_deref()));
            pane.place.prompt = None;
            let Some(session) = &pane.session else { return };
            let key = |key, ctrl| KeyPress {
                key,
                mods: Mods {
                    ctrl,
                    ..Mods::default()
                },
                text: None,
            };
            let (Some((folder, files, as_root, shell)), Some(names)) = (found, names) else {
                return session.key(key(Key::Enter, false));
            };
            // The shell never gets to see it: the line is emptied, not run.
            session.key(key(Key::Char('u'), true));
            if let Some((shell, link)) = shell {
                s.shell_is(id, shell, link, folder.as_ref());
            }
            let Some(folder) = folder else {
                return s.say(t("Terminal user changed. Reopen files with sudo"));
            };
            match files {
                Ok(files) => s.open_names(id, files, as_root, &folder, &names),
                Err(e) => s.say(tf!("Opening files failed. {e}", e)),
            }
        });
    }

    fn open_names(
        &mut self,
        id: PaneId,
        files: Arc<Files>,
        root: bool,
        folder: &RemotePath,
        names: &[String],
    ) {
        if names.is_empty() {
            return self.show_folder(id, folder.clone());
        }
        for name in names.iter().take(MOST) {
            let path = match name.strip_prefix('~') {
                Some("") => files.home().clone(),
                Some(rest) if rest.starts_with('/') => files.home().join(&rest.as_bytes()[1..]),
                _ if name.starts_with('/') => match RemotePath::absolute(name) {
                    Some(path) => path,
                    None => continue,
                },
                _ => folder.join(name.as_bytes()),
            };
            let (looker, at) = (files.clone(), path);
            let files = files.clone();
            let work = async move {
                // Without `..` and links in it, so the same file is one tab.
                let at = looker.resolve(&at).await.unwrap_or(at);
                (looker.kind(&at).await, at)
            };
            self.link
                .run(work, move |s, (kind, path), tx: &mut Tx| match kind {
                    Ok(Some(Kind::Folder)) => s.show_folder(id, path),
                    Ok(Some(_)) if s.settings.external_editor_in_menu => {
                        s.edit_file(id, files, path, root, tx);
                    }
                    Ok(Some(_)) => s.open_file(id, files, path, root, tx),
                    Ok(None) => s.new_file(id, files, path, root, tx),
                    Err(e) => s.say(tf!("{name} was not opened. {e}", name = path.name(), e)),
                });
        }
    }
}

/// The line with the cursor, up to it, from where it began.
pub fn typed_line(screen: &Screen) -> Option<String> {
    let cursor = screen.cursor.filter(|_| !screen.alternate)?;
    let at = usize::from(cursor.row);
    let mut first = at;
    while first > 0 && screen.rows.get(first - 1)?.wraps {
        first -= 1;
    }
    let mut line = String::new();
    for row in screen.rows.get(first..at)? {
        line.push_str(&row.text);
        // Rows end at their last letter.
        let missing = usize::from(screen.cols).saturating_sub(row.text.chars().count());
        line.extend(std::iter::repeat_n(' ', missing));
    }
    let row = &screen.rows.get(at)?.text;
    let before = usize::from(cursor.col);
    let shown = row.chars().chain(std::iter::repeat(' ')).take(before);
    line.extend(shown);
    Some(line)
}

/// The names after `lux`, if that is the command on this line. `prompt` is how the line began
/// before anything was typed.
fn command(line: &str, prompt: Option<&str>) -> Option<Vec<String>> {
    let name = NAME.to_lowercase();
    let after = |typed: &str| -> Option<String> {
        let rest = typed.trim_start().strip_prefix(&name)?;
        (rest.is_empty() || rest.starts_with(' ')).then(|| rest.to_owned())
    };
    let rest = match prompt.and_then(|p| line.strip_prefix(p)) {
        Some(typed) => after(typed)?,
        // The prompt was not seen, or drawn anew. Then only after what a prompt ends with, so
        // that `echo lux` is left alone.
        None => {
            let mut starts = line.match_indices(&name).map(|(at, _)| at);
            starts.find_map(|at| {
                let before = line[..at].trim_end();
                let last = before.chars().last()?;
                let ends = before.len() < at && !last.is_alphanumeric();
                let ends = ends && !"|&;<>()-_=+*/\\'\"`.,:!?[{".contains(last);
                ends.then(|| after(&line[at..]))?
            })?
        }
    };
    words(&rest)
}

/// Splits as a shell does. `None` when it would do more than that.
fn words(text: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            ' ' => words.extend(word.take()),
            '\\' => word.get_or_insert_default().push(chars.next()?),
            '\'' | '"' => {
                let word = word.get_or_insert_default();
                loop {
                    match chars.next()? {
                        end if end == c => break,
                        '\\' if c == '"' => word.push(chars.next()?),
                        '$' | '`' if c == '"' => return None,
                        other => word.push(other),
                    }
                }
            }
            '$' | '`' | '*' | '?' | '[' | '|' | '&' | ';' | '<' | '>' | '(' | ')' => return None,
            _ => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    Some(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_is_found_behind_any_prompt() {
        let some = |names: &[&str]| Some(names.iter().map(|n| n.to_string()).collect());
        assert_eq!(command("root@pve:~# lux hosts", None), some(&["hosts"]));
        assert_eq!(
            command("~ on main ❯ lux 'a b' c\\ d", None),
            some(&["a b", "c d"])
        );
        assert_eq!(command("$ lux", None), some(&[]));
        assert_eq!(
            command("➜  etc lux hosts", Some("➜  etc ")),
            some(&["hosts"])
        );
        assert_eq!(command("lux:~$ lux ../x", Some("lux:~$ ")), some(&["../x"]));

        for other in [
            "$ echo lux hosts",
            "$ cat x | lux y",
            "$ ./lux x",
            "$ luxury x",
            "$ lux $HOME/x",
            "$ lux *.conf",
            "$ lux 'open",
            "lux",
        ] {
            assert_eq!(command(other, None), None, "{other}");
        }
        assert_eq!(command("$ echo % lux x", Some("$ ")), None);
    }
}
