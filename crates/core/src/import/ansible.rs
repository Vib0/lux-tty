//! An Ansible inventory in INI form, the usual `/etc/ansible/hosts`.

use std::collections::BTreeMap;

use super::{Imported, MAX_LINE};
use crate::hosts::Host;

/// `web[001:999]` can stand for many hosts. More than this in one file are a mistake.
const MOST: usize = 20_000;

type Vars = BTreeMap<String, String>;

pub(super) fn inventory(text: &str) -> Imported {
    let mut hosts: Vec<(String, String, Vars)> = Vec::new();
    let mut places: BTreeMap<String, usize> = BTreeMap::new();
    let mut parents: BTreeMap<String, String> = BTreeMap::new();
    let mut shared: BTreeMap<String, Vars> = BTreeMap::new();
    let (mut group, mut kind) = (String::new(), String::new());
    for line in text.lines().filter(|l| l.len() <= MAX_LINE) {
        let line = line.trim();
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        if let Some(section) = line.strip_prefix('[').and_then(|l| l.split(']').next()) {
            let (name, of) = section.split_once(':').unwrap_or((section, ""));
            (group, kind) = (name.trim().into(), of.trim().into());
            continue;
        }
        match kind.as_str() {
            "" => {
                let words = words(line);
                let Some((name, vars)) = words.split_first() else {
                    continue;
                };
                let vars: Vars = vars.iter().filter_map(|v| variable(v)).collect();
                for name in expand(name, MOST - hosts.len()) {
                    // A host in several groups stays in the first, and learns from the others.
                    match places.get(&name) {
                        Some(at) => hosts[*at].2.extend(vars.clone()),
                        None => {
                            places.insert(name.clone(), hosts.len());
                            hosts.push((name, group.clone(), vars.clone()));
                        }
                    }
                }
            }
            "children" => {
                let child = line.split_whitespace().next().unwrap_or(line);
                parents.entry(child.into()).or_insert(group.clone());
            }
            "vars" => {
                let vars = shared.entry(group.clone()).or_default();
                vars.extend(variable(line));
            }
            _ => {}
        }
    }
    let mut out = Imported::default();
    for (name, group, vars) in hosts {
        // From the host outwards: the closest value counts.
        let mut above = vec![group.clone()];
        while let Some(parent) = above.last().and_then(|g| parents.get(g)) {
            if above.contains(parent) || parent == "all" {
                break;
            }
            above.push(parent.clone());
        }
        let of = |keys: [&str; 2]| {
            let groups = above.iter().map(String::as_str).chain(["all"]);
            let sets = std::iter::once(&vars).chain(groups.filter_map(|g| shared.get(g)));
            let mut found = sets.filter_map(|vars| keys.iter().find_map(|k| vars.get(*k)));
            found.next().cloned().unwrap_or_default()
        };
        if of(["ansible_connection", "ansible_connection"]) == "local" {
            continue;
        }
        let target = match of(["ansible_host", "ansible_ssh_host"]) {
            address if address.is_empty() => Host::parse_target(&name),
            address => Host::parse_target(&address),
        };
        let Some(target) = target else {
            out.skipped.push(name);
            continue;
        };
        let port = of(["ansible_port", "ansible_ssh_port"]);
        let folders = above.iter().rev().map(String::as_str);
        let folders: Vec<&str> = folders
            .filter(|g| !matches!(*g, "all" | "ungrouped" | ""))
            .collect();
        out.add(Host {
            name,
            folder: folders.join("/"),
            port: port.parse().unwrap_or(target.port),
            user: of(["ansible_user", "ansible_ssh_user"]),
            key_file: of(["ansible_ssh_private_key_file", "ansible_private_key_file"]),
            ..target
        });
    }
    out
}

/// The words of a line, up to a comment. Quotes keep spaces in one.
fn words(line: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut quote = None;
    for c in line.chars() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (None, '#') if out.last().is_some_and(String::is_empty) => break,
            (None, c) if c.is_whitespace() => {
                if out.last().is_some_and(|w| !w.is_empty()) {
                    out.push(String::new());
                }
            }
            _ => out.last_mut().expect("never empty").push(c),
        }
    }
    out.retain(|w| !w.is_empty());
    out
}

fn variable(text: &str) -> Option<(String, String)> {
    let (key, value) = text.split_once('=')?;
    let key = key.trim();
    // The only ones of use here. Passwords are among the others.
    let wanted = [
        "ansible_host",
        "ansible_ssh_host",
        "ansible_port",
        "ansible_ssh_port",
        "ansible_user",
        "ansible_ssh_user",
        "ansible_ssh_private_key_file",
        "ansible_private_key_file",
        "ansible_connection",
    ];
    // One that is worked out when Ansible runs says nothing here.
    (wanted.contains(&key) && !value.contains("{{"))
        .then(|| (key.into(), value.trim().trim_matches(['"', '\'']).into()))
}

/// `web[01:03].example` stands for three hosts, and `db-[a:c]` too.
fn expand(name: &str, most: usize) -> Vec<String> {
    let whole = || {
        if most == 0 {
            Vec::new()
        } else {
            vec![name.to_owned()]
        }
    };
    let Some((before, rest)) = name.split_once('[') else {
        return whole();
    };
    let Some((range, after)) = rest.split_once(']') else {
        return whole();
    };
    let mut parts = range.split(':');
    let (Some(from), Some(to)) = (parts.next(), parts.next()) else {
        return whole();
    };
    let step = parts
        .next()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1)
        .max(1);
    let one = |s: &str| s.parse::<u8>().is_err().then(|| s.bytes().next()).flatten();
    let middles: Vec<String> = match (from.parse::<u32>(), to.parse::<u32>()) {
        (Ok(a), Ok(b)) => {
            let width = if from.starts_with('0') {
                from.len().min(10)
            } else {
                0
            };
            let numbers = (a..=b).step_by(step).take(most);
            numbers.map(|n| format!("{n:0width$}")).collect()
        }
        _ => match (one(from), one(to)) {
            (Some(a), Some(b)) if from.len() == 1 && to.len() == 1 => (a..=b)
                .step_by(step)
                .map(|c| char::from(c).to_string())
                .collect(),
            _ => return whole(),
        },
    };
    let mut out = Vec::new();
    for middle in middles {
        for end in expand(after, most - out.len()) {
            out.push(format!("{before}{middle}{end}"));
        }
        if out.len() >= most {
            break;
        }
    }
    out
}
