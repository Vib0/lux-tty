//! What runs on the hosts: looking for it, and opening a terminal in it.

use rune::{Icon, Tx};
use tty_core::{Found, Guest, GuestKind, Host, HostId, LOOK, Protocol, read_look};

use crate::dialogs::{Dialog, Then};
use crate::icons;
use crate::state::{Source, Window};

/// Names a guest across looks at its host.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct GuestId {
    pub host: HostId,
    kind: GuestKind,
    id: String,
}

impl GuestId {
    pub fn new(host: HostId, guest: &Guest) -> GuestId {
        GuestId {
            host,
            kind: guest.kind,
            id: guest.id().to_owned(),
        }
    }

    /// For the element that shows it.
    pub fn key(&self) -> String {
        format!("guest-{}-{:?}-{}", self.host.0, self.kind, self.id)
    }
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
        GuestKind::Lxc => format!("Proxmox container {}", guest.id()),
        GuestKind::Vm => format!("Proxmox VM {}", guest.id()),
        GuestKind::Podman => "Podman container".into(),
        GuestKind::Docker => "Docker container".into(),
    };
    match guest.about.as_str() {
        "" => kind,
        about => format!("{kind}, {about}"),
    }
}

pub fn fits(guest: &Guest, words: &[String]) -> bool {
    let text = format!("{} {} {}", guest.name, guest.id(), guest.about).to_lowercase();
    words.iter().all(|w| text.contains(w))
}

impl Window {
    pub fn found(&self, id: HostId) -> Option<&Found> {
        self.finds.of(self.library.host(id)?)
    }

    pub fn guest(&self, id: &GuestId) -> Option<&Guest> {
        let mut guests = self.found(id.host)?.guests.iter();
        guests.find(|g| g.kind == id.kind && g.id() == id.id)
    }

    /// Guests with all the words in them, with their hosts.
    pub fn guests_with(&self, query: &str) -> Vec<(&Host, &Guest)> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        if words.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for host in self.library.search("") {
            let guests = self.finds.of(host).map_or(&[][..], |f| &f.guests);
            out.extend(guests.iter().filter(|g| fits(g, &words)).map(|g| (host, g)));
        }
        out
    }

    pub fn open_guest(&mut self, id: &GuestId, tx: &mut Tx) {
        let (Some(host), Some(guest)) = (self.library.host(id.host), self.guest(id)) else {
            return;
        };
        match guest.command("") {
            Ok(_) => {
                let source = Source::Guest(Box::new(host.clone()), Box::new(guest.clone()));
                self.open_tab(source, tx);
            }
            Err(reason) => self.say(reason),
        }
    }

    pub fn ask_container_start(&mut self, id: &GuestId, tx: &mut Tx) {
        let (Some(host), Some(guest)) = (self.library.host(id.host), self.guest(id)) else {
            return;
        };
        let (value, label) = (host.start_in(guest), "Startup command");
        let then = Then::ContainerStart(id.clone());
        let dialog = Dialog::prompt(&guest.name, label, value, "Save", then);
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

    /// Looks because the user asked to. Without a connection it opens one first.
    pub fn ask_look(&mut self, id: HostId, tx: &mut Tx) {
        let Some(host) = self.library.host(id).cloned() else {
            return;
        };
        self.look_loud = Some(id);
        if self.shared_connection(&host).is_some() {
            self.look_at(id);
        } else {
            self.open(host, tx);
        }
    }

    /// Looks at a host someone just signed in to.
    pub fn look_after_sign_in(&mut self, host: &Host) {
        let kept = self
            .library
            .host(host.id)
            .is_some_and(|h| h.target() == host.target());
        if kept && (self.settings.look_for_guests || self.look_loud == Some(host.id)) {
            self.look_at(host.id);
        }
    }

    /// Asks a connected host what runs on it.
    fn look_at(&mut self, id: HostId) {
        let Some(host) = self.library.host(id).cloned() else {
            return;
        };
        let Some(connection) = self.shared_connection(&host) else {
            return;
        };
        if host.protocol != Protocol::Ssh || !self.looking.insert(id) {
            return;
        }
        let work = async move { connection.script(LOOK).await };
        self.link.run(work, move |s, result, _| {
            s.looking.remove(&id);
            let loud = s.look_loud == Some(id);
            if loud {
                s.look_loud = None;
            }
            let title = host.title();
            let news = match result.map(|text| read_look(&text)) {
                Ok(Some(found)) => {
                    let news = summary(title, &found);
                    s.keep_found(&host, found);
                    news
                }
                Ok(None) => format!("{title}: no container or VM list"),
                Err(e) => format!("Check of {title} failed. {e}"),
            };
            if loud {
                s.say(news);
            }
        });
    }

    pub fn keep_found(&mut self, host: &Host, found: Found) {
        // It may have been deleted meanwhile. If it was changed, this shows with its old address.
        if self.library.host(host.id).is_some() {
            self.finds.put(host, found);
            self.save_finds();
        }
    }
}

pub fn summary(title: &str, found: &Found) -> String {
    let count = found.guests.len();
    let found_some = match count {
        0 => format!("No containers or VMs on {title}"),
        1 => format!("Found 1 container or VM on {title}"),
        _ => format!("Found {count} containers and VMs on {title}"),
    };
    match refusal(found) {
        Some(refusal) => format!("{found_some}. {refusal}"),
        None => found_some,
    }
}

/// Which programs kept their list to themselves.
pub fn refusal(found: &Found) -> Option<String> {
    let names = found.refused.join(" and ");
    (!names.is_empty()).then(|| format!("No {names} list for this user"))
}
