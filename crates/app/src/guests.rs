//! What runs on the hosts: looking for it, and opening a terminal in it.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use rune::{Icon, Tx};
use tty_core::{
    Found, Guest, GuestKind, Host, HostId, LOOK_AT_SESSIONS, Lxc, Mux, MuxSession, Protocol,
    look_without, read_look, read_sessions,
};
use tty_lang::{t, tf};

use crate::dialogs::Dialog;
use crate::files::FilesPanel;
use crate::icons;
use crate::layout::PaneId;
use crate::pace::{Lists, Look, Pace};
use crate::picks::Selected;
use crate::prompts::Then;
use crate::state::{Pane, Run, Source, Window};

/// Until what a line does can be seen.
const AFTER_LINE: Duration = Duration::from_millis(1500);
const AFTER_END: Duration = Duration::from_millis(300);
/// The longest that the connection of a closed tab waits for its last look.
const LONGEST_KEPT: Duration = Duration::from_secs(6);
/// A host that takes longer to list its sessions is left alone for a while.
const SHORT_LOOK: Duration = Duration::from_secs(8);

/// A place that is asked what runs in it: a host, or a Proxmox container on it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Spot {
    pub host: HostId,
    /// Its number.
    pub lxc: Option<String>,
}

impl From<HostId> for Spot {
    fn from(host: HostId) -> Spot {
        Spot { host, lxc: None }
    }
}

/// For the key of an element.
fn within(lxc: Option<&String>) -> String {
    lxc.map_or(String::new(), |lxc| format!("-in-{lxc}"))
}

/// Names a guest across looks at its host.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct GuestId {
    pub host: HostId,
    /// The Proxmox container it is in.
    pub lxc: Option<String>,
    pub kind: GuestKind,
    pub id: String,
}

impl GuestId {
    pub fn new(host: HostId, guest: &Guest) -> GuestId {
        GuestId {
            host,
            lxc: guest.lxc.as_ref().map(|lxc| lxc.id().to_owned()),
            kind: guest.kind,
            id: guest.id().to_owned(),
        }
    }

    /// For the element that shows it.
    pub fn key(&self) -> String {
        let within = within(self.lxc.as_ref());
        format!("guest-{}{within}-{:?}-{}", self.host.0, self.kind, self.id)
    }
}

/// Names a session across looks at its host.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct MuxId {
    pub host: HostId,
    pub lxc: Option<String>,
    pub mux: Mux,
    pub id: String,
}

impl MuxId {
    pub fn new(host: HostId, session: &MuxSession) -> MuxId {
        MuxId {
            host,
            lxc: session.lxc.as_ref().map(|lxc| lxc.id().to_owned()),
            mux: session.mux,
            id: session.id().to_owned(),
        }
    }

    /// For the element that shows it.
    pub fn key(&self) -> String {
        let within = within(self.lxc.as_ref());
        format!("mux-{}{within}-{:?}-{}", self.host.0, self.mux, self.id)
    }
}

pub fn session_fits(session: &MuxSession, words: &[String]) -> bool {
    if words.is_empty() {
        return true;
    }
    let text = format!("{} {}", session.name, session.mux.name()).to_lowercase();
    words.iter().all(|w| text.contains(w))
}

pub fn session_symbol(session: &MuxSession) -> &'static Icon {
    let own = match session.mux {
        Mux::Screen => &icons::WINDOW,
        _ => &icons::GRID,
    };
    crate::logos::of(session.mux.name()).unwrap_or(own)
}

pub fn symbol(guest: &Guest) -> &'static Icon {
    match guest.kind {
        GuestKind::Lxc => crate::logos::of(&guest.about).unwrap_or(&icons::BOX),
        GuestKind::Vm => &icons::MONITOR,
        _ => &icons::BOX,
    }
}

/// What a guest is, in a few words.
pub fn describe(guest: &Guest) -> String {
    let kind = match guest.kind {
        GuestKind::Lxc => tf!("Proxmox container {id}", id = guest.id()),
        GuestKind::Vm => tf!("Proxmox VM {id}", id = guest.id()),
        GuestKind::Podman if guest.root => t("Podman container of root").into(),
        GuestKind::Docker if guest.root => t("Docker container of root").into(),
        GuestKind::Podman => t("Podman container").into(),
        GuestKind::Docker => t("Docker container").into(),
    };
    match guest.about.as_str() {
        "" => kind,
        about => format!("{kind}, {about}"),
    }
}

pub fn fits(guest: &Guest, words: &[String]) -> bool {
    if words.is_empty() {
        return true;
    }
    let text = format!("{} {} {}", guest.name, guest.id(), guest.about).to_lowercase();
    words.iter().all(|w| text.contains(w))
}

impl Window {
    pub fn found(&self, id: HostId) -> Option<&Found> {
        self.finds.of(self.library.host(id)?)
    }

    fn found_in(&self, host: HostId, lxc: Option<&str>) -> Option<&Found> {
        self.finds.of_in(self.library.host(host)?, lxc)
    }

    pub fn guest(&self, id: &GuestId) -> Option<&Guest> {
        let mut guests = self.found_in(id.host, id.lxc.as_deref())?.guests.iter();
        guests.find(|g| g.kind == id.kind && g.id() == id.id)
    }

    pub fn mux_session(&self, id: &MuxId) -> Option<&MuxSession> {
        let mut sessions = self.found_in(id.host, id.lxc.as_deref())?.sessions.iter();
        sessions.find(|s| s.mux == id.mux && s.id() == id.id)
    }

    /// The first session with all the words in it, in the order of the hosts.
    pub fn session_with(&self, query: &str) -> Option<MuxId> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        if words.is_empty() || self.finds.is_empty() {
            return None;
        }
        let lookup = self.finds.indexed();
        let hosts = self.library.search("").into_iter();
        let first = |host: &Host| {
            let mut sessions = lookup(host)?.sessions.iter();
            let found = sessions.find(|s| session_fits(s, &words))?;
            Some(MuxId::new(host.id, found))
        };
        hosts.filter_map(first).next()
    }

    /// The tab that is attached to a session, or about to be.
    pub fn attached_to(&self, id: &MuxId) -> Option<PaneId> {
        let is_it = |p: &Pane| match &p.source {
            Source::Mux(host, m) => {
                let over = matches!(p.run, Run::Ended(_) | Run::Failed { .. });
                !over && MuxId::new(host.id, m) == *id
            }
            _ => false,
        };
        let mut panes = self.panes.iter();
        panes.find(|(_, p)| is_it(p)).map(|(id, _)| *id)
    }

    /// What a terminal for a line of the sidebar runs in. The error says why there is none, for the
    /// user, and is empty for a line that has gone.
    pub fn source_of(&self, one: &Selected) -> Result<Source, String> {
        let host = |id: HostId| self.library.host(id).cloned().map(Box::new);
        let source = match one {
            Selected::Host(id) => host(*id).map(Source::Remote),
            Selected::Guest(id) => match host(id.host).zip(self.guest(id)) {
                Some((host, guest)) => {
                    guest.command("")?;
                    Some(Source::Guest(host, Box::new(guest.clone())))
                }
                None => None,
            },
            Selected::Mux(id) => {
                let found = host(id.host).zip(self.mux_session(id));
                found.map(|(host, session)| Source::Mux(host, Box::new(session.clone())))
            }
            Selected::Shell(name) => {
                let shell = self.shells.iter().find(|s| s.name == *name);
                shell.cloned().map(Source::Local)
            }
            Selected::Folder(_) | Selected::Shells | Selected::Part(_) => None,
        };
        source.ok_or_else(String::new)
    }

    /// Opens a line of the sidebar in a new tab, or goes to the one that is attached to a session.
    /// The error is as with [`Window::source_of`].
    pub fn try_line(&mut self, one: &Selected, tx: &mut Tx) -> Result<(), String> {
        match one {
            Selected::Host(id) => self.open_host(*id, tx),
            Selected::Mux(id) if let Some(pane) = self.attached_to(id) => {
                self.focus_pane(pane, tx);
            }
            one => {
                let source = self.source_of(one)?;
                self.open_tab(source, tx);
            }
        }
        Ok(())
    }

    pub fn open_line(&mut self, one: &Selected, tx: &mut Tx) {
        if let Err(reason) = self.try_line(one, tx) {
            self.say_refused(vec![reason]);
        }
    }

    /// Says why some of what was selected did not open, in one notice.
    pub fn say_refused(&mut self, mut reasons: Vec<String>) {
        reasons.retain(|reason| !reason.is_empty());
        match reasons.as_slice() {
            [] => {}
            [reason] => self.say(reason),
            [reason, ..] => self.say(tf!("{n} not opened. {reason}", n = reasons.len(), reason)),
        }
    }

    pub fn open_mux_session(&mut self, id: &MuxId, tx: &mut Tx) {
        self.open_line(&Selected::Mux(id.clone()), tx);
    }

    /// Guests with all the words in them, with their hosts.
    pub fn guests_with(&self, query: &str) -> Vec<(&Host, &Guest)> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        if words.is_empty() || self.finds.is_empty() {
            return Vec::new();
        }
        let lookup = self.finds.indexed();
        let mut out = Vec::new();
        for host in self.library.search("") {
            let guests = lookup(host).map_or(&[][..], |f| &f.guests);
            out.extend(guests.iter().filter(|g| fits(g, &words)).map(|g| (host, g)));
        }
        out
    }

    pub fn open_guest(&mut self, id: &GuestId, tx: &mut Tx) {
        self.open_line(&Selected::Guest(id.clone()), tx);
    }

    pub fn ask_container_start(&mut self, id: &GuestId, tx: &mut Tx) {
        let (Some(host), Some(guest)) = (self.library.host(id.host), self.guest(id)) else {
            return;
        };
        let (value, label) = (host.start_in(guest), t("Startup command"));
        let then = Then::ContainerStart(id.clone());
        let dialog = Dialog::prompt(&guest.name, label, value, t("Save"), then);
        self.show(dialog, tx);
    }

    /// The error says why it can't be saved, for the user.
    pub fn set_container_start(&mut self, id: &GuestId, start: &str) -> Result<(), &'static str> {
        let (Some(mut host), Some(guest)) = (self.library.host(id.host).cloned(), self.guest(id))
        else {
            return Ok(());
        };
        host.set_start_in(guest, start);
        host.check()?;
        self.library.put(host);
        self.save_library();
        Ok(())
    }

    pub fn toggle_guests(&mut self, id: HostId) {
        self.finds.toggle(id);
        self.save_finds();
    }

    /// Whether a host may be asked what runs on it at all.
    pub fn may_detect(&self, id: HostId) -> bool {
        self.library.host(id).is_some_and(|h| !h.undetected)
    }

    /// After the host list changed: ends looks at hosts that are not to be asked any more, and
    /// drops what was found on them. What the user set up for their containers stays.
    pub fn settle_undetected(&mut self) {
        let hosts = self.library.hosts().iter();
        let off: BTreeSet<HostId> = hosts.filter(|h| h.undetected).map(|h| h.id).collect();
        if off.is_empty() {
            return;
        }
        self.stop_stray_visit();
        self.look_loud.take_if(|spot| off.contains(&spot.host));
        self.paces.retain(|spot, _| !off.contains(&spot.host));
        self.stop_own_looks(&off);
        if self.finds.keep(|id| !off.contains(&id)) {
            self.drop_gone_picks();
            self.save_finds();
        }
    }

    /// Looks because the user asked to. Without a connection it signs in for that.
    pub fn ask_look(&mut self, spot: impl Into<Spot>) {
        let spot = spot.into();
        let id = spot.host;
        let Some(host) = self.library.host(id).filter(|h| !h.undetected).cloned() else {
            return;
        };
        if self.shared_connection(&host).is_some() && !self.visits.is_at(id) {
            self.look_loud = Some(spot.clone());
            self.look_now(spot);
        } else {
            self.visit_host(id, true);
        }
    }

    /// Looks at a host someone just signed in to.
    pub fn look_after_sign_in(&mut self, host: &Host) {
        let kept = self
            .library
            .host(host.id)
            .is_some_and(|h| h.target() == host.target());
        if kept && (self.settings.look_for_guests || self.look_loud == Some(host.id.into())) {
            self.look_now(host.id);
        }
    }

    pub fn look_now(&mut self, spot: impl Into<Spot>) {
        let spot = spot.into();
        if !self.may_detect(spot.host) {
            return;
        }
        self.pace(&spot).ask(Instant::now());
        self.look_when_due(spot);
    }

    fn pace(&mut self, spot: &Spot) -> &mut Pace {
        let new = || Pace::new(spot.lxc.is_some());
        self.paces.entry(spot.clone()).or_insert_with(new)
    }

    /// Looks into the Proxmox container that a terminal just opened in, if it is in one.
    pub fn look_into(&mut self, id: PaneId) {
        let spot = self.panes.get(&id).and_then(Pane::spot);
        let Some(spot) = spot.filter(|s| s.lxc.is_some() && self.settings.look_for_guests) else {
            return;
        };
        let found = self.found_in(spot.host, spot.lxc.as_deref());
        match found.is_some_and(|f| f.fresh) {
            true => self.look_soon(spot, Duration::ZERO),
            false => self.look_now(spot),
        }
    }

    /// The Proxmox container with this number, and its name if that is known.
    fn lxc_of(&self, host: HostId, number: &str) -> Lxc {
        let is_it = |g: &&Guest| g.kind == GuestKind::Lxc && g.id() == number;
        let listed = || self.found(host)?.guests.iter().find(is_it);
        let open = |p: &Pane| match &p.source {
            Source::Guest(h, g) if h.id == host => Some(&**g).filter(is_it).map(|g| g.name.clone()),
            _ => None,
        };
        let name = listed().map(|g| g.name.clone());
        let name = name.or_else(|| self.panes.values().find_map(open));
        Lxc::new(number, name.as_deref().unwrap_or(number))
    }

    /// The files of a host that are root's in its tabs.
    fn root_of_host(&self, host: &Host) -> impl Iterator<Item = &FilesPanel> {
        let same = |h: &Host| h.id == host.id && h.target() == host.target();
        let panes = self.panes.values().filter(|p| !p.is_guest());
        let panes = panes.filter(move |p| p.host().is_some_and(same));
        panes
            .filter_map(|p| p.files.as_ref())
            .filter(|p| p.is_root())
    }

    /// Whether it is known if `guest` runs, or just whether it did.
    pub fn is_fresh(&self, host: &Host, found: &Found, guest: &Guest) -> bool {
        let root = || found.fresh_root && self.root_of_host(host).next().is_some();
        found.fresh && (!guest.root || root())
    }

    /// The files of a host were opened as root, which shows root's containers too.
    pub fn look_with_root(&mut self, id: PaneId) {
        let pane = self.panes.get(&id).filter(|p| !p.is_guest());
        let Some(host) = pane.and_then(|p| p.host()).cloned() else {
            return;
        };
        // What was seen before they were closed may be long ago.
        self.finds.put_root(&host, None);
        if self.settings.look_for_guests {
            self.look_now(host.id);
        }
    }

    /// Asks root too, where its files are open. Nobody waits for that.
    fn look_at_root(&mut self, host: &Host) {
        if !self.may_detect(host.id) {
            return;
        }
        let files = self.root_of_host(host).filter_map(|p| p.root_files());
        let Some(files) = files.into_iter().find(|f| f.can_look_as_root()) else {
            // What is known was seen by one that can't look any more, or not at all.
            self.finds.put_root(host, None);
            return;
        };
        let (work, host) = (async move { files.look_as_root().await }, host.clone());
        self.link.run(work, move |s, said, _| {
            let said = match said {
                Ok(None) => return,
                Ok(said) => said,
                Err(_) => None,
            };
            // Switched off meanwhile, and maybe on again.
            if !s.may_detect(host.id) {
                return;
            }
            let news = s.finds.put_root(&host, said.as_deref());
            if s.finds.of(&host).is_some_and(|f| f.fresh_root && f.listed) {
                s.pace(&host.id.into()).saw_root();
            }
            if news {
                s.drop_gone_picks();
                s.save_finds();
            }
        });
    }

    /// Looks again by itself at a host that is connected, not more often than [`Pace`] lets it.
    pub fn look_soon(&mut self, spot: impl Into<Spot>, wait: Duration) {
        let spot = spot.into();
        let host = self.library.host(spot.host).filter(|h| !h.undetected);
        let connected = host.is_some_and(|h| self.shared_connection(h).is_some());
        if self.settings.look_for_guests && connected {
            self.pace(&spot).want(Instant::now() + wait);
            self.look_when_due(spot);
        }
    }

    /// The same for the hosts whose lists are in sight.
    pub fn look_in_sight(&mut self) {
        if !self.settings.sidebar_open {
            return;
        }
        let shown = self.files_pane().filter(|_| self.is_files_in_sight());
        let spots: BTreeSet<Spot> = match shown {
            Some(shown) => {
                let pane = self.panes.get(&shown);
                pane.and_then(Pane::spot).into_iter().collect()
            }
            // The list of hosts only has what runs on them.
            None => {
                let panes = self.panes.values().filter(|p| p.connection.is_some());
                panes.filter_map(|p| Some(p.host()?.id.into())).collect()
            }
        };
        for spot in spots {
            self.look_soon(spot, Duration::ZERO);
        }
    }

    /// After Enter or Ctrl+D in the terminals `panes`, which may start or end something.
    pub fn look_after_line(&mut self, panes: &[PaneId]) {
        for id in panes {
            let pane = self.panes.get(id).filter(|p| p.is_machine());
            if let Some(spot) = pane.and_then(Pane::spot) {
                self.look_soon(spot, AFTER_LINE);
            }
        }
    }

    /// Called before a terminal lets go of its connection. A session that ended, or was started
    /// just before, is still looked for, as there may be no connection later.
    pub fn look_at_end(&mut self, id: PaneId) {
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        let Some(spot) = pane.spot().filter(|_| pane.is_machine()) else {
            return;
        };
        let is_session = matches!(pane.source, Source::Mux(..));
        let connection = pane.connection.clone().filter(|c| !c.is_closed());
        let wanted = self.paces.get(&spot).is_some_and(Pace::is_wanted);
        let wanted = (is_session || wanted) && self.may_detect(spot.host);
        let Some(connection) = connection.filter(|_| wanted) else {
            return;
        };
        self.look_soon(spot.clone(), AFTER_END);
        if let Some(pace) = self.paces.get_mut(&spot)
            // Without a time, one is under way.
            && pace.next().is_none_or(|(at, _)| at < Instant::now() + LONGEST_KEPT)
        {
            pace.kept = Some(connection);
        }
    }

    /// Looks if it is time to, or sets a timer for when it is.
    fn look_when_due(&mut self, spot: Spot) {
        let now = Instant::now();
        let Some(pace) = self.paces.get_mut(&spot) else {
            return;
        };
        if let Some((look, skips)) = pace.begin(now) {
            return self.look_at(spot, look, skips);
        }
        let Some((at, _)) = pace.next() else { return };
        if at > now + LONGEST_KEPT {
            pace.kept = None;
        }
        if pace.timer.is_some_and(|timer| timer <= at) {
            return;
        }
        pace.timer = Some(at);
        let wait = async move { tokio::time::sleep_until(at.into()).await };
        self.link.run(wait, move |s, (), tx| {
            tx.live_only();
            if let Some(pace) = s.paces.get_mut(&spot) {
                pace.timer = None;
            }
            s.look_when_due(spot);
        });
    }

    /// Asks a connected host what runs on it. This never opens a connection.
    fn look_at(&mut self, spot: Spot, look: Look, skips: bool) {
        let id = spot.host;
        let kept = self.paces.get_mut(&spot).and_then(|p| p.kept.take());
        // A visit is to a host itself, and only over once that was looked at.
        let visit = self.visits.connected_to(id).filter(|_| spot.lxc.is_none());
        let lxc = spot.lxc.as_ref().map(|number| self.lxc_of(id, number));
        let inside = lxc.as_ref().map_or(Ok(String::new()), Lxc::inside);
        let host = self.library.host(id).cloned();
        let host = host.filter(|h| h.protocol == Protocol::Ssh && !h.undetected);
        let connection = host.as_ref().and_then(|h| self.shared_connection(h));
        let (Some(host), Some(connection), Ok(inside)) = (host, connection.or(kept), inside) else {
            if let Some(pace) = self.paces.get_mut(&spot) {
                pace.give_up();
            }
            return self.end_visit(visit);
        };
        if look == Look::Sessions {
            let work = async move {
                let said = connection.short_script(inside, LOOK_AT_SESSIONS, SHORT_LOOK);
                said.await.ok().and_then(|text| read_sessions(&text))
            };
            self.link.run(work, move |s, sessions, _| {
                let pace = s.pace(&spot);
                match sessions {
                    Some(sessions) => {
                        pace.saw_sessions(sessions.has_program);
                        // Its address may have changed meanwhile.
                        let same = |h: &Host| h.target() == host.target() && !h.undetected;
                        let same = s.library.host(id).is_some_and(same);
                        let news = same
                            && match lxc {
                                Some(lxc) => s.finds.put_sessions_in(&host, lxc, sessions),
                                None => s.finds.put_sessions(&host, sessions),
                            };
                        if news {
                            s.drop_gone_picks();
                            s.save_finds();
                        }
                    }
                    None => pace.failed(Instant::now()),
                }
                s.look_when_due(spot);
            });
            return;
        }
        let refused = self.finds.of_in(&host, spot.lxc.as_deref());
        let refused = refused.filter(|_| skips);
        let skipped = refused.map_or_else(Vec::new, |f| f.refused.clone());
        let mut left_out = skipped.clone();
        if lxc.is_some() {
            // Its numbers would be taken for those of the host.
            left_out.push("Proxmox".into());
        }
        let script = look_without(&left_out);
        let user = connection.user().to_owned();
        let work = async move { connection.script_in(&inside, &script).await };
        self.link.run(work, move |s, result, _| {
            let host = s.signed_in_as(&host, &user);
            let loud = s.look_loud.as_ref() == Some(&spot);
            if loud {
                s.look_loud = None;
            }
            let title = lxc
                .as_ref()
                .map_or(host.title(), |lxc| &lxc.name)
                .to_owned();
            let title = title.as_str();
            let found = result.map(|text| read_look(&text));
            let pace = s.pace(&spot);
            match &found {
                Ok(Some(found)) if found.listed => pace.saw_all(Lists::Some),
                Ok(Some(found)) if found.refused.is_empty() && skipped.is_empty() => {
                    pace.saw_all(Lists::None);
                }
                Ok(Some(_)) => pace.saw_all(Lists::Refused),
                _ => pace.failed(Instant::now()),
            }
            let news = match found {
                Ok(Some(found)) => {
                    let news = summary(title, &found);
                    match lxc.clone() {
                        Some(lxc) => s.keep_found_in(&host, lxc, found, &skipped),
                        None => {
                            s.keep_found(&host, found, &skipped);
                            s.look_at_root(&host);
                        }
                    }
                    // With root's, as far as they are known.
                    let known = s.finds.of_in(&host, spot.lxc.as_deref());
                    known.map_or(news, |f| summary(title, f))
                }
                Ok(None) => tf!("{title}: no container or VM list", title),
                Err(e) => tf!("Check of {title} failed. {e}", title, e),
            };
            if loud {
                s.say(news);
            }
            s.end_visit(visit);
            s.look_when_due(spot);
        });
    }

    /// `skipped` are the programs that were not asked, as they had refused before.
    pub fn keep_found(&mut self, host: &Host, found: Found, skipped: &[String]) {
        // It may have been deleted or switched off meanwhile. If it was changed, this shows with its
        // old address.
        if self.may_detect(host.id) && self.finds.put(host, found, skipped) {
            self.drop_gone_picks();
            self.save_finds();
        }
    }

    /// The same for the Proxmox container `lxc` of `host`.
    fn keep_found_in(&mut self, host: &Host, lxc: Lxc, found: Found, skipped: &[String]) {
        if self.may_detect(host.id) && self.finds.put_in(host, lxc, found, skipped) {
            self.drop_gone_picks();
            self.save_finds();
        }
    }
}

pub fn summary(title: &str, found: &Found) -> String {
    let count = found.guests.len();
    let sessions = found.sessions.len();
    let found_some = match count {
        0 if sessions == 1 => tf!("Found 1 session on {title}", title),
        0 if sessions > 1 => tf!("Found {sessions} sessions on {title}", sessions, title),
        0 => tf!("No containers or VMs on {title}", title),
        1 => tf!("Found 1 container or VM on {title}", title),
        _ => tf!("Found {count} containers and VMs on {title}", count, title),
    };
    match refusal(found) {
        Some(refusal) => tf!("{found_some}. {refusal}", found_some, refusal),
        None => found_some,
    }
}

/// Which programs kept their list to themselves.
pub fn refusal(found: &Found) -> Option<String> {
    let names = found.refused.join(t(" and "));
    (!names.is_empty()).then(|| tf!("No {names} list for this user", names))
}

/// Against a real server, tmux and screen, and a `docker` made here that prints what it is told.
#[cfg(all(test, unix, feature = "demo"))]
pub mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::process::{Child, Command, Stdio};
    use std::sync::Arc;

    use rune::{App, AppSpec, Env, KeyEvent, Runtime};
    use tty_core::NAME;
    use tty_session::Size;
    use tty_ssh::{Ask, Connection};

    use super::*;
    use crate::layout::Layout;
    use crate::state::Link;

    pub struct Server(Child);

    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    pub fn has(program: &str, arg: &str) -> bool {
        Command::new(program).arg(arg).output().is_ok()
    }

    fn mode(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    pub fn serve(dir: &Path) -> (Server, Host) {
        for key in ["host_key", "key"] {
            let mut keygen = Command::new("ssh-keygen");
            let keygen = keygen.args(["-qt", "ed25519", "-N", "", "-f"]);
            assert!(keygen.arg(dir.join(key)).status().unwrap().success());
        }
        fs::create_dir(dir.join("bin")).unwrap();
        fs::create_dir(dir.join("screens")).unwrap();
        mode(&dir.join("screens"), 0o700);
        let d = dir.display();
        let docker = format!(
            "#!/bin/sh\n[ \"$1\" = ps ] || exit 0\necho >> {d}/calls\ncat {d}/containers\n"
        );
        fs::write(dir.join("bin/docker"), docker).unwrap();
        mode(&dir.join("bin/docker"), 0o755);
        fs::write(dir.join("calls"), "").unwrap();
        fs::write(
            dir.join("containers"),
            "0123456789ab|db|postgres|Up 1 day\n",
        )
        .unwrap();
        let free = std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr());
        let port = free.unwrap().port();
        let config = format!(
            "ListenAddress 127.0.0.1:{port}\nHostKey {d}/host_key\nAuthorizedKeysFile {d}/key.pub\n\
             PidFile none\nStrictModes no\nUsePAM no\nPermitRootLogin yes\n\
             Subsystem sftp internal-sftp\n\
             SetEnv PATH={d}/bin:/usr/bin:/bin TMUX_TMPDIR={d} SCREENDIR={d}/screens\n"
        );
        fs::write(dir.join("config"), config).unwrap();
        let _ = fs::create_dir_all("/run/sshd");
        let server = Command::new("/usr/sbin/sshd")
            .args(["-D", "-e", "-f"])
            .arg(dir.join("config"))
            .stderr(Stdio::null())
            .spawn();
        let server = Server(server.unwrap());
        while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
            std::thread::sleep(Duration::from_millis(20));
        }
        let me = Command::new("id").arg("-un").output().unwrap().stdout;
        let host = Host {
            name: "one".into(),
            address: "127.0.0.1".into(),
            port,
            user: String::from_utf8(me).unwrap().trim().into(),
            key_file: dir.join("key").display().to_string(),
            ..Host::default()
        };
        (server, host)
    }

    pub fn until(run: &mut Runtime<Window>, what: &str, secs: u64, is: impl Fn(&Window) -> bool) {
        let begin = Instant::now();
        while !is(&run.state) {
            let found: Vec<_> = run.state.library.search("").into_iter().cloned().collect();
            let found: Vec<_> = found.iter().map(|h| run.state.finds.of(h)).collect();
            assert!(begin.elapsed().as_secs() < secs, "no {what}: {found:?}");
            run.frame(0.02);
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn line(run: &mut Runtime<Window>, id: PaneId, text: &str) {
        let session = run.state.panes[&id].session.as_ref().unwrap();
        session.text(text.into());
        run.update(move |s, tx| {
            let enter = KeyEvent {
                key: rune::Key::Enter,
                mods: rune::Mods::NONE,
            };
            assert!(s.term_key(id, &enter, tx));
        });
    }

    /// `TTY_TEST_CONTAINERS` has those that run here, such as `lxc:102 docker:0123456789ab`.
    /// tmux and screen are tried where they are.
    #[test]
    fn a_copy_of_a_containers_tab_begins_in_its_folder() {
        let Ok(all) = std::env::var("TTY_TEST_CONTAINERS") else {
            eprintln!("skipped: no containers");
            return;
        };
        for one in all.split(' ') {
            let found = match one.split_once(':').unwrap() {
                ("lxc", id) => format!(
                    "node\npve\n==end 0\n==guests\n\
                     [{{\"type\":\"lxc\",\"vmid\":{id},\"name\":\"box\",\"node\":\"pve\",\"status\":\"running\"}}]"
                ),
                (kind, id) => format!("{kind}\n{id}|box|debian|Up 1 day"),
            };
            let found = format!("==look 1\n=={found}\n==end 0\n==done\n");
            let guest = tty_core::read_look(&found).unwrap().guests.remove(0);
            copies_in_its_folder(guest);
        }
    }

    fn copies_in_its_folder(guest: Guest) {
        let dir = tempfile::tempdir().unwrap();
        let (_server, mut host) = serve(dir.path());
        fs::remove_file(dir.path().join("bin/docker")).unwrap();
        host.set_start_in(&guest, "touch /tmp/started");
        let threads = tokio::runtime::Runtime::new().unwrap();
        let size = (1180.0, 760.0);
        let app = App::new(AppSpec::without_init(NAME, size, crate::view::view));
        let link = Link {
            app: app.handle(),
            runtime: threads.handle().clone(),
        };
        let mut s = Window::new(link, None);
        s.settings.sidebar_files = true;
        s.library.put(host);
        let host = s.library.by_title("one").unwrap().clone();
        let known = dir.path().join("known_hosts");
        s.known_hosts_file = Some(known.clone());
        let ask = |ask| match ask {
            Ask::NewHost { answer, .. } => _ = answer.send(true),
            Ask::Account { answer, .. } => _ = answer.send(None),
            _ => {}
        };
        let opening = Connection::open(vec![host.clone()], known, None, ask);
        drop(threads.block_on(opening).unwrap());
        let source = Source::Guest(Box::new(host), Box::new(guest));
        let first = s.add_pane(source);
        let tab = s.new_tab(crate::layout::Layout::Pane(first), first);
        let tab_id = tab.id;
        s.tabs.push(tab);
        let mut run = app.with_state(s).headless_runtime(size, Env::default());

        let sees = |run: &mut Runtime<Window>, id: PaneId, text: &str| {
            until(run, text, 20, |s| {
                let rows = s.panes[&id].screen.iter().flat_map(|s| &s.rows);
                rows.map(|r| r.text.trim_end()).any(|r| r == text)
            });
        };
        let wait = |run: &mut Runtime<Window>, millis: u64| {
            for _ in 0..millis / 20 {
                run.frame(0.02);
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        let found = |s: &Window| s.menu.as_ref().and_then(|m| m.found.clone());
        let look = |run: &mut Runtime<Window>| {
            run.update(move |s, _| {
                let at = rune::PointerPress { x: 9.0, y: 9.0 };
                s.open_menu(crate::menus::About::Tab(tab_id), at);
            });
        };
        until(&mut run, "a shell", 20, |s| s.panes[&first].is_live());
        wait(&mut run, 2000);
        line(
            &mut run,
            first,
            "rm -rf /tmp/x /tmp/started; mkdir /tmp/x; cd /tmp/x; echo o''k",
        );
        sees(&mut run, first, "ok");
        // Nothing but a name that is safe to type is offered.
        for bad in [r"q\047; touch ran; \047", r"q\ntouch ran\n", r"q\041\041"] {
            let make = format!("N=$(printf '{bad}.'); mkdir \"${{N%.}}\"; cd \"${{N%.}}\"");
            line(&mut run, first, &make);
            wait(&mut run, 500);
            look(&mut run);
            wait(&mut run, 2500);
            assert_eq!(found(&run.state), None, "{bad}");
            line(&mut run, first, "cd /tmp/x");
        }
        line(
            &mut run,
            first,
            "D='a b;$(touch ran)'; mkdir \"$D\"; cd \"$D\"; clear",
        );
        wait(&mut run, 500);
        look(&mut run);
        until(&mut run, "the folder", 20, |s| found(s).is_some());
        let at = found(&run.state).unwrap();
        assert_eq!(at.folder, "/tmp/x/a b;$(touch ran)");
        run.update(move |s, tx| {
            s.menu = None;
            s.duplicate_tab_in(tab_id, &at, tx);
        });
        let copy = run.state.focused().unwrap();
        assert_ne!(copy, first);
        until(&mut run, "the copy", 20, |s| s.panes[&copy].is_live());
        wait(&mut run, 2500);
        line(&mut run, copy, "clear; pwd");
        sees(&mut run, copy, "/tmp/x/a b;$(touch ran)");
        let shown = |s: &Window| {
            let panel = s.panes[&copy].files.as_ref();
            panel.and_then(|p| p.folder()).map(|f| f.to_string())
        };
        // Its files are there too, and go on following.
        until(&mut run, "its files", 20, |s| {
            shown(s).as_deref() == Some("/tmp/x/a b;$(touch ran)")
        });
        wait(&mut run, 1500);
        assert!(shown(&run.state).unwrap().ends_with("ran)"));
        line(&mut run, copy, "cd /var");
        until(&mut run, "its files to follow", 20, |s| {
            shown(s).as_deref() == Some("/var")
        });
        line(&mut run, copy, "cd -; clear");
        // Nor did the startup command run.
        line(
            &mut run,
            copy,
            "clear; ls /tmp/started ran ../ran 2>/dev/null | wc -l",
        );
        sees(&mut run, copy, "0");
        assert!(!Path::new("/tmp/x").exists(), "made on the host");

        run.update(move |s, tx| s.focus_pane(first, tx));
        wait(&mut run, 200);
        for holder in ["tmux", "screen"] {
            line(&mut run, first, holder);
            wait(&mut run, 2000);
            line(&mut run, first, "cd /usr; echo in''side");
            wait(&mut run, 500);
            look(&mut run);
            wait(&mut run, 2500);
            let rows = run.state.panes[&first].screen.iter().flat_map(|s| &s.rows);
            let is_in = rows.clone().any(|r| r.text.contains("inside"));
            let none = rows.clone().any(|r| r.text.contains("not found"));
            assert!(none || is_in && found(&run.state).is_none());
            if none {
                break;
            }
            line(&mut run, first, "exit");
            wait(&mut run, 1500);
        }

        // Started again, it is the new shell that counts. In Docker the old one lives on.
        run.update(move |s, tx| s.start(first, tx));
        until(&mut run, "a new shell", 20, |s| s.panes[&first].is_live());
        wait(&mut run, 2500);
        line(&mut run, first, "cd /var");
        wait(&mut run, 500);
        look(&mut run);
        until(&mut run, "the new folder", 20, |s| found(s).is_some());
        assert_eq!(found(&run.state).unwrap().folder, "/var");
    }

    #[test]
    fn lists_stay_fresh_while_a_host_is_connected() {
        if !has("/usr/sbin/sshd", "-V") || !has("tmux", "-V") || !has("screen", "-v") {
            eprintln!("skipped: no sshd, tmux or screen");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (_server, host) = serve(dir.path());
        let threads = tokio::runtime::Runtime::new().unwrap();
        let size = (1180.0, 760.0);
        let app = App::new(AppSpec::without_init(NAME, size, crate::view::view));
        let link = Link {
            app: app.handle(),
            runtime: threads.handle().clone(),
        };
        let mut s = Window::new(link, None);
        let host = {
            s.library.put(host);
            s.library.by_title("one").unwrap().clone()
        };
        let ask = |ask| match ask {
            Ask::NewHost { answer, .. } => _ = answer.send(true),
            Ask::Account { answer, .. } => _ = answer.send(None),
            _ => {}
        };
        let known = dir.path().join("known_hosts");
        let opening = Connection::open(vec![host.clone()], known, None, ask);
        let connection = Arc::new(threads.block_on(opening).unwrap());
        let cells = Size {
            cols: 80,
            rows: 24,
            cell_width: 8,
            cell_height: 16,
        };
        let shell = connection.terminal(None, cells);
        let (wire, _) = threads.block_on(shell).unwrap();
        let first = s.add_pane(Source::Remote(Box::new(host.clone())));
        let tab = s.new_tab(Layout::Pane(first), first);
        s.tabs.push(tab);
        let pane = s.panes.get_mut(&first).unwrap();
        pane.size = Some(cells);
        pane.connection = Some(connection);
        s.attach(first, wire);
        let mut run = app.with_state(s).headless_runtime(size, Env::default());

        let names = |s: &Window| -> Vec<String> {
            let found = s.finds.of(&s.library.by_title("one").unwrap().clone());
            let sessions = found.map_or(&[][..], |f| &f.sessions);
            sessions.iter().map(|m| m.name.clone()).collect()
        };
        let calls = || fs::read_to_string(dir.path().join("calls")).unwrap().len();
        let up = |s: &Window| {
            let found = s.finds.of(&s.library.by_title("one").unwrap().clone());
            found.is_some_and(|f| f.guests.iter().any(|g| g.running))
        };
        // Before anyone signed in through Lux, nothing is known.
        run.update({
            let host = host.clone();
            move |s, _| s.look_after_sign_in(&host)
        });
        until(&mut run, "container", 10, up);
        assert_eq!((names(&run.state).len(), calls()), (0, 1));

        let begin = Instant::now();
        line(&mut run, first, "tmux new-session -d -s work");
        until(&mut run, "tmux session", 9, |s| names(s) == ["work"]);
        fs::write(
            dir.path().join("containers"),
            "0123456789ab|db|postgres|Exited (0) 1 second ago\n",
        )
        .unwrap();
        line(&mut run, first, "screen -dmS logs");
        until(&mut run, "screen session", 9, |s| {
            names(s) == ["work", "logs"]
        });
        // The container is looked at less often, and shows as stopped then.
        until(&mut run, "stopped container", 25, |s| !up(s));
        assert!(begin.elapsed() > Duration::from_secs(15));
        assert_eq!(calls(), 2);

        // Attached to, and ended in there.
        let found = run.state.finds.of(&host).unwrap().sessions.clone();
        for (at, session) in found.iter().enumerate() {
            let id = MuxId::new(host.id, session);
            for _ in 0..2 {
                let id = id.clone();
                run.update(move |s, tx| s.open_mux_session(&id, tx));
                run.frame(0.02);
            }
            assert_eq!(run.state.tabs.len(), 2);
            let pane = run.state.attached_to(&id).unwrap();
            until(&mut run, "prompt", 10, |s| {
                let screen = s.panes[&pane].screen.as_ref();
                screen.is_some_and(|s| s.rows.iter().any(|r| r.text.contains(['#', '$'])))
            });
            // One that ends at once stays to be seen.
            let wait = Instant::now();
            until(&mut run, "time", 9, |_| wait.elapsed().as_secs() >= 4);
            line(&mut run, pane, "exit");
            until(&mut run, "end", 12, |s| names(s).len() == 1 - at);
            assert!(run.state.attached_to(&id).is_none());
        }

        // Closed right after one was started, the last tab still brings it.
        line(&mut run, first, "screen -dmS last");
        let wait = Instant::now();
        until(&mut run, "time", 2, |_| wait.elapsed().as_millis() > 500);
        run.update(move |s, tx| s.drop_pane(first, tx));
        assert!(run.state.shared_connection(&host).is_none());
        until(&mut run, "session of a closed tab", 9, |s| {
            names(s) == ["last"]
        });
        assert!(run.state.paces[&host.id.into()].kept.is_none());

        let d = dir.path().display();
        let end = format!(
            "export SCREENDIR={d}/screens TMUX_TMPDIR={d}; screen -S last -X quit; tmux kill-server"
        );
        let _ = Command::new("sh").args(["-c", &end]).output();
    }
}
