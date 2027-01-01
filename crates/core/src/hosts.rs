//! Hosts in folders, as `hosts.toml` keeps them.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use tty_lang::{t, tf};

use serde::{Deserialize, Serialize};

use crate::order::{Entry, Item};
use crate::{Guest, GuestKind, Tag};

/// Names a host for as long as it exists, across renames and moves.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
pub struct HostId(pub u64);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    #[default]
    Ssh,
    Rdp,
    Vnc,
    Serial,
}

impl Protocol {
    pub fn default_port(self) -> u16 {
        match self {
            Protocol::Ssh => 22,
            Protocol::Rdp => 3389,
            Protocol::Vnc => 5900,
            Protocol::Serial => 0,
        }
    }
}

/// How many bits make one character on a serial line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DataBits {
    #[serde(rename = "5")]
    Five,
    #[serde(rename = "6")]
    Six,
    #[serde(rename = "7")]
    Seven,
    #[default]
    #[serde(rename = "8")]
    Eight,
}

impl DataBits {
    pub const ALL: [DataBits; 4] = [
        DataBits::Five,
        DataBits::Six,
        DataBits::Seven,
        DataBits::Eight,
    ];

    pub fn label(self) -> &'static str {
        match self {
            DataBits::Five => "5",
            DataBits::Six => "6",
            DataBits::Seven => "7",
            DataBits::Eight => "8",
        }
    }

    pub fn from_label(label: &str) -> Option<DataBits> {
        DataBits::ALL.into_iter().find(|d| d.label() == label)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StopBits {
    #[default]
    #[serde(rename = "1")]
    One,
    #[serde(rename = "1.5")]
    OnePointFive,
    #[serde(rename = "2")]
    Two,
}

impl StopBits {
    pub const ALL: [StopBits; 3] = [StopBits::One, StopBits::OnePointFive, StopBits::Two];

    pub fn label(self) -> &'static str {
        match self {
            StopBits::One => "1",
            StopBits::OnePointFive => "1.5",
            StopBits::Two => "2",
        }
    }

    pub fn from_label(label: &str) -> Option<StopBits> {
        StopBits::ALL.into_iter().find(|s| s.label() == label)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Parity {
    #[default]
    None,
    Odd,
    Even,
    Mark,
    Space,
}

impl Parity {
    pub const ALL: [Parity; 5] = [
        Parity::None,
        Parity::Odd,
        Parity::Even,
        Parity::Mark,
        Parity::Space,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Parity::None => "None",
            Parity::Odd => "Odd",
            Parity::Even => "Even",
            Parity::Mark => "Mark",
            Parity::Space => "Space",
        }
    }

    pub fn from_label(label: &str) -> Option<Parity> {
        Parity::ALL.into_iter().find(|p| p.label() == label)
    }

    /// The one letter of `8N1` and the like.
    pub fn letter(self) -> char {
        match self {
            Parity::None => 'N',
            Parity::Odd => 'O',
            Parity::Even => 'E',
            Parity::Mark => 'M',
            Parity::Space => 'S',
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FlowControl {
    #[default]
    None,
    XonXoff,
    RtsCts,
    DsrDtr,
}

impl FlowControl {
    pub const ALL: [FlowControl; 4] = [
        FlowControl::None,
        FlowControl::XonXoff,
        FlowControl::RtsCts,
        FlowControl::DsrDtr,
    ];

    pub fn label(self) -> &'static str {
        match self {
            FlowControl::None => "None",
            FlowControl::XonXoff => "Xon/Xoff",
            FlowControl::RtsCts => "RTS/CTS",
            FlowControl::DsrDtr => "DSR/DTR",
        }
    }

    pub fn from_label(label: &str) -> Option<FlowControl> {
        FlowControl::ALL.into_iter().find(|f| f.label() == label)
    }

    /// Its compact form in a pane's subtitle, or nothing for no flow control.
    pub fn summary(self) -> &'static str {
        match self {
            FlowControl::None => "",
            FlowControl::XonXoff => "XON/XOFF",
            FlowControl::RtsCts => "RTS/CTS",
            FlowControl::DsrDtr => "DSR/DTR",
        }
    }
}

/// How a serial device ends lines in what it sends.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReceiveNewline {
    /// Let the terminal show CR, LF and CRLF as full line ends.
    #[default]
    Auto,
    /// CR only, `\r`.
    Cr,
    /// CR and LF, `\r\n`.
    CrLf,
    /// LF only, `\n`.
    Lf,
}

impl ReceiveNewline {
    pub const ALL: [ReceiveNewline; 4] = [
        ReceiveNewline::Auto,
        ReceiveNewline::Cr,
        ReceiveNewline::CrLf,
        ReceiveNewline::Lf,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ReceiveNewline::Auto => "AUTO",
            ReceiveNewline::Cr => "CR",
            ReceiveNewline::CrLf => "CR+LF",
            ReceiveNewline::Lf => "LF",
        }
    }

    pub fn from_label(label: &str) -> Option<ReceiveNewline> {
        ReceiveNewline::ALL.into_iter().find(|e| e.label() == label)
    }

    /// The short form kept in tables.
    pub fn id(self) -> &'static str {
        match self {
            ReceiveNewline::Auto => "auto",
            ReceiveNewline::Cr => "cr",
            ReceiveNewline::CrLf => "crlf",
            ReceiveNewline::Lf => "lf",
        }
    }

    pub fn from_id(id: &str) -> Option<ReceiveNewline> {
        match id.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(ReceiveNewline::Auto),
            "cr" | "\\r" => Some(ReceiveNewline::Cr),
            "crlf" | "cr+lf" | "\\r\\n" => Some(ReceiveNewline::CrLf),
            "lf" | "\\n" | "nl" => Some(ReceiveNewline::Lf),
            _ => None,
        }
    }

    /// Whether this is the default, which is left out of `hosts.toml`.
    pub fn is_auto(&self) -> bool {
        matches!(self, ReceiveNewline::Auto)
    }
}

/// What Enter sends to a serial device.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SendNewline {
    /// CR only, `\r`.
    Cr,
    /// CR and LF, `\r\n`.
    #[default]
    CrLf,
    /// LF only, `\n`.
    Lf,
}

impl SendNewline {
    pub const ALL: [SendNewline; 3] = [SendNewline::Cr, SendNewline::CrLf, SendNewline::Lf];

    pub fn label(self) -> &'static str {
        match self {
            SendNewline::Cr => "CR",
            SendNewline::CrLf => "CR+LF",
            SendNewline::Lf => "LF",
        }
    }

    pub fn from_label(label: &str) -> Option<SendNewline> {
        SendNewline::ALL.into_iter().find(|e| e.label() == label)
    }

    /// The short form kept in tables.
    pub fn id(self) -> &'static str {
        match self {
            SendNewline::Cr => "cr",
            SendNewline::CrLf => "crlf",
            SendNewline::Lf => "lf",
        }
    }

    pub fn from_id(id: &str) -> Option<SendNewline> {
        match id.trim().to_ascii_lowercase().as_str() {
            "cr" | "\\r" => Some(SendNewline::Cr),
            "crlf" | "cr+lf" | "\\r\\n" => Some(SendNewline::CrLf),
            "lf" | "\\n" | "nl" => Some(SendNewline::Lf),
            _ => None,
        }
    }

    /// Whether this is the default, which is left out of `hosts.toml`.
    pub fn is_crlf(&self) -> bool {
        matches!(self, SendNewline::CrLf)
    }
}

/// The line settings of a serial port, as `hosts.toml` keeps them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SerialSettings {
    /// Serial port name or device path (e.g. `COM3`, `/dev/ttyUSB0`).
    /// The form requires one; an empty port is only kept for old files, which ask on session
    /// start.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub port: String,
    /// Baud rate in bits per second. Default: 115200.
    pub speed: u32,
    pub data_bits: DataBits,
    pub stop_bits: StopBits,
    pub parity: Parity,
    pub flow_control: FlowControl,
    /// How the device ends lines in its output.
    #[serde(default, skip_serializing_if = "ReceiveNewline::is_auto")]
    pub receive_newline: ReceiveNewline,
    /// What Enter sends to the device.
    #[serde(default, skip_serializing_if = "SendNewline::is_crlf")]
    pub send_newline: SendNewline,
    /// Show typed characters in the terminal, for a device that does not echo them itself.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub local_echo: bool,
    /// On Linux, only look at `/sys/class/tty` and skip the `/dev` fallback scan.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub sysfs_only: bool,
}

fn default_true() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

impl Default for SerialSettings {
    fn default() -> Self {
        SerialSettings {
            port: String::new(),
            speed: 115200,
            data_bits: DataBits::Eight,
            stop_bits: StopBits::One,
            parity: Parity::None,
            flow_control: FlowControl::None,
            receive_newline: ReceiveNewline::Auto,
            send_newline: SendNewline::CrLf,
            local_echo: true,
            sysfs_only: false,
        }
    }
}

impl SerialSettings {
    /// Normalized port identity for matching saved serial hosts across imports and backups:
    /// Windows `COM` names ignore case and `\\.\`, while Unix device paths preserve exact case.
    pub fn port_key(&self) -> String {
        let port = self.port.trim();
        let bare = port.strip_prefix(r"\\.\").unwrap_or(port);
        if bare.len() > 3
            && bare.as_bytes()[..3].eq_ignore_ascii_case(b"COM")
            && bare[3..].bytes().all(|b| b.is_ascii_digit())
        {
            format!("COM{}", &bare[3..])
        } else {
            port.to_owned()
        }
    }

    /// The settings as a compact signature: `115200 8N1`, and the flow control when it is on.
    pub fn summary(&self) -> String {
        let mut out = format!(
            "{} {}{}{}",
            self.speed,
            self.data_bits.label(),
            self.parity.letter(),
            self.stop_bits.label()
        );
        let flow = self.flow_control.summary();
        if !flow.is_empty() {
            out.push_str(" · ");
            out.push_str(flow);
        }
        out
    }
}

/// A port of this computer that leads to a place a host can reach.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Forward {
    /// The port on this computer, or on the host for a remote one.
    pub here: u16,
    /// The host listens, and the place is as this computer sees it.
    /// In the file these are a list of their own, as older versions would open them here.
    #[serde(skip)]
    pub remote: bool,
    /// The place, as the host sees it. Empty: wherever each program asks to go, as a SOCKS proxy.
    pub host: String,
    pub port: u16,
}

impl Forward {
    /// What to type for a port that leads anywhere.
    pub const ANYWHERE: &str = "socks";

    pub fn is_anywhere(&self) -> bool {
        self.host.is_empty()
    }

    /// Reads what was typed: the port here, and `port` on the host itself or `host:port` beyond
    /// it. Without a port here, it is the same one.
    pub fn parse(here: &str, to: &str) -> Result<Forward, &'static str> {
        let number = |text: &str| text.trim().parse().ok().filter(|&p: &u16| p != 0);
        let to = to.trim();
        if to.is_empty() {
            return Err(t("Target required, e.g. 8080 or db.example:5432"));
        }
        if to.eq_ignore_ascii_case(Forward::ANYWHERE) {
            // The port such proxies usually have.
            let here = match here.trim() {
                "" => 1080,
                typed => number(typed).ok_or(t("A port is a number from 1 to 65535"))?,
            };
            return Ok(Forward {
                here,
                remote: false,
                host: String::new(),
                port: 0,
            });
        }
        let (host, port) = match to.strip_prefix('[').and_then(|to| to.split_once("]:")) {
            Some(v6) => v6,
            None => to.rsplit_once(':').unwrap_or(("localhost", to)),
        };
        let bad = |c: char| !(c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '%'));
        // More than one colon is an IPv6 address, which only brackets tell from its port.
        if host.is_empty() || host.contains(bad) || host.contains(':') && !to.starts_with('[') {
            return Err(t("Use host:port, e.g. db.example:5432"));
        }
        let port = number(port).ok_or(t("A port is a number from 1 to 65535"))?;
        let here = match here.trim() {
            "" => port,
            typed => number(typed).ok_or(t("A port is a number from 1 to 65535"))?,
        };
        Ok(Forward {
            here,
            remote: false,
            host: host.into(),
            port,
        })
    }

    /// The same for a port on the host that leads to a place this computer can reach.
    pub fn parse_remote(there: &str, to: &str) -> Result<Forward, &'static str> {
        let forward = Forward::parse(there, to)?;
        if forward.is_anywhere() {
            return Err(t(
                "Remote forwards need a target, e.g. 8080 or db.example:5432",
            ));
        }
        Ok(Forward {
            remote: true,
            ..forward
        })
    }

    /// Whether both listen on the same port of the same computer.
    pub fn collides(&self, other: &Forward) -> bool {
        (self.here, self.remote) == (other.here, other.remote)
    }

    /// The place, the way it is typed.
    pub fn target(&self) -> String {
        if self.is_anywhere() {
            return Forward::ANYWHERE.into();
        }
        match self.host.contains(':') {
            true => format!("[{}]:{}", self.host, self.port),
            false => format!("{}:{}", self.host, self.port),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Host {
    pub id: HostId,
    pub name: String,
    /// The folder it is in, levels separated by `/`. Empty: the top level.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub folder: String,
    /// Listed above everything else. It stays in its folder, and is back there once this is off.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    pub protocol: Protocol,
    pub address: String,
    /// 0: the protocol's own.
    #[serde(skip_serializing_if = "is_zero")]
    pub port: u16,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub user: String,
    /// Private key file. Empty: the agent, then the usual files in `~/.ssh`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub key_file: String,
    /// Host to connect through, as `[user@]host[:port]` or the name of a saved host.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub jump: String,
    /// The name of its tag, which the list describes. Empty: none.
    #[serde(
        skip_serializing_if = "String::is_empty",
        deserialize_with = "crate::written::word"
    )]
    pub tag: String,
    /// An account in the password safe signs in, so the safe is worth unlocking first. Which one
    /// it is, and for which address, only the safe knows.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub safe: bool,
    /// Never offer to save what was typed to sign in. Only for this computer.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub never_save: bool,
    /// Its graphical programs may show windows here.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub x11: bool,
    /// Its remote desktop does not share the clipboard with this computer. In the file it is the
    /// other way round, as `clipboard = false`.
    #[serde(
        rename = "clipboard",
        skip_serializing_if = "std::ops::Not::not",
        with = "turned"
    )]
    pub own_clipboard: bool,
    /// Its remote desktop keeps its size, and only the picture follows the pane.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub scaled: bool,
    /// Its remote desktop opens in Windows' own program, and not in a tab.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub own_window: bool,
    /// Opened with every connection.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ports: Vec<Forward>,
    /// The same for ports of the host that lead here.
    #[serde(
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "remote_forwards"
    )]
    pub remote_ports: Vec<Forward>,
    /// Typed for the user in every new terminal, such as `sudo -i`. Empty: nothing.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub start: String,
    /// Take encryption that is not safe any more too, for equipment that offers nothing else.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub outdated: bool,
    /// Sign in to it when the app starts, to see what runs on it. Never comes from another
    /// computer's list.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub look_at_start: bool,
    /// It is never asked what runs on it, whatever the reason. In the file it is the other way
    /// round, as `detect = false`.
    #[serde(
        rename = "detect",
        skip_serializing_if = "std::ops::Not::not",
        with = "turned"
    )]
    pub undetected: bool,
    /// What is typed in its containers, which are found again at each look.
    #[serde(rename = "container", skip_serializing_if = "Vec::is_empty")]
    pub containers: Vec<ContainerStart>,
    /// What an import could not take over. The list marks the host until it is saved in its dialog.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub import_notes: Vec<String>,
    /// Serial port settings, when this host is a serial one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub serial: Option<SerialSettings>,
}

/// What is typed for the user in every new terminal of one container of a host.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContainerStart {
    pub kind: GuestKind,
    /// A Proxmox container's number, or the name of a Docker or Podman one, whose id is new
    /// each time it is made again. In a Proxmox container that is `102/name`.
    #[serde(deserialize_with = "crate::written::word")]
    pub guest: String,
    /// As `start` of a host.
    #[serde(deserialize_with = "crate::written::word")]
    pub start: String,
}

impl ContainerStart {
    /// What a guest is known by, for as long as it is the same one to its user.
    fn key(guest: &Guest) -> String {
        let name = match guest.kind {
            GuestKind::Lxc | GuestKind::Vm => guest.id(),
            GuestKind::Podman | GuestKind::Docker => &guest.name,
        };
        match &guest.lxc {
            Some(lxc) => format!("{}/{name}", lxc.id()),
            None => name.to_owned(),
        }
    }

    fn is_for(&self, guest: &Guest) -> bool {
        // A VM's terminal asks for a name and password first. A file may say otherwise.
        guest.kind != GuestKind::Vm
            && self.kind == guest.kind
            && self.guest == ContainerStart::key(guest)
    }
}

/// What the hosts on the way to it are called.
fn jumps(host: &Host) -> impl Iterator<Item = &str> {
    host.jump
        .split(',')
        .map(str::trim)
        .filter(|n| !n.is_empty())
}

fn is_zero(v: &u16) -> bool {
    *v == 0
}

/// A yes that is a no in the file.
mod turned {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(value: &bool, to: S) -> Result<S::Ok, S::Error> {
        to.serialize_bool(!value)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<bool, D::Error> {
        bool::deserialize(from).map(|value| !value)
    }
}

fn remote_forwards<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Vec<Forward>, D::Error> {
    let mut forwards = Vec::<Forward>::deserialize(from)?;
    forwards.iter_mut().for_each(|f| f.remote = true);
    Ok(forwards)
}

impl Host {
    /// The forwarded ports of both directions.
    pub fn forwards(&self) -> impl Iterator<Item = &Forward> {
        self.ports.iter().chain(&self.remote_ports)
    }

    /// Keeps a forwarded port, unless it is kept already.
    pub fn add_forward(&mut self, forward: Forward) {
        let list = match forward.remote {
            true => &mut self.remote_ports,
            false => &mut self.ports,
        };
        if !list.contains(&forward) {
            list.push(forward);
        }
    }

    pub fn remove_forward(&mut self, forward: &Forward) {
        self.ports.retain(|f| f != forward);
        self.remote_ports.retain(|f| f != forward);
    }

    /// Whether both are the same account of the same computer.
    pub fn same_place(&self, other: &Host) -> bool {
        let default = SerialSettings::default();
        let serial_eq = self.protocol != Protocol::Serial
            || self.serial.as_ref().unwrap_or(&default)
                == other.serial.as_ref().unwrap_or(&default);
        self.protocol == other.protocol
            && self.address == other.address
            && self.port() == other.port()
            && self.user == other.user
            && serial_eq
    }

    pub fn port(&self) -> u16 {
        if self.port == 0 {
            self.protocol.default_port()
        } else {
            self.port
        }
    }

    /// What to type in a new terminal of this container. Empty: nothing.
    pub fn start_in(&self, guest: &Guest) -> &str {
        let found = self.containers.iter().find(|c| c.is_for(guest));
        found.map_or("", |c| &c.start)
    }

    pub fn set_start_in(&mut self, guest: &Guest, start: &str) {
        self.containers.retain(|c| !c.is_for(guest));
        let start = start.trim();
        if !start.is_empty() {
            self.containers.push(ContainerStart {
                kind: guest.kind,
                guest: ContainerStart::key(guest),
                start: start.to_owned(),
            });
        }
    }

    /// What to call it: its name, or its address when it has none.
    pub fn title(&self) -> &str {
        if !self.name.is_empty() {
            return &self.name;
        }
        if self.protocol == Protocol::Serial {
            if let Some(port) = self.serial.as_ref().map(|s| s.port.as_str())
                && !port.is_empty()
            {
                return port;
            }
            return t("Serial");
        }
        &self.address
    }

    /// Whether both lead to the same place in the same way, no matter who signs in there.
    pub fn leads_like(&self, other: &Host) -> bool {
        let default = SerialSettings::default();
        let serial = self.protocol != Protocol::Serial
            || self.serial.as_ref().unwrap_or(&default)
                == other.serial.as_ref().unwrap_or(&default);
        serial
            && (self.protocol, self.port(), &self.address, &self.jump)
                == (other.protocol, other.port(), &other.address, &other.jump)
    }

    /// `[user@]host[:port]`, with an IPv6 address in brackets. For serial hosts, the device port.
    pub fn target(&self) -> String {
        if self.protocol == Protocol::Serial {
            return self
                .serial
                .as_ref()
                .map(|s| s.port.trim().to_owned())
                .unwrap_or_default();
        }
        let mut out = String::new();
        if !self.user.is_empty() {
            out.push_str(&self.user);
            out.push('@');
        }
        let v6 = self.address.contains(':');
        out.push_str(&if v6 {
            format!("[{}]", self.address)
        } else {
            self.address.clone()
        });
        if self.port() != self.protocol.default_port() {
            out.push_str(&format!(":{}", self.port()));
        }
        out
    }

    /// Reads `[user@]host[:port]`. The host follows the last `@`, as with OpenSSH, so user names
    /// for bastions such as `me@realm` work.
    pub fn parse_target(text: &str) -> Option<Host> {
        let text = text.trim();
        let text = text
            .strip_prefix("ssh://")
            .unwrap_or(text)
            .trim_end_matches('/');
        let (user, rest) = text.rsplit_once('@').unwrap_or(("", text));
        let (address, port) = if let Some(rest) = rest.strip_prefix('[') {
            let (address, rest) = rest.split_once(']')?;
            (address, rest.strip_prefix(':'))
        } else if rest.matches(':').count() == 1 {
            let (address, port) = rest.split_once(':')?;
            (address, Some(port))
        } else {
            (rest, None)
        };
        let port = match port {
            Some(port) => port.parse().ok().filter(|&p| p != 0)?,
            None => 0,
        };
        let host = Host {
            address: address.into(),
            user: user.into(),
            port,
            ..Host::default()
        };
        host.check().is_ok().then_some(host)
    }

    /// Why this host can't be saved or connected to, if it can't.
    pub fn check(&self) -> Result<(), &'static str> {
        let bad = |s: &str| s.chars().any(|c| c.is_control() || c.is_whitespace());
        if self.protocol == Protocol::Serial {
            if let Some(serial) = &self.serial {
                let speed = serial.speed;
                if !(50..=12_000_000).contains(&speed) {
                    return Err(t("Serial speed must be from 50 to 12000000"));
                }
                if serial.port.chars().any(char::is_control) {
                    return Err(t("Invalid serial port"));
                }
            }
            let mut typed =
                std::iter::once(&self.start).chain(self.containers.iter().map(|c| &c.start));
            if typed.any(|t| t.chars().any(char::is_control)) {
                return Err(t("Startup command must be one line"));
            }
            return Ok(());
        }
        if self.address.is_empty() {
            return Err(t("Enter an address"));
        }
        // A leading dash would be read as an option by programs the address is handed to.
        if bad(&self.address) || self.address.starts_with('-') || self.address.contains(['/', '@'])
        {
            return Err(t("Invalid address"));
        }
        if bad(&self.user) || self.user.starts_with('-') {
            return Err(t("Invalid user name"));
        }
        let mut typed =
            std::iter::once(&self.start).chain(self.containers.iter().map(|c| &c.start));
        if typed.any(|t| t.chars().any(char::is_control)) {
            return Err(t("Startup command must be one line"));
        }
        Ok(())
    }
}

/// How to reach a desktop over VNC, which has no encryption worth the name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tunnel {
    /// It is on this computer, so nothing goes over a network.
    Here { port: u16 },
    /// Through SSH: the hosts to go through, and where the last one finds the desktop.
    Ssh {
        route: Vec<Host>,
        address: String,
        port: u16,
    },
}

/// Whether an address is this computer itself, whatever its name service says.
pub fn is_here(address: &str) -> bool {
    let ip = address.parse::<std::net::IpAddr>();
    address.eq_ignore_ascii_case("localhost") || ip.is_ok_and(|ip| ip.is_loopback())
}

/// One line of the sidebar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreeRow {
    Folder {
        path: String,
        name: String,
        depth: usize,
        open: bool,
        hosts: usize,
    },
    Host {
        id: HostId,
        depth: usize,
    },
}

/// One level of the tree for this filter. The count includes the hosts in subfolders,
/// even when those folders are closed.
#[derive(Default)]
struct Level<'a> {
    folders: Vec<&'a str>,
    hosts: Vec<&'a Host>,
    count: usize,
}

/// `hosts.toml`. How it is read and written is in `written.rs`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(from = "crate::written::Written")]
pub struct Library {
    /// Every folder, so one without hosts stays. Parents are always listed too.
    pub(crate) folders: BTreeSet<String>,
    pub(crate) closed: BTreeSet<String>,
    /// What was put in an order by hand, by folder. The rest is sorted by name.
    pub(crate) order: BTreeMap<String, Vec<Item>>,
    /// The same for the pinned hosts.
    pub(crate) pinned: Vec<HostId>,
    /// Without any mention of them, there are the first ones.
    pub(crate) tags: Vec<Tag>,
    pub(crate) hosts: Vec<Host>,
    /// Hosts with a value that makes no sense, as they are in the file, so that they stay in it.
    pub(crate) broken: Vec<toml::Value>,
}

impl Default for Library {
    fn default() -> Library {
        Library {
            folders: BTreeSet::new(),
            closed: BTreeSet::new(),
            order: BTreeMap::new(),
            pinned: Vec::new(),
            tags: Tag::first_ones(),
            hosts: Vec::new(),
            broken: Vec::new(),
        }
    }
}

/// A folder path without empty levels or stray spaces.
fn clean_path(path: &str) -> String {
    let parts: Vec<_> = path
        .split('/')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    parts.join("/")
}

pub(crate) fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

pub(crate) fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Whether `path` is `folder` or inside it.
pub(crate) fn within(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Order for people: ignores case, and counts numbers, so `web-2` comes before `web-10`.
pub(crate) fn by_name(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a, b);
    loop {
        let (Some(x), Some(y)) = (a.chars().next(), b.chars().next()) else {
            return a.len().cmp(&b.len());
        };
        if x.is_ascii_digit() && y.is_ascii_digit() {
            let digits =
                |s: &str| s.len() - s.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            let (n, m) = (digits(a), digits(b));
            let (p, q) = (
                a[..n].trim_start_matches('0'),
                b[..m].trim_start_matches('0'),
            );
            match p.len().cmp(&q.len()).then_with(|| p.cmp(q)) {
                Ordering::Equal => (a, b) = (&a[n..], &b[m..]),
                other => return other,
            }
        } else {
            match x.to_lowercase().cmp(y.to_lowercase()) {
                Ordering::Equal => (a, b) = (&a[x.len_utf8()..], &b[y.len_utf8()..]),
                other => return other,
            }
        }
    }
}

pub(crate) fn by_title(a: &Host, b: &Host) -> Ordering {
    by_name(a.title(), b.title()).then(a.id.cmp(&b.id))
}

impl Library {
    pub fn hosts(&self) -> &[Host] {
        &self.hosts
    }

    pub fn folders(&self) -> impl Iterator<Item = &str> {
        self.folders.iter().map(String::as_str)
    }

    pub fn is_empty(&self) -> bool {
        self.hosts.is_empty() && self.folders.is_empty()
    }

    pub fn host(&self, id: HostId) -> Option<&Host> {
        self.hosts.iter().find(|h| h.id == id)
    }

    pub fn by_title(&self, title: &str) -> Option<&Host> {
        self.hosts.iter().find(|h| h.title() == title)
    }

    /// Fills in what a file edited by hand may lack: ids, and the folders and tags that hosts name.
    pub fn repair(&mut self) {
        self.repair_tags();
        let mut seen: BTreeSet<HostId> = self.broken_ids().collect();
        for i in 0..self.hosts.len() {
            if self.hosts[i].id == HostId(0) || !seen.insert(self.hosts[i].id) {
                self.hosts[i].id = self.next_id();
                seen.insert(self.hosts[i].id);
            }
            self.hosts[i].folder = clean_path(&self.hosts[i].folder);
        }
        let named: Vec<_> = self.folders.iter().cloned().collect();
        let used: Vec<_> = self.hosts.iter().map(|h| h.folder.clone()).collect();
        self.folders.clear();
        for path in named.iter().chain(&used) {
            self.add_folder(path);
        }
        self.closed.retain(|path| self.folders.contains(path));
        self.tidy_order();
    }

    fn next_id(&self) -> HostId {
        // Those of broken hosts too, as they come back once they are mended.
        let ids = self.hosts.iter().map(|h| h.id).chain(self.broken_ids());
        let ids = ids.chain(self.placed_ids());
        let used: BTreeSet<u64> = ids.map(|id| id.0).collect();
        let next = used.last().map_or(1, |id| id.saturating_add(1));
        // The file can't have a higher number.
        if next <= i64::MAX as u64 {
            return HostId(next);
        }
        let mut free = 1..;
        HostId(free.find(|id| !used.contains(id)).unwrap_or(next))
    }

    fn broken_ids(&self) -> impl Iterator<Item = HostId> {
        let ids = self.broken.iter().filter_map(|h| h.get("id")?.as_integer());
        ids.filter_map(|id| u64::try_from(id).ok()).map(HostId)
    }

    /// Adds a folder and its parents. Returns its cleaned path.
    pub fn add_folder(&mut self, path: &str) -> String {
        let path = clean_path(path);
        let mut at = path.as_str();
        while !at.is_empty() {
            self.folders.insert(at.to_owned());
            at = parent(at);
        }
        path
    }

    /// Adds the host, or replaces the one with its id. Returns the id.
    /// Hosts that go through one of that name go on doing so when it gets another name.
    pub fn put(&mut self, mut host: Host) -> HostId {
        host.folder = self.add_folder(&host.folder);
        host.tag = self.settle_tag(&host.tag);
        let old = self.host(host.id).map(|h| h.title().to_owned());
        let old = old.filter(|t| t != host.title() && self.leads_to(t, &[host.id]));
        match self
            .hosts
            .iter_mut()
            .find(|h| h.id == host.id && host.id != HostId(0))
        {
            Some(old) => {
                let stays = old.folder == host.folder;
                *old = host.clone();
                if !stays {
                    self.tidy_order();
                }
            }
            None => {
                host.id = self.next_id();
                self.hosts.push(host.clone());
            }
        }
        if let Some(old) = old {
            self.rename_jump(&old, &host);
        }
        host.id
    }

    /// Whether a jump host of this name is one of these saved hosts.
    fn leads_to(&self, name: &str, hosts: &[HostId]) -> bool {
        self.by_title(name).is_some_and(|h| hosts.contains(&h.id))
    }

    fn rename_jump(&mut self, old: &str, host: &Host) {
        // The new name may mean another host, or not fit into a list of names.
        let new = match self.leads_to(host.title(), &[host.id]) && !host.title().contains(',') {
            true => host.title().trim().to_owned(),
            false => host.target(),
        };
        for other in &mut self.hosts {
            if jumps(other).any(|j| j == old) {
                let names = jumps(other).map(|j| if j == old { &new } else { j });
                other.jump = names.collect::<Vec<_>>().join(", ");
            }
        }
    }

    /// The hosts that go through one of these and are not among them.
    pub fn behind(&self, hosts: &[HostId]) -> Vec<&Host> {
        let through = |h: &&Host| jumps(h).any(|j| self.leads_to(j, hosts));
        let left = self.hosts.iter().filter(|h| !hosts.contains(&h.id));
        left.filter(through).collect()
    }

    pub fn host_mut(&mut self, id: HostId) -> Option<&mut Host> {
        self.hosts.iter_mut().find(|h| h.id == id)
    }

    pub fn remove(&mut self, id: HostId) -> Option<Host> {
        let at = self.hosts.iter().position(|h| h.id == id)?;
        let host = self.hosts.remove(at);
        self.tidy_order();
        Some(host)
    }

    pub fn move_host(&mut self, id: HostId, folder: &str) {
        let folder = self.add_folder(folder);
        if let Some(host) = self.hosts.iter_mut().find(|h| h.id == id) {
            host.folder = folder;
        }
        self.tidy_order();
    }

    /// Gives a folder a new path, with everything in it. Moving it onto an existing folder joins
    /// the two. Returns false if the new path is empty or inside the folder itself.
    pub fn move_folder(&mut self, from: &str, to: &str) -> bool {
        let to = clean_path(to);
        if to.is_empty() || !self.folders.contains(from) || (to != from && within(&to, from)) {
            return false;
        }
        let moved = |path: &String| match within(path, from) {
            true => format!("{to}{}", &path[from.len()..]),
            false => path.clone(),
        };
        self.folders = self.folders.iter().map(moved).collect();
        self.closed = self.closed.iter().map(moved).collect();
        for host in &mut self.hosts {
            host.folder = moved(&host.folder);
        }
        self.add_folder(&to);
        self.move_order(from, &to);
        true
    }

    /// Puts hosts and folders into the folder `to`, or at the top level when that is empty. What is
    /// in one of the folders goes along with it. Returns how many were not there before.
    pub fn move_all(&mut self, hosts: &[HostId], folders: &[String], to: &str) -> usize {
        let inside = |path: &str| folders.iter().any(|f| within(path, f));
        let loose: Vec<HostId> = self
            .hosts
            .iter()
            .filter(|h| hosts.contains(&h.id) && !inside(&h.folder) && h.folder != to)
            .map(|h| h.id)
            .collect();
        let mut moved = 0;
        for folder in folders {
            let nested = folders.iter().any(|f| f != folder && within(folder, f));
            let name = folder.rsplit('/').next().unwrap_or(folder);
            if !nested && parent(folder) != to && self.move_folder(folder, &format!("{to}/{name}"))
            {
                moved += 1;
            }
        }
        for id in &loose {
            self.move_host(*id, to);
        }
        moved + loose.len()
    }

    /// Removes hosts, and folders without the other hosts in them, which move up.
    pub fn remove_all(&mut self, hosts: &[HostId], folders: &[String]) {
        self.hosts.retain(|h| !hosts.contains(&h.id));
        let mut folders: Vec<&String> = folders.iter().collect();
        // The deepest first, so that the paths of the rest stay true.
        folders.sort_by_key(|f| std::cmp::Reverse(f.matches('/').count()));
        for folder in folders {
            self.remove_folder(folder);
        }
        self.tidy_order();
    }

    /// Goes back to `before`, if nothing but which folders are open changed since `after`.
    pub fn put_back(&mut self, before: &Library, after: &Library) -> bool {
        let same = self.hosts == after.hosts && self.folders == after.folders;
        let same = same && self.order == after.order && self.pinned == after.pinned;
        if !same || self.tags != after.tags {
            return false;
        }
        self.tags.clone_from(&before.tags);
        self.hosts.clone_from(&before.hosts);
        self.folders.clone_from(&before.folders);
        self.order.clone_from(&before.order);
        self.pinned.clone_from(&before.pinned);
        self.closed.retain(|path| self.folders.contains(path));
        true
    }

    /// Removes a folder. What is in it moves up one level, so no host is ever lost this way.
    pub fn remove_folder(&mut self, path: &str) {
        self.dissolve_order(path);
        let up = parent(path).to_owned();
        let moved = |p: &String| match within(p, path) {
            true => clean_path(&format!("{up}/{}", &p[path.len()..])),
            false => p.clone(),
        };
        self.folders = self
            .folders
            .iter()
            .map(moved)
            .filter(|p| !p.is_empty())
            .collect();
        self.closed = self
            .closed
            .iter()
            .filter(|p| *p != path)
            .map(moved)
            .collect();
        for host in &mut self.hosts {
            host.folder = moved(&host.folder);
        }
        self.tidy_order();
    }

    pub fn is_closed(&self, path: &str) -> bool {
        self.closed.contains(path)
    }

    pub fn toggle_folder(&mut self, path: &str) {
        if !self.closed.remove(path) {
            self.closed.insert(path.to_owned());
        }
    }

    /// Takes the mark of an import from the hosts.
    pub fn clear_import_notes(&mut self, hosts: &[HostId]) {
        for host in self.hosts.iter_mut().filter(|h| hosts.contains(&h.id)) {
            host.import_notes.clear();
        }
    }

    /// Lists hosts above everything else, or in their folders again.
    pub fn pin(&mut self, hosts: &[HostId], on: bool) {
        for host in self.hosts.iter_mut().filter(|h| hosts.contains(&h.id)) {
            host.pinned = on;
        }
        self.tidy_order();
    }

    /// The sidebar's lines: pinned hosts first, then folders, then the other hosts, each by name
    /// unless they were put in another order.
    /// With a filter, only hosts that match it and the folders they are in, all open.
    pub fn tree(&self, filter: &str) -> Vec<TreeRow> {
        self.tree_and(filter, |_| false)
    }

    /// The same, with the hosts that `also` picks while there is a filter.
    pub fn tree_and(&self, filter: &str, also: impl Fn(&Host) -> bool) -> Vec<TreeRow> {
        let words: Vec<String> = filter.split_whitespace().map(str::to_lowercase).collect();
        let mut levels: HashMap<&str, Level> = HashMap::with_capacity(self.folders.len() + 1);
        for path in self.folders() {
            levels.entry(parent(path)).or_default().folders.push(path);
        }
        let mut pinned = Vec::new();
        for host in self.hosts.iter().filter(|h| matches(h, &words) || also(h)) {
            if host.pinned {
                pinned.push(host);
                continue;
            }
            let mut at = host.folder.as_str();
            levels.entry(at).or_default().hosts.push(host);
            while !at.is_empty() {
                levels.entry(at).or_default().count += 1;
                at = parent(at);
            }
        }
        self.sort_pinned(&mut pinned);
        let pinned = pinned
            .into_iter()
            .map(|h| TreeRow::Host { id: h.id, depth: 0 });
        let mut rows: Vec<TreeRow> = pinned.collect();
        self.level("", 0, &mut levels, !words.is_empty(), &mut rows);
        rows
    }

    fn level(
        &self,
        at: &str,
        depth: usize,
        levels: &mut HashMap<&str, Level<'_>>,
        all_open: bool,
        out: &mut Vec<TreeRow>,
    ) {
        let Some(level) = levels.remove(at) else {
            return;
        };
        for one in self.arrange(at, level.folders, level.hosts) {
            let path = match one {
                Entry::Folder(path) => path,
                Entry::Host(host) => {
                    out.push(TreeRow::Host { id: host.id, depth });
                    continue;
                }
            };
            let hosts = levels.get(path).map_or(0, |child| child.count);
            if all_open && hosts == 0 {
                continue;
            }
            let open = all_open || !self.closed.contains(path);
            out.push(TreeRow::Folder {
                path: path.to_owned(),
                name: name_of(path).to_owned(),
                depth,
                open,
                hosts,
            });
            if open {
                self.level(path, depth + 1, levels, all_open, out);
            }
        }
    }

    /// The hosts to go through to reach `host`, which comes last. A jump host is the name of a
    /// host in the library or a target such as `user@gate:2222`; several are separated by commas.
    pub fn route(&self, host: &Host) -> Result<Vec<Host>, String> {
        let mut route = Vec::new();
        self.add_route(host, &mut route, 0)?;
        Ok(route)
    }

    fn add_route(&self, host: &Host, route: &mut Vec<Host>, depth: usize) -> Result<(), String> {
        const DEEPEST: usize = 8;
        if depth == DEEPEST {
            return Err(tf!("Jump host loop for {host}", host = host.title()));
        }
        for name in jumps(host) {
            let known = self.by_title(name).cloned();
            // Its name would be looked up instead, and lead to a computer of someone else.
            if known.is_none() && self.is_left_out(name) {
                return Err(tf!(
                    "Jump host {name} skipped: invalid value in the file",
                    name
                ));
            }
            let Some(jump) = known.or_else(|| Host::parse_target(name)) else {
                return Err(tf!("Jump host {name} not found", name));
            };
            if jump.protocol != Protocol::Ssh {
                return Err(tf!("The jump host {name} is not an SSH host", name));
            }
            self.add_route(&jump, route, depth + 1)?;
        }
        route.push(host.clone());
        Ok(())
    }

    /// How to reach the desktop of a VNC host. Without a host to go through, the desktop's own
    /// computer is asked for SSH, as the saved SSH host of that address if there is one.
    pub fn tunnel(&self, host: &Host) -> Result<Tunnel, String> {
        let port = host.port();
        let mut route = self.route(host)?;
        route.pop();
        if !route.is_empty() {
            let address = host.address.clone();
            return Ok(Tunnel::Ssh {
                route,
                address,
                port,
            });
        }
        if is_here(&host.address) {
            return Ok(Tunnel::Here { port });
        }
        let same = |h: &&Host| {
            h.protocol == Protocol::Ssh
                && h.address.eq_ignore_ascii_case(&host.address)
                && (host.user.is_empty() || h.user == host.user)
        };
        let saved = self.hosts.iter().find(same).cloned();
        let itself = saved.unwrap_or_else(|| Host {
            address: host.address.clone(),
            user: host.user.clone(),
            tag: host.tag.clone(),
            ..Host::default()
        });
        Ok(Tunnel::Ssh {
            route: self.route(&itself)?,
            address: "localhost".into(),
            port,
        })
    }

    /// The address and port that tell whether a host can be reached. None if the way there leads
    /// through another host, which only a sign-in to that one could tell.
    pub fn door(&self, host: &Host) -> Option<(String, u16)> {
        let mut route = match host.protocol {
            Protocol::Vnc => match self.tunnel(host).ok()? {
                Tunnel::Here { port } => return Some(("localhost".into(), port)),
                // The desktop itself may be hidden from the network.
                Tunnel::Ssh { route, address, .. } if address == "localhost" => route,
                Tunnel::Ssh { .. } => return None,
            },
            Protocol::Ssh | Protocol::Rdp => self.route(host).ok()?,
            Protocol::Serial => return None,
        };
        let last = route.pop()?;
        route
            .is_empty()
            .then(|| (last.address.clone(), last.port()))
    }

    /// Whether a host with this title would be gone through by hosts that go somewhere else now: they
    /// have it as the address of a jump host, and a title comes before that.
    pub fn takes_over(&self, title: &str) -> bool {
        let is_jump = |h: &Host| jumps(h).any(|j| j == title);
        let broken = |h: &toml::Value| {
            let jump = h.get("jump").and_then(|j| j.as_str()).unwrap_or("");
            jump.split(',').any(|j| j.trim() == title)
        };
        self.by_title(title).is_none()
            && (self.is_left_out(title)
                || self.hosts.iter().any(is_jump)
                || self.broken.iter().any(broken))
    }

    /// The addresses on the way to a host, and what it is asked for at the end of it.
    pub(crate) fn stops(&self, host: &Host) -> Option<Vec<(String, u16)>> {
        let stop = |h: &Host| (h.address.to_lowercase(), h.port());
        if host.protocol == Protocol::Serial {
            return Some(Vec::new());
        }
        if host.protocol != Protocol::Vnc {
            let mut route = self.route(host).ok()?;
            route.pop();
            return Some(route.iter().map(stop).collect());
        }
        Some(match self.tunnel(host).ok()? {
            Tunnel::Here { port } => vec![(String::new(), port)],
            Tunnel::Ssh {
                route,
                address,
                port,
            } => route.iter().map(stop).chain([(address, port)]).collect(),
        })
    }

    /// Hosts for the palette, best match first.
    pub fn search(&self, query: &str) -> Vec<&Host> {
        let mut found: Vec<_> = self.ranked(query).collect();
        found.sort_by(by_match);
        found.into_iter().map(|(_, host)| host).collect()
    }

    /// What Enter opens in the sidebar. Like the palette, keep the first of equal matches.
    pub fn best_host(&self, query: &str) -> Option<&Host> {
        self.ranked(query).min_by(by_match).map(|(_, host)| host)
    }

    fn ranked(&self, query: &str) -> impl Iterator<Item = (u8, &Host)> {
        let query = query.to_lowercase();
        let words: Vec<String> = query.split_whitespace().map(str::to_owned).collect();
        let found = self.hosts.iter().filter(move |h| matches(h, &words));
        found.map(move |h| {
            if query.is_empty() {
                return (0, h);
            }
            let title = h.title().to_lowercase();
            let rank = match () {
                () if title == query => 0,
                () if title.starts_with(&query) => 1,
                () if title.contains(&query) => 2,
                () => 3,
            };
            (rank, h)
        })
    }
}

fn by_match((left, a): &(u8, &Host), (right, b): &(u8, &Host)) -> Ordering {
    left.cmp(right).then_with(|| by_name(a.title(), b.title()))
}

/// Whether every word is somewhere in what the host is called, where it is or how it is reached.
fn matches(host: &Host, words: &[String]) -> bool {
    if words.is_empty() {
        return true;
    }
    let serial = host.serial.as_ref().map_or("", |s| s.port.as_str());
    let text = format!(
        "{} {} {} {} {} {serial}",
        host.name, host.folder, host.address, host.user, host.tag
    )
    .to_lowercase();
    words.iter().all(|w| text.contains(w))
}
