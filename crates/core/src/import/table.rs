//! A table of hosts, such as one saved from Excel as CSV, or a plain list with one per line.

use super::Imported;
use crate::hosts::{
    DataBits, FlowControl, Host, Library, Parity, Protocol, ReceiveNewline, SendNewline,
    SerialSettings, StopBits,
};
use tty_lang::t;

#[derive(Clone, Copy, PartialEq)]
enum Column {
    Name,
    Address,
    /// A name that is an address too, if there is no better one.
    HostName,
    Port,
    SerialPort,
    Speed,
    User,
    Folder,
    Tag,
    Jump,
    Key,
    Protocol,
    /// The Windows domain of the user.
    Domain,
    DataBits,
    StopBits,
    Parity,
    FlowControl,
    ReceiveNewline,
    SendNewline,
    LocalEcho,
    SysfsOnly,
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
        "serialport" | "comport" | "device" => Column::SerialPort,
        "speed" | "baud" | "baudrate" => Column::Speed,
        "user" | "username" | "login" | "benutzer" | "account" => Column::User,
        "folder" | "group" | "path" | "groups" | "ordner" | "gruppe" => Column::Folder,
        "tag" | "tags" | "environment" | "env" | "umgebung" | "stage" => Column::Tag,
        "jump" | "jumphost" | "gateway" | "proxyjump" | "bastion" => Column::Jump,
        "key" | "keyfile" | "identityfile" | "privatekey" => Column::Key,
        "protocol" | "type" | "kind" | "connectiontype" => Column::Protocol,
        "domain" => Column::Domain,
        "databits" => Column::DataBits,
        "stopbits" => Column::StopBits,
        "parity" => Column::Parity,
        "flowcontrol" => Column::FlowControl,
        "autocrlf" | "autolfcrlf" | "receivenewline" => Column::ReceiveNewline,
        "sendnewline" | "lineending" => Column::SendNewline,
        "localecho" => Column::LocalEcho,
        "sysfsonly" => Column::SysfsOnly,
        _ => return None,
    })
}

fn parse_bool(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn parse_flow_control(raw: &str) -> Option<FlowControl> {
    let norm: String = raw
        .chars()
        .filter(|c| c.is_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    match norm.as_str() {
        "none" => Some(FlowControl::None),
        "xonxoff" => Some(FlowControl::XonXoff),
        "rtscts" => Some(FlowControl::RtsCts),
        "dsrdtr" => Some(FlowControl::DsrDtr),
        _ => None,
    }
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
    if !(has(Column::Address)
        || has(Column::HostName)
        || has(Column::Name)
        || has(Column::SerialPort))
    {
        return list(text);
    }
    for (index, line) in lines.enumerate() {
        let row_no = index + 2;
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
        let raw_address = either(Column::Address, Column::HostName);
        let name = either(Column::Name, Column::HostName);
        let protocol = match kind.as_str() {
            "" | "ssh" | "ssh2" | "sftp" | "linux" | "sshshell" => Protocol::Ssh,
            "rdp" | "remote desktop" | "windows" | "rdpconfigured" => Protocol::Rdp,
            "vnc" => Protocol::Vnc,
            "serial" => Protocol::Serial,
            _ => {
                if !raw_address.is_empty() || !name.is_empty() {
                    out.skipped.push(name.to_owned());
                }
                continue;
            }
        };
        if protocol == Protocol::Serial {
            let serial_port = either(Column::SerialPort, Column::Address);
            let serial_port = if serial_port.is_empty() {
                of(Column::HostName)
            } else {
                serial_port
            };
            if serial_port.is_empty() && name.is_empty() {
                continue;
            }
            let who = if name.is_empty() { serial_port } else { name };
            let mut bad = None::<(&str, &str)>;
            let speed_raw = either(Column::Speed, Column::Port);
            let speed = if speed_raw.is_empty() {
                SerialSettings::default().speed
            } else {
                match speed_raw
                    .parse::<u32>()
                    .ok()
                    .filter(|s| (50..=12_000_000).contains(s))
                {
                    Some(v) => v,
                    None => {
                        bad = Some(("speed", speed_raw));
                        0
                    }
                }
            };
            let data_raw = of(Column::DataBits);
            let data_bits = if data_raw.is_empty() {
                DataBits::default()
            } else {
                match DataBits::ALL
                    .into_iter()
                    .find(|v| data_raw.eq_ignore_ascii_case(v.label()))
                {
                    Some(v) => v,
                    None => {
                        bad.get_or_insert(("data bits", data_raw));
                        DataBits::default()
                    }
                }
            };
            let stop_raw = of(Column::StopBits);
            let stop_bits = if stop_raw.is_empty() {
                StopBits::default()
            } else {
                match StopBits::ALL
                    .into_iter()
                    .find(|v| stop_raw.eq_ignore_ascii_case(v.label()))
                {
                    Some(v) => v,
                    None => {
                        bad.get_or_insert(("stop bits", stop_raw));
                        StopBits::default()
                    }
                }
            };
            let parity_raw = of(Column::Parity);
            let parity = if parity_raw.is_empty() {
                Parity::default()
            } else {
                match Parity::ALL
                    .into_iter()
                    .find(|v| parity_raw.eq_ignore_ascii_case(v.label()))
                {
                    Some(v) => v,
                    None => {
                        bad.get_or_insert(("parity", parity_raw));
                        Parity::default()
                    }
                }
            };
            let flow_raw = of(Column::FlowControl);
            let flow_control = if flow_raw.is_empty() {
                FlowControl::default()
            } else {
                match parse_flow_control(flow_raw) {
                    Some(v) => v,
                    None => {
                        bad.get_or_insert(("flow control", flow_raw));
                        FlowControl::default()
                    }
                }
            };
            let rx_raw = of(Column::ReceiveNewline);
            let receive_newline = if rx_raw.is_empty() {
                ReceiveNewline::default()
            } else {
                match parse_bool(rx_raw) {
                    Some(true) => ReceiveNewline::Auto,
                    Some(false) => ReceiveNewline::CrLf,
                    None => match ReceiveNewline::from_id(rx_raw) {
                        Some(v) => v,
                        None => {
                            bad.get_or_insert(("receive newline", rx_raw));
                            ReceiveNewline::default()
                        }
                    },
                }
            };
            let tx_raw = of(Column::SendNewline);
            let send_newline = if tx_raw.is_empty() {
                SendNewline::default()
            } else {
                match SendNewline::from_id(tx_raw) {
                    Some(v) => v,
                    None => {
                        bad.get_or_insert(("send newline", tx_raw));
                        SendNewline::default()
                    }
                }
            };
            let echo_raw = of(Column::LocalEcho);
            let local_echo = if echo_raw.is_empty() {
                SerialSettings::default().local_echo
            } else {
                match parse_bool(echo_raw) {
                    Some(v) => v,
                    None => {
                        bad.get_or_insert(("local echo", echo_raw));
                        SerialSettings::default().local_echo
                    }
                }
            };
            let sysfs_raw = of(Column::SysfsOnly);
            let sysfs_only = if sysfs_raw.is_empty() {
                SerialSettings::default().sysfs_only
            } else {
                match parse_bool(sysfs_raw) {
                    Some(v) => v,
                    None => {
                        bad.get_or_insert(("sysfs only", sysfs_raw));
                        SerialSettings::default().sysfs_only
                    }
                }
            };
            if let Some((field, value)) = bad {
                out.skipped
                    .push(format!("{who} (line {row_no}: {field}={value})"));
                continue;
            }
            out.add(Host {
                name: if !serial_port.is_empty() && name == serial_port {
                    String::new()
                } else {
                    name.into()
                },
                folder: of(Column::Folder).replace('\\', "/"),
                protocol,
                serial: Some(SerialSettings {
                    port: serial_port.to_owned(),
                    speed,
                    data_bits,
                    stop_bits,
                    parity,
                    flow_control,
                    receive_newline,
                    send_newline,
                    local_echo,
                    sysfs_only,
                }),
                tag: of(Column::Tag).into(),
                ..Host::default()
            });
            continue;
        }
        let address = match raw_address {
            "" => of(Column::Name),
            address => address,
        };
        if address.is_empty() {
            continue;
        }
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
    let mut out = String::from(
        "name,address,port,user,folder,environment,jump,key file,protocol,data bits,stop bits,parity,flow control,receive newline,send newline,local echo,sysfs only\r\n",
    );
    for host in library.hosts() {
        let protocol = match host.protocol {
            Protocol::Ssh => "ssh",
            Protocol::Rdp => "rdp",
            Protocol::Vnc => "vnc",
            Protocol::Serial => "serial",
        };
        let default_serial = SerialSettings::default();
        let serial = (host.protocol == Protocol::Serial)
            .then(|| host.serial.as_ref().unwrap_or(&default_serial));
        let address = serial.map_or(host.address.as_str(), |s| s.port.as_str());
        let port = match serial {
            Some(s) => s.speed.to_string(),
            None => host.port().to_string(),
        };
        let data_bits = serial.map(|s| s.data_bits.label()).unwrap_or("");
        let stop_bits = serial.map(|s| s.stop_bits.label()).unwrap_or("");
        let parity = serial.map(|s| s.parity.label()).unwrap_or("");
        let flow_control = serial.map(|s| s.flow_control.label()).unwrap_or("");
        let receive_newline = serial.map(|s| s.receive_newline.id()).unwrap_or("");
        let send_newline = serial.map(|s| s.send_newline.id()).unwrap_or("");
        let local_echo = match serial {
            Some(s) if s.local_echo => "true",
            Some(_) => "false",
            None => "",
        };
        let sysfs_only = match serial {
            Some(s) if s.sysfs_only => "true",
            Some(_) => "false",
            None => "",
        };
        let cells = [
            host.title(),
            address,
            &port,
            &host.user,
            &host.folder,
            &host.tag,
            &host.jump,
            &host.key_file,
            protocol,
            data_bits,
            stop_bits,
            parity,
            flow_control,
            receive_newline,
            send_newline,
            local_echo,
            sysfs_only,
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
