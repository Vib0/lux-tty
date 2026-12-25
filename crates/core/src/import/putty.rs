//! PuTTY and KiTTY keep sessions in Windows' registry, WinSCP there or in an INI file.

use std::collections::HashMap;

use super::{Imported, MAX_LINE, percent_decode};
use crate::hosts::Host;

/// A `.reg` file, as the registry editor exports it.
pub fn putty(text: &str) -> Imported {
    sections(text, |section| {
        let at = section.to_lowercase().rfind(r"\sessions\")?;
        Some(section.get(at + r"\sessions\".len()..)?.to_owned())
    })
}

/// `WinSCP.ini`.
pub(super) fn winscp(text: &str) -> Imported {
    sections(text, |s| s.strip_prefix(r"Sessions\").map(str::to_owned))
}

/// Reads PuTTY's sessions on this computer, with Windows' own tool.
#[cfg(windows)]
pub fn saved_putty() -> std::io::Result<Imported> {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    let system = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let tool = std::path::Path::new(&system).join(r"System32\reg.exe");
    let mut out = Imported::default();
    for key in [
        r"HKCU\Software\SimonTatham\PuTTY\Sessions",
        r"HKCU\Software\9bis.com\KiTTY\Sessions",
    ] {
        // `reg query` prints in the console's letters, which lose some. An export is Unicode.
        let name = format!("lux-putty-{}.reg", std::process::id());
        let file = std::env::temp_dir().join(name);
        let done = std::process::Command::new(&tool)
            .args(["export", key])
            .arg(&file)
            .arg("/y")
            .creation_flags(NO_WINDOW)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()?;
        if done.success() {
            let bytes = std::fs::read(&file);
            let _ = std::fs::remove_file(&file);
            let found = putty(&super::decode(&bytes?));
            out.hosts.extend(found.hosts);
            out.skipped.extend(found.skipped);
        }
    }
    Ok(out)
}

/// Reads `[section]`s of `key=value`. `named` gives the session's name, still encoded, if the
/// section is one.
fn sections(text: &str, named: impl Fn(&str) -> Option<String>) -> Imported {
    let mut out = Imported::default();
    let mut current: Option<(String, HashMap<String, String>)> = None;
    let end = "[]";
    for line in text.lines().chain([end]).filter(|l| l.len() <= MAX_LINE) {
        let line = line.trim();
        if let Some(section) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            if let Some((name, values)) = current.take() {
                session(&name, &values, &mut out);
            }
            current = named(section).map(|name| (name, HashMap::new()));
        } else if let (Some((_, values)), Some((key, value))) = (&mut current, line.split_once('='))
        {
            values.insert(key.trim_matches('"').to_lowercase(), plain(value));
        }
    }
    out
}

/// A value without the marks of a `.reg` file: `"C:\\key"` or `dword:00000016`.
fn plain(value: &str) -> String {
    if let Some(hex) = value.strip_prefix("dword:") {
        return u32::from_str_radix(hex, 16).unwrap_or(0).to_string();
    }
    match value.strip_prefix('"').and_then(|v| v.strip_suffix('"')) {
        Some(text) => text.replace("\\\"", "\"").replace(r"\\", r"\"),
        None => percent_decode(value),
    }
}

fn session(name: &str, values: &HashMap<String, String>, out: &mut Imported) {
    let of = |key: &str| values.get(key).map(String::as_str).unwrap_or_default();
    let name = percent_decode(name);
    // Only the settings a new session starts with, or a folder.
    if name == "Default Settings" || of("hostname").is_empty() {
        return;
    }
    // WinSCP writes the folder before the name, KiTTY beside it.
    let (folder, name) = name.rsplit_once('/').unwrap_or((of("folder"), &name));
    let ssh = match of("protocol") {
        "" => !matches!(of("fsprotocol"), "5" | "6" | "7"),
        protocol => protocol == "ssh",
    };
    if !ssh {
        return out.skipped.push(name.to_owned());
    }
    // PuTTY takes a whole target as the host.
    let target = Host::parse_target(of("hostname")).unwrap_or_default();
    let user = match of("username") {
        "" => target.user,
        user => user.to_owned(),
    };
    // Since PuTTY 0.77 a "proxy" can be a server to go through with SSH.
    let jump = match of("proxymethod") {
        "6" => {
            let gate = Host {
                address: of("proxyhost").into(),
                port: of("proxyport").parse().unwrap_or(0),
                user: of("proxyusername").into(),
                ..Host::default()
            };
            gate.check().map(|()| gate.target()).unwrap_or_default()
        }
        _ => String::new(),
    };
    out.add(Host {
        name: name.to_owned(),
        folder: folder.replace('\\', "/"),
        address: target.address,
        port: of("portnumber").parse().unwrap_or(0),
        user,
        key_file: of("publickeyfile").into(),
        jump,
        ..Host::default()
    });
}
