//! What runs on a host: its system, Proxmox guests, and Podman and Docker containers.
//!
//! A host is asked with one fixed script, [`LOOK`], that only reads. Everything it answers is
//! someone else's text: names are cleaned before they show, and an id has to look like one
//! before it goes into the only other command there is, [`Guest::command`].

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Host, HostId, MARK};

/// Sent to `/bin/sh` on the host. Each part begins with a line of its own that starts with `==`,
/// and ends with one that has the command's exit code.
///
/// It never asks for more rights. Podman is left alone for someone who has not used it, because
/// it would set up its storage in their home folder to say that there is nothing.
pub const LOOK: &str = r#"{
PATH="$PATH:/usr/sbin:/sbin"
LC_ALL=C
export PATH LC_ALL
have() { command -v "$1" >/dev/null 2>&1; }
part() { echo; echo "==$1"; shift; "$@"; echo; echo "==end $?"; }
limit=
have timeout && limit="timeout 10"
echo "==look 1"
part system cat /etc/os-release
if have pvesh && have pct; then
  part node hostname
  part proxmox pveversion
  part guests $limit pvesh get /cluster/resources --type vm --output-format json
  for f in /etc/pve/lxc/*.conf /etc/pve/qemu-server/*.conf; do
    [ -r "$f" ] && part "config $f" sed -n '/^\[/q;/^ostype:/p;/^serial[0-9]:/p' "$f"
  done
fi
store="${XDG_DATA_HOME:-$HOME/.local/share}/containers/storage"
[ "$(id -u)" = 0 ] && store=/var/lib/containers
list='{{.ID}}|{{.Names}}|{{.Image}}|{{.Status}}'
if have podman && [ -d "$store" ]; then
  part podman $limit podman ps -a --format "$list"
fi
if have docker && ! docker --version 2>/dev/null | grep -qi podman; then
  part docker $limit docker ps -a --format "$list"
fi
echo "==done"
} </dev/null 2>/dev/null
"#;

/// More than anyone looks through in a sidebar.
const MOST: usize = 500;
const LONGEST: usize = 80;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GuestKind {
    /// A Proxmox container.
    Lxc,
    /// A Proxmox virtual machine.
    Vm,
    Podman,
    Docker,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Guest {
    pub kind: GuestKind,
    id: String,
    pub name: String,
    /// What it runs: a system for a Proxmox guest, an image for a container.
    #[serde(default)]
    pub about: String,
    #[serde(default)]
    pub running: bool,
    /// The cluster node it is on, when that is not the host that was asked.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub node: String,
    /// A virtual machine with a serial port, which is what its terminal goes through.
    #[serde(default)]
    pub serial: bool,
}

impl Guest {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn is_proxmox(&self) -> bool {
        matches!(self.kind, GuestKind::Lxc | GuestKind::Vm)
    }

    /// The command that opens a terminal in it, to be run on its host.
    ///
    /// `mark` tells this terminal from others in the same container. The error says why there is
    /// no command, for the user.
    pub fn command(&self, mark: &str) -> Result<String, String> {
        self.reach()?;
        let name = &self.name;
        let id = &self.id;
        let inside = |program: &str| {
            format!(
                "{program} exec -it -e TERM=xterm-256color -e {MARK}={mark} {id} \
                 /bin/sh -c 'command -v bash >/dev/null 2>&1 && exec bash; exec sh'"
            )
        };
        match self.kind {
            // Not `pct enter`: that starts a shell that skips the profile, and tells it of a
            // terminal without colours, so prompts such as Oh My Posh stay away.
            GuestKind::Lxc => Ok(format!(
                "/usr/sbin/pct exec {id} -- env TERM=xterm-256color su -l root"
            )),
            GuestKind::Vm if self.serial => Ok(format!("/usr/sbin/qm terminal {id}")),
            GuestKind::Vm => Err(format!(
                "{name} has no serial console. Add it as an SSH host"
            )),
            GuestKind::Podman => Ok(inside("podman")),
            GuestKind::Docker => Ok(inside("docker")),
        }
    }

    /// What goes before a command so that it runs in here, for its files. `None` for a virtual
    /// machine, which its host can't look into.
    pub fn inside(&self) -> Option<String> {
        self.reach().ok()?;
        let id = &self.id;
        match self.kind {
            // Its input is not a terminal, so the bytes go through as they are.
            GuestKind::Lxc => Some(format!("/usr/sbin/pct exec {id} --")),
            GuestKind::Vm => None,
            GuestKind::Podman => Some(format!("podman exec -i {id}")),
            GuestKind::Docker => Some(format!("docker exec -i {id}")),
        }
    }

    /// The same as the container's root, where its commands may run as someone else. In a Proxmox
    /// container they are root's already.
    pub fn inside_as_root(&self) -> Option<String> {
        self.reach().ok()?;
        let id = &self.id;
        match self.kind {
            GuestKind::Lxc | GuestKind::Vm => None,
            GuestKind::Podman => Some(format!("podman exec -i -u 0 {id}")),
            GuestKind::Docker => Some(format!("docker exec -i -u 0 {id}")),
        }
    }

    /// Whether its host can be told to do something with it.
    fn reach(&self) -> Result<(), String> {
        let name = &self.name;
        // A saved list may have been changed by hand.
        if !is_id(self.kind, &self.id) {
            return Err(format!("{name} has an invalid ID"));
        }
        if !self.node.is_empty() {
            let node = &self.node;
            return Err(format!("{name} runs on {node}. Connect there"));
        }
        Ok(())
    }
}

/// What was found on one host.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Found {
    pub host: HostId,
    /// The host's address then. A host that points elsewhere now has other guests.
    pub target: String,
    /// `Debian 13`
    pub system: String,
    /// `Debian GNU/Linux 13 (trixie)`
    pub system_name: String,
    /// The guests are folded away in the list.
    pub closed: bool,
    pub guests: Vec<Guest>,
    /// Programs that are there but did not let this user see their list.
    #[serde(skip)]
    pub refused: Vec<String>,
    /// Looked up since the app started, so what is running is known.
    #[serde(skip)]
    pub fresh: bool,
}

/// `found.toml`: what the last look at each host brought.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Finds {
    hosts: Vec<Found>,
}

impl Finds {
    pub fn of(&self, host: &Host) -> Option<&Found> {
        let target = host.target();
        let mut hosts = self.hosts.iter();
        hosts.find(|f| f.host == host.id && f.target == target)
    }

    /// Keeps what was found on `host` in place of what was known before.
    pub fn put(&mut self, host: &Host, mut found: Found) {
        found.host = host.id;
        found.target = host.target();
        found.closed = self.of(host).is_some_and(|f| f.closed);
        self.forget(host.id);
        self.hosts.push(found);
    }

    pub fn toggle(&mut self, id: HostId) {
        for found in self.hosts.iter_mut().filter(|f| f.host == id) {
            found.closed = !found.closed;
        }
    }

    pub fn forget(&mut self, id: HostId) {
        self.hosts.retain(|f| f.host != id);
    }

    /// Drops what belongs to hosts that are gone.
    pub fn keep(&mut self, exists: impl Fn(HostId) -> bool) {
        self.hosts.retain(|f| exists(f.host));
    }
}

/// Reads what [`LOOK`] printed. Nothing when the script did not get to run to its end, as on a
/// host without a Unix shell.
pub fn read_look(text: &str) -> Option<Found> {
    let (_, text) = text.split_once("==look 1\n")?;
    let mut found = Found::default();
    let mut done = false;
    let (mut node, mut proxmox) = (String::new(), String::new());
    let mut notes: Vec<(GuestKind, String, String, bool)> = Vec::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        if line == "==done" {
            done = true;
            break;
        }
        let Some(part) = line.strip_prefix("==") else {
            continue;
        };
        let mut body = Vec::new();
        let mut worked = false;
        for line in lines.by_ref() {
            if let Some(code) = line.strip_prefix("==end ") {
                worked = code == "0";
                break;
            }
            body.push(line);
        }
        match part {
            "system" => (found.system, found.system_name) = system(&body),
            "node" => {
                let name = body.first().map_or("", |l| l.trim());
                node = clean(name.split('.').next().unwrap_or(""));
            }
            // pve-manager/9.1.6/0123abcd (running kernel: 6.17.2-1-pve)
            "proxmox" => {
                let line = body.first().unwrap_or(&"");
                proxmox = clean(line.split('/').nth(1).unwrap_or(""));
            }
            "guests" if worked => found.guests.extend(proxmox_guests(&body.concat(), &node)),
            "guests" => found.refused.push("Proxmox".into()),
            "podman" if worked => found.guests.extend(containers(GuestKind::Podman, &body)),
            "podman" => found.refused.push("Podman".into()),
            "docker" if worked => found.guests.extend(containers(GuestKind::Docker, &body)),
            "docker" => found.refused.push("Docker".into()),
            _ => notes.extend(config(part, &body)),
        }
    }
    if !done {
        return None;
    }
    for (kind, id, about, serial) in notes {
        let mut guests = found.guests.iter_mut();
        if let Some(guest) = guests.find(|g| g.kind == kind && g.id == id) {
            guest.about = about;
            guest.serial = serial;
        }
    }
    if !proxmox.is_empty() {
        found.system_name = format!("Proxmox VE {proxmox} on {}", found.system_name);
        found.system = format!("Proxmox {proxmox}");
    }
    found.guests.sort_by_key(order);
    found.guests.truncate(MOST);
    found.fresh = true;
    Some(found)
}

/// Proxmox guests by number, as Proxmox lists them, then containers by name.
fn order(guest: &Guest) -> (bool, u64, GuestKind, String) {
    let number = match guest.is_proxmox() {
        true => guest.id.parse().unwrap_or(u64::MAX),
        false => 0,
    };
    let name = guest.name.to_lowercase();
    (!guest.is_proxmox(), number, guest.kind, name)
}

/// The short and the full name of a system, from its `os-release`.
fn system(lines: &[&str]) -> (String, String) {
    let value = |key: &str| {
        let mut values = lines.iter().filter_map(|l| l.strip_prefix(key));
        let value = values.find_map(|l| l.strip_prefix('=')).unwrap_or("");
        clean(value.trim().trim_matches(['"', '\'']))
    };
    let name = value("NAME");
    let short = match value("ID").as_str() {
        "rhel" => "RHEL".to_owned(),
        "ol" => "Oracle Linux".to_owned(),
        _ => {
            let short = name.strip_suffix(" GNU/Linux").unwrap_or(&name);
            short.strip_suffix(" Linux").unwrap_or(short).to_owned()
        }
    };
    let short = format!("{short} {}", value("VERSION_ID")).trim().to_owned();
    let full = match value("PRETTY_NAME") {
        full if full.is_empty() => short.clone(),
        full => full,
    };
    (short, full)
}

fn proxmox_guests(json: &str, here: &str) -> Vec<Guest> {
    let Ok(Value::Array(list)) = serde_json::from_str(json) else {
        return Vec::new();
    };
    let guest = |v: &Value| {
        let word = |key: &str| v.get(key).and_then(Value::as_str).unwrap_or("");
        let kind = match word("type") {
            "lxc" => GuestKind::Lxc,
            "qemu" => GuestKind::Vm,
            _ => return None,
        };
        // A template is a mould for guests, not one of them.
        if v.get("template").and_then(Value::as_u64) == Some(1) {
            return None;
        }
        let id = v.get("vmid")?.as_u64()?.to_string();
        let node = clean(word("node"));
        Some(Guest {
            kind,
            name: named(word("name"), &id),
            about: String::new(),
            running: word("status") == "running",
            node: if node == here { String::new() } else { node },
            serial: false,
            id,
        })
    };
    list.iter().filter_map(guest).collect()
}

/// What the configuration of a Proxmox guest says about its system and serial port.
fn config(part: &str, body: &[&str]) -> Option<(GuestKind, String, String, bool)> {
    let path = part.strip_prefix("config /etc/pve/")?;
    let (folder, file) = path.split_once('/')?;
    let kind = match folder {
        "lxc" => GuestKind::Lxc,
        "qemu-server" => GuestKind::Vm,
        _ => return None,
    };
    let id = file.strip_suffix(".conf")?.to_owned();
    let mut types = body.iter().filter_map(|l| l.strip_prefix("ostype:"));
    let about = match types.next().map_or("", str::trim) {
        "" | "unmanaged" | "other" => String::new(),
        "l24" | "l26" => "Linux".into(),
        "win10" => "Windows 10, 2016 or 2019".into(),
        "win11" => "Windows 11, 2022 or 2025".into(),
        old if old.starts_with('w') => "Windows".into(),
        "nixos" => "NixOS".into(),
        "opensuse" => "openSUSE".into(),
        "centos" => "CentOS".into(),
        name => {
            let name = clean(name);
            let mut letters = name.chars();
            let first = letters.next().map(|c| c.to_ascii_uppercase());
            first.into_iter().chain(letters).collect()
        }
    };
    let serial = body.iter().any(|l| l.starts_with("serial"));
    Some((kind, id, about, serial))
}

fn containers(kind: GuestKind, lines: &[&str]) -> Vec<Guest> {
    let guest = |line: &&str| {
        let mut parts = line.split('|');
        let (id, names) = (parts.next()?.trim(), parts.next()?);
        let (image, status) = (parts.next()?, parts.next()?);
        // The container that only holds a pod together has nothing in it to open.
        let holds_pod = image.contains("podman-pause") || image.contains("/pause:");
        if holds_pod || !is_id(kind, id) {
            return None;
        }
        Some(Guest {
            kind,
            name: named(names.split(',').next().unwrap_or(""), id),
            about: clean(image),
            running: status.starts_with("Up") && !status.contains("Paused"),
            node: String::new(),
            serial: false,
            id: id.to_owned(),
        })
    };
    lines.iter().filter_map(guest).collect()
}

fn is_id(kind: GuestKind, id: &str) -> bool {
    match kind {
        GuestKind::Lxc | GuestKind::Vm => {
            (1..=9).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit())
        }
        GuestKind::Podman | GuestKind::Docker => {
            (12..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_hexdigit())
        }
    }
}

fn named(name: &str, id: &str) -> String {
    match clean(name) {
        name if name.is_empty() => id.to_owned(),
        name => name,
    }
}

/// Without what could hide or turn around the text next to it.
pub(crate) fn clean(text: &str) -> String {
    let text = text.trim().chars().filter(|&c| !hides(c));
    text.take(LONGEST).collect()
}

/// Whether a character shows nothing, but can hide or turn around the text next to it.
pub fn hides(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

/// The same for what a server writes at the sign-in, with characters that names of hosts and tags may
/// have, as in some flags and Japanese names.
pub fn hides_at_sign_in(c: char) -> bool {
    hides(c)
        || matches!(
            c,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
        )
        || matches!(
            c,
            '\u{180b}'..='\u{180f}' | '\u{2028}' | '\u{2029}' | '\u{3164}' | '\u{ffa0}'
        )
        || matches!(c, '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e0fff}')
}

#[cfg(test)]
mod tests {
    use super::{hides, hides_at_sign_in};

    #[test]
    fn what_hides_or_turns_text_is_told_from_what_shows() {
        for c in "\u{202e}\u{200b}\u{2066}".chars() {
            assert!(hides(c) && hides_at_sign_in(c), "{c:?}");
        }
        for c in "\u{61c}\u{ad}\u{34f}\u{115f}\u{3164}\u{180e}\u{2028}\u{fff9}\u{e0041}".chars() {
            assert!(!hides(c) && hides_at_sign_in(c), "{c:?}");
        }
        for c in "aé中שلوم한😀❤\u{fe0f} ".chars() {
            assert!(!hides_at_sign_in(c), "{c:?}");
        }
    }
}
