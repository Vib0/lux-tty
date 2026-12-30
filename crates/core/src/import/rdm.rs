//! Devolutions Remote Desktop Manager, as XML (`.rdm`): one `<Connection>` for each entry,
//! whether it is a host, a folder or a login. Passwords, encrypted or not, are never read.

use std::collections::HashMap;
use tty_lang::{later, t};

use roxmltree::Node;

use super::Imported;
use super::xml::{account, children};
use crate::hosts::{Host, Protocol};

pub(super) const LOCKED: &str =
    later("No readable entries. Re-export without password or master key");

/// The text of the element at the end of `path`, or nothing.
fn text<'a>(node: Node<'a, '_>, path: &[&str]) -> &'a str {
    let mut at = node;
    for name in path {
        match children(at).find(|n| n.has_tag_name(*name)) {
            Some(inner) => at = inner,
            None => return "",
        }
    }
    at.text().unwrap_or_default().trim()
}

/// The first of these places that says something.
fn first<'a>(node: Node<'a, '_>, paths: &[&[&str]]) -> &'a str {
    let found = paths.iter().map(|path| text(node, path));
    found.into_iter().find(|t| !t.is_empty()).unwrap_or("")
}

fn kind<'a>(entry: Node<'a, '_>) -> &'a str {
    text(entry, &["ConnectionType"])
}

/// Where an entry leads and who signs in, if it is of a kind that can be opened.
fn read<'a, 'input>(entry: Node<'a, 'input>, logins: &ById<'a, 'input>) -> Option<Host> {
    let (protocol, addresses, ports, users): (_, Places, Places, Places) = match kind(entry) {
        "SSHShell" => (
            Protocol::Ssh,
            &[&["Terminal", "Host"], &["Host"], &["Url"]],
            &[&["Terminal", "HostPort"], &["HostPort"], &["Port"]],
            &[&["Terminal", "Username"], &["Username"], &["UserName"]],
        ),
        "RDPConfigured" => (
            Protocol::Rdp,
            &[&["Url"], &["Host"]],
            &[&["RDP", "Port"], &["Port"]],
            &[&["RDP", "UserName"], &["UserName"]],
        ),
        "VNC" => (
            Protocol::Vnc,
            &[&["VNC", "Host"], &["Host"], &["Url"]],
            &[&["VNC", "Port"], &["Port"]],
            &[],
        ),
        _ => return None,
    };
    let address = first(entry, addresses);
    let target = Host::parse_target(address).unwrap_or(Host {
        address: address.into(),
        ..Host::default()
    });
    let mut user = first(entry, users).to_owned();
    let mut domain = first(entry, &[&["RDP", "Domain"], &["Domain"]]).to_owned();
    // A login kept as an entry of its own, which others point at.
    let linked = text(entry, &["CredentialConnectionID"]).to_lowercase();
    if let Some(login) = logins.get(&linked)
        && user.is_empty()
        && protocol != Protocol::Vnc
    {
        let named = |name| first(*login, &[&["Credentials", name], &[name]]).to_owned();
        user = named("UserName");
        domain = named("Domain");
    }
    if user.is_empty() {
        user = target.user;
    } else if !user.contains(['\\', '@']) {
        user = account(&domain, &user, protocol);
    }
    let port = first(entry, ports).parse().ok().filter(|p| *p != 0);
    Some(Host {
        protocol,
        address: target.address,
        port: port.unwrap_or(target.port),
        user,
        ..Host::default()
    })
}

/// Paths to elements that may say the same thing.
type Places = &'static [&'static [&'static str]];

type ById<'a, 'input> = HashMap<String, Node<'a, 'input>>;

/// The gateways on the way to an entry, the first one first, as a host's jump hosts. `None` when
/// one of them can't be told, or they lead on too far, as they do in a circle.
fn way<'a, 'input>(mut at: Node<'a, 'input>, by_id: &ById<'a, 'input>) -> Option<String> {
    const MOST: usize = 8;
    let of = |entry, name| first(entry, &[&["Terminal", name], &[name]]);
    let mut jumps = Vec::new();
    while of(at, "UseSSHGateway").eq_ignore_ascii_case("true") {
        if jumps.len() == MOST {
            return None;
        }
        at = *by_id.get(&of(at, "LinkedSSHGateway").to_lowercase())?;
        let mut gateway = read(at, by_id)?;
        if gateway.protocol != Protocol::Ssh || gateway.check().is_err() {
            return None;
        }
        if gateway.port == gateway.protocol.default_port() {
            gateway.port = 0;
        }
        jumps.push(gateway.target());
    }
    jumps.reverse();
    Some(jumps.join(", "))
}

/// A name of a folder can have a `/`, which would make two folders of it.
fn folder(entry: Node) -> String {
    let levels = text(entry, &["Group"]).split('\\').map(str::trim);
    let levels = levels.filter(|l| !l.is_empty());
    let levels: Vec<String> = levels.map(|l| l.replace('/', "-")).collect();
    levels.join("/")
}

pub(super) fn rdm(root: Node) -> Result<Imported, String> {
    let list = children(root).find(|n| n.has_tag_name("Connections"));
    let entries: Vec<Node> = children(list.unwrap_or(root))
        .filter(|n| n.has_tag_name("Connection"))
        .collect();
    if entries.is_empty() {
        return Err(t(LOCKED).into());
    }
    let by_id: ById = entries
        .iter()
        .map(|e| (text(*e, &["ID"]).to_lowercase(), *e))
        .filter(|(id, _)| !id.is_empty())
        .collect();
    let mut out = Imported::default();
    for entry in &entries {
        let entry = *entry;
        // Folders and logins are not hosts, so nothing of them is missing.
        if matches!(kind(entry), "Group" | "Credential") {
            continue;
        }
        let name = text(entry, &["Name"]);
        let Some(mut host) = read(entry, &by_id) else {
            out.skipped.push(name.into());
            continue;
        };
        host.name = name.into();
        host.folder = folder(entry);
        if host.protocol == Protocol::Ssh {
            let of = |name| first(entry, &[&["Terminal", name], &[name]]);
            host.key_file = of("PrivateKeyFileName").into();
            match way(entry, &by_id) {
                Some(jumps) => host.jump = jumps,
                // Without it the host may not be reachable, or be another one.
                None => {
                    out.ignored.insert(t("the SSH gateway"));
                    host.import_notes
                        .push(super::not_imported(t("the SSH gateway")));
                }
            }
        }
        out.add(host);
    }
    Ok(out)
}
