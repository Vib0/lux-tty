//! OpenSSH's own list of hosts, `~/.ssh/config`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::{Imported, MAX_LINE};
use crate::hosts::{Forward, Host};

/// Files that include each other go no deeper than this, as with OpenSSH.
const DEEPEST: usize = 16;
/// More files than this are a mistake.
const MOST_FILES: usize = 1000;

/// Whether a text with no name looks like one.
pub(super) fn is_config(text: &str) -> bool {
    let first = lines(text).next();
    let mut keys = lines(text).map(|(key, _)| key);
    // The first word alone could be a column or a host of some list.
    first.is_some_and(|(key, _)| !key.starts_with('['))
        && keys.any(|k| k == "host" || k == "include")
        && lines(text).any(|(k, _)| matches!(k.as_str(), "hostname" | "user" | "port" | "include"))
}

/// Reads the file and those it includes. One that is included and can't be read is left out.
pub fn ssh_config_file(path: &Path) -> std::io::Result<Imported> {
    let text = super::decode(&std::fs::read(path)?);
    let folder = path.parent().unwrap_or(Path::new("")).to_owned();
    let mut left = MOST_FILES;
    Ok(ssh_config(&with_included(&text, &folder, 0, &mut left)))
}

fn with_included(text: &str, folder: &Path, depth: usize, left: &mut usize) -> String {
    let mut out = String::new();
    let mut block = String::new();
    for line in text.lines() {
        match pair(line) {
            Some((key, value)) if key == "include" && depth < DEEPEST => {
                for path in value.split_whitespace().flat_map(|p| files(p, folder)) {
                    if *left == 0 {
                        break;
                    }
                    *left -= 1;
                    if let Ok(more) = std::fs::read(path) {
                        let more = super::decode(&more);
                        out.push_str(&with_included(&more, folder, depth + 1, left));
                        // What follows still belongs to the block around the line.
                        let around = if block.is_empty() { "Host *" } else { &block };
                        out.push_str(&format!("\n{around}\n"));
                    }
                }
                continue;
            }
            Some((key, _)) if key == "host" || key == "match" => block = line.to_owned(),
            _ => {}
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// The files a name in `Include` stands for. Only its last part may have a `*`.
fn files(name: &str, folder: &Path) -> Vec<PathBuf> {
    let name = name.trim_matches('"');
    let path = match (name.strip_prefix("~/"), std::env::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => folder.join(name),
    };
    let last = path.file_name().unwrap_or_default().to_string_lossy();
    if !last.contains(['*', '?']) {
        return vec![path];
    }
    let entries = std::fs::read_dir(path.parent().unwrap_or(folder));
    let entries = entries.into_iter().flatten().flatten();
    let fits = |e: &std::fs::DirEntry| fits(&last, &e.file_name().to_string_lossy());
    let mut found: Vec<PathBuf> = entries.filter(fits).map(|e| e.path()).collect();
    found.sort();
    found
}

/// Whether a name fits a pattern with `*` and `?`.
fn fits(pattern: &str, name: &str) -> bool {
    // Nearly all are told apart by what is before the first of these.
    match pattern.find(['*', '?']) {
        None => return pattern == name,
        Some(at) if !name.starts_with(&pattern[..at]) => return false,
        Some(_) => {}
    }
    let (pattern, name): (Vec<char>, Vec<char>) =
        (pattern.chars().collect(), name.chars().collect());
    let (mut p, mut n, mut star) = (0, 0, None);
    while n < name.len() {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, n));
                p += 1;
            }
            Some(c) if *c == '?' || *c == name[n] => (p, n) = (p + 1, n + 1),
            _ => match star {
                // The last star takes one more letter.
                Some((at, from)) => {
                    star = Some((at, from + 1));
                    (p, n) = (at + 1, from + 1);
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|c| *c == '*')
}

/// The key of a line in lower case, and its value.
fn pair(line: &str) -> Option<(String, &str)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') || line.len() > MAX_LINE {
        return None;
    }
    let (key, value) = line.split_once(|c: char| c.is_whitespace() || c == '=')?;
    let value = value.trim_start_matches(|c: char| c.is_whitespace() || c == '=');
    Some((key.to_ascii_lowercase(), value.trim()))
}

fn lines(text: &str) -> impl Iterator<Item = (String, &str)> {
    text.lines().filter_map(pair)
}

/// Settings, and the hosts they are for.
struct Block<'a> {
    patterns: Vec<&'a str>,
    settings: Vec<(String, &'a str)>,
}

impl Block<'_> {
    fn is_for(&self, name: &str) -> bool {
        let not = |p: &&str| p.strip_prefix('!').is_some_and(|p| fits(p, name));
        self.patterns.iter().any(|p| fits(p, name)) && !self.patterns.iter().any(not)
    }
}

/// Every name in a `Host` line, with the settings of all blocks that fit it. As in OpenSSH, the
/// first value of a setting counts. `Match` blocks are left out: they can depend on anything.
pub fn ssh_config(text: &str) -> Imported {
    let mut blocks = vec![Block {
        patterns: vec!["*"],
        settings: Vec::new(),
    }];
    for (key, value) in lines(text) {
        match key.as_str() {
            "host" => blocks.push(Block {
                patterns: value
                    .split_whitespace()
                    .map(|p| p.trim_matches('"'))
                    .collect(),
                settings: Vec::new(),
            }),
            "match" => blocks.push(Block {
                patterns: if value == "all" {
                    vec!["*"]
                } else {
                    Vec::new()
                },
                settings: Vec::new(),
            }),
            _ => {
                if let Some(block) = blocks.last_mut() {
                    block.settings.push((key, value.trim_matches('"')));
                }
            }
        }
    }
    let mut out = Imported::default();
    let mut seen = std::collections::HashSet::new();
    for block in &blocks {
        let names = block.patterns.iter();
        let mut names = names.filter(|p| !p.is_empty() && !p.contains(['*', '?', '!']));
        // More names for one address are the same host. Without an address, each is its own.
        let one = block
            .settings
            .iter()
            .any(|(k, v)| k == "hostname" && !v.contains("%h"));
        let names: Vec<&&str> = if one {
            names.next().into_iter().collect()
        } else {
            names.collect()
        };
        for name in names {
            if seen.insert(*name) {
                let host = host(name, &blocks, &mut out.ignored);
                out.add(host);
            }
        }
    }
    out
}

/// Settings that change what a connection does, and that Lux does not have.
const MISSING: [&str; 6] = [
    "ForwardAgent",
    "RemoteCommand",
    "LocalCommand",
    "SetEnv",
    "SendEnv",
    "PKCS11Provider",
];

/// A forwarded port in the way of the file: `[address:]port host:port`. Lux only listens on
/// localhost, so one for others is not taken over.
fn forward(value: &str, remote: bool) -> Option<Forward> {
    let mut words = value.split_whitespace();
    let (here, to) = (words.next()?, words.next().unwrap_or(Forward::ANYWHERE));
    let (address, here) = here.rsplit_once(':').unwrap_or(("localhost", here));
    let ours = ["localhost", "127.0.0.1", "[::1]"].contains(&address);
    let parse = match remote {
        true => Forward::parse_remote,
        false => Forward::parse,
    };
    parse(here, to).ok().filter(|_| ours)
}

fn host(name: &str, blocks: &[Block], ignored: &mut BTreeSet<&'static str>) -> Host {
    let blocks: Vec<&Block> = blocks.iter().filter(|b| b.is_for(name)).collect();
    let settings = || blocks.iter().flat_map(|b| b.settings.iter());
    let of = |key: &str| settings().find(|(k, _)| k == key).map_or("", |(_, v)| *v);
    let address = match of("hostname") {
        "" => name.to_owned(),
        address => address.replace("%h", name),
    };
    // Whichever of the two comes first counts.
    let through = settings().find(|(k, _)| k == "proxyjump" || k == "proxycommand");
    let mut import_notes = Vec::new();
    let jump = match through {
        Some((key, value)) if key == "proxyjump" && *value != "none" => (*value).to_owned(),
        Some((key, value)) if key == "proxycommand" => {
            let gate = gate(value);
            if gate.is_none() && *value != "none" {
                ignored.insert("ProxyCommand");
                import_notes.push(super::not_imported("ProxyCommand"));
            }
            gate.unwrap_or_default()
        }
        _ => String::new(),
    };
    let mut ports: Vec<Forward> = Vec::new();
    // Marked on the host too, as something there may count on these ports.
    let mut lost = BTreeSet::new();
    for (key, value) in settings() {
        let name = match key.as_str() {
            "localforward" => "LocalForward",
            "dynamicforward" => "DynamicForward",
            "remoteforward" => "RemoteForward",
            _ => {
                let missing = MISSING.iter().find(|m| m.eq_ignore_ascii_case(key));
                let off = value.eq_ignore_ascii_case("no") || value.eq_ignore_ascii_case("none");
                ignored.extend(missing.filter(|_| !off));
                continue;
            }
        };
        match forward(value, name == "RemoteForward") {
            Some(port) if ports.iter().all(|p| !p.collides(&port)) => ports.push(port),
            Some(_) => {}
            None => {
                ignored.insert(name);
                lost.insert(name);
            }
        }
    }
    import_notes.extend(lost.into_iter().map(super::not_imported));
    let (remote_ports, ports) = ports.into_iter().partition(|p| p.remote);
    Host {
        ports,
        remote_ports,
        name: name.into(),
        address,
        user: of("user").into(),
        port: of("port").parse().unwrap_or(0),
        key_file: of("identityfile").into(),
        jump,
        import_notes,
        ..Host::default()
    }
}

/// The server in `ssh -W %h:%p user@gate`, which is how a jump host was written before
/// `ProxyJump`. Any other command can't be told.
fn gate(command: &str) -> Option<String> {
    let mut words = command.split_whitespace();
    let program = words.next()?.trim_matches('"');
    let program = program.rsplit(['/', '\\']).next()?;
    if program != "ssh" && program != "ssh.exe" {
        return None;
    }
    let (mut to, mut user, mut port, mut leads) = (None, None, 0, false);
    while let Some(word) = words.next() {
        let Some(option) = word.strip_prefix('-') else {
            to = to.or(Some(word));
            continue;
        };
        let (letter, joined) = option.split_at_checked(1)?;
        // The options of ssh that have a value, beside the word or in the next one.
        if "BbcDEeFIiJLlmOoPpQRSWw".contains(letter) {
            let value = if joined.is_empty() {
                words.next()?
            } else {
                joined
            };
            match letter {
                "W" => leads = value == "%h:%p" || value == "[%h]:%p",
                "l" => user = Some(value),
                "p" => port = value.parse().ok()?,
                _ => {}
            }
        }
    }
    let mut gate = Host::parse_target(to.filter(|_| leads)?)?;
    if let Some(user) = user {
        gate.user = user.into();
    }
    if port != 0 {
        gate.port = port;
    }
    gate.check().ok()?;
    Some(gate.target())
}
