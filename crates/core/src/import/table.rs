//! A table of hosts, such as one saved from Excel as CSV, or a plain list with one per line.

use super::Imported;
use crate::hosts::{Host, Library, Protocol};
use tty_lang::t;

#[derive(Clone, Copy, PartialEq)]
enum Column {
    Name,
    Address,
    /// A name that is an address too, if there is no better one.
    HostName,
    Port,
    User,
    Folder,
    Tag,
    Jump,
    Key,
    Protocol,
    /// The Windows domain of the user.
    Domain,
}

/// What a column is, by its title. Any other is left out, passwords too.
fn column(title: &str) -> Option<Column> {
    let title: String = title.chars().filter(|c| c.is_alphanumeric()).collect();
    Some(match title.to_lowercase().as_str() {
        "name" | "label" | "title" | "session" | "sessionname" | "alias" | "server" => Column::Name,
        "address" | "ip" | "ipaddress" | "ipv4" | "fqdn" | "dnsname" | "adresse" | "target" => {
            Column::Address
        }
        "host" | "hostname" => Column::HostName,
        "port" => Column::Port,
        "user" | "username" | "login" | "benutzer" | "account" => Column::User,
        "folder" | "group" | "path" | "groups" | "ordner" | "gruppe" => Column::Folder,
        "tag" | "tags" | "environment" | "env" | "umgebung" | "stage" => Column::Tag,
        "jump" | "jumphost" | "gateway" | "proxyjump" | "bastion" => Column::Jump,
        "key" | "keyfile" | "identityfile" | "privatekey" => Column::Key,
        "protocol" | "type" | "kind" | "connectiontype" => Column::Protocol,
        "domain" => Column::Domain,
        _ => return None,
    })
}

pub fn table(text: &str) -> Result<Imported, String> {
    let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let count = |c: char| first.matches(c).count();
    let comma = [';', '\t', ','].into_iter().max_by_key(|c| count(*c));
    let comma = comma.unwrap_or(',');
    let mut lines = rows(text, comma).into_iter();
    let titles = lines.next().unwrap_or_default();
    let columns: Vec<Option<Column>> = titles.iter().map(|t| column(t)).collect();
    let has = |c: Column| columns.contains(&Some(c));
    let mut out = Imported::default();
    if !(has(Column::Address) || has(Column::HostName) || has(Column::Name)) {
        return list(text);
    }
    for line in lines {
        let of = |wanted: Column| {
            let at = columns.iter().position(|c| *c == Some(wanted));
            at.and_then(|at| line.get(at)).map_or("", |v| v.trim())
        };
        let either = |a: Column, b: Column| if of(a).is_empty() { of(b) } else { of(a) };
        // Remote Desktop Manager lists folders and logins among the hosts.
        let kind = of(Column::Protocol).to_lowercase();
        if matches!(kind.as_str(), "group" | "credential") {
            continue;
        }
        let address = match either(Column::Address, Column::HostName) {
            "" => of(Column::Name),
            address => address,
        };
        if address.is_empty() {
            continue;
        }
        let name = either(Column::Name, Column::HostName);
        let protocol = match kind.as_str() {
            "" | "ssh" | "ssh2" | "sftp" | "linux" | "sshshell" => Protocol::Ssh,
            "rdp" | "remote desktop" | "windows" | "rdpconfigured" => Protocol::Rdp,
            "vnc" => Protocol::Vnc,
            _ => {
                out.skipped.push(name.to_owned());
                continue;
            }
        };
        let target = Host::parse_target(address).unwrap_or(Host {
            address: address.into(),
            ..Host::default()
        });
        let given = |c: Column, else_: String| match of(c) {
            "" => else_,
            text => text.to_owned(),
        };
        let mut user = given(Column::User, target.user);
        if !user.contains(['\\', '@']) {
            user = super::xml::account(of(Column::Domain), &user, protocol);
        }
        out.add(Host {
            name: if name == address {
                String::new()
            } else {
                name.into()
            },
            folder: of(Column::Folder).replace('\\', "/"),
            protocol,
            port: of(Column::Port).parse().unwrap_or(target.port),
            user,
            key_file: of(Column::Key).into(),
            jump: of(Column::Jump).into(),
            // `Library::bring` makes sense of it.
            tag: of(Column::Tag).into(),
            address: target.address,
            ..Host::default()
        });
    }
    Ok(out)
}

/// One address per line, as `[user@]host[:port]`, and perhaps a name after it as in `/etc/hosts`.
fn list(text: &str) -> Result<Imported, String> {
    let mut out = Imported::default();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let mut words = line.split([' ', '\t', ',', ';']).filter(|w| !w.is_empty());
        let Some(address) = words.next() else {
            continue;
        };
        let Some(mut host) = Host::parse_target(address) else {
            return Err(t("Unsupported file format").into());
        };
        host.name = words.next().unwrap_or_default().to_owned();
        out.add(host);
    }
    // A sentence has words that could be hosts, but hardly ever only one or two in each line.
    let long = |l: &&str| l.split_whitespace().count() > 6;
    match text.lines().filter(long).count() * 2 > out.hosts.len() {
        true => Err(t("Unsupported file format").into()),
        false => Ok(out),
    }
}

/// The cells of each line. A quoted one can have commas and line ends in it.
fn rows(text: &str, comma: char) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    let mut row = vec![String::new()];
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let cell = row.last_mut().expect("a row has a cell");
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                cell.push('"');
            }
            '"' if quoted => quoted = false,
            '"' if cell.is_empty() => quoted = true,
            '\n' if !quoted => out.push(std::mem::replace(&mut row, vec![String::new()])),
            '\r' if !quoted => {}
            c if c == comma && !quoted => row.push(String::new()),
            c => cell.push(c),
        }
    }
    out.push(row);
    out.retain(|row| row.iter().any(|cell| !cell.trim().is_empty()));
    out
}

/// The list as a table that [`table`] reads again, and that Excel opens. It has no passwords, as
/// the list has none.
pub fn export(library: &Library) -> String {
    let mut out =
        String::from("name,address,port,user,folder,environment,jump,key file,protocol\r\n");
    for host in library.hosts() {
        let protocol = match host.protocol {
            Protocol::Ssh => "ssh",
            Protocol::Rdp => "rdp",
            Protocol::Vnc => "vnc",
        };
        let port = host.port().to_string();
        let cells = [
            host.title(),
            &host.address,
            &port,
            &host.user,
            &host.folder,
            &host.tag,
            &host.jump,
            &host.key_file,
            protocol,
        ];
        let line: Vec<String> = cells.iter().map(|c| cell(c)).collect();
        out.push_str(&line.join(","));
        out.push_str("\r\n");
    }
    out
}

fn cell(text: &str) -> String {
    // A spreadsheet would run a cell that begins like this. A name with a space in front is
    // still the same name when it is read again.
    let text = match text.starts_with(['=', '+', '-', '@', '\t']) {
        true => format!(" {text}"),
        false => text.to_owned(),
    };
    match text.contains(['"', ',', ';', '\n', '\r']) {
        true => format!("\"{}\"", text.replace('"', "\"\"")),
        false => text,
    }
}
