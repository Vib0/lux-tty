//! Reads sessions other programs saved. Passwords are never read.

mod ansible;
mod putty;
mod rdm;
mod sshconfig;
mod table;
mod xml;

use std::collections::BTreeSet;
use tty_lang::{t, tf};

use crate::found::hides_at_sign_in;
use crate::hosts::{Host, Protocol};
use crate::setup::is_word;

pub use putty::putty;
#[cfg(windows)]
pub use putty::saved_putty;
pub use sshconfig::{ssh_config, ssh_config_file};
pub use table::{export, table};

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Imported {
    pub hosts: Vec<Host>,
    /// Entries left out, by name: another protocol, or something that isn't a valid host.
    pub skipped: Vec<String>,
    /// How many entries are encrypted, so that not even their names can be read.
    pub locked: usize,
    /// How many hosts had a key file on another computer, which is left out.
    pub keys_elsewhere: usize,
    /// Settings that were not taken over, by the name they have in the file.
    pub ignored: BTreeSet<&'static str>,
}

/// Longest line read. Real ones are a few hundred bytes.
const MAX_LINE: usize = 8 * 1024;

impl Imported {
    /// Keeps a host that can be connected to, and the name of any other.
    fn add(&mut self, mut host: Host) {
        if host.port == host.protocol.default_port() {
            host.port = 0;
        }
        if is_elsewhere(&host.key_file) {
            host.import_notes.push(tf!(
                "Key file on a network path not imported: {path}",
                path = readable(&host.key_file)
            ));
            host.key_file.clear();
            self.keys_elsewhere += 1;
        }
        match host.check() {
            Ok(()) => self.hosts.push(host),
            Err(_) => self.skipped.push(host.title().to_owned()),
        }
    }
}

/// Text of a file as a question shows it, where it can't turn around or push away what is beside it.
pub fn readable(text: &str) -> String {
    let shown = text.chars().filter(|c| !hides_at_sign_in(*c));
    shown.take(200).collect()
}

fn not_imported(what: &str) -> String {
    tf!("Not imported: {what}", what)
}

/// Whether a path leads to another computer. Windows would sign in there to open it, and so give the
/// user's password hash to whoever wrote the file.
pub fn is_elsewhere(path: &str) -> bool {
    let path = path.trim_start_matches(|c: char| c == '~' || c == '"' || c.is_whitespace());
    let slash = |c: Option<char>| matches!(c, Some('/' | '\\'));
    let mut letters = path.chars();
    slash(letters.next()) && matches!(letters.next(), Some('/' | '\\' | '?'))
}

/// Reads whatever file has sessions in it, and finds out itself whose it is. `name` is the file's,
/// without the folder.
pub fn any(name: &str, bytes: &[u8]) -> Result<Imported, String> {
    // A CSV export with passwords comes packed.
    if bytes.starts_with(b"PK\x03\x04") {
        return Err(t("Zip file. Unpack it or export without passwords").into());
    }
    let text = decode(bytes);
    let start = text.trim_start();
    if start.starts_with('{') && text.contains("\"ConnectionType\"") {
        return Err(t("Export from Remote Desktop Manager as .rdm or CSV, not as JSON").into());
    }
    if name.to_ascii_lowercase().ends_with(".rdm") && !start.starts_with('<') {
        return Err(t(rdm::LOCKED).into());
    }
    let has = |start: &str| text.lines().any(|l| l.trim_start().starts_with(start));
    let found = if text.trim_start().starts_with('<') {
        xml::xml(&text)?
    } else if has("[Bookmarks") {
        mobaxterm(bytes)
    } else if has("[HKEY_") {
        putty(&text)
    } else if has("[Sessions\\") {
        putty::winscp(&text)
    } else if has("full address:s:") {
        remote_desktop(name, &text)
    } else if sshconfig::is_config(&text) {
        ssh_config(&text)
    } else if has("[") {
        ansible::inventory(&text)
    } else {
        table(&text)?
    };
    if found == Imported::default() {
        return Err(t("No hosts in file").into());
    }
    Ok(found)
}

/// A `.rdp` file: one computer, named by the file.
fn remote_desktop(name: &str, text: &str) -> Imported {
    let value = |key: &str| {
        let mut lines = text.lines().filter_map(|l| l.trim().strip_prefix(key));
        lines.next().unwrap_or_default().trim().to_owned()
    };
    let mut out = Imported::default();
    let mut import_notes = Vec::new();
    let target = Host::parse_target(&value("full address:s:")).unwrap_or_default();
    let gateway = value("gatewayhostname:s:");
    // 0 and 4: not to be used.
    if !gateway.is_empty() && !matches!(value("gatewayusagemethod:i:").as_str(), "0" | "4") {
        out.ignored.insert(t("the Remote Desktop gateway"));
        import_notes.push(not_imported(t("the Remote Desktop gateway")));
    }
    if value("remoteapplicationmode:i:") == "1" {
        out.ignored.insert(t("the RemoteApp"));
        import_notes.push(not_imported(t("the RemoteApp")));
    }
    out.add(Host {
        name: name.rsplit_once('.').map_or(name, |(stem, _)| stem).into(),
        protocol: Protocol::Rdp,
        import_notes,
        user: value("username:s:"),
        // Shared is what Windows does without the line, and Lux too.
        own_clipboard: value("redirectclipboard:i:") == "0",
        ..target
    });
    out
}

/// `%20` and the like, as PuTTY and WinSCP write names.
fn percent_decode(text: &str) -> String {
    let mut out = Vec::with_capacity(text.len());
    let mut left = text.as_bytes();
    while let [first, rest @ ..] = left {
        let hex = |b: &u8| char::from(*b).to_digit(16);
        left = rest;
        match (first, rest) {
            (b'%', [a, b, rest @ ..]) if hex(a).is_some() && hex(b).is_some() => {
                out.push((hex(a).unwrap_or(0) * 16 + hex(b).unwrap_or(0)) as u8);
                left = rest;
            }
            _ => out.push(*first),
        }
    }
    decode(&out)
}

/// MobaXterm: a `.mxtsessions` export or `MobaXterm.ini`.
///
/// The file is INI text. Each `[Bookmarks…]` section is a folder, named by `SubRep` with `\`
/// between levels. Every other key is a session, `name=#icon#type%host%port%user%…#…`, where type
/// 0 is SSH, 4 is RDP, 5 is VNC and 8 is Serial.
pub fn mobaxterm(bytes: &[u8]) -> Imported {
    let text = decode(bytes);
    let mut out = Imported::default();
    let mut section = None::<String>;
    for line in text.lines().filter(|l| l.len() <= MAX_LINE) {
        let line = line.trim();
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name.starts_with("Bookmarks").then(String::new);
            continue;
        }
        let (Some(folder), Some((name, value))) = (&mut section, line.split_once('=')) else {
            continue;
        };
        match name {
            "SubRep" => *folder = value.replace('\\', "/"),
            "ImgNum" => {}
            _ => match moba_session(name.trim(), value, folder, &mut out.ignored) {
                Some(host) => out.add(host),
                None => out.skipped.push(name.trim().to_owned()),
            },
        }
    }
    out
}

fn moba_session(
    name: &str,
    value: &str,
    folder: &str,
    ignored: &mut BTreeSet<&'static str>,
) -> Option<Host> {
    let fields: Vec<&str> = value.split('#').nth(2)?.split('%').collect();
    let field = |i: usize| fields.get(i).map(|f| moba_unescape(f)).unwrap_or_default();
    let protocol = match field(0).as_str() {
        "0" => Protocol::Ssh,
        "4" => Protocol::Rdp,
        "5" => Protocol::Vnc,
        "8" => Protocol::Serial,
        _ => return None,
    };
    let mut ignore = |host: &mut Host, what: &'static str| {
        ignored.insert(what);
        host.import_notes.push(not_imported(what));
    };
    if protocol == Protocol::Serial {
        let raw_port = field(8);
        let port = raw_port.split(" (").next().unwrap_or("").trim().to_owned();
        let raw_speed = field(2);
        let speed = moba_serial_speed(&raw_speed);
        let mut host = Host {
            name: name.to_owned(),
            folder: folder.to_owned(),
            protocol,
            serial: Some(crate::hosts::SerialSettings {
                port,
                speed: speed.unwrap_or_else(|| crate::hosts::SerialSettings::default().speed),
                ..crate::hosts::SerialSettings::default()
            }),
            ..Host::default()
        };
        if speed.is_none() {
            ignore(&mut host, t("serial speed"));
        }
        // MobaXterm encodes data bits, stop bits, parity, flow control and newline/echo options
        // as internal indices in fields 3..=7; mark them as not imported so the user verifies them.
        if (3..=7).any(|i| !field(i).trim().is_empty()) {
            ignore(&mut host, t("serial line settings"));
        }
        host.check().ok()?;
        return Some(host);
    }
    let port = field(2).parse().unwrap_or(0);
    let user = Some(field(3))
        // VNC has no user names, and another setting in this place.
        .filter(|u| !u.starts_with('<') && protocol != Protocol::Vnc)
        .unwrap_or_default();
    let mut host = Host {
        name: name.to_owned(),
        folder: folder.to_owned(),
        protocol,
        address: field(1),
        port: if port == protocol.default_port() {
            0
        } else {
            port
        },
        user,
        ..Host::default()
    };
    if protocol == Protocol::Ssh {
        // Fields 8 to 10 are the gateways' hosts, ports and users, each separated by `|`.
        let [hosts, ports, users] = [field(8), field(9), field(10)];
        let (mut ports, mut users) = (ports.split('|'), users.split('|'));
        let mut jumps = Vec::new();
        for address in hosts.split('|') {
            let gateway = Host {
                address: address.into(),
                port: ports.next().and_then(|p| p.parse().ok()).unwrap_or(0),
                user: users.next().unwrap_or_default().into(),
                ..Host::default()
            };
            if !address.is_empty() {
                gateway.check().ok()?;
                jumps.push(gateway.target());
            }
        }
        host.jump = jumps.join(", ");
        host.key_file = moba_path(&field(14));
        if host.key_file.is_empty() && !field(14).is_empty() {
            let path = readable(&field(14));
            let note = tf!("Key file not imported: {path}", path);
            host.import_notes.push(note);
        }
        if !field(15).trim_matches('|').is_empty() {
            ignore(&mut host, t("the gateway's private key"));
        }
        // What can't be read in the question before the import is not typed for anyone.
        let command = field(7);
        match is_word(&command) && !command.contains(hides_at_sign_in) {
            true => host.start = command.trim().to_owned(),
            false => ignore(&mut host, t("the command at login")),
        }
    } else if protocol == Protocol::Rdp && !(field(13).is_empty() && field(20).is_empty()) {
        ignore(&mut host, t("the Remote Desktop gateway"));
    }
    host.check().ok()?;
    Some(host)
}

/// A path as MobaXterm writes it. Empty when it is in a place only MobaXterm knows.
fn moba_path(path: &str) -> String {
    let path = match path.strip_prefix("_ProfileDir_") {
        Some(rest) => format!("~{rest}"),
        None => path.replace("_CurrentDrive_:", "C:"),
    };
    match path.starts_with('_') || path.starts_with('<') || !path.contains(['/', '\\']) {
        true => String::new(),
        false => path,
    }
}

/// A MobaXterm serial speed is written as `100` and the speed, such as `1009600`.
/// Returns `Some(default)` when empty, `Some(speed)` when parsed, or `None` when unrecognized.
fn moba_serial_speed(raw: &str) -> Option<u32> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Some(crate::hosts::SerialSettings::default().speed);
    }
    let valid = |value: u32| (50..=12_000_000).contains(&value);
    if let Some(rest) = raw.strip_prefix("100")
        && !rest.starts_with('0')
        && let Ok(speed) = rest.parse::<u32>()
        && valid(speed)
    {
        return Some(speed);
    }
    raw.parse::<u32>().ok().filter(|s| valid(*s))
}

fn moba_unescape(field: &str) -> String {
    field
        .replace("__PIPE__", "|")
        .replace("__DIEZE__", "#")
        .replace("__PTVIRG__", ";")
        .replace("__DBLQUO__", "\"")
        .replace("__PERCENT__", "%")
}

/// UTF-16 with its mark and UTF-8 are told by looking. Anything else is from an older Windows
/// program, in the letters of that PC: Cyrillic or Western European ones.
pub(crate) fn decode(bytes: &[u8]) -> String {
    let wide = |rest: &[u8], unit: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = rest.as_chunks().0.iter().map(|b| unit(*b)).collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xff, 0xfe, rest @ ..] => return wide(rest, u16::from_le_bytes),
        [0xfe, 0xff, rest @ ..] => return wide(rest, u16::from_be_bytes),
        _ => {}
    }
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) if is_cyrillic(bytes) => bytes.iter().map(|&b| windows_1251(b)).collect(),
        Err(_) => bytes.iter().map(|&b| windows_1252(b)).collect(),
    }
}

/// Words in Cyrillic are letters beyond ASCII throughout. In other languages those stand alone.
fn is_cyrillic(bytes: &[u8]) -> bool {
    let letter = |b: &u8| *b >= 0xc0;
    let all = bytes.iter().filter(|b| letter(b)).count();
    let pairs = bytes.windows(2).filter(|p| p.iter().all(letter)).count();
    pairs * 2 > all
}

fn windows_1251(b: u8) -> char {
    match b {
        0xc0..=0xff => char::from_u32(0x410 + u32::from(b - 0xc0)).unwrap_or('?'),
        0xa8 => 'Ё',
        0xb8 => 'ё',
        0xaa => 'Є',
        0xba => 'є',
        0xaf => 'Ї',
        0xbf => 'ї',
        0xb2 => 'І',
        0xb3 => 'і',
        0xb9 => '№',
        _ => windows_1252(b),
    }
}

fn windows_1252(b: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž',
        '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}',
        'ž', 'Ÿ',
    ];
    match b {
        0x80..=0x9f => HIGH[usize::from(b - 0x80)],
        _ => char::from(b),
    }
}
