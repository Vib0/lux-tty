//! Programs that keep their connections as XML: SecureCRT, mRemoteNG, Microsoft's Remote
//! Desktop Connection Manager, and Devolutions' one, which `rdm.rs` reads.

use roxmltree::{Document, Node};
use tty_lang::{t, tf};

use super::Imported;
use crate::hosts::{Host, Protocol};

/// Folders go no deeper than this. Real ones stop at five or so.
const DEEPEST: usize = 32;

pub(super) fn xml(text: &str) -> Result<Imported, String> {
    // It refuses entities, so a small file can't grow into a huge one.
    let document = Document::parse(text).map_err(|e| tf!("File is damaged. {e}", e))?;
    let root = document.root_element();
    let mut out = Imported::default();
    match root.tag_name().name() {
        "RDMExport" | "ArrayOfConnection" => return super::rdm::rdm(root),
        // mRemoteNG has the same name for its root, with `<Node>` in it.
        "Connections" if children(root).any(|n| n.has_tag_name("Connection")) => {
            return super::rdm::rdm(root);
        }
        "VanDyke" => {
            let sessions = children(root).find(|n| n.attribute("name") == Some("Sessions"));
            for node in sessions.into_iter().flat_map(children) {
                securecrt(node, "", 0, &mut out);
            }
        }
        "Connections" => {
            let whole = root.attribute("FullFileEncryption") == Some("true");
            if whole {
                out.locked = 1;
            }
            for node in children(root).filter(|_| !whole) {
                mremoteng(node, "", 0, &mut out);
            }
        }
        "RDCMan" => {
            for node in children(root) {
                rdcman(node, "", 0, &mut out);
            }
        }
        _ => return Err(t("No sessions in file").into()),
    }
    Ok(out)
}

pub(super) fn children<'a, 'b>(node: Node<'a, 'b>) -> impl Iterator<Item = Node<'a, 'b>> {
    node.children().filter(Node::is_element)
}

/// A folder path can't have a `/` in one of its names.
fn inside(folder: &str, name: &str) -> String {
    format!("{folder}/{}", name.replace('/', "-"))
}

fn securecrt(node: Node, folder: &str, depth: usize, out: &mut Imported) {
    let name = node.attribute("name").unwrap_or_default();
    let value = |key: &str| {
        let found = children(node).find(|n| n.attribute("name") == Some(key));
        found.and_then(|n| n.text()).unwrap_or_default().trim()
    };
    if value("Is Session") != "1" {
        if depth < DEEPEST {
            for inner in children(node).filter(|n| n.has_tag_name("key")) {
                securecrt(inner, &inside(folder, name), depth + 1, out);
            }
        }
        return;
    }
    if name == "Default" {
        return;
    }
    let (protocol, port) = match value("Protocol Name") {
        "SSH2" => (Protocol::Ssh, value("[SSH2] Port")),
        "RDP" => (Protocol::Rdp, value("Port")),
        _ => return out.skipped.push(name.into()),
    };
    // "Session:gate" is another session to go through.
    let jump = value("Firewall Name").strip_prefix("Session:");
    let jump = jump.map(|path| path.rsplit('/').next().unwrap_or(path));
    out.add(Host {
        name: name.into(),
        folder: folder.into(),
        protocol,
        address: value("Hostname").into(),
        port: port.parse().unwrap_or(0),
        user: value("Username").into(),
        jump: jump.unwrap_or_default().into(),
        ..Host::default()
    });
}

fn mremoteng(node: Node, folder: &str, depth: usize, out: &mut Imported) {
    let of = |key: &str| node.attribute(key).unwrap_or_default();
    if of("Type") == "Container" {
        if depth < DEEPEST {
            for inner in children(node) {
                mremoteng(inner, &inside(folder, of("Name")), depth + 1, out);
            }
        }
        return;
    }
    let protocol = match of("Protocol") {
        "SSH1" | "SSH2" => Protocol::Ssh,
        "RDP" => Protocol::Rdp,
        "VNC" => Protocol::Vnc,
        _ => return out.skipped.push(of("Name").into()),
    };
    out.add(Host {
        name: of("Name").into(),
        folder: folder.into(),
        protocol,
        address: of("Hostname").into(),
        port: of("Port").parse().unwrap_or(0),
        user: account(of("Domain"), of("Username"), protocol),
        ..Host::default()
    });
}

fn rdcman(node: Node, folder: &str, depth: usize, out: &mut Imported) {
    let part = |of: Node, name: &str| {
        let found = children(of).find(|n| n.has_tag_name(name));
        found
            .and_then(|n| n.text())
            .unwrap_or_default()
            .trim()
            .to_owned()
    };
    let find = |name: &str| children(node).find(|n| n.has_tag_name(name));
    match node.tag_name().name() {
        "file" | "group" if depth < DEEPEST => {
            let name = find("properties")
                .map(|p| part(p, "name"))
                .unwrap_or_default();
            for inner in children(node) {
                rdcman(inner, &inside(folder, &name), depth + 1, out);
            }
        }
        "server" => {
            let about = find("properties").unwrap_or(node);
            let account = find("logonCredentials")
                .map(|of| account(&part(of, "domain"), &part(of, "userName"), Protocol::Rdp));
            out.add(Host {
                name: part(about, "displayName"),
                folder: folder.into(),
                protocol: Protocol::Rdp,
                address: part(about, "name"),
                user: account.unwrap_or_default(),
                ..Host::default()
            });
        }
        _ => {}
    }
}

/// Remote Desktop wants the domain in front of the user.
pub(super) fn account(domain: &str, user: &str, protocol: Protocol) -> String {
    match protocol {
        Protocol::Rdp if !domain.is_empty() && !user.is_empty() => format!(r"{domain}\{user}"),
        _ => user.to_owned(),
    }
}
