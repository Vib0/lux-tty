//! What runs on a host: its system, Proxmox guests, Podman and Docker containers, and the tmux,
//! screen and herdr sessions of the user who is signed in.
//!
//! A host is asked with one fixed script, [`LOOK`], that only reads. Everything it answers is
//! someone else's text: names are cleaned before they show, and an id has to look like one
//! before it goes into the only other commands there are, [`Guest::command`] and
//! [`MuxSession::command`].

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tty_lang::tf;

use crate::{Host, HostId, MARK};

macro_rules! begin {
    ($limit:literal) => {
        concat!(
            r#"{
PATH="$PATH:/usr/sbin:/sbin"
LC_ALL=C
export PATH LC_ALL
have() { command -v "$1" >/dev/null 2>&1; }
part() { echo; echo "==$1"; shift; "$@"; code=$?; echo; echo "==end $code"; }
limit=
have timeout && limit="timeout "#,
            $limit,
            r#""
echo "==look 1"
"#
        )
    };
}

macro_rules! sessions {
    () => {
        r#"
# Listing never starts a tmux server. -u keeps names that are not ASCII.
if have tmux; then
  part tmux $limit tmux -u list-sessions -F '#{session_id} #{session_name}'
fi
if have screen; then
  part screen $limit screen -ls
fi
# Its installer puts it where only a login shell looks.
PATH="$PATH:$HOME/.local/bin"
if have herdr; then
  part herdr $limit herdr session list --json
fi
"#
    };
}

/// Needs `store`, where Podman keeps the containers of whoever asks.
macro_rules! containers {
    () => {
        r#"list="{{.ID}}|{{.Names}}|{{.Image}}|{{.Status}}"
if have podman && may Podman && [ -d "$store" ]; then
  part podman $limit podman ps -a --format "$list"
fi
if have docker && may Docker && ! $limit docker --version 2>/dev/null | grep -qi podman; then
  part docker $limit docker ps -a --format "$list"
fi
"#
    };
}

macro_rules! end {
    () => {
        "echo \"==done\"\n} </dev/null 2>/dev/null\n"
    };
}

/// Sent to `/bin/sh` on the host. Each part begins with a line of its own that starts with `==`,
/// and ends with one that has the command's exit code.
///
/// It never asks for more rights. Podman is left alone for someone who has not used it, because
/// it would set up its storage in their home folder to say that there is nothing.
pub const LOOK: &str = concat!(
    begin!("10"),
    r#"part system cat /etc/os-release
may() { case " $skip " in *" $1 "*) return 1 ;; esac; }
if have pvesh && have pct && may Proxmox; then
  part node hostname
  part proxmox pveversion
  part guests $limit pvesh get /cluster/resources --type vm --output-format json
  for f in /etc/pve/lxc/*.conf /etc/pve/qemu-server/*.conf; do
    [ -r "$f" ] && part "config $f" sed -n '/^\[/q;/^ostype:/p;/^serial[0-9]:/p' "$f"
  done
fi
store="${XDG_DATA_HOME:-$HOME/.local/share}/containers/storage"
[ "$(id -u)" = 0 ] && store=/var/lib/containers
"#,
    containers!(),
    sessions!(),
    end!()
);

/// Only the part of [`LOOK`] that lists sessions. It costs the host little, so it can run often.
/// For [`read_sessions`].
pub const LOOK_AT_SESSIONS: &str = concat!(begin!("3"), sessions!(), end!());

/// The containers of [`LOOK`] alone, for a shell of root that reads it from a pipe, in
/// surroundings that are root's own. For [`Finds::put_root`].
///
/// It runs beside that shell, which goes on reading. So when the pipe ends, or another look
/// begins, the shell can end what still runs, but only its own child, and not another program that
/// got its number. Podman is left alone without containers, as it would set up its storage. `n`
/// is a number that the answer begins with.
pub const LOOK_AS_ROOT: &str = concat!(
    r#"stop() { grep -qsx "PPid:.$$" "/proc/$job/status" && kill "$job"; }
trap stop EXIT
stop; wait
"#,
    begin!("10"),
    r#"trap '[ "$p" ] && { kill -- "-$p" "$p"; sleep 1; kill -KILL -- "-$p" "$p"; }; exit' TERM
part() { echo; echo "==$1"; shift; "$@" & p=$!; wait "$p"; code=$?; p=; echo; echo "==end $code"; }
if have timeout; then
  limit="timeout -s KILL 10"
  timeout -k 2 8 true && limit="timeout -k 2 8"
fi
cd /
may() { :; }
store=
for f in /var/lib/containers/storage/*-containers/containers.json; do [ -e "$f" ] && store=${f%/*}; done
"#,
    containers!(),
    "echo \"==done $n\"\n} </dev/null 2>/dev/null &\njob=$!\n"
);

/// [`LOOK`] without the programs in `skip`, by the names in [`Found::refused`].
pub fn look_without(skip: &[String]) -> String {
    let known = |name: &&String| ["Proxmox", "Podman", "Docker"].contains(&name.as_str());
    let skip: Vec<&str> = skip.iter().filter(known).map(String::as_str).collect();
    format!("skip='{}'\n{LOOK}", skip.join(" "))
}

/// More than anyone looks through in a sidebar.
const MOST: usize = 500;
const LONGEST: usize = 80;
const PROXMOX: &str = "Proxmox";
const MOST_SESSIONS: usize = 50;

/// A Proxmox container on a host, as the place where something runs. All commands for what is in
/// there are run through it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lxc {
    id: String,
    pub name: String,
}

impl Lxc {
    pub fn new(id: &str, name: &str) -> Lxc {
        Lxc {
            id: id.to_owned(),
            name: name.to_owned(),
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// What goes before a command so that it runs in here. The error is for the user.
    pub fn inside(&self) -> Result<String, String> {
        // A saved list may have been changed by hand.
        if !is_id(GuestKind::Lxc, &self.id) {
            return Err(tf!("{name} has an invalid ID", name = self.name));
        }
        Ok(format!("/usr/sbin/pct exec {} --", self.id))
    }
}

/// `command`, to be run where `lxc` says, or on the host itself.
fn through(lxc: Option<&Lxc>, command: String) -> Result<String, String> {
    match lxc {
        Some(lxc) => Ok(format!("{} {command}", lxc.inside()?)),
        None => Ok(command),
    }
}

/// What keeps a session running on its host.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mux {
    Tmux,
    Screen,
    Herdr,
}

impl Mux {
    pub fn name(self) -> &'static str {
        match self {
            Mux::Tmux => "tmux",
            Mux::Screen => "screen",
            Mux::Herdr => "herdr",
        }
    }
}

/// A running terminal session on a host, or in a Proxmox container of it. It is not a machine of
/// its own: its files are those of where it runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MuxSession {
    pub mux: Mux,
    /// `$3` for tmux, which no name can be mistaken for, and the process for screen, as `1234`.
    /// herdr only knows names.
    id: String,
    pub name: String,
    /// The container it runs in, if that is not the host itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lxc: Option<Lxc>,
}

impl MuxSession {
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The command that attaches to it, to be run on its host. Others that are attached stay.
    pub fn command(&self) -> Result<String, String> {
        let id = &self.id;
        // A saved list may have been changed by hand.
        if !is_session_id(self.mux, id) {
            return Err(tf!("{name} has an invalid ID", name = self.name));
        }
        let command = match self.mux {
            // Without -T it rounds colours to 256, as it can't know this terminal. tmux before 3.2
            // has no such option. A shell of its own, as the user's may be any.
            Mux::Tmux => format!(
                "/bin/sh -c 'tmux -T RGB -V >/dev/null 2>&1 && exec tmux -u -T RGB attach-session -t \"$1\"; \
                 exec tmux -u attach-session -t \"$1\"' sh '{id}'"
            ),
            // It takes what a session begins with. The point keeps 1234 from also being 12345.
            Mux::Screen => format!("screen -U -x {id}."),
            Mux::Herdr => format!(
                "/bin/sh -c 'PATH=\"$PATH:$HOME/.local/bin\"; exec herdr session attach {id}'"
            ),
        };
        match &self.lxc {
            Some(_) => through(
                self.lxc.as_ref(),
                format!("env TERM=xterm-256color {command}"),
            ),
            None => Ok(command),
        }
    }
}

fn is_session_id(mux: Mux, id: &str) -> bool {
    match mux {
        Mux::Tmux => id.strip_prefix('$').is_some_and(is_short_number),
        Mux::Screen => is_short_number(id),
        Mux::Herdr => {
            (1..=64).contains(&id.len())
                && !id.starts_with('-')
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        }
    }
}

fn is_short_number(text: &str) -> bool {
    (1..=9).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit())
}

fn tmux_sessions(lines: &[&str]) -> Vec<MuxSession> {
    let session = |line: &&str| {
        let (id, name) = line.split_once(' ')?;
        is_session_id(Mux::Tmux, id).then(|| MuxSession {
            mux: Mux::Tmux,
            id: id.to_owned(),
            name: named(name, id),
            lxc: None,
        })
    };
    lines.iter().filter_map(session).collect()
}

/// Lines such as `\t1234.name\t(Detached)`, some with a date before the state. `None` when it did
/// not get to say what there is. Its exit code differs from version to version.
fn screen_sessions(lines: &[&str]) -> Option<Vec<MuxSession>> {
    let says = |line: &&str| {
        let known = ["There is a screen", "There are screens", "No Sockets found"];
        known.iter().any(|k| line.starts_with(k)) || line.contains(" Socket")
    };
    if !lines.iter().any(says) {
        return None;
    }
    let session = |line: &&str| {
        let (whole, state) = line.strip_prefix('\t')?.split_once('\t')?;
        let (id, name) = whole.split_once('.')?;
        let state = state.to_lowercase();
        let gone = state.contains("dead") || state.contains("removed");
        (!gone && is_session_id(Mux::Screen, id)).then(|| MuxSession {
            mux: Mux::Screen,
            id: id.to_owned(),
            name: named(name, id),
            lxc: None,
        })
    };
    Some(lines.iter().filter_map(session).collect())
}

/// A list of objects with a `name`, by itself or as `sessions`. `None` when it is something else.
fn herdr_sessions(json: &str) -> Option<Vec<MuxSession>> {
    let value = serde_json::from_str::<Value>(json).ok()?;
    let list = value.get("sessions").unwrap_or(&value).as_array();
    let session = |v: &Value| {
        let id = v.get("name")?.as_str()?;
        let stopped = v.get("running").and_then(Value::as_bool) == Some(false);
        (!stopped && is_session_id(Mux::Herdr, id)).then(|| MuxSession {
            mux: Mux::Herdr,
            id: id.to_owned(),
            name: id.to_owned(),
            lxc: None,
        })
    };
    Some(list?.iter().filter_map(session).collect())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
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
    /// Only root sees it, so its host is told with sudo what to do with it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub root: bool,
    /// The cluster node it is on, when that is not the host that was asked.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub node: String,
    /// A virtual machine with a serial port, which is what its terminal goes through.
    #[serde(default)]
    pub serial: bool,
    /// The Proxmox container that a Podman or Docker one runs in, if that is not the host itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lxc: Option<Lxc>,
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
        // If sudo wants a password, it asks in that terminal.
        let sudo = if self.root { "sudo " } else { "" };
        let inside = |program: &str| {
            format!(
                "{sudo}{program} exec -it -e TERM=xterm-256color -e {MARK}={mark} {id} \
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
            GuestKind::Vm => Err(tf!(
                "{name} has no serial console. Add it as an SSH host",
                name
            )),
            GuestKind::Podman => through(self.lxc.as_ref(), inside("podman")),
            GuestKind::Docker => through(self.lxc.as_ref(), inside("docker")),
        }
    }

    /// What goes before a command so that it runs in here, for its files. `None` for a virtual
    /// machine, which its host can't look into, and for a container of root: each command would
    /// need a sudo of its own.
    pub fn inside(&self) -> Option<String> {
        self.reach().ok().filter(|()| !self.root)?;
        let id = &self.id;
        match self.kind {
            // Its input is not a terminal, so the bytes go through as they are.
            GuestKind::Lxc => Some(format!("/usr/sbin/pct exec {id} --")),
            GuestKind::Vm => None,
            GuestKind::Podman => through(self.lxc.as_ref(), format!("podman exec -i {id}")).ok(),
            GuestKind::Docker => through(self.lxc.as_ref(), format!("docker exec -i {id}")).ok(),
        }
    }

    /// The same as the container's root, where its commands may run as someone else. In a Proxmox
    /// container they are root's already.
    pub fn inside_as_root(&self) -> Option<String> {
        self.reach().ok().filter(|()| !self.root)?;
        let id = &self.id;
        match self.kind {
            GuestKind::Lxc | GuestKind::Vm => None,
            GuestKind::Podman => {
                through(self.lxc.as_ref(), format!("podman exec -i -u 0 {id}")).ok()
            }
            GuestKind::Docker => {
                through(self.lxc.as_ref(), format!("docker exec -i -u 0 {id}")).ok()
            }
        }
    }

    /// Whether its host can be told to do something with it.
    fn reach(&self) -> Result<(), String> {
        let name = &self.name;
        // A saved list may have been changed by hand.
        if !is_id(self.kind, &self.id) || self.lxc.is_some() && self.is_proxmox() {
            return Err(tf!("{name} has an invalid ID", name));
        }
        if let Some(lxc) = &self.lxc {
            lxc.inside()?;
        }
        if !self.node.is_empty() {
            let node = &self.node;
            return Err(tf!("{name} runs on {node}. Connect there", name, node));
        }
        Ok(())
    }
}

/// What was found on one host, or in one Proxmox container of it.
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
    pub sessions: Vec<MuxSession>,
    /// The container that was looked into, if it was not the host itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    lxc: Option<Lxc>,
    /// Programs that are there but did not let this user see their list.
    #[serde(skip)]
    pub refused: Vec<String>,
    /// At least one of Proxmox, Podman and Docker gave its list.
    #[serde(skip)]
    pub listed: bool,
    /// What gave no answer in time, or none that makes sense, so what was known of it stands.
    #[serde(skip)]
    silent: Vec<GuestKind>,
    #[serde(skip)]
    silent_sessions: Vec<Mux>,
    /// Root was asked since its files were opened, so what runs there is known.
    #[serde(skip)]
    pub fresh_root: bool,
    /// Looked up since the app started, so what is running is known.
    #[serde(skip)]
    pub fresh: bool,
    /// The same for the sessions, which are looked at more often.
    #[serde(skip)]
    pub fresh_sessions: bool,
}

impl Found {
    fn is_in(&self, lxc: Option<&str>) -> bool {
        self.lxc.as_ref().map(Lxc::id) == lxc
    }

    /// Says of all in it where that runs.
    fn place(&mut self) {
        for guest in &mut self.guests {
            guest.lxc.clone_from(&self.lxc);
        }
        for session in &mut self.sessions {
            session.lxc.clone_from(&self.lxc);
        }
    }

    /// Whether all in it says the same about where it runs. A file changed by hand may not.
    fn is_placed(&self) -> bool {
        self.guests.iter().all(|g| g.lxc == self.lxc)
            && self.sessions.iter().all(|s| s.lxc == self.lxc)
    }

    /// What the user sees too stays the user's, as that takes no sudo.
    fn settle(&mut self) {
        let users = self.guests.iter().filter(|g| !g.root);
        let users: HashSet<_> = users.map(|g| (g.kind, g.id.clone())).collect();
        self.guests
            .retain(|g| !g.root || !users.contains(&(g.kind, g.id.clone())));
        self.guests.sort_by_key(order);
        self.guests.truncate(MOST);
    }
}

/// What [`LOOK_AT_SESSIONS`] brought.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sessions {
    pub list: Vec<MuxSession>,
    /// There is a program that keeps sessions.
    pub has_program: bool,
    silent: Vec<Mux>,
}

/// The exit code of a command that was stopped for taking too long, or that never ran.
fn is_silent(code: &str) -> bool {
    code.parse().map_or(true, |code: u32| code >= 124)
}

impl Sessions {
    fn read(&mut self, part: &str, code: &str, body: &[&str]) {
        let worked = code == "0";
        let (mux, list) = match part {
            // Without a server, tmux fails. That is no sessions, not an error.
            "tmux" if worked => (Mux::Tmux, Some(tmux_sessions(body))),
            "tmux" => (Mux::Tmux, (!is_silent(code)).then(Vec::new)),
            "screen" if is_silent(code) => (Mux::Screen, None),
            "screen" => (Mux::Screen, screen_sessions(body)),
            "herdr" if worked => (Mux::Herdr, herdr_sessions(&body.concat())),
            "herdr" => (Mux::Herdr, None),
            _ => return,
        };
        self.has_program = true;
        match list {
            Some(list) => self.list.extend(list),
            None => self.silent.push(mux),
        }
    }

    fn settle(&mut self) {
        let key = |s: &MuxSession| (s.mux, s.name.to_lowercase(), s.id.clone());
        self.list.sort_by_key(key);
        self.list.dedup_by(|a, b| a.mux == b.mux && a.id == b.id);
        self.list.truncate(MOST_SESSIONS);
    }

    /// Keeps the sessions in `before` of a program that did not answer.
    fn fill(&mut self, before: &[MuxSession]) {
        let kept = before.iter().filter(|s| self.silent.contains(&s.mux));
        let kept: Vec<_> = kept.cloned().collect();
        self.list.extend(kept);
        self.settle();
    }
}

/// `found.toml`: what the last look at each host brought.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Finds {
    hosts: Vec<Found>,
    /// What runs in Proxmox containers. Apart, as older versions take each of `hosts` for a
    /// host.
    lxc: Vec<Found>,
}

impl Finds {
    pub fn is_empty(&self) -> bool {
        self.hosts.is_empty() && self.lxc.is_empty()
    }

    pub fn of(&self, host: &Host) -> Option<&Found> {
        self.of_in(host, None)
    }

    /// What runs in the Proxmox container `lxc` of `host`, by its number, or on the host itself.
    pub fn of_in(&self, host: &Host, lxc: Option<&str>) -> Option<&Found> {
        let mut list = if lxc.is_some() {
            &self.lxc
        } else {
            &self.hosts
        }
        .iter();
        let found =
            list.find(|f| f.host == host.id && f.target == host.target() && f.is_in(lxc))?;
        found.is_placed().then_some(found)
    }

    fn list(&mut self, lxc: Option<&str>) -> &mut Vec<Found> {
        if lxc.is_some() {
            &mut self.lxc
        } else {
            &mut self.hosts
        }
    }

    fn entry(&mut self, host: &Host, lxc: Option<&str>) -> Option<&mut Found> {
        let target = host.target();
        let mut list = self.list(lxc).iter_mut();
        list.find(|f| f.host == host.id && f.target == target && f.is_in(lxc) && f.is_placed())
    }

    /// Like `of`, for a pass over the whole host list. An id alone can belong to a new address.
    pub fn indexed<'a>(&'a self) -> impl Fn(&Host) -> Option<&'a Found> {
        let mut index = HashMap::with_capacity(self.hosts.len());
        for found in &self.hosts {
            index
                .entry((found.host, found.target.as_str()))
                .or_insert(found);
        }
        index.retain(|_, found| found.is_placed() && found.is_in(None));
        move |host| {
            if index.is_empty() {
                return None;
            }
            index.get(&(host.id, host.target().as_str())).copied()
        }
    }

    /// Keeps what was found on `host` in place of what was known before. Programs that were
    /// skipped, or did not answer, keep what they had. True when that is news worth saving.
    pub fn put(&mut self, host: &Host, found: Found, skipped: &[String]) -> bool {
        let news = self.put_at(host, None, found, skipped);
        if !self.lxc.is_empty()
            && let Some(found) = self.of(host).cloned()
        {
            let known = found.listed && !found.refused.iter().any(|r| r == PROXMOX);
            let is_there = |id: &str| {
                let mut guests = found.guests.iter();
                guests.any(|g| g.kind == GuestKind::Lxc && g.id == id && g.node.is_empty())
            };
            self.lxc.retain(|f| {
                let there = !known || f.lxc.as_ref().is_some_and(|lxc| is_there(&lxc.id));
                f.host != host.id || f.target == found.target && there
            });
        }
        news
    }

    /// The same for the Proxmox container `lxc` of `host`.
    pub fn put_in(&mut self, host: &Host, lxc: Lxc, mut found: Found, skipped: &[String]) -> bool {
        found.guests.retain(|g| !g.is_proxmox());
        self.put_at(host, Some(lxc), found, skipped)
    }

    fn put_at(
        &mut self,
        host: &Host,
        lxc: Option<Lxc>,
        mut found: Found,
        skipped: &[String],
    ) -> bool {
        found.host = host.id;
        found.target = host.target();
        let id = lxc.as_ref().map(|lxc| lxc.id.clone());
        found.lxc = lxc;
        let before = self.of_in(host, id.as_deref()).cloned();
        if let Some(before) = &before {
            found.closed = before.closed;
            found.fresh_root = before.fresh_root;
            let kept = before.guests.iter();
            let kept = kept.filter(|g| g.root || found.silent.contains(&g.kind));
            let kept: Vec<_> = kept.cloned().collect();
            found.guests.extend(kept);
            found.settle();
            let mut sessions = Sessions {
                list: std::mem::take(&mut found.sessions),
                has_program: true,
                silent: std::mem::take(&mut found.silent_sessions),
            };
            sessions.fill(&before.sessions);
            found.sessions = sessions.list;
            if skipped.iter().any(|s| s == PROXMOX) {
                found.system.clone_from(&before.system);
                found.system_name.clone_from(&before.system_name);
            }
        }
        found.refused.extend_from_slice(skipped);
        found.place();
        let news = before.is_none_or(|b| {
            (&b.system, &b.system_name, &b.guests, &b.sessions)
                != (
                    &found.system,
                    &found.system_name,
                    &found.guests,
                    &found.sessions,
                )
        });
        let list = self.list(id.as_deref());
        list.retain(|f| f.host != host.id || !f.is_in(id.as_deref()));
        list.push(found);
        news
    }

    /// Keeps what an answer to [`LOOK_AS_ROOT`] says of `host`, beside what its user sees. Without
    /// one, it is only no longer known what of that runs. True when that is news worth saving.
    pub fn put_root(&mut self, host: &Host, text: Option<&str>) -> bool {
        let Some(found) = self.entry(host, None) else {
            return false;
        };
        let root = text.and_then(read_look);
        found.fresh_root = root.is_some();
        let Some(root) = root else { return false };
        let before = found.guests.clone();
        let silent = root.silent;
        found.guests.retain(|g| !g.root || silent.contains(&g.kind));
        let containers = root.guests.into_iter().filter(|g| !g.is_proxmox());
        let containers = containers.map(|g| Guest { root: true, ..g });
        found.guests.extend(containers);
        found.listed |= root.listed;
        found.settle();
        found.guests != before
    }

    /// Keeps the sessions found on `host`, and leaves all else as it is. True when that is news
    /// worth saving.
    pub fn put_sessions(&mut self, host: &Host, sessions: Sessions) -> bool {
        self.put_sessions_at(host, None, sessions)
    }

    /// The same for the Proxmox container `lxc` of `host`.
    pub fn put_sessions_in(&mut self, host: &Host, lxc: Lxc, sessions: Sessions) -> bool {
        self.put_sessions_at(host, Some(lxc), sessions)
    }

    fn put_sessions_at(&mut self, host: &Host, lxc: Option<Lxc>, mut sessions: Sessions) -> bool {
        if let Some(found) = self.entry(host, lxc.as_ref().map(Lxc::id)) {
            sessions.fill(&found.sessions);
            found.fresh_sessions = true;
            let before = std::mem::replace(&mut found.sessions, sessions.list);
            found.place();
            return found.sessions != before;
        }
        let news = !sessions.list.is_empty();
        if news {
            let found = Found {
                sessions: sessions.list,
                fresh_sessions: true,
                ..Found::default()
            };
            self.put_at(host, lxc, found, &[]);
        }
        news
    }

    pub fn toggle(&mut self, id: HostId) {
        for found in self.hosts.iter_mut().filter(|f| f.host == id) {
            found.closed = !found.closed;
        }
    }

    /// Keeps what was found when it turns out who has signed in to a host.
    pub fn follow(&mut self, from: &Host, to: &Host) {
        let all = self.hosts.iter_mut().chain(&mut self.lxc);
        for found in all.filter(|f| f.host == from.id && f.target == from.target()) {
            found.target = to.target();
        }
    }

    pub fn forget(&mut self, id: HostId) {
        self.keep(|host| host != id);
    }

    /// Drops what belongs to hosts that are gone, or are not looked at. True when there was some.
    pub fn keep(&mut self, stays: impl Fn(HostId) -> bool) -> bool {
        let count = |s: &Finds| s.hosts.len() + s.lxc.len();
        let before = count(self);
        self.hosts.retain(|f| stays(f.host));
        self.lxc.retain(|f| stays(f.host));
        count(self) != before
    }
}

/// The parts of what a script printed: the name, the exit code and the lines of each. Nothing when
/// it did not get to run to its end, as on a host without a Unix shell.
fn parts(text: &str) -> Option<Vec<(&str, &str, Vec<&str>)>> {
    let (_, text) = text.split_once("==look 1\n")?;
    let mut parts = Vec::new();
    let mut lines = text.lines();
    loop {
        let line = lines.next()?;
        if line == "==done" {
            return Some(parts);
        }
        let Some(part) = line.strip_prefix("==") else {
            continue;
        };
        let mut body = Vec::new();
        let mut code = "";
        for line in lines.by_ref() {
            if let Some(end) = line.strip_prefix("==end ") {
                code = end;
                break;
            }
            body.push(line);
        }
        parts.push((part, code, body));
    }
}

/// Reads what [`LOOK_AT_SESSIONS`] printed. Nothing when it did not get to run to its end.
pub fn read_sessions(text: &str) -> Option<Sessions> {
    let mut sessions = Sessions::default();
    for (part, code, body) in parts(text)? {
        sessions.read(part, code, &body);
    }
    sessions.settle();
    Some(sessions)
}

/// Reads what [`LOOK`] printed. Nothing when it did not get to run to its end.
pub fn read_look(text: &str) -> Option<Found> {
    let mut found = Found::default();
    let (mut node, mut proxmox) = (String::new(), String::new());
    let mut notes: Vec<(GuestKind, String, String, bool)> = Vec::new();
    let mut sessions = Sessions::default();
    for (part, code, body) in parts(text)? {
        let guests = |kind| (code == "0").then(|| containers(kind, &body));
        let (name, kinds, guests) = match part {
            "system" => {
                (found.system, found.system_name) = system(&body);
                continue;
            }
            "node" => {
                let name = body.first().map_or("", |l| l.trim());
                node = clean(name.split('.').next().unwrap_or(""));
                continue;
            }
            // pve-manager/9.1.6/0123abcd (running kernel: 6.17.2-1-pve)
            "proxmox" => {
                let line = body.first().unwrap_or(&"");
                proxmox = clean(line.split('/').nth(1).unwrap_or(""));
                continue;
            }
            "guests" => {
                let list = (code == "0").then(|| proxmox_guests(&body.concat(), &node));
                (PROXMOX, &[GuestKind::Lxc, GuestKind::Vm][..], list)
            }
            "podman" => (
                "Podman",
                &[GuestKind::Podman][..],
                guests(GuestKind::Podman),
            ),
            "docker" => (
                "Docker",
                &[GuestKind::Docker][..],
                guests(GuestKind::Docker),
            ),
            "tmux" | "screen" | "herdr" => {
                sessions.read(part, code, &body);
                continue;
            }
            _ => {
                notes.extend(config(part, &body));
                continue;
            }
        };
        match guests {
            Some(guests) => {
                found.guests.extend(guests);
                found.listed = true;
            }
            None => {
                found.refused.push(name.into());
                if is_silent(code) {
                    found.silent.extend(kinds);
                }
            }
        }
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
    found.settle();
    sessions.settle();
    found.sessions = sessions.list;
    found.silent_sessions = sessions.silent;
    (found.fresh, found.fresh_sessions) = (true, true);
    Some(found)
}

/// Proxmox guests by number, as Proxmox lists them, then containers by name.
fn order(guest: &Guest) -> (bool, u64, GuestKind, bool, String) {
    let number = match guest.is_proxmox() {
        true => guest.id.parse().unwrap_or(u64::MAX),
        false => 0,
    };
    let name = guest.name.to_lowercase();
    (!guest.is_proxmox(), number, guest.kind, guest.root, name)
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
            root: false,
            running: word("status") == "running",
            node: if node == here { String::new() } else { node },
            serial: false,
            lxc: None,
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
            root: false,
            running: status.starts_with("Up") && !status.contains("Paused"),
            node: String::new(),
            serial: false,
            lxc: None,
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
