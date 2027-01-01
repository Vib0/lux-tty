//! What keeps sessions going: connecting again, opening the last ones, and writing logs.

use std::path::PathBuf;
use std::time::{Duration, SystemTime};
use tty_lang::{t, tf};

use rune::Tx;
use tokio::net::TcpStream;
use tokio::time::{sleep, timeout};
use tty_core::{HostId, NAME, OpenPart, OpenTab, OpenTabs, Protocol};
use tty_session::Log;

use crate::guests::{GuestId, MuxId};
use crate::layout::{Layout, PaneId, Split};
use crate::picks::Selected;
use crate::state::{Run, Source, Window};

/// How long a server that went away is waited for.
const PATIENCE: Duration = Duration::from_secs(30 * 60);
const TRY: Duration = Duration::from_secs(5);
/// More than this at start are a mistake.
const MOST_TABS: usize = 200;
const MOST_PARTS: usize = 500;
/// Splits inside each other.
const DEEPEST: usize = 50;

impl Window {
    /// Connects a lost session again once its server answers. Until then the last output stays.
    pub fn wait_for(&mut self, id: PaneId) {
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        let Source::Remote(host) = &pane.source else {
            return;
        };
        // The way there starts at the first jump host.
        let Some(first) = self
            .library
            .route(host)
            .ok()
            .and_then(|r| r.into_iter().next())
        else {
            return;
        };
        if let Run::Ended(reason) = &mut pane.run {
            reason.push_str(t(". Waiting for the server"));
        }
        let start = pane.start_count();
        let answers = async move {
            let place = (first.address.as_str(), first.port());
            let begin = tokio::time::Instant::now();
            let mut pause = Duration::from_secs(2);
            while begin.elapsed() < PATIENCE {
                sleep(pause).await;
                if let Ok(Ok(_)) = timeout(TRY, TcpStream::connect(place)).await {
                    return true;
                }
                pause = (pause * 2).min(Duration::from_secs(30));
            }
            false
        };
        // Held by the pane, so closing it ends the waiting.
        let waiting = self.link.run(answers, move |s, back, tx| {
            let Some(pane) = s.panes.get_mut(&id) else {
                return;
            };
            if pane.start_count() != start || !matches!(pane.run, Run::Ended(_)) {
                return;
            }
            if back {
                s.start(id, tx);
                if let Some(pane) = s.panes.get_mut(&id) {
                    pane.unattended = true;
                }
            } else {
                pane.run = Run::Ended(t("Server unreachable").into());
            }
        });
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.wait_on(waiting);
        }
    }

    /// Something was printed in a tab that is not in view. True when that is news.
    pub fn mark_news(&mut self, id: PaneId) -> bool {
        let mut tabs = self.tabs.iter_mut();
        let tab = tabs.find(|t| t.layout.panes().contains(&id));
        tab.is_some_and(|tab| !std::mem::replace(&mut tab.news, true))
    }

    /// The tab a host is open in.
    pub fn open_at(&self, host: HostId) -> Option<PaneId> {
        let mut panes = self.panes.iter();
        let here = |s: &Source| matches!(s, Source::Remote(h) | Source::Desktop(h) if h.id == host);
        panes.find(|(_, p)| here(&p.source)).map(|(id, _)| *id)
    }

    /// Writes down which tabs are open, if they are wanted at the next start.
    pub fn remember_tabs(&mut self) {
        // The next window has them already, and may have written its own.
        if self.updates.leaves() {
            return;
        }
        // The hosts of last time are in the file, and come back once the list can be read again.
        if self.is_list_broken() {
            return;
        }
        let Some(paths) = self.paths.as_ref().filter(|_| self.settings.reopen) else {
            return;
        };
        if let Err(e) = tty_core::save(&paths.open, &self.open_tabs()) {
            self.say(tf!("Saving open tabs failed. {e}", e));
        }
    }

    /// Which tab is in front, and how they are split, is not written down before the end.
    pub fn remember_at_end(&mut self) {
        // Hosts that were left out would be missing.
        if self.library.problems().is_empty() {
            self.remember_tabs();
        }
    }

    /// The tabs that can be opened again.
    pub fn open_tabs(&self) -> OpenTabs {
        // A file does not open again, but the server it is from does.
        let front = self.tab().map(|t| self.root_of(t.id));
        let mut open = OpenTabs::default();
        for tab in &self.tabs {
            let parts = self.parts_of(&tab.layout);
            if parts.is_empty() {
                continue;
            }
            if front == Some(tab.id) {
                open.active = open.tabs.len();
            }
            let mut panes = tab.layout.panes();
            panes.retain(|id| self.part_of(*id).is_some());
            let focus = panes.iter().position(|id| *id == tab.focus);
            open.tabs.push(OpenTab::Tab {
                focus: focus.unwrap_or(0),
                parts,
            });
        }
        open
    }

    fn parts_of(&self, layout: &Layout) -> Vec<OpenPart> {
        let split = match layout {
            Layout::Pane(id) => return self.part_of(*id).into_iter().collect(),
            Layout::Split(split) => split,
        };
        let [first, second] = split.parts.each_ref().map(|part| self.parts_of(part));
        let both = !first.is_empty() && !second.is_empty();
        let line = both.then_some(OpenPart::Split {
            across: split.across,
            ratio: split.ratio,
        });
        line.into_iter().chain(first).chain(second).collect()
    }

    /// What finds it again. None for a file, and for a host that is not in the list any more.
    fn part_of(&self, id: PaneId) -> Option<OpenPart> {
        let pane = self.panes.get(&id)?;
        if let Some(host) = pane.host() {
            self.library.host(host.id)?;
        }
        Some(match &pane.source {
            Source::Local(shell) => OpenPart::Shell(shell.name.clone()),
            Source::Remote(host) | Source::Desktop(host) => OpenPart::Host(host.id),
            Source::Guest(host, guest) => OpenPart::Guest {
                host: host.id,
                kind: guest.kind,
                id: guest.id().to_owned(),
                lxc: guest.lxc.as_ref().map(|lxc| lxc.id().to_owned()),
            },
            Source::Mux(host, session) => OpenPart::Session {
                host: host.id,
                mux: session.mux,
                id: session.id().to_owned(),
                lxc: session.lxc.as_ref().map(|lxc| lxc.id().to_owned()),
            },
            Source::File(_) => return None,
        })
    }

    /// Looks it up in what the app knows. Whatever else the file has does not open.
    fn source_again(&self, part: &OpenPart) -> Option<Source> {
        let one = match part {
            OpenPart::Split { .. } => return None,
            OpenPart::Host(id) => {
                let host = Box::new(self.library.host(*id)?.clone());
                return match host.protocol {
                    Protocol::Ssh => Some(Source::Remote(host)),
                    Protocol::Rdp if host.own_window || !tty_rdp::is_here() => None,
                    Protocol::Vnc | Protocol::Rdp => Some(Source::Desktop(host)),
                };
            }
            OpenPart::Shell(name) => {
                // The usual one can be one of the settings, which is not in the list.
                let mut shells = self.shells.iter().cloned().chain(self.default_shell());
                return shells.find(|s| s.name == *name).map(Source::Local);
            }
            OpenPart::Guest { host, .. } | OpenPart::Session { host, .. }
                if !self.may_detect(*host) =>
            {
                return None;
            }
            OpenPart::Guest {
                host,
                kind,
                id,
                lxc,
            } => Selected::Guest(GuestId {
                host: *host,
                lxc: lxc.clone(),
                kind: *kind,
                id: id.clone(),
            }),
            OpenPart::Session { host, mux, id, lxc } => Selected::Mux(MuxId {
                host: *host,
                lxc: lxc.clone(),
                mux: *mux,
                id: id.clone(),
            }),
        };
        self.source_of(&one).ok()
    }

    /// Opens the tabs of last time: after an update always, else if the setting says so. Each
    /// connects when its tab is looked at.
    pub fn reopen_tabs(&mut self) {
        let Some(paths) = &self.paths else { return };
        let last = match OpenTabs::take(&paths.reopen) {
            Some(note) => note,
            None if self.settings.reopen => tty_core::load(&paths.open).unwrap_or_default(),
            None => return,
        };
        for (at, tab) in last.tabs.iter().take(MOST_TABS).enumerate() {
            let (layout, focus) = match tab {
                OpenTab::Hosts(hosts) => {
                    let panes = hosts.iter().take(MOST_PARTS);
                    let panes = panes.filter_map(|id| self.pane_again(&OpenPart::Host(*id)));
                    let panes: Vec<PaneId> = panes.collect();
                    ((!panes.is_empty()).then(|| Layout::grid(&panes)), None)
                }
                OpenTab::Tab { focus, parts } => {
                    let mut panes = Vec::new();
                    let mut parts = parts.iter().take(MOST_PARTS);
                    let layout = self.layout_again(&mut parts, &mut panes, 0);
                    (layout, panes.get(*focus).copied().flatten())
                }
            };
            let Some(layout) = layout else { continue };
            let focus = focus.unwrap_or_else(|| layout.panes()[0]);
            let tab = self.new_tab(layout, focus);
            // One that is gone leaves the front to the one before it.
            if at <= last.active {
                self.active = self.tabs.len();
            }
            self.tabs.push(tab);
        }
    }

    fn pane_again(&mut self, part: &OpenPart) -> Option<PaneId> {
        let source = self.source_again(part)?;
        Some(self.add_pane(source))
    }

    /// Reads the parts of one layout, with a line in `panes` for each pane that was there. One that
    /// can't be opened leaves its space to its neighbour.
    fn layout_again<'a>(
        &mut self,
        parts: &mut impl Iterator<Item = &'a OpenPart>,
        panes: &mut Vec<Option<PaneId>>,
        depth: usize,
    ) -> Option<Layout> {
        let part = parts.next().filter(|_| depth < DEEPEST)?;
        let OpenPart::Split { across, ratio } = *part else {
            let pane = self.pane_again(part);
            panes.push(pane);
            return pane.map(Layout::Pane);
        };
        let first = self.layout_again(parts, panes, depth + 1);
        let second = self.layout_again(parts, panes, depth + 1);
        let (Some(a), Some(b)) = (&first, &second) else {
            return first.or(second);
        };
        Some(Layout::Split(Box::new(Split {
            across,
            // Someone may have written anything.
            ratio: if (0.01..=0.99).contains(&ratio) {
                ratio
            } else {
                0.5
            },
            parts: [a.clone(), b.clone()],
        })))
    }

    pub fn toggle_log(&mut self, id: PaneId) {
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        match pane.log.take() {
            Some(path) => {
                if let Some(session) = &pane.session {
                    session.log(None);
                }
                self.say(tf!("The log is in {path}", path = path.display()));
            }
            None => {
                if let Some(path) = self.start_log(id) {
                    self.say(tf!("Logging to {path}", path = path.display()));
                }
            }
        }
    }

    /// Writes what a session prints from now on to a file of its own.
    pub fn start_log(&mut self, id: PaneId) -> Option<PathBuf> {
        let folder = logs()?;
        let pane = self.panes.get_mut(&id)?;
        let session = pane.session.as_ref()?;
        let name = format!("{} {}", pane.name(), today());
        match Log::create(&folder, &name) {
            Ok(log) => {
                let path = log.path().to_owned();
                session.log(Some(log));
                pane.log = Some(path.clone());
                Some(path)
            }
            Err(e) => {
                self.say(format!("{}: {e}", folder.display()));
                None
            }
        }
    }

    /// Takes the old key of a server off the record, and connects again to be asked about the new.
    pub fn forget_key(&mut self, id: PaneId, tx: &mut Tx) {
        let Some(stranger) = self.panes.get_mut(&id).and_then(|p| p.stranger.take()) else {
            return;
        };
        match tty_ssh::forget(&stranger.file, &stranger.host, stranger.port) {
            Ok(()) => self.start(id, tx),
            Err(e) => {
                self.say(format!("{}: {e}", stranger.file.display()));
                if let Some(pane) = self.panes.get_mut(&id) {
                    pane.stranger = Some(stranger);
                }
            }
        }
    }
}

/// Where logs go.
pub fn logs() -> Option<PathBuf> {
    let home = std::env::home_dir()?;
    let documents = home.join("Documents");
    let folder = if documents.is_dir() { documents } else { home };
    Some(folder.join(format!("{NAME} logs")))
}

/// Such as 2026-12-24.
pub fn today() -> String {
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    let days = now.map_or(0, |now| now.as_secs() / 86_400);
    let (year, month, day) = date(days as i64);
    format!("{year}-{month:02}-{day:02}")
}

/// The date so many days after 1 January 1970.
fn date(days: i64) -> (i64, i64, i64) {
    // Years that begin in March have their extra day at the end.
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day = days.rem_euclid(146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    (year + era * 400 + i64::from(month <= 2), month, day)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use rune::{App, AppSpec, Env, Runtime};
    use tty_core::{Host, LocalSession, Paths};

    use super::*;
    use crate::state::{Link, Tab};

    const LOOK: &str = "==look 1
==docker
0123456789ab|db|postgres|Up 2 days
==end 0
==tmux
$1 main
==end 0
==done
";

    fn window(threads: &tokio::runtime::Runtime, dir: &Path) -> Runtime<Window> {
        let size = (1180.0, 760.0);
        let app = App::new(AppSpec::without_init(NAME, size, crate::view::view));
        let link = Link {
            app: app.handle(),
            runtime: threads.handle().clone(),
        };
        let window = Window::new(link, Some(Paths::in_dir(dir)));
        app.with_state(window)
            .headless_runtime(size, Env::default())
    }

    /// Hosts that nothing answers for, and what was once found on the first.
    fn fill(s: &mut Window) {
        for name in ["one", "two", "desk"] {
            s.library.put(Host {
                name: name.into(),
                address: "127.0.0.1".into(),
                port: 1,
                user: "kim".into(),
                protocol: match name {
                    "desk" => Protocol::Vnc,
                    _ => Protocol::Ssh,
                },
                ..Host::default()
            });
        }
        assert!(s.save_library());
        let found = tty_core::read_look(LOOK).unwrap();
        let one = s.library.by_title("one").unwrap().clone();
        s.finds.put(&one, found, &[]);
        s.save_finds();
    }

    fn host(s: &Window, name: &str) -> Source {
        let host = Box::new(s.library.by_title(name).unwrap().clone());
        match host.protocol {
            Protocol::Ssh => Source::Remote(host),
            _ => Source::Desktop(host),
        }
    }

    fn guest(s: &Window) -> Source {
        let one = Box::new(s.library.by_title("one").unwrap().clone());
        let guest = s.finds.of(&one).unwrap().guests[0].clone();
        Source::Guest(one, Box::new(guest))
    }

    fn session(s: &Window) -> Source {
        let one = Box::new(s.library.by_title("one").unwrap().clone());
        let session = s.finds.of(&one).unwrap().sessions[0].clone();
        Source::Mux(one, Box::new(session))
    }

    fn push(s: &mut Window, sources: Vec<Source>) -> Vec<PaneId> {
        let panes: Vec<_> = sources.into_iter().map(|p| s.add_pane(p)).collect();
        let tab = s.new_tab(Layout::grid(&panes), panes[0]);
        s.tabs.push(tab);
        panes
    }

    /// The names in each tab.
    fn names(s: &Window) -> Vec<Vec<String>> {
        let name = |id: &PaneId| s.panes[id].name().to_owned();
        let tab = |t: &Tab| t.layout.panes().iter().map(name).collect();
        s.tabs.iter().map(tab).collect()
    }

    /// Every kind of tab, a file and a split. The one with the session is in front.
    fn open_all(s: &mut Window) {
        fill(s);
        let shell = s.shells[0].clone();
        push(s, vec![host(s, "two")]);
        push(s, vec![Source::File("notes.txt".into())]);
        let file = Source::File("todo.txt".into());
        let split = push(s, vec![guest(s), file, session(s), host(s, "desk")]);
        push(s, vec![Source::Local(shell)]);
        let Layout::Split(rows) = &mut s.tabs[2].layout else {
            panic!("four panes are a grid");
        };
        rows.ratio = 0.25;
        s.tabs[2].focus = split[2];
        s.active = 2;
    }

    fn assert_all(s: &Window) {
        let shell = s.shells[0].name.clone();
        let split = ["db", "main", "desk"].map(String::from).to_vec();
        assert_eq!(names(s), [vec!["two".into()], split, vec![shell]]);
        assert_eq!(s.active, 1);
        assert_eq!(s.focused_pane().unwrap().name(), "main");
        let Layout::Split(rows) = &s.tabs[1].layout else {
            panic!("the split is lost");
        };
        // The file left its half of the upper row to the container.
        assert_eq!((rows.across, rows.ratio), (false, 0.25));
        assert!(matches!(rows.parts[0], Layout::Pane(_)));
        let kinds = |i: usize| &s.panes[&s.tabs[1].layout.panes()[i]].source;
        assert!(matches!(kinds(0), Source::Guest(..)));
        assert!(matches!(kinds(1), Source::Mux(..)));
        assert!(matches!(kinds(2), Source::Desktop(_)));
    }

    #[test]
    fn a_duplicate_has_the_same_terminals_and_comes_after_its_tab() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut run = window(&threads, dir.path());
        open_all(&mut run.state);
        let ids: Vec<u64> = run.state.tabs.iter().map(|t| t.id).collect();
        let before = names(&run.state);

        // The split, while another tab is in front. Its file and its desktop are left out.
        run.state.active = 0;
        run.update(|s, tx| s.duplicate_tab(ids[2], tx));
        let s = &run.state;
        let twin: Vec<String> = ["db", "main"].map(String::from).into();
        let mut after = before.clone();
        after.insert(3, twin);
        assert_eq!(names(s), after);
        assert_eq!(s.active, 3);
        assert_eq!(s.focused_pane().unwrap().name(), "main");
        let Layout::Split(split) = &s.tabs[3].layout else {
            panic!("the split is lost");
        };
        assert_eq!(split.ratio, 0.25);
        let (old, new) = (s.tabs[2].layout.panes(), s.tabs[3].layout.panes());
        assert!(new.iter().all(|id| !old.contains(id)));
        assert_eq!(s.panes[&new[0]].source, s.panes[&old[0]].source);

        // By its action, for the tab in front.
        run.state.active = 0;
        run.update(|s, tx| s.act(crate::actions::Action::DuplicateTab, tx));
        assert_eq!(
            names(&run.state)[..2],
            [before[0].clone(), before[0].clone()]
        );
        assert_eq!(run.state.active, 1);

        // A tab with nothing but a file has nothing to open again.
        let count = run.state.tabs.len();
        assert!(!run.state.can_duplicate(ids[1]));
        run.update(|s, tx| s.duplicate_tab(ids[1], tx));
        assert_eq!(run.state.tabs.len(), count);
    }

    /// Presses "Restart now", and waits until the start went well or not.
    fn restart(run: &mut Runtime<Window>, program: &str) {
        run.update(|s, tx| s.restart_with(program.into(), tx));
        assert!(run.state.updates.leaves());
    }

    fn until_back(run: &mut Runtime<Window>) {
        let begin = std::time::Instant::now();
        while run.state.updates.leaves() {
            assert!(begin.elapsed() < Duration::from_secs(20), "still waiting");
            std::thread::sleep(Duration::from_millis(10));
            run.frame(0.016);
        }
    }

    #[test]
    fn an_update_brings_the_tabs_back_once() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut old = window(&threads, dir.path());
        open_all(&mut old.state);
        assert!(!old.state.settings.reopen);
        old.state
            .open_tabs()
            .leave(&dir.path().join("reopen.toml"))
            .unwrap();

        let mut new = window(&threads, dir.path());
        assert!(!dir.path().join("reopen.toml").exists());
        assert_all(&new.state);
        // Only what is in view connects.
        assert!(new.state.panes.values().all(|p| p.run == Run::Waiting));
        (0..5).for_each(|_| _ = new.frame(0.016));
        for (at, tab) in new.state.tabs.iter().enumerate() {
            for id in tab.layout.panes() {
                let waits = new.state.panes[&id].run == Run::Waiting;
                assert_eq!(waits, at != 1, "{}", new.state.panes[&id].name());
            }
        }

        assert!(window(&threads, dir.path()).state.tabs.is_empty());
    }

    #[test]
    fn the_setting_brings_back_the_same_at_every_start() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut old = window(&threads, dir.path());
        open_all(&mut old.state);
        old.state.settings.reopen = true;
        old.state.save_settings();
        old.state.remember_tabs();
        for _ in 0..2 {
            assert_all(&window(&threads, dir.path()).state);
        }
        // A note comes first, for one start.
        let paths = Paths::in_dir(dir.path());
        OpenTabs::default().leave(&paths.reopen).unwrap();
        assert!(window(&threads, dir.path()).state.tabs.is_empty());
        assert_all(&window(&threads, dir.path()).state);
    }

    #[test]
    fn a_saved_local_session_is_listed_by_its_name_and_comes_back() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut old = window(&threads, dir.path());
        let taken = old.state.shells[0].name.clone();
        let session = |name: &str| LocalSession {
            name: name.into(),
            folder: "~".into(),
            start: "make run".into(),
            ..LocalSession::default()
        };
        // A shell's name, and one twice, as only a hand-written file has them.
        old.state.settings.local_sessions = vec![session("work"), session(&taken), session("work")];
        old.state.list_sessions();
        let saved = old.state.shells.iter().filter(|s| s.saved.is_some());
        let saved: Vec<_> = saved.cloned().collect();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].program, old.state.shells[0].program);
        assert_eq!(saved[0].saved.as_ref().unwrap().start, "make run");

        push(&mut old.state, vec![Source::Local(saved[0].clone())]);
        old.state.settings.reopen = true;
        old.state.save_settings();
        old.state.remember_tabs();
        let new = window(&threads, dir.path());
        assert_eq!(names(&new.state), [["work"]]);

        // One that was deleted stays closed.
        old.state.delete_session("work");
        assert!(window(&threads, dir.path()).state.tabs.is_empty());
    }

    #[test]
    fn what_is_gone_stays_closed() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let note = dir.path().join("reopen.toml");
        let mut old = window(&threads, dir.path());
        open_all(&mut old.state);
        let s = &mut old.state;
        s.shells[0].name = "no such shell".into();
        let shell = s.shells[0].clone();
        push(s, vec![Source::Local(shell)]);
        let open = s.open_tabs();
        open.clone().leave(&note).unwrap();
        let two = s.library.by_title("two").unwrap().id;
        s.library.remove(two);
        assert!(s.save_library());
        let new = window(&threads, dir.path());
        assert_eq!(names(&new.state).len(), 2);
        assert_eq!(new.state.focused_pane().unwrap().name(), "main");

        // Nothing is opened in a host that is not to be asked what runs there.
        let one = s.library.by_title("one").unwrap().id;
        s.library.host_mut(one).unwrap().undetected = true;
        assert!(s.save_library());
        open.leave(&note).unwrap();
        let new = window(&threads, dir.path());
        assert_eq!(names(&new.state)[0], ["desk"]);
        assert_eq!(new.state.focused_pane().unwrap().name(), "desk");
    }

    #[test]
    fn the_file_of_an_earlier_version_still_opens() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut old = window(&threads, dir.path());
        fill(&mut old.state);
        old.state.settings.reopen = true;
        old.state.save_settings();
        std::fs::write(dir.path().join("open.toml"), "tabs = [[9], [1, 9, 3], [2]]").unwrap();
        let new = window(&threads, dir.path());
        assert_eq!(names(&new.state), [vec!["one", "desk"], vec!["two"]]);
        assert_eq!(new.state.active, 0);
    }

    #[test]
    fn a_window_that_closes_leaves_the_files_alone() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::in_dir(dir.path());
        let mut old = window(&threads, dir.path());
        open_all(&mut old.state);
        old.state.settings.reopen = true;
        let mut other = window(&threads, dir.path());
        other.state.settings.reopen = true;
        // Nothing takes the news of the start before the next frame.
        let program = std::env::current_exe().unwrap();
        restart(
            &mut old,
            &program.with_file_name("no such program").to_string_lossy(),
        );
        let read = |path: &Path| std::fs::read_to_string(path).unwrap();
        let (note, open) = (read(&paths.reopen), read(&paths.open));
        assert!(note.contains("0123456789ab"));
        let last = old.state.tabs[3].focus;
        old.update(|s, tx| s.drop_pane(last, tx));
        old.state.remember_tabs();
        assert_eq!(
            (read(&paths.reopen), read(&paths.open)),
            (note.clone(), open)
        );
        // Another window has a file of its own to write to.
        other.state.remember_tabs();
        assert_eq!(read(&paths.reopen), note);
    }

    #[test]
    fn a_broken_host_list_keeps_the_tabs_of_last_time() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::in_dir(dir.path());
        let mut old = window(&threads, dir.path());
        open_all(&mut old.state);
        old.state.settings.reopen = true;
        old.state.save_settings();
        old.state.remember_at_end();
        let hosts = std::fs::read_to_string(&paths.hosts).unwrap();
        let wrong = [
            format!("{hosts}\nnonsense"),
            hosts.replacen("port = 1", "port = \"x\"", 1),
        ];
        for wrong in wrong {
            assert_ne!(wrong, hosts);
            std::fs::write(&paths.hosts, wrong).unwrap();
            let mut new = window(&threads, dir.path());
            assert!(new.state.tabs.len() < 3 || names(&new.state)[1].len() < 3);
            new.state.remember_at_end();
        }
        std::fs::write(&paths.hosts, hosts).unwrap();
        assert_all(&window(&threads, dir.path()).state);
    }

    #[test]
    fn a_note_with_too_many_splits_is_survived() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let split = OpenPart::Split {
            across: true,
            ratio: 0.5,
        };
        let tabs = vec![OpenTab::Tab {
            focus: 0,
            parts: vec![split; 100_000],
        }];
        let mut note = OpenTabs::default();
        note.tabs = tabs;
        note.leave(&dir.path().join("reopen.toml")).unwrap();
        assert!(window(&threads, dir.path()).state.tabs.is_empty());
    }

    #[test]
    fn a_failed_start_takes_the_note_back() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::in_dir(dir.path());
        let mut old = window(&threads, dir.path());
        open_all(&mut old.state);
        restart(&mut old, "/no/such/program");
        assert!(paths.reopen.exists());
        until_back(&mut old);
        assert!(!paths.reopen.exists());
        assert_eq!(old.state.tabs.len(), 4);
        assert!(
            old.state
                .update_error()
                .unwrap()
                .starts_with("Restart failed. ")
        );
        // It goes on as before.
        old.state.settings.reopen = true;
        old.state.remember_tabs();
        assert!(paths.open.exists());
    }

    #[test]
    fn the_tab_in_front_is_scrolled_to() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut old = window(&threads, dir.path());
        let s = &mut old.state;
        fill(s);
        for _ in 0..40 {
            push(s, vec![host(s, "two")]);
        }
        s.active = 39;
        s.open_tabs()
            .leave(&dir.path().join("reopen.toml"))
            .unwrap();
        let mut new = window(&threads, dir.path());
        (0..60).for_each(|_| _ = new.frame(0.016));
        let key = crate::view::tab_key(new.state.tabs[39].id);
        let ([x, _, w, _], _) = new.presented(&key).unwrap();
        assert!(x > 0.0 && x + w <= 1180.0, "{x} {w}");
    }

    #[test]
    fn days_become_dates() {
        assert_eq!(date(0), (1970, 1, 1));
        assert_eq!(date(11_016), (2000, 2, 29));
        assert_eq!(date(20_811), (2026, 12, 24));
    }
}
