//! What is open: tabs, their panes, and the sessions in them.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tty_lang::{t, tf};

use rune::{AppHandle, MagnifyEvent, NativeView, TextEdit, Tx};
use tokio::runtime::Handle;
use tokio::sync::watch;
use tokio::task::AbortHandle;
use tty_core::{
    Appearance, Finds, Guest, GuestKind, Host, HostId, Library, Lxc, MuxSession, NAME, Paths,
    Protocol, Settings, Shared, StoreError, Tag,
};
use tty_ghostty::{Event, Screen};
use tty_safe::Memory;
use tty_session::{
    End, Saved, Session, Shell, Size, ToProgram, Update, Wire, local_shells, spawn_local,
};
use tty_ssh::{Ask, Connection, Display, Error, Leftover, Pipe, RemotePath};

use crate::actions::Action;
use crate::arguments::enter;
use crate::background::Background;
use crate::checks::Checks;
use crate::desktop::Desktop;
use crate::dialogs::Dialog;
use crate::editor::Editor;
use crate::files::FilesPanel;
use crate::guests::Spot;
use crate::identity::Waiting;
use crate::layout::{Layout, PaneId};
use crate::look::{Look, TERM_PAD};
use crate::menus::{About, At};
use crate::pace::Pace;
use crate::palette::Palette;
use crate::place::Place;
use crate::rdp::Remote;
use crate::safe::Keeper;
use crate::sidebar::Sidebar;
use crate::signin::Question;
use crate::term::{self, Rows};
use crate::themes::{Themes, scheme};
use crate::update::Updates;
use crate::usage::Monitor;
use crate::versions::Versions;
use crate::visits::Visits;

/// Runs work beside the window, and brings its result back.
#[derive(Clone)]
pub struct Link {
    pub app: AppHandle<Window>,
    pub runtime: Handle,
}

impl Link {
    pub fn run<T: Send + 'static>(
        &self,
        work: impl Future<Output = T> + Send + 'static,
        then: impl FnOnce(&mut Window, T, &mut Tx) + Send + 'static,
    ) -> AbortHandle {
        let app = self.app.clone();
        let task = self.runtime.spawn(async move {
            let result = work.await;
            app.update(move |s, tx| then(s, result, tx));
        });
        task.abort_handle()
    }
}

/// Whose question it is when it belongs to no pane. They are counted from 1.
const NO_PANE: PaneId = PaneId(0);

pub struct Tab {
    pub id: u64,
    pub layout: Layout,
    pub focus: PaneId,
    /// Something rang the bell since the tab was last looked at.
    pub bell: bool,
    /// Something was printed since the tab was last looked at.
    pub news: bool,
    /// The sessions that are typed into at once, while that is on.
    pub together: Option<BTreeSet<PaneId>>,
    /// The tab with files of this one that was last in use, unless the terminal was.
    pub last_file: Option<u64>,
}

impl Tab {
    /// Takes a pane out of it. False when that was the last one, so there is nothing to show.
    pub fn lose(&mut self, id: PaneId) -> bool {
        let Some(rest) = self.layout.clone().without(id) else {
            return false;
        };
        if self.focus == id {
            self.focus = rest.panes()[0];
        }
        self.layout = rest;
        if let Some(chosen) = &mut self.together {
            chosen.remove(&id);
        }
        if self.layout.panes().len() < 2 {
            self.together = None;
        }
        true
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Local(Shell),
    Remote(Box<Host>),
    /// A container or virtual machine on a host.
    Guest(Box<Host>, Box<Guest>),
    /// A tmux, screen or herdr session on a host, or in a Proxmox container of it.
    Mux(Box<Host>, Box<MuxSession>),
    /// A desktop, over VNC or Remote Desktop.
    Desktop(Box<Host>),
    /// A file being edited, by name.
    File(String),
}

/// How a pane's program is doing.
#[derive(Clone, Debug, PartialEq)]
pub enum Run {
    /// Starts once the pane's size is known.
    Waiting,
    Connecting,
    Live,
    /// It ran, and ended.
    Ended(String),
    /// It never ran.
    Failed {
        title: String,
        detail: String,
    },
}

/// How saving the host list went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveOutcome {
    Ok,
    /// Another window wrote the file first. Its value was loaded and the local change was not saved.
    Changed,
    /// The file could not be written at all.
    Failed,
}

/// A connection that was lost sooner than this is not worth trying again by itself: the server
/// may end each one.
const SETTLED: Duration = Duration::from_secs(20);
/// A program that ended sooner than this was not used.
const SHORTEST_RUN: Duration = Duration::from_secs(1);

/// A server that shows another key than the one on record.
#[derive(Clone, Debug, PartialEq)]
pub struct Stranger {
    pub host: String,
    pub port: u16,
    pub file: PathBuf,
}

pub struct Pane {
    pub source: Source,
    pub run: Run,
    pub session: Option<Session>,
    pub connection: Option<Arc<Connection>>,
    pub screen: Option<Screen>,
    pub rows: Rows,
    pub images: term::Images,
    /// What the program calls itself.
    pub title: String,
    pub directory: String,
    /// Typed first in each new shell, to begin in the folder Lux was started for.
    pub enter: Option<String>,
    /// Where the shell begins the first time. The startup command is left out then: it can lead
    /// elsewhere, or mean something else there.
    pub folder: Option<String>,
    pub place: Place,
    pub files: Option<FilesPanel>,
    /// The sidebar has yet to turn for this pane. Only its first connection does that, so one that
    /// comes back leaves the sidebar as the user has it.
    pub turns: bool,
    /// The folder the files were in when their connection was let go, to show again over the next.
    pub kept: Option<RemotePath>,
    /// What uploads left on the server when the connection broke, to remove over the next.
    pub leftovers: Vec<Leftover>,
    pub monitor: Monitor,
    /// What a [`Source::File`] shows in place of a terminal.
    pub editor: Option<Box<Editor>>,
    /// The server whose key changed, which is why it did not connect.
    pub stranger: Option<Stranger>,
    /// The file that what it prints is written to.
    pub log: Option<PathBuf>,
    /// What a [`Source::Desktop`] shows in place of a terminal, over VNC.
    pub desktop: Option<Box<Desktop>>,
    /// The same over Remote Desktop.
    pub remote: Option<Box<Remote>>,
    /// The host that a desktop's connection is to, which is on the way to the desktop.
    pub gate: Option<Host>,
    /// Text an input method is composing.
    pub composing: String,
    pub size: Option<Size>,
    /// What is looked for in the output.
    pub find: Option<TextEdit>,
    /// Counts starts, to tell a new session's news from an old one's.
    start: u64,
    live_since: Option<Instant>,
    /// The last connection broke, and nobody ended it.
    lost: bool,
    /// There was no way to its host, as opposed to one that answered and said no.
    pub unreached: bool,
    connecting: Option<AbortHandle>,
    /// Closed once its attempt to sign in is over. Others for the same host wait for that.
    signs_in: Option<watch::Receiver<()>>,
    /// It was started by itself, and nobody has answered it a question since.
    pub unattended: bool,
    pub pointer: crate::pane::Pointer,
}

/// The user in a title such as `root@web: ~`, which most shells set. Programs set others.
fn user_in(title: &str) -> Option<&str> {
    let (user, _) = title.split_once('@')?;
    let user = user.trim();
    let fits = |c: char| c.is_ascii_alphanumeric() || "-_.$".contains(c);
    (!user.is_empty() && user.chars().all(fits)).then_some(user)
}

impl Pane {
    fn new(source: Source) -> Pane {
        Pane {
            source,
            run: Run::Waiting,
            session: None,
            connection: None,
            screen: None,
            rows: Rows::default(),
            images: term::Images::default(),
            title: String::new(),
            directory: String::new(),
            enter: None,
            folder: None,
            place: Place::default(),
            files: None,
            turns: true,
            kept: None,
            leftovers: Vec::new(),
            monitor: Monitor::default(),
            editor: None,
            stranger: None,
            log: None,
            desktop: None,
            remote: None,
            gate: None,
            composing: String::new(),
            size: None,
            find: None,
            start: 0,
            live_since: None,
            lost: false,
            unreached: false,
            connecting: None,
            signs_in: None,
            unattended: false,
            pointer: Default::default(),
        }
    }

    pub fn name(&self) -> &str {
        match &self.source {
            Source::Local(shell) => &shell.name,
            Source::Remote(host) | Source::Desktop(host) => host.title(),
            Source::Guest(_, guest) => &guest.name,
            Source::Mux(_, session) => &session.name,
            Source::File(name) => name,
        }
    }

    /// What is in it now: the title a program gave it, or its folder.
    pub fn about(&self) -> String {
        let place = self.machine();
        match &self.source {
            Source::Remote(host) if self.directory.is_empty() && self.title.is_empty() => {
                host.target()
            }
            Source::Guest(..) => match user_in(&self.title) {
                Some(user) if user != "root" => tf!("{user} on {host}", user, host = place),
                _ => tf!("on {host}", host = place),
            },
            Source::Mux(..) if self.title.is_empty() => tf!("on {host}", host = place),
            Source::Desktop(host) => crate::desktop::describe(host),
            _ if !self.title.is_empty() => self.title.clone(),
            _ => self.directory.clone(),
        }
    }

    /// More than [`Pane::about`] has room for.
    pub fn about_help(&self) -> String {
        match &self.source {
            Source::Guest(_, guest) if self.title.is_empty() => crate::guests::describe(guest),
            Source::Guest(..) => self.title.clone(),
            _ => self.about(),
        }
    }

    /// Its whole name and what is in it, for its tab.
    pub fn tab_help(&self) -> String {
        let about = match &self.editor {
            Some(editor) => editor.path.shown(),
            None => self.about(),
        };
        match about.is_empty() || about == self.name() {
            true => self.name().to_owned(),
            false => format!("{} · {about}", self.name()),
        }
    }

    pub fn host(&self) -> Option<&Host> {
        match &self.source {
            Source::Local(_) | Source::File(_) => None,
            Source::Remote(host)
            | Source::Guest(host, _)
            | Source::Mux(host, _)
            | Source::Desktop(host) => Some(host),
        }
    }

    /// The Proxmox container that what it shows is in, for a container or session in one.
    fn lxc(&self) -> Option<&Lxc> {
        match &self.source {
            Source::Guest(_, guest) => guest.lxc.as_ref(),
            Source::Mux(_, session) => session.lxc.as_ref(),
            _ => None,
        }
    }

    /// The name of what its container or session is on: its host, or a Proxmox container of that.
    pub fn machine(&self) -> &str {
        match self.lxc() {
            Some(lxc) => &lxc.name,
            None => self.host().map_or("", |h| h.title()),
        }
    }

    /// Where the list of what runs beside it is from. For a Proxmox container that is what runs
    /// in it.
    pub fn spot(&self) -> Option<Spot> {
        let lxc = match &self.source {
            Source::Guest(_, guest) if guest.kind == GuestKind::Lxc => Some(guest.id()),
            _ => self.lxc().map(Lxc::id),
        };
        Some(Spot {
            host: self.host()?.id,
            lxc: lxc.map(str::to_owned),
        })
    }

    /// Whether it is in a shell of what [`Pane::spot`] says, so a line there can start something.
    pub fn is_machine(&self) -> bool {
        match &self.source {
            Source::Remote(_) | Source::Mux(..) => true,
            Source::Guest(_, guest) => guest.kind == GuestKind::Lxc,
            _ => false,
        }
    }

    /// The host of its desktop, with what is set for it.
    pub fn desktop_host(&mut self) -> Option<&mut Host> {
        match &mut self.source {
            Source::Desktop(host) => Some(host),
            _ => None,
        }
    }

    /// The host that its connection is signed in to.
    fn signed_in_to(&self) -> Option<&Host> {
        match self.source {
            Source::Desktop(_) => self.gate.as_ref(),
            _ => self.host(),
        }
    }

    /// Lets go of the files, and remembers what the next connection needs to know of them.
    pub fn let_go_of_files(&mut self) {
        if let Some(mut panel) = self.files.take() {
            // Those of root that opened by themselves are not where the user's own will open.
            let seen = &self.place.seen;
            let own = match panel.is_root() && seen.root == Some(true) && !seen.by_hand {
                true => panel.leave(),
                false => None,
            };
            if let Some(folder) = own.as_ref().or(panel.folder()) {
                self.kept = Some(folder.clone());
            }
            self.leftovers.extend(panel.left());
        }
    }

    pub fn is_desktop(&self) -> bool {
        matches!(self.source, Source::Desktop(_))
    }

    /// The desktop over VNC, for as long as it is connected.
    pub fn desktop_link(&self) -> Option<&tty_vnc::Desktop> {
        self.desktop.as_ref()?.link.as_ref()
    }

    /// The remote desktop, for as long as it is connected.
    pub fn remote_link(&self) -> Option<&tty_rdp::Desktop> {
        self.remote.as_ref()?.link.as_ref()
    }

    /// Whether its files are not those of its host.
    pub fn is_guest(&self) -> bool {
        matches!(self.source, Source::Guest(..)) || self.lxc().is_some()
    }

    /// What goes before a command to run it in the container this is, or in the Linux
    /// distribution under Windows.
    pub fn inside(&self) -> Option<String> {
        match &self.source {
            Source::Guest(_, guest) => guest.inside(),
            Source::Mux(_, session) => session.lxc.as_ref()?.inside().ok(),
            Source::Local(shell) => shell.linux().map(|name| format!("wsl.exe -d {name} --")),
            _ => None,
        }
    }

    /// The same as the container's root, if that is someone else.
    pub fn inside_as_root(&self) -> Option<String> {
        match &self.source {
            Source::Guest(_, guest) => guest.inside_as_root(),
            _ => None,
        }
    }

    /// Whether it is of a kind that has files, rather than a virtual machine or a desktop.
    fn reaches_files(&self) -> bool {
        match &self.source {
            Source::Local(_) | Source::Remote(_) => true,
            Source::Mux(_, session) => session.lxc.as_ref().is_none_or(|l| l.inside().is_ok()),
            Source::Guest(_, guest) => guest.inside().is_some(),
            Source::File(_) | Source::Desktop(_) => false,
        }
    }

    /// Whether there are files to show.
    pub fn has_files(&self) -> bool {
        // Example pictures have files and no connection.
        let shown = cfg!(feature = "demo") && self.files.is_some();
        let reached = match self.is_local() {
            true => self.is_live() || self.files.is_some(),
            false => self.connection.is_some(),
        };
        self.reaches_files() && (reached || shown)
    }

    /// The same, or will be once it has connected.
    pub fn gets_files(&self) -> bool {
        self.has_files() || self.reaches_files() && self.run == Run::Connecting
    }

    /// An editor whose text is not on the server yet.
    pub fn is_unsaved(&self) -> bool {
        self.editor.as_ref().is_some_and(|e| e.is_unsaved())
    }

    /// How many copies to or from its machine are under way.
    pub fn copies(&self) -> usize {
        self.files.as_ref().map_or(0, |f| f.copies())
    }

    /// Tells one run of its program from the next.
    pub fn start_count(&self) -> u64 {
        self.start
    }

    /// Ends `task` with the pane.
    pub fn wait_on(&mut self, task: AbortHandle) {
        self.connecting = Some(task);
    }

    pub fn is_live(&self) -> bool {
        self.run == Run::Live
    }

    /// The connection was lost, and is not back yet.
    pub fn is_lost(&self) -> bool {
        self.lost && matches!(self.run, Run::Ended(_))
    }
}

/// Whether one connection does for both.
fn is_same_way(a: &Host, b: &Host) -> bool {
    let way = |h: &Host| (h.port(), h.outdated, h.x11);
    way(a) == way(b)
        && (&a.address, &a.user, &a.jump, &a.key_file)
            == (&b.address, &b.user, &b.jump, &b.key_file)
}

impl Drop for Pane {
    fn drop(&mut self) {
        if let Some(task) = &self.connecting {
            task.abort();
        }
    }
}

pub struct Window {
    pub link: Link,
    pub paths: Option<Paths>,
    pub hosts_file: Option<Shared>,
    settings_file: Option<Shared>,
    pub library: Library,
    /// Where remote desktops show, for as long as their processes run.
    pub places: Vec<NativeView>,
    pub stills: crate::rdp::Stills,
    /// What runs on the hosts, as far as the app has seen.
    pub finds: Finds,
    /// Which hosts answer.
    pub checks: Checks,
    /// When each host is looked at again.
    pub paces: BTreeMap<Spot, Pace>,
    /// The host whose next look was asked for, so its result is said.
    pub look_loud: Option<Spot>,
    /// Sign-ins for a look, without a pane.
    pub visits: Visits,
    /// Where known server keys are kept.
    pub known_hosts_file: Option<PathBuf>,
    pub safe: Keeper,
    pub updates: Updates,
    /// An update that the sidebar still says something about.
    pub news: bool,
    pub settings: Settings,
    /// How far down everything is, below the title bar that a Mac slides over a full screen.
    pub lowered: f32,
    /// What files were like before the editor saved them.
    pub versions: Versions,
    /// The copies of files that are open in another program, while there are any.
    pub copies: std::sync::Weak<crate::outside::Folder>,
    pub dark: bool,
    pub themes: Themes,
    pub background: Background,
    /// How many dialogs there were, to tell them apart.
    pub asked: u64,
    pub scale: f32,
    /// How large the window is, for the next start.
    pub size: crate::size::Size,
    pub tabs: Vec<Tab>,
    pub active: usize,
    /// How wide the place for the tabs is. A guess until the first layout, as a picture has only one.
    pub tab_room: f32,
    /// Stays where it was until the window closes.
    pub settings_page: crate::settings::Page,
    /// What is searched for in the settings.
    pub settings_find: TextEdit,
    /// How wide the settings are, as the last layout had them.
    pub settings_room: f32,
    /// A tab or pane that is being dragged.
    pub carry: Option<crate::arrange::Carry>,
    pub peek: crate::attached::Peek,
    pub panes: BTreeMap<PaneId, Pane>,
    pub ports: Vec<crate::ports::Port>,
    /// Root on the servers in use, for files that follow the shell.
    pub access: Vec<crate::root::Access>,
    pub shells: Vec<Shell>,
    /// The fonts to choose from, once they were looked for.
    pub fonts: Vec<String>,
    /// Which state of the fonts the terminals were measured and drawn with.
    pub font_epoch: u64,
    pub sidebar: Sidebar,
    /// The terminal that has the keyboard.
    pub typing: Option<PaneId>,
    /// Whether the window is in front.
    pub front: bool,
    /// Changes with focus, tabs, the window being in front, the capture switch and overlays, so an
    /// old caught key is not taken for a new target or after capture stopped.
    pub capture_epoch: crate::alt_tab::CaptureEpoch,
    /// Whether the window was left, and not yet clicked since.
    pub left: bool,
    pub dialog: Option<Dialog>,
    /// Shown once the one that is open is closed.
    pub later: VecDeque<Dialog>,
    /// A dialog that lent its place to the safe's.
    pub waiting: Option<Waiting>,
    /// What connections ask for. The first one shows.
    pub questions: VecDeque<Question>,
    pub palette: Option<Palette>,
    pub menu: Option<crate::menus::Open>,
    /// Counts them.
    pub menus: u64,
    pub notice: Option<String>,
    notices: u64,
    /// Turns of the wheel that did not add up to a size yet.
    zoom: f32,
    last_id: u64,
}

impl Window {
    pub fn new(link: Link, paths: Option<Paths>) -> Window {
        let safe = paths.as_ref();
        let safe = safe.map(|p| Memory::new(p.safe.clone(), p.safe_key.clone()));
        let login = paths.as_ref().map(|p| p.login.clone());
        let mut s = Window {
            link,
            hosts_file: paths.as_ref().map(|p| Shared::new(p.hosts.clone())),
            settings_file: paths.as_ref().map(|p| Shared::new(p.settings.clone())),
            paths,
            library: Library::default(),
            places: Vec::new(),
            stills: Default::default(),
            finds: Finds::default(),
            checks: Checks::default(),
            paces: BTreeMap::new(),
            look_loud: None,
            visits: Visits::default(),
            known_hosts_file: std::env::home_dir().map(|h| h.join(".ssh").join("known_hosts")),
            safe: Keeper::at(safe),
            updates: Updates::at(login),
            news: false,
            settings: Settings::default(),
            lowered: 0.0,
            versions: Versions::default(),
            copies: Default::default(),
            dark: true,
            themes: Themes::default(),
            background: Background::default(),
            asked: 0,
            scale: 1.0,
            size: Default::default(),
            tabs: Vec::new(),
            active: 0,
            tab_room: 800.0,
            settings_page: Default::default(),
            settings_find: Default::default(),
            settings_room: crate::settings::WIDTH,
            carry: None,
            peek: Default::default(),
            panes: BTreeMap::new(),
            ports: Vec::new(),
            access: Vec::new(),
            shells: local_shells(),
            fonts: Vec::new(),
            font_epoch: 0,
            sidebar: Sidebar::default(),
            typing: None,
            front: true,
            capture_epoch: crate::alt_tab::CaptureEpoch::default(),
            left: false,
            dialog: None,
            later: VecDeque::new(),
            waiting: None,
            questions: VecDeque::new(),
            palette: None,
            menu: None,
            menus: 0,
            notice: None,
            notices: 0,
            zoom: 0.0,
            last_id: 0,
        };
        s.load();
        s.list_sessions();
        s.reopen_tabs();
        s
    }

    /// Whether no tab was open since the program started.
    pub fn is_untouched(&self) -> bool {
        self.last_id == 0
    }

    fn load(&mut self) {
        let Some(paths) = self.paths.clone() else {
            return;
        };
        if let Some(file) = &mut self.settings_file {
            match file.load::<Settings>() {
                Ok(settings) => {
                    let settings = settings.unwrap_or_default();
                    self.dark = settings.appearance != Appearance::Light;
                    self.settings = settings;
                }
                Err(e) => {
                    // Settings are quickly set again, so a new file may take the place of a broken
                    // one. One that could not be read at all is left alone.
                    let broken = matches!(e, StoreError::Parse(..));
                    let kept = broken.then(|| file.set_aside().ok()).flatten();
                    let words = match kept {
                        Some(kept) => tf!(
                            "Default settings loaded. Old file kept as {kept}.",
                            kept = kept.display()
                        ),
                        None => t("Changes are not saved until it can be read.").into(),
                    };
                    let title = t("The settings can't be read");
                    let dialog = Dialog::message(title, words).with_quote(e.to_string());
                    self.dialog = Some(dialog);
                    self.capture_epoch.bump();
                }
            }
        }
        // A list that can't be read is left alone: nothing is saved over it.
        if let Some(file) = &mut self.hosts_file {
            match file.load() {
                Ok(library) => self.library = library.unwrap_or_default(),
                Err(e) => {
                    let words =
                        t("Changes are not saved until the file is fixed. Hosts are still in it.");
                    let dialog = Dialog::message(t("The host list can't be read"), words.into());
                    self.later.extend(self.dialog.take());
                    self.dialog = Some(dialog.with_quote(e.to_string()));
                    self.capture_epoch.bump();
                }
            }
        }
        self.read_themes();
        self.library.repair();
        let problems = self.library.problems();
        if !problems.is_empty() {
            let title = match problems.len() {
                1 => t("1 host was left out").to_owned(),
                n => tf!("{n} hosts were left out", n),
            };
            let words = t(
                "Invalid value in the file. Skipped entries stay in the file and return once fixed.",
            );
            let dialog = Dialog::message(&title, words.into()).with_quote(problems.join("\n"));
            match self.dialog {
                Some(_) => self.later.push_back(dialog),
                None => self.dialog = Some(dialog),
            }
            self.capture_epoch.bump();
        }
        // Only a memory of what can be looked up again, so a broken file is not worth a word.
        self.finds = tty_core::load(&paths.found).unwrap_or_default();
        self.finds.keep(|id| self.library.host(id).is_some());
        self.settle_undetected();
    }

    /// The host list is there, but makes no sense, so nothing is saved to it.
    pub fn is_list_broken(&self) -> bool {
        self.hosts_file.as_ref().is_some_and(|file| !file.is_good())
    }

    /// Takes over what another window, or the user, wrote to the files since they were read.
    pub fn look_at_files(&mut self, tx: &mut Tx) {
        let asked = self.questions.front().map(|q| q.pane);
        let asked = asked.filter(|_| self.dialog.is_none());
        self.look_at_hosts();
        if asked.is_some() && self.questions.front().map(|q| q.pane) != asked {
            // It was for a host that is gone, and had the keyboard.
            self.next_question(tx);
        }
        self.check_hosts();
        self.look_at_shells();
        let Some(file) = &mut self.settings_file else {
            return;
        };
        match file.load::<Settings>() {
            Ok(Some(settings)) => self.take_settings(settings, tx),
            Ok(None) => {}
            Err(e) => self.say(tf!("The settings can't be read. {e}", e = first_line(&e))),
        }
    }

    /// Reads the host list again if someone else wrote it. Do so before a change to it that can't
    /// just be made again.
    pub fn look_at_hosts(&mut self) {
        let Some(file) = &mut self.hosts_file else {
            return;
        };
        match file.load() {
            Ok(Some(library)) => {
                let before = std::mem::replace(&mut self.library, library);
                // What is dragged may be something else in this one.
                self.sidebar.moving = None;
                self.library.repair();
                self.stop_stray_visit();
                self.settle_undetected();
                self.adopt_capture_settings();
                self.sync_capture();
                let problems = self.library.problems();
                let known = before.problems();
                if let Some(new) = problems.iter().find(|p| !known.contains(p)) {
                    self.say(tf!("Skipped from host list. {new}", new));
                }
            }
            Ok(None) => {}
            Err(e) => self.say(tf!("The host list can't be read. {e}", e = first_line(&e))),
        }
    }

    /// How saving the host list went, telling the user when it did not.
    pub fn save_library_outcome(&mut self) -> SaveOutcome {
        self.settle_undetected();
        // There may be new ones, or a folder was unfolded.
        self.check_hosts();
        let Some(file) = &mut self.hosts_file else {
            return SaveOutcome::Ok;
        };
        match file.save(&self.library) {
            Ok(()) => SaveOutcome::Ok,
            // Rare, as a window looks at the file when it comes to the front.
            Err(StoreError::Changed(_)) => {
                self.look_at_hosts();
                self.say(t(
                    "Host list changed in another window. Last change not saved, repeat it",
                ));
                SaveOutcome::Changed
            }
            Err(e) => {
                self.say(tf!("The host list was not saved. {e}", e));
                SaveOutcome::Failed
            }
        }
    }

    /// False when it was not saved, which the user is told. The list may then be another one.
    pub fn save_library(&mut self) -> bool {
        self.save_library_outcome() == SaveOutcome::Ok
    }

    pub fn save_finds(&mut self) {
        let Some(paths) = &self.paths else { return };
        if let Err(e) = tty_core::save(&paths.found, &self.finds) {
            self.say(tf!("Saving detected guests failed. {e}", e));
        }
    }

    pub fn save_settings(&mut self) {
        let Some(file) = &mut self.settings_file else {
            return;
        };
        let mut result = file.save(&self.settings);
        if let Err(StoreError::Changed(_)) = result
            && let Ok(Some(theirs)) = file.load::<Settings>()
        {
            // Commands and sessions are the user's work. The rest is as good from here.
            for session in theirs.local_sessions {
                let ours = &mut self.settings.local_sessions;
                if ours.iter().all(|s| s.name != session.name) {
                    ours.push(session);
                }
            }
            for command in theirs.commands {
                if !self.settings.commands.contains(&command) {
                    self.settings.commands.push(command);
                }
            }
            result = file.save(&self.settings);
            self.list_sessions();
        }
        if let Err(e) = result {
            self.say(tf!("The settings were not saved. {e}", e));
        }
    }

    /// Settings from another window. The sidebar is each window's own.
    fn take_settings(&mut self, theirs: Settings, tx: &mut Tx) {
        let ours = std::mem::take(&mut self.settings);
        let keys_differ = ours.hotkeys != theirs.hotkeys;
        self.settings = Settings {
            sidebar_width: ours.sidebar_width,
            sidebar_open: ours.sidebar_open,
            sidebar_files: ours.sidebar_files,
            ..theirs
        };
        self.list_sessions();
        self.settle_visits();
        self.settle_language();
        if keys_differ {
            self.hotkeys_changed(tx);
        }
        self.read_themes();
        self.show_settings(tx);
        self.restyle();
        self.refit();
    }

    /// How careful to be in a pane, as its host is marked now. One that is not in the list, or
    /// not any more, keeps the mark it was opened with.
    pub fn tag_of(&self, pane: &Pane) -> Option<Tag> {
        let host = match &pane.editor {
            Some(editor) => editor.host.as_deref(),
            None => pane.host(),
        };
        let host = host?;
        let listed = self.library.host(host.id);
        // The number of a deleted host can go to a new one.
        let listed = listed.filter(|h| h.address == host.address);
        self.library.tag_of(listed.unwrap_or(host))
    }

    pub fn is_prod(&self, pane: &Pane) -> bool {
        self.tag_of(pane).is_some_and(|t| t.production)
    }

    pub fn cell(&self) -> term::Cell {
        let settings = &self.settings;
        term::cell(
            settings.font_size,
            self.scale,
            self.font_epoch,
            &settings.font,
        )
    }

    /// Shows a line at the bottom of the window for a few seconds.
    pub fn say(&mut self, text: impl Into<String>) {
        self.notice = Some(text.into());
        self.notices += 1;
        let shown = self.notices;
        self.link.run(
            // Made inside the runtime, which a timer needs.
            async { tokio::time::sleep(Duration::from_secs(6)).await },
            move |s, (), _| {
                if s.notices == shown {
                    s.notice = None;
                }
            },
        );
    }

    pub fn id(&mut self) -> u64 {
        self.last_id += 1;
        self.last_id
    }

    // Tabs and panes

    pub fn tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    pub fn focused(&self) -> Option<PaneId> {
        self.tab().map(|t| t.focus)
    }

    pub fn focused_pane(&self) -> Option<&Pane> {
        self.panes.get(&self.focused()?)
    }

    pub fn is_shown(&self, id: PaneId) -> bool {
        self.tab().is_some_and(|t| t.layout.panes().contains(&id))
    }

    /// Puts the keyboard where typing should go.
    pub fn refocus(&self, tx: &mut Tx) {
        if self.dialog.is_none()
            && self.questions.is_empty()
            && self.palette.is_none()
            && let Some(id) = self.focused()
        {
            let key = match self.panes.get(&id) {
                Some(p) if p.editor.is_some() => crate::editor::key(id),
                Some(p) if p.remote_link().is_some() => crate::rdp::key(id),
                _ => crate::pane::term_key(id),
            };
            tx.focus_when_shown(key, false);
        } else if self.dialog.is_none() && !self.questions.is_empty() {
            tx.focus_when_shown(self.first(), false);
        }
    }

    /// Gives the pane last used the keyboard, unless a pane, a text field or something open has it.
    pub fn back_to_pane(&self, tx: &mut Tx) {
        let in_pane = tx.focused().is_some_and(|at| {
            self.tab().is_some_and(|tab| {
                let keys = |id| {
                    let term = crate::pane::term_key(id);
                    [term, crate::editor::key(id), crate::rdp::key(id)]
                };
                tab.layout
                    .panes()
                    .into_iter()
                    .any(|id| keys(id).iter().any(|k| k == at))
            })
        });
        let over = self.menu.is_some() || self.themes.editor.is_some();
        if !in_pane && !over && !tx.text_focused() {
            self.refocus(tx);
        }
    }

    pub fn focus_pane(&mut self, id: PaneId, tx: &mut Tx) {
        let Some(at) = self
            .tabs
            .iter()
            .position(|t| t.layout.panes().contains(&id))
        else {
            return;
        };
        self.tabs[at].focus = id;
        self.show_tab(at, tx);
    }

    pub fn show_tab(&mut self, at: usize, tx: &mut Tx) {
        if at >= self.tabs.len() {
            return;
        }
        self.capture_epoch.bump();
        self.active = at;
        self.note_shown(at);
        self.tabs[at].bell = false;
        self.tabs[at].news = false;
        self.bring_files(self.tabs[at].focus);
        if let Some(id) = self.files_pane() {
            self.look_for_root(id);
        }
        self.watch_usage();
        for id in self.tabs[at].layout.panes() {
            self.take_screen(id);
        }
        self.show_desktops();
        self.look_in_sight();
        crate::attached::scroll_to(self, self.tabs[at].id, tx);
        self.title_window(tx);
        self.refocus(tx);
        self.sync_capture();
    }

    fn title_window(&self, tx: &mut Tx) {
        tx.set_title(match self.focused_pane() {
            Some(pane) => format!("{} · {NAME}", pane.name()),
            None => NAME.into(),
        });
    }

    pub fn open_tab(&mut self, source: Source, tx: &mut Tx) -> PaneId {
        let pane = self.add_pane(source);
        self.add_tab(Layout::Pane(pane), pane, tx);
        pane
    }

    pub fn add_pane(&mut self, source: Source) -> PaneId {
        let pane = PaneId(self.id());
        self.panes.insert(pane, Pane::new(source));
        pane
    }

    pub fn new_tab(&mut self, layout: Layout, focus: PaneId) -> Tab {
        Tab {
            id: self.id(),
            layout,
            focus,
            bell: false,
            news: false,
            together: None,
            last_file: None,
        }
    }

    /// Shows new panes in a tab after the current one.
    pub fn add_tab(&mut self, layout: Layout, focus: PaneId, tx: &mut Tx) {
        let at = self.insert_tab(layout, focus);
        self.show_tab(at, tx);
        self.remember_tabs();
    }

    /// Adds a tab and leaves the one in use in front. Returns where it is.
    pub fn insert_tab(&mut self, layout: Layout, focus: PaneId) -> usize {
        let tab = self.new_tab(layout, focus);
        // After the server in use, not between it and its files.
        let is_file = self.panes.get(&focus).is_some_and(|p| p.editor.is_some());
        let after = self.tab().map(|t| match is_file {
            true => t.id,
            false => self.root_of(t.id),
        });
        let at = after.and_then(|id| self.tab_at(id)).map_or(0, |at| at + 1);
        self.tabs.insert(at, tab);
        at
    }

    /// A pane that shows a made-up screen.
    #[cfg(feature = "demo")]
    pub fn open_picture(&mut self, source: Source, screen: Screen, beside: Option<bool>) -> PaneId {
        let id = PaneId(self.id());
        let mut pane = Pane::new(source);
        pane.run = Run::Live;
        // It is not one that has just connected.
        pane.turns = false;
        pane.rows
            .update(&screen, self.cell(), paint(self.look_of_terminals()));
        pane.images.update(&screen);
        pane.screen = Some(screen);
        self.panes.insert(id, pane);
        if let (Some(across), Some(from)) = (beside, self.focused()) {
            self.tabs[self.active].layout.split(from, id, across);
        } else {
            let tab = self.new_tab(Layout::Pane(id), id);
            self.tabs.push(tab);
        }
        id
    }

    /// Puts another made-up screen in a pane.
    #[cfg(feature = "demo")]
    pub fn show_picture(&mut self, id: PaneId, screen: Screen) {
        let (cell, look) = (self.cell(), self.look_of_terminals());
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.rows.update(&screen, cell, paint(look));
            pane.images.update(&screen);
            pane.screen = Some(screen);
        }
    }

    /// Opens the same thing again beside the focused pane.
    pub fn split(&mut self, across: bool, tx: &mut Tx) {
        let Some(from) = self.focused() else { return };
        let Some(pane) = self.panes.get(&from) else {
            return;
        };
        let source = pane.source.clone();
        if let Source::File(_) = source {
            return self.say(t("File is already open"));
        }
        let new = PaneId(self.id());
        self.panes.insert(new, Pane::new(source));
        let tab = &mut self.tabs[self.active];
        tab.layout.split(from, new, across);
        tab.focus = new;
        self.refocus(tx);
    }

    /// Closes a pane, unless there is something to save first.
    pub fn close_pane(&mut self, id: PaneId, tx: &mut Tx) {
        let mut tabs = self.tabs.iter();
        let alone = tabs.find(|t| t.layout == Layout::Pane(id)).map(|t| t.id);
        if alone.is_some_and(|tab| self.asks_for_files(tab, tx)) {
            return;
        }
        self.close_panes(&[id], tx);
    }

    /// Closes what can go, and asks about the rest.
    fn close_panes(&mut self, ids: &[PaneId], tx: &mut Tx) {
        let mut questions = Vec::new();
        let mut running = Vec::new();
        for &id in ids {
            match self.panes.get(&id) {
                Some(pane) if pane.is_unsaved() => {
                    let outside = pane.editor.as_ref().is_some_and(|e| e.outside.is_some());
                    let dialog = match outside {
                        true => Dialog::not_uploaded(id, pane.name()),
                        false => Dialog::unsaved(id, pane.name()),
                    };
                    questions.push((id, dialog));
                }
                Some(pane) if pane.copies() > 0 => {
                    let dialog = Dialog::copying(id, pane.name(), pane.copies());
                    questions.push((id, dialog));
                }
                Some(pane) if self.settings.confirm_prod && self.runs_on_prod(pane) => {
                    running.push(id)
                }
                _ => {
                    // Beside a terminal that also goes, its files would outlast it.
                    if ids.len() > 1 {
                        self.close_saved(id, tx);
                    }
                    self.drop_pane(id, tx);
                }
            }
        }
        if let Some(first) = running.first().and_then(|id| self.panes.get(id)) {
            let dialog = Dialog::running(first.name(), running.clone());
            questions.push((running[0], dialog));
        }
        let mut questions = questions.into_iter();
        if let Some((id, dialog)) = questions.next() {
            self.focus_pane(id, tx);
            self.show(dialog, tx);
        }
        self.later.extend(questions.map(|(_, dialog)| dialog));
    }

    /// Whether closing it could stop something on a production host.
    pub fn runs_on_prod(&self, pane: &Pane) -> bool {
        pane.session.is_some() && pane.is_live() && self.is_prod(pane)
    }

    pub fn drop_pane(&mut self, id: PaneId, tx: &mut Tx) {
        let Some(at) = self
            .tabs
            .iter()
            .position(|t| t.layout.panes().contains(&id))
        else {
            return;
        };
        let tab = self.tabs[at].id;
        if let Some(source) = self.panes.get(&id).map(|p| p.source.clone()) {
            self.leave_files(id, &source, tx);
        }
        let from = self.panes.get(&id).and_then(|p| p.editor.as_ref());
        let from = from.map(|e| e.from);
        let shown = self.tab().map(|t| t.id);
        let next = match shown == Some(tab) {
            true => self.after(tab),
            false => shown,
        };
        self.look_at_end(id);
        self.panes.remove(&id);
        self.close_unused();
        self.safe.forget_typed(id);
        self.questions.retain(|q| q.pane != id);
        self.note_capture_change();
        if let Some(at) = self.tab_at(tab)
            && !self.tabs[at].lose(id)
        {
            self.tabs.remove(at);
            self.close_tab_menu(tab);
            let next = next.and_then(|id| self.tab_at(id));
            self.active = next.unwrap_or(0);
        }
        if self.tabs.is_empty() {
            self.title_window(tx);
        } else {
            self.show_tab(self.active, tx);
        }
        self.remember_tabs();
        if let Some(from) = from {
            self.let_go(from, tx);
        }
    }

    pub fn close_tab(&mut self, at: usize, tx: &mut Tx) {
        let Some(tab) = self.tabs.get(at) else { return };
        let (id, panes) = (tab.id, tab.layout.panes());
        if self.asks_for_files(id, tx) {
            return;
        }
        self.close_panes(&panes, tx);
    }

    /// The tab and pane a tab can open again from: its one session, when that is no file.
    fn duplicable(&self, id: u64) -> Option<(usize, PaneId)> {
        let at = self.tab_at(id)?;
        let panes = self.tabs[at].layout.panes();
        let [pane] = panes.as_slice() else {
            return None;
        };
        let no_file = !matches!(self.panes.get(pane)?.source, Source::File(_));
        no_file.then_some((at, *pane))
    }

    /// Whether a tab can open again from what is in it.
    pub fn can_duplicate(&self, id: u64) -> bool {
        self.duplicable(id).is_some()
    }

    /// Whether that can also be in a folder that the system tells.
    pub fn can_duplicate_in_folder(&self, id: u64) -> bool {
        let pane = self.duplicable(id).map(|(_, pane)| &self.panes[&pane]);
        pane.is_some_and(|p| match &p.source {
            Source::Local(_) | Source::Remote(_) => true,
            // In one of root, sudo may ask for a password first, and would take the folder for it.
            Source::Guest(_, guest) => guest.inside().is_some(),
            Source::Mux(..) | Source::Desktop(_) | Source::File(_) => false,
        })
    }

    /// Looks for the folder of the tab that the menu is about, to open a copy in it.
    pub fn find_menu_folder(&mut self) {
        let Some(menu) = self.menu.clone() else {
            return;
        };
        let About::Tab(tab) = menu.about else { return };
        let Some((_, id)) = self.duplicable(tab) else {
            return;
        };
        let pane = &self.panes[&id];
        if !pane.is_live() || !self.can_duplicate_in_folder(tab) {
            return;
        }
        let start = pane.start;
        let found = move |s: &mut Window, folder: Option<String>, _: &mut Tx| {
            if let Some(open) = s.menu.as_mut().filter(|open| **open == menu) {
                open.found = folder.map(|folder| At {
                    pane: id,
                    start,
                    folder,
                });
            }
        };
        if let Some(files) = pane.files_here(None) {
            let linux = matches!(&pane.source, Source::Local(shell) if shell.linux().is_some());
            // Windows can't tell whether tmux is in front there, with shells that are elsewhere.
            if linux && pane.screen.as_ref().is_some_and(|s| s.alternate) {
                return;
            }
            let work = async move {
                let folder = files.await.1?.to_string();
                // Lossy, or for WSL to read as more than a path.
                let bad = |c: char| {
                    c == '\u{fffd}' || linux && (c.is_control() || matches!(c, '"' | '\\'))
                };
                Some(folder).filter(|f| !f.contains(bad))
            };
            self.link.run(work, found);
        } else if let Some(finder) = pane.place.finder() {
            let work = async move {
                let folder = finder.find().await.ok()??.folder?.to_string();
                // What Linux calls a folder that is gone.
                let gone = folder.ends_with(" (deleted)");
                (!gone && enter(&folder).is_ok()).then_some(folder)
            };
            self.link.run(work, found);
        }
    }

    /// Opens a new tab after this one from its one session.
    pub fn duplicate_tab(&mut self, id: u64, tx: &mut Tx) {
        self.duplicate(id, None, tx);
    }

    /// Whether `at` is about what the tab has in it now.
    pub fn is_still_at(&self, id: u64, at: &At) -> bool {
        let pane = self.duplicable(id).map(|(_, pane)| pane);
        pane == Some(at.pane) && self.panes[&at.pane].start == at.start
    }

    /// The same, in the folder that the session is in.
    pub fn duplicate_tab_in(&mut self, id: u64, at: &At, tx: &mut Tx) {
        if self.is_still_at(id, at) {
            self.duplicate(id, Some(at.folder.clone()), tx);
        }
    }

    fn duplicate(&mut self, id: u64, folder: Option<String>, tx: &mut Tx) {
        let Some((at, pane)) = self.duplicable(id) else {
            return;
        };
        let source = self.panes[&pane].source.clone();
        let new = self.add_pane(source);
        if let Some(pane) = self.panes.get_mut(&new) {
            pane.folder = folder;
        }
        let tab = self.new_tab(Layout::Pane(new), new);
        self.tabs.insert(at + 1, tab);
        self.show_tab(at + 1, tx);
        self.remember_tabs();
    }

    pub fn live_panes(&self) -> usize {
        let live = |p: &&Pane| {
            let desktop = p.desktop_link().is_some() || p.remote_link().is_some();
            p.session.is_some() && p.is_live() || desktop
        };
        self.panes.values().filter(live).count()
    }

    pub fn copies(&self) -> usize {
        self.panes.values().map(Pane::copies).sum()
    }

    pub fn unsaved_panes(&self) -> usize {
        self.panes.values().filter(|p| p.is_unsaved()).count()
    }

    // Opening things

    pub fn default_shell(&self) -> Option<Shell> {
        let wanted = &self.settings.shell;
        if !wanted.is_empty() {
            // All distributions were one shell of that name until 0.1.0.
            let is_wanted = |s: &&Shell| {
                if s.saved.is_some() {
                    return false;
                }
                let wsl = || s.program.ends_with("wsl.exe");
                s.name == *wanted || *wanted == "WSL" && wsl()
            };
            let known = self.shells.iter().find(is_wanted);
            return Some(known.cloned().unwrap_or_else(|| Shell::at(wanted)));
        }
        self.shells.iter().find(|s| s.saved.is_none()).cloned()
    }

    pub fn open_shell(&mut self, shell: Option<Shell>, tx: &mut Tx) {
        match shell.or_else(|| self.default_shell()) {
            Some(shell) => {
                self.open_tab(Source::Local(shell), tx);
            }
            None => self.say(t("No shell found")),
        }
    }

    pub fn open_host(&mut self, id: HostId, tx: &mut Tx) {
        if let Some(host) = self.library.host(id).cloned() {
            self.open(host, tx);
        }
    }

    pub fn open(&mut self, host: Host, tx: &mut Tx) {
        match host.protocol {
            Protocol::Ssh => {
                self.open_tab(Source::Remote(Box::new(host)), tx);
            }
            Protocol::Rdp if host.own_window || !tty_rdp::is_here() => self.open_rdp(host, tx),
            Protocol::Vnc | Protocol::Rdp => {
                self.open_tab(Source::Desktop(Box::new(host)), tx);
            }
        }
    }

    /// Opens it in Windows' own window. Gets the identity first, if the host has one, in the way a connection does.
    fn open_rdp(&mut self, host: Host, tx: &mut Tx) {
        let (answer, saved) = tokio::sync::oneshot::channel();
        let ask = Ask::Account {
            host: Box::new(host.clone()),
            answer,
        };
        if self.wants_account(&ask) {
            self.questions.push_back(Question::new(NO_PANE, ask));
            self.note_capture_change();
            if self.dialog.is_none() && self.questions.len() == 1 {
                self.focus_dialog(tx);
            }
        } else {
            self.hand_over(ask);
        }
        self.link.run(saved, move |s, saved, _| {
            // Without an answer, it was cancelled.
            let Ok(saved) = saved else { return };
            match crate::rdp::open(&host, saved) {
                Ok(None) => s.say(tf!("Opening {host} in Remote Desktop", host = host.title())),
                Ok(Some(note)) => s.say(note),
                Err(reason) => s.say(reason),
            }
        });
    }

    /// An open connection to the same place, signed in the same way.
    pub fn shared_connection(&self, host: &Host) -> Option<Arc<Connection>> {
        let same = |other: &Host| is_same_way(other, host);
        let visited = self.visits.connected().filter(|(h, _)| same(h));
        let mut panes = self
            .panes
            .values()
            .filter(|p| p.signed_in_to().is_some_and(same));
        let own = panes.find_map(|p| p.connection.clone().filter(|c| !c.is_closed()));
        own.or_else(|| visited.map(|(_, c)| c.clone()).filter(|c| !c.is_closed()))
    }

    /// Called with the size of a pane's terminal, in points, whenever it changes.
    pub fn fit(&mut self, id: PaneId, width: f32, height: f32, tx: &mut Tx) {
        if self.scale != tx.scale() {
            self.scale = tx.scale();
            self.restyle();
        }
        let cell = self.cell();
        let scale = self.scale;
        let count =
            |room: f32, one: f32| ((room - 2.0 * TERM_PAD) / one).floor().clamp(2.0, 1000.0);
        let size = Size {
            cols: count(width, cell.w) as u16,
            rows: count(height, cell.h) as u16,
            cell_width: (cell.w * scale).round() as u16,
            cell_height: (cell.h * scale).round() as u16,
        };
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        // A desktop needs it exactly, also when the columns and rows are the same.
        pane.pointer.area = Some([width, height]);
        if pane.size == Some(size) {
            return;
        }
        pane.size = Some(size);
        if let Some(session) = &pane.session {
            session.resize(size);
        }
        if pane.run == Run::Waiting {
            self.start(id, tx);
        }
    }

    /// Says that copies end here, when a pane is about to let go of its files.
    fn tell_of_copies(&mut self, id: PaneId) {
        let panel = self.panes.get(&id).and_then(|p| p.files.as_ref());
        let left = panel.map_or_else(Vec::new, FilesPanel::left);
        if !left.is_empty() {
            let names = crate::files::some_names(&left);
            return self.say(tf!(
                "Upload interrupted. Partial files: {names}. Removed on next connect",
                names
            ));
        }
        let local = self.panes.get(&id).is_some_and(Pane::is_local);
        match self.panes.get(&id).map_or(0, Pane::copies) {
            0 => {}
            _ if local => self.say(t("Copy interrupted")),
            1 => self.say(t("Copy interrupted: connection lost")),
            n => self.say(tf!("{n} copies interrupted: connection lost", n)),
        }
    }

    /// Starts a pane's program, or starts it again.
    pub fn start(&mut self, id: PaneId, tx: &mut Tx) {
        if self.visits.asks(id) {
            return self.begin_visit(false);
        }
        let Some(size) = self.panes.get(&id).and_then(|p| p.size) else {
            return;
        };
        self.untick(id);
        self.safe.forget_typed(id);
        self.tell_of_copies(id);
        let pane = self.panes.get_mut(&id).expect("checked just now");
        if let Some(waiting) = pane.connecting.take() {
            waiting.abort();
        }
        pane.start += 1;
        pane.unattended = false;
        pane.connection = None;
        pane.let_go_of_files();
        pane.monitor = Monitor::default();
        pane.place = Place::default();
        (pane.desktop, pane.gate, pane.remote) = (None, None, None);
        pane.find = None;
        pane.stranger = None;
        pane.log = None;
        let mut source = pane.source.clone();
        // A host's has to wait for the connection.
        if let Source::Local(shell) = &mut source
            && let Some(folder) = pane.folder.take()
        {
            shell.saved = Some(Saved {
                folder,
                start: String::new(),
            });
        }
        self.close_unused();
        match source {
            Source::Local(shell) => match spawn_local(&shell, size) {
                Ok(wire) => {
                    if let Some(pane) = self.panes.get_mut(&id) {
                        pane.place.process = wire.process;
                        if pane.kept.is_some() {
                            pane.place.begin_anew();
                        }
                    }
                    self.attach(id, wire);
                    if let (Some(pane), Some(saved)) = (self.panes.get(&id), &shell.saved) {
                        begin(pane, &saved.start);
                    }
                    self.bring_files(id);
                }
                Err(e) => self.fail(
                    id,
                    tf!("{shell} did not start", shell = shell.name),
                    e.to_string(),
                ),
            },
            Source::Remote(host) => self.connect(id, *host, None, size),
            Source::Guest(host, guest) => match guest.command(&mark(id, self.panes[&id].start)) {
                Ok(command) => self.connect(id, *host, Some(command), size),
                Err(reason) => self.fail(id, tf!("Can't open {guest}", guest = guest.name), reason),
            },
            Source::Mux(host, session) => match session.command() {
                Ok(command) => self.connect(id, *host, Some(command), size),
                Err(reason) => self.fail(
                    id,
                    tf!("Can't open {session}", session = session.name),
                    reason,
                ),
            },
            Source::Desktop(host) if host.protocol == Protocol::Rdp => {
                self.connect_remote(id, *host);
            }
            Source::Desktop(host) => self.connect_desktop(id, *host),
            Source::File(_) => {}
        }
        self.refocus(tx);
    }

    /// Where the graphical programs of a host show, if they may. Each connection gets a server of
    /// its own, which keeps the windows of other hosts from them.
    pub fn display(&self, host: &Host) -> Option<Display> {
        if !host.x11 || !tty_x11::is_here() {
            return None;
        }
        let server = tty_x11::Server::new(self.paths.as_ref()?.x11.clone(), host.title());
        let app = self.link.app.clone();
        Some(Display::new(move || {
            let (server, app) = (server.clone(), app.clone());
            async move {
                let opened = server.open().await;
                let (stream, cookie) = opened.inspect_err(|e| {
                    let why = tf!("X11 unavailable. {e}", e);
                    app.update(move |s, _| s.say(why));
                })?;
                Ok((Box::new(stream) as Box<dyn Pipe>, cookie))
            }
        }))
    }

    /// Signs in to `host` and starts `command` there, or a shell.
    fn connect(&mut self, id: PaneId, host: Host, command: Option<String>, size: Size) {
        let route = match self.library.route(&host) {
            Ok(route) => route,
            Err(reason) => return self.fail(id, t("Can't connect").into(), reason),
        };
        let Some(known_hosts) = self.known_hosts(id) else {
            return;
        };
        let shared = self.shared_connection(&host);
        if shared.is_none()
            && let Some((first, over)) = self.signing_in_to(&host, id)
        {
            return self.connect_after(first, over, id, host, command);
        }
        let (turn, over) = watch::channel(());
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.signs_in = Some(over);
        }
        let display = self.display(&host);
        let start = self.panes.get(&id).map_or(0, |p| p.start);
        let ask = self.asker(id, start);
        let own = command.is_none();
        let work = async move {
            if let Some(connection) = shared
                && let Ok((wire, number)) = connection.terminal(command.as_deref(), size).await
            {
                return Ok((connection, wire, number, false));
            }
            let connection = Arc::new(Connection::open(route, known_hosts, display, ask).await?);
            let (wire, number) = connection.terminal(command.as_deref(), size).await?;
            Ok::<_, Error>((connection, wire, number, true))
        };
        self.run_connecting(id, work, move |s, result, _| {
            // The others go on after this.
            let _turn = turn;
            match result {
                Ok((connection, wire, number, new)) => {
                    let folder = s.panes.get_mut(&id).and_then(|p| p.folder.take());
                    // The files go there as the shell does, and not first to where it starts.
                    let ahead = folder.as_deref().filter(|_| s.settings.files_follow);
                    let ahead = ahead.and_then(RemotePath::absolute);
                    let goes_ahead = ahead.is_some();
                    if let Some(pane) = s.panes.get_mut(&id) {
                        // The window may have changed since, as one that opens maximized does.
                        if let Some(now) = pane.size.filter(|now| *now != size) {
                            let _ = wire.input.send(ToProgram::Resize(now));
                        }
                        pane.place =
                            Place::new(&pane.source, &connection, number, &mark(id, start));
                        if let Some(ahead) = ahead {
                            pane.place.is_at(&ahead);
                            pane.kept = Some(ahead);
                        } else if pane.kept.is_some() {
                            pane.place.begin_anew();
                        }
                        pane.connection = Some(connection.clone());
                    }
                    s.heard_from(&host, Ok(()));
                    s.open_ports(host.id, &connection);
                    s.attach(id, wire);
                    if let Some(pane) = s.panes.get(&id) {
                        if let Some(folder) = folder {
                            begin_in_folder(pane, &folder, own);
                        } else if own {
                            begin(pane, pane.enter.as_deref().unwrap_or_default());
                            begin(pane, &host.start);
                        } else {
                            s.begin_in_container(pane, &host);
                        }
                    }
                    s.bring_files(id);
                    if let Some(pane) = s.panes.get_mut(&id)
                        && goes_ahead
                        && pane.files.is_none()
                    {
                        // By the time they are asked for, the shell may have moved.
                        pane.kept = None;
                    }
                    s.clear_leftovers(id);
                    s.watch_usage();
                    if new || s.look_loud == Some(host.id.into()) {
                        s.look_after_sign_in(&host);
                    } else {
                        s.look_soon(host.id, Duration::ZERO);
                    }
                    s.look_into(id);
                }
                Err(e) => {
                    s.heard_from(&host, Err(&e));
                    s.refused(id, &e);
                }
            }
        });
    }

    /// Another pane or a visit that is signing in to `host` just now, and what closes when that is
    /// over.
    pub fn signing_in_to(&self, host: &Host, but: PaneId) -> Option<(PaneId, watch::Receiver<()>)> {
        let mut panes = self.panes.iter().filter(|(id, _)| **id != but);
        let pane = panes.find_map(|(id, p)| {
            let over = p.signs_in.clone().filter(|o| o.has_changed().is_ok())?;
            p.host().filter(|h| is_same_way(h, host))?;
            Some((*id, over))
        });
        let visit = || self.visits.signing_in().filter(|(id, ..)| *id != but);
        pane.or_else(|| {
            let (id, _, over) = visit().filter(|(_, h, _)| is_same_way(h, host))?;
            Some((id, over))
        })
    }

    /// Connects a pane once `first` has signed in, so that several for one host ask only once. What
    /// kept that one out holds for this one too.
    fn connect_after(
        &mut self,
        first: PaneId,
        mut over: watch::Receiver<()>,
        id: PaneId,
        host: Host,
        command: Option<String>,
    ) {
        let work = async move {
            let _ = over.changed().await;
            Ok::<_, ()>(())
        };
        self.run_connecting(id, work, move |s, _, _| {
            if s.fail_like_visit(first, id) {
                return;
            }
            let first = s.panes.get(&first).filter(|p| !p.unattended);
            if let Some((Run::Failed { title, detail }, unreached)) =
                first.map(|p| (p.run.clone(), p.unreached))
            {
                s.fail(id, title, detail);
                if unreached {
                    s.not_reached(id);
                }
            } else if let Some(size) = s.panes.get(&id).and_then(|p| p.size) {
                s.connect(id, host, command, size);
            }
        });
    }

    /// Types what the container in a pane is set to begin with. It goes into the terminal, never
    /// into a command for the host, so nothing in it runs out there.
    fn begin_in_container(&self, pane: &Pane, host: &Host) {
        let (Source::Guest(_, guest), Some(session)) = (&pane.source, &pane.session) else {
            return;
        };
        // For one of root, sudo may ask for a password first, and would take this for it.
        if guest.root {
            return;
        }
        // As it is saved now, which may be newer than what the pane was opened with.
        let saved = self.library.host(host.id);
        let saved = saved.filter(|h| h.target() == host.target());
        let start = saved.map_or("", |h| h.start_in(guest));
        if !start.is_empty() {
            session.text_when_ready(format!("{start}\r"));
        }
    }

    /// The last connection failed because nothing answered there.
    pub fn not_reached(&mut self, id: PaneId) {
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.unreached = true;
        }
    }

    /// Says why a connection did not come about.
    pub fn refused(&mut self, id: PaneId, error: &Error) {
        let (title, detail) = explain(error);
        self.fail(id, title, detail);
        if matches!(error, Error::Unreachable { .. } | Error::Tunnel { .. }) {
            self.not_reached(id);
        }
        if let Error::HostKeyChanged {
            host, port, file, ..
        } = error
            && let Some(pane) = self.panes.get_mut(&id)
        {
            pane.stranger = Some(Stranger {
                host: host.clone(),
                port: *port,
                file: file.clone(),
            });
        }
    }

    /// Where known server keys are kept, or a pane that says why not.
    pub fn known_hosts(&mut self, id: PaneId) -> Option<PathBuf> {
        if self.known_hosts_file.is_none() {
            self.fail(id, t("Can't connect").into(), no_home().to_string());
        }
        self.known_hosts_file.clone()
    }

    /// Brings the questions of a connection to the window, for as long as its pane or visit waits.
    pub fn asker(
        &self,
        id: PaneId,
        start: u64,
    ) -> impl Fn(Ask) + Clone + Send + Sync + 'static + use<> {
        let app = self.link.app.clone();
        move |ask: Ask| {
            app.update(move |s, tx| {
                // Letting go of a question nobody waits for cancels it.
                let pane = s.panes.get(&id);
                let unattended = pane.is_some_and(|p| p.unattended);
                if pane.is_some_and(|p| p.start == start) || s.visits.asks_in(id, start) {
                    let ask = match ask {
                        Ask::NoticeNow(said) => return s.renew_notice(id, said, tx),
                        Ask::Notice { .. } | Ask::Secrets { said: Some(_), .. } if unattended => {
                            return s.leave_sign_in(id, tx);
                        }
                        ask => ask,
                    };
                    let Some(ask) = s.answer_ready(id, ask) else {
                        return;
                    };
                    if !s.wants_account(&ask) {
                        return s.hand_over(ask);
                    }
                    let question = Question::new(id, ask);
                    if s.visits.asks(id) {
                        return s.visits.held.push_back(question);
                    }
                    s.questions.push_back(question);
                    s.note_capture_change();
                    if s.dialog.is_none() && s.questions.len() == 1 {
                        s.focus_dialog(tx);
                    }
                }
            });
        }
    }

    /// Ends a connection that began by itself and needs someone to sign in elsewhere. That is for
    /// the user to begin, not for a window that comes up unasked.
    fn leave_sign_in(&mut self, id: PaneId, tx: &mut Tx) {
        if let Some(task) = self.panes.get_mut(&id).and_then(|p| p.connecting.take()) {
            task.abort();
        }
        self.settle_typed(id, false, tx);
        let why = t("The server needs an interactive sign-in. Connect again to start it.");
        self.fail(id, t("Not reconnected").into(), why.into());
    }

    /// Connects a pane, unless it is closed or started again meanwhile.
    pub fn run_connecting<T: Send + 'static, E: Send + 'static>(
        &mut self,
        id: PaneId,
        work: impl Future<Output = Result<T, E>> + Send + 'static,
        then: impl FnOnce(&mut Window, Result<T, E>, &mut Tx) + Send + 'static,
    ) {
        let link = self.link.clone();
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        let start = pane.start;
        pane.run = Run::Connecting;
        pane.connecting = Some(link.run(work, move |s, result, tx| {
            if s.panes.get(&id).is_none_or(|p| p.start != start) {
                return;
            }
            s.questions.retain(|q| q.pane != id);
            s.note_capture_change();
            s.settle_typed(id, result.is_ok(), tx);
            then(s, result, tx);
            s.refocus(tx);
        }));
    }

    pub fn attach(&mut self, id: PaneId, wire: Wire) {
        let scrollback = self.settings.scrollback_bytes();
        let theme = &self.look_of_terminals().term;
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        let (start, app) = (pane.start, self.link.app.clone());
        let notify = move |update| {
            app.update_if(move |s, tx| {
                let current = s.panes.get(&id).is_some_and(|p| p.start == start);
                current && s.update(id, update, tx)
            });
        };
        let size = pane.size.expect("a pane starts once it has a size");
        // What was printed before stays above what comes now.
        let session = match pane.session.take().filter(Session::is_there) {
            Some(session) => {
                session.again(wire, notify);
                Ok(session)
            }
            None => Session::start(wire, size, theme, scrollback, notify),
        };
        match session {
            Ok(session) => {
                pane.session = Some(session);
                pane.run = Run::Live;
                pane.live_since = Some(Instant::now());
                pane.lost = false;
                pane.title.clear();
                pane.directory.clear();
                if self.settings.log_sessions {
                    self.start_log(id);
                }
            }
            Err(e) => self.fail(id, t("The terminal did not start").into(), e.to_string()),
        }
    }

    pub fn fail(&mut self, id: PaneId, title: String, detail: String) {
        self.untick(id);
        if let Some(pane) = self.panes.get_mut(&id) {
            // The session keeps what was printed, for when it works.
            pane.screen = None;
            pane.images.clear();
            (pane.desktop, pane.gate, pane.remote) = (None, None, None);
            pane.run = Run::Failed { title, detail };
            pane.unreached = false;
        }
    }

    /// News from a session. True when the window should be drawn again.
    fn update(&mut self, id: PaneId, update: Update, tx: &mut Tx) -> bool {
        match update {
            // A hidden pane takes its screen when it is shown.
            Update::Screen if self.is_shown(id) => return self.take_screen(id),
            Update::Screen => return self.mark_news(id),
            Update::LogEnded(reason) => {
                if let Some(pane) = self.panes.get_mut(&id) {
                    pane.log = None;
                }
                self.say(tf!("The log ended. {reason}", reason));
            }
            Update::Program(event) => return self.program_event(id, event, tx),
            Update::Copied(text) => tx.copy(text),
            Update::RiskyPaste(text) => {
                self.dialog = Some(Dialog::risky_paste(vec![id], text));
                self.note_capture_change();
            }
            Update::Ended(end) => {
                self.untick(id);
                let mut lost = false;
                // The shell is done, and the files are still being copied.
                let copying = matches!(end, End::Exited(_))
                    && self.panes.get(&id).is_some_and(|p| p.copies() > 0);
                if !copying {
                    self.tell_of_copies(id);
                }
                let files = self.keeps_files(id);
                self.look_at_end(id);
                if let Some(pane) = self.panes.get_mut(&id) {
                    // One that ends at once did not get going, which is worth seeing.
                    let ran = pane
                        .live_since
                        .is_some_and(|at| at.elapsed() > SHORTEST_RUN);
                    if end == End::Exited(0) && ran && !copying && !files {
                        self.drop_pane(id, tx);
                        return true;
                    }
                    let used = pane.live_since.is_some_and(|at| at.elapsed() > SETTLED);
                    pane.lost = matches!(end, End::Lost(_));
                    lost = used && pane.lost;
                    // They can still be saved through it.
                    let ended = matches!(end, End::Exited(_));
                    if !copying && !(ended && files) {
                        pane.connection = None;
                        pane.let_go_of_files();
                    }
                    // There is no shell left to follow, and this holds the connection too.
                    pane.place = Place::default();
                    pane.monitor = Monitor::default();
                    pane.log = None;
                    pane.run = Run::Ended(match end {
                        End::Exited(0) if ran && files => crate::attached::ENDED.into(),
                        End::Exited(0) if ran => crate::attached::COPYING.into(),
                        End::Exited(0) => t("Ended right after it started").into(),
                        End::Exited(code) => tf!("Ended with code {code}", code),
                        End::Lost(reason) => reason,
                    });
                }
                self.close_unused();
                if lost && self.settings.reconnect {
                    self.wait_for(id);
                }
            }
        }
        true
    }

    /// Marks the tab of a pane that rang the bell, unless it is looked at. True when that is new.
    pub fn ring(&mut self, id: PaneId) -> bool {
        let shown = self.is_shown(id);
        let mut tabs = self.tabs.iter_mut();
        let tab = tabs.find(|t| t.layout.panes().contains(&id));
        !shown && tab.is_some_and(|tab| !std::mem::replace(&mut tab.bell, true))
    }

    fn program_event(&mut self, id: PaneId, event: Event, tx: &mut Tx) -> bool {
        let Some(pane) = self.panes.get_mut(&id) else {
            return false;
        };
        match event {
            Event::Bell => self.ring(id),
            Event::Title(title) => {
                pane.title = title.chars().filter(|c| !tty_core::hides(*c)).collect();
                if pane.is_local() {
                    self.titled_here(id, &title);
                }
                true
            }
            Event::Directory(url) if pane.is_local() => {
                self.reported_here(id, &url, directory(&url));
                true
            }
            Event::Directory(url) => {
                pane.directory = directory(&url);
                if let Some(folder) = RemotePath::absolute(&pane.directory)
                    && pane.has_files()
                    // Any program can report a folder. It does not get to choose what root reads.
                    && pane.files.as_ref().is_none_or(|p| p.root_files().is_none())
                {
                    self.moved(id, folder);
                }
                true
            }
            // Only the pane in use may touch the clipboard, and it is said so.
            Event::Clipboard(text) => {
                if self.focused() == Some(id) && !text.is_empty() {
                    tx.copy(text);
                    self.say(t("Terminal program wrote to the clipboard"));
                }
                true
            }
        }
    }

    pub fn take_screen(&mut self, id: PaneId) -> bool {
        let (cell, look) = (self.cell(), self.look_of_terminals());
        let Some(pane) = self.panes.get_mut(&id) else {
            return false;
        };
        // What went wrong is in the place of the old output.
        if matches!(pane.run, Run::Failed { .. }) {
            return false;
        }
        let Some(screen) = pane.session.as_ref().and_then(Session::take_screen) else {
            return false;
        };
        pane.rows.update(&screen, cell, paint(look));
        pane.images.update(&screen);
        let folder = match pane.is_local() {
            true => crate::here::prompted(&screen),
            false => None,
        };
        pane.screen = Some(screen);
        if folder.is_some() {
            self.shows_folder(id, folder);
        }
        true
    }

    // Looks

    /// Draws every row again, after the font or the colours changed.
    pub fn restyle(&mut self) {
        let (cell, look) = (self.cell(), self.look_of_terminals());
        for pane in self.panes.values_mut() {
            pane.rows.clear();
            if let Some(screen) = &pane.screen {
                pane.rows.update(screen, cell, paint(look));
            }
            if let Some(session) = &pane.session {
                session.set_theme(look.term.clone());
            }
        }
    }

    /// Measures and draws again, once other fonts are loaded.
    pub fn set_font_epoch(&mut self, epoch: u64) {
        if epoch != self.font_epoch {
            self.font_epoch = epoch;
            self.restyle();
            self.refit();
        }
    }

    pub fn set_font_size(&mut self, size: f32) {
        let size = size.clamp(8.0, 32.0);
        if size != self.settings.font_size {
            self.settings.font_size = size;
            // The sizes come with the next layout; until then nothing is known to fit.
            self.restyle();
            self.refit();
            self.save_settings();
        }
    }

    /// Ctrl and the wheel, or two fingers: a notch is a point of text size.
    pub fn zoom(&mut self, event: MagnifyEvent) -> bool {
        // Fingers on a trackpad go through many small steps.
        self.zoom += event.ticks.unwrap_or(event.delta * 12.0);
        let whole = self.zoom.trunc();
        self.zoom -= whole;
        let was = self.settings.font_size;
        self.set_font_size(was + whole);
        let size = self.settings.font_size;
        if size != was {
            let normal = size == tty_core::Settings::default().font_size;
            self.say(match normal {
                true => tf!(
                    "Text size {size}, the normal one",
                    size = format!("{size:.0}")
                ),
                false => tf!(
                    "Text size {size}. {keys} for the normal one",
                    size = format!("{size:.0}"),
                    keys = self.shortcut(Action::NormalSize)
                ),
            });
        }
        true
    }

    /// Counts columns and rows again for the same space.
    fn refit(&mut self) {
        let rects: Vec<_> = self
            .panes
            .iter()
            .filter_map(|(id, p)| Some((*id, p.pointer.area?)))
            .collect();
        let link = self.link.clone();
        link.app.update(move |s, tx| {
            for (id, [w, h]) in rects {
                s.fit(id, w, h, tx);
            }
        });
    }

    pub fn set_appearance(&mut self, appearance: Appearance, tx: &mut Tx) {
        self.settings.appearance = appearance;
        tx.set_color_scheme(scheme(appearance));
        self.save_settings();
    }

    /// Takes over all settings at once, such as those of another computer.
    pub fn use_settings(&mut self, new: Settings, tx: &mut Tx) {
        self.settings = new;
        self.list_sessions();
        self.settle_language();
        self.hotkeys_changed(tx);
        self.settle_memory();
        self.settle_sudo();
        tx.set_color_scheme(scheme(self.settings.appearance));
        let font = self.settings.font.clone();
        self.set_font(&font, tx);
        self.set_glass(self.settings.glass, tx);
        self.restyle();
        self.refit();
        self.watch_usage();
        self.remember_tabs();
    }

    /// Follows the window from light to dark and back.
    pub fn set_dark(&mut self, dark: bool) {
        self.dark = dark;
    }
}

fn paint(look: &Look) -> term::Paint {
    let found = look.kit.find_highlight_colors();
    term::Paint {
        selection: look.accent.alpha(0.32),
        found: found.bg,
        current: found.current_bg,
    }
}

pub fn no_home() -> Error {
    Error::Files(t("Home folder not found (known_hosts)").into())
}

/// What went wrong, and what it means.
pub fn explain(error: &Error) -> (String, String) {
    match error {
        Error::HostKeyChanged {
            host,
            fingerprint,
            file,
            line,
            ..
        } => (
            tf!("Host key mismatch: {host}", host),
            tf!(
                "New fingerprint: {fingerprint}. Server reinstalled, or the connection is being intercepted. Not connected, no password sent.\n\nOld key: line {line} of {file}.",
                fingerprint,
                line,
                file = file.display()
            ),
        ),
        Error::Cancelled => (t("Not connected").into(), t("Sign-in cancelled.").into()),
        Error::Refused { .. } => (t("Not signed in").into(), tf!("{error}.", error)),
        _ => (t("Can't connect").into(), tf!("{error}.", error)),
    }
}

/// An error without the drawing of where in the file it is.
fn first_line(error: &StoreError) -> String {
    let text = error.to_string();
    text.lines().next().unwrap_or_default().to_owned()
}

/// Types the command that enters `folder`, into the shell of a host or of a container. Never as a
/// part of the command that opens the container, which the host runs.
fn begin_in_folder(pane: &Pane, folder: &str, of_host: bool) {
    match (enter(folder), &pane.session) {
        (Ok(enter), _) if of_host => begin(pane, &enter),
        (Ok(enter), Some(session)) => session.text_when_ready(format!("{enter}\r")),
        _ => {}
    }
}

/// Types what a host or a saved session is set to begin with.
fn begin(pane: &Pane, start: &str) {
    if let (Some(session), false) = (&pane.session, start.is_empty()) {
        session.text(format!("{start}\r"));
    }
}

/// Tells the terminal of a pane from all others in its container, also those of another window, and
/// from its own before it was started again: what ran in that one can live on.
pub fn mark(id: PaneId, start: u64) -> String {
    format!("{}-{}-{start}.", std::process::id(), id.0)
}

/// The path in a directory report, which is usually a `file://` URL.
fn directory(url: &str) -> String {
    let Some(rest) = url.strip_prefix("file://") else {
        return url.to_owned();
    };
    let path = rest.find('/').map_or("", |at| &rest[at..]);
    let mut bytes = Vec::with_capacity(path.len());
    let mut left = path.as_bytes();
    while let [first, rest @ ..] = left {
        let code = match (first, rest) {
            (b'%', [a, b, ..]) => std::str::from_utf8(&[*a, *b])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok()),
            _ => None,
        };
        bytes.push(code.unwrap_or(*first));
        left = if code.is_some() { &rest[2..] } else { rest };
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Where downloads go unless another folder is picked.
pub fn downloads() -> Option<PathBuf> {
    let folder = std::env::home_dir()?.join("Downloads");
    Path::is_dir(&folder).then_some(folder)
}

/// One line for a text field.
pub fn field(text: &str) -> TextEdit {
    let mut edit = TextEdit::new(text);
    edit.set_single_line(true);
    edit
}

#[cfg(test)]
mod tests {
    use super::{directory, user_in};

    #[test]
    fn a_directory_report_is_a_url_or_a_path() {
        assert_eq!(directory("file://web-01/var/log"), "/var/log");
        assert_eq!(directory("file:///srv/a%20b/%C3%A4"), "/srv/a b/ä");
        assert_eq!(directory("/plain/100%"), "/plain/100%");
        assert_eq!(directory("file:///odd%zz%"), "/odd%zz%");
    }

    #[test]
    fn a_title_tells_the_user_only_where_it_has_one() {
        assert_eq!(user_in("root@web: /srv"), Some("root"));
        assert_eq!(user_in("www-data @ bash in html"), Some("www-data"));
        for other in ["", "htop", "@web", "mail to me@web", "vim a.txt"] {
            assert_eq!(user_in(other), None, "{other}");
        }
    }
}
