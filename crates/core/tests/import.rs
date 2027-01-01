use tty_core::import::{Imported, any, export, ssh_config, ssh_config_file, table};
use tty_core::{
    DataBits, FlowControl, Host, Library, Parity, Protocol, ReceiveNewline, SendNewline,
    SerialSettings, StopBits,
};

fn show(found: &Imported) -> Vec<String> {
    let line = |h: &Host| {
        let mut out = format!(
            "{}|{}|{}",
            h.folder.trim_matches('/'),
            h.title(),
            h.target()
        );
        for (mark, more) in [(" via ", &h.jump), (" key ", &h.key_file)] {
            if !more.is_empty() {
                out.push_str(&format!("{mark}{more}"));
            }
        }
        if h.protocol == Protocol::Rdp {
            out.push_str(" rdp");
        }
        out
    };
    found.hosts.iter().map(line).collect()
}

fn read(name: &str, text: &str) -> Vec<String> {
    show(&any(name, text.as_bytes()).unwrap())
}

#[test]
fn putty_sessions_from_a_registry_file() {
    let text = "Windows Registry Editor Version 5.00\r\n\r\n\
        [HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\Sessions]\r\n\r\n\
        [HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\Sessions\\Default%20Settings]\r\n\
        \"HostName\"=\"\"\r\n\r\n\
        [HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\Sessions\\B%FCro%20web]\r\n\
        \"HostName\"=\"ops@web.example\"\r\n\"Protocol\"=\"ssh\"\r\n\"PortNumber\"=dword:000008ae\r\n\
        \"PublicKeyFile\"=\"C:\\\\keys\\\\web.ppk\"\r\n\"ProxyMethod\"=dword:00000006\r\n\
        \"ProxyHost\"=\"gate.example\"\r\n\"ProxyPort\"=dword:00000016\r\n\"ProxyUsername\"=\"me\"\r\n\
        \"ProxyPassword\"=\"hush\"\r\n\r\n\
        [HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\Sessions\\switch]\r\n\
        \"HostName\"=\"192.0.2.9\"\r\n\"Protocol\"=\"serial\"\r\n";
    let expected = ["|Büro web|ops@web.example:2222 via me@gate.example key C:\\keys\\web.ppk"];
    // The registry editor writes UTF-16.
    let wide: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let found = any("putty.reg", &[&[0xff, 0xfe], &wide[..]].concat()).unwrap();
    assert_eq!(show(&found), expected);
    assert_eq!(found.skipped, ["switch"]);
    assert!(!format!("{found:?}").contains("hush"));
}

#[test]
fn winscp_and_remote_desktop_files() {
    let text = "[Configuration]\nx=1\n[Sessions\\Work/web%20one]\nHostName=web.example\nUserName=me\n\
        Password=A35C\n[Sessions\\bucket]\nHostName=s3.example\nFSProtocol=7\n";
    let found = any("WinSCP.ini", text.as_bytes()).unwrap();
    assert_eq!(show(&found), ["Work|web one|me@web.example"]);
    assert_eq!(found.skipped, ["bucket"]);
    let text = "screen mode id:i:2\r\nfull address:s:win.example:3390\r\nusername:s:CORP\\me\r\n";
    assert_eq!(
        read("Office PC.rdp", text),
        ["|Office PC|CORP\\me@win.example:3390 rdp"]
    );
    for (line, own) in [
        ("", false),
        ("redirectclipboard:i:1", false),
        ("redirectclipboard:i:0", true),
    ] {
        let text = format!("full address:s:pc.example\r\n{line}\r\n");
        let found = any("pc.rdp", text.as_bytes()).unwrap();
        assert_eq!(found.hosts[0].own_clipboard, own, "{line}");
    }
}

#[test]
fn an_ssh_config_means_what_it_means_to_openssh() {
    let found = ssh_config(
        "Host a b\n User one\nHost gate\n HostName gate.example\nHost *.lab\n HostName %h.example\n\
         ProxyJump gate\nHost x.lab\nHost old\n ProxyCommand /usr/bin/ssh -q -p 2200 me@gate -W %h:%p\n\
         Host odd\n ProxyCommand nc -X 5 %h %p\nHost !a *\n User all\n Port 2022\n",
    );
    assert_eq!(
        show(&found),
        [
            "|a|one@a",
            "|b|one@b:2022",
            "|gate|all@gate.example:2022",
            "|x.lab|all@x.lab.example:2022 via gate",
            "|old|all@old:2022 via me@gate:2200",
            "|odd|all@odd:2022",
        ]
    );
}

#[test]
fn an_ssh_config_brings_its_ports_and_says_what_it_does_not_bring() {
    let found = ssh_config(
        "Host a\n LocalForward 8080 localhost:80\n LocalForward 127.0.0.1:5432 db.example:5432\n \
         DynamicForward 1080\n LocalForward *:9000 localhost:9000\n ForwardAgent yes\n\
         Host b\n ForwardAgent no\n ProxyCommand nc -X 5 %h %p\n",
    );
    let ports: Vec<_> = found.hosts[0]
        .ports
        .iter()
        .map(|p| (p.here, p.target()))
        .collect();
    let all = [
        (8080, "localhost:80".into()),
        (5432, "db.example:5432".into()),
        (1080, "socks".into()),
    ];
    assert_eq!(ports, all);
    assert!(found.hosts[1].ports.is_empty());
    let ignored: Vec<_> = found.ignored.into_iter().collect();
    assert_eq!(ignored, ["ForwardAgent", "LocalForward", "ProxyCommand"]);
}

#[test]
fn an_ssh_config_marks_hosts_whose_ports_it_does_not_bring() {
    let found = ssh_config(
        "Host a\n LocalForward 8080 localhost:80\n LocalForward *:9000 localhost:9000\n \
         RemoteForward 8080 localhost:22\n RemoteForward 0.0.0.0:3333 localhost:33\n\
         RemoteForward 1080\n\
         Host b\n LocalForward 8080 localhost:80\n",
    );
    let ports: Vec<_> = found.hosts[0]
        .forwards()
        .map(|p| (p.here, p.remote, p.target()))
        .collect();
    let all = [
        (8080, false, "localhost:80".into()),
        (8080, true, "localhost:22".into()),
    ];
    assert_eq!(ports, all);
    let notes = &found.hosts[0].import_notes;
    assert_eq!(
        notes[..],
        ["Not imported: LocalForward", "Not imported: RemoteForward"]
    );
    assert!(found.hosts[1].import_notes.is_empty());
    assert!(found.ignored.contains("RemoteForward"));
}

#[test]
fn an_ssh_config_brings_the_files_it_includes() {
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
    std::fs::create_dir(dir.path().join("config.d")).unwrap();
    write(
        "config",
        "Include config.d/*.conf missing\nHost last\n Port 2222\n",
    );
    write("config.d/a.conf", "Host first\n User me\n");
    // One that includes itself ends too.
    write(
        "config.d/b.conf",
        "Host second\nInclude config.d/b.conf\n User you\n",
    );
    write("config.d/c.txt", "Host never\n");
    let found = ssh_config_file(&dir.path().join("config")).unwrap();
    assert_eq!(
        show(&found),
        ["|first|me@first", "|second|you@second", "|last|last:2222"]
    );
}

#[test]
fn an_ansible_inventory() {
    let text = "localhost ansible_connection=local\nlone.example\n\
        [web]\nweb[08:10].example ansible_user=ops # three\nweb09.example ansible_port=2222\n\
        [db]\ndb-[a:b] ansible_host=\"192.0.2.5\" ansible_password=hush\n\
        [prod:children]\nweb\ndb\n[prod:vars]\nansible_user=admin\nansible_ssh_pass=hush\n\
        [all:vars]\nansible_ssh_private_key_file=~/.ssh/work\n";
    let found = any("hosts", text.as_bytes()).unwrap();
    assert_eq!(
        show(&found),
        [
            "|lone.example|lone.example key ~/.ssh/work",
            "prod/web|web08.example|ops@web08.example key ~/.ssh/work",
            "prod/web|web09.example|ops@web09.example:2222 key ~/.ssh/work",
            "prod/web|web10.example|ops@web10.example key ~/.ssh/work",
            "prod/db|db-a|admin@192.0.2.5 key ~/.ssh/work",
            "prod/db|db-b|admin@192.0.2.5 key ~/.ssh/work",
        ]
    );
    assert!(!format!("{found:?}").contains("hush"));
    // One line can't fill the memory.
    let many = any("hosts", b"[x]\na[0:9999][0:9999][0:9999]\n").unwrap();
    assert!(many.hosts.len() <= 20_000);
}

#[test]
fn a_table_from_a_spreadsheet() {
    let text = "Server;IP Address;Login;Umgebung;Passwort;Group;Type\r\n\
        web-1;192.0.2.1:2222;ops;PROD;hush;\"Work/Web; new\";\r\n\
        win;192.0.2.2;;test;;Work;RDP\r\n\r\nold;192.0.2.3;;;;;Telnet\r\npre;p.example;;preprod;;;\r\n";
    let found = any("hosts.csv", text.as_bytes()).unwrap();
    assert_eq!(
        show(&found),
        [
            "Work/Web; new|web-1|ops@192.0.2.1:2222",
            "Work|win|192.0.2.2 rdp",
            "|pre|p.example"
        ]
    );
    let mut library = Library::default();
    for host in found.hosts.clone() {
        library.bring(host);
    }
    let tags: Vec<&str> = library.hosts().iter().map(|h| h.tag.as_str()).collect();
    assert_eq!(tags, ["prod", "test", "test"]);
    assert_eq!(found.skipped, ["old"]);
    assert!(!format!("{found:?}").contains("hush"));
}

#[test]
fn a_plain_list_but_not_any_text() {
    assert_eq!(
        read("list.txt", "# mine\nme@a.example:2222\n192.0.2.7  nas\n"),
        ["|a.example|me@a.example:2222", "|nas|192.0.2.7"]
    );
    for text in [
        "Dear reader, this is a letter and not a list of hosts at all.\n",
        "",
        "<html><body>x</body></html>",
        "<a",
        "[section]\n",
    ] {
        assert!(any("x", text.as_bytes()).is_err(), "{text}");
    }
    assert!(any("x", &[0xff, 0x00, 0x13, 0x80]).is_err());
}

#[test]
fn what_is_exported_comes_back() {
    let mut library = Library::default();
    for (name, address, folder) in [("a, \"b\"", "a.example", "X/Y"), ("=cmd()", "::1", "")] {
        library.put(Host {
            name: name.into(),
            address: address.into(),
            folder: folder.into(),
            user: "me".into(),
            tag: "Internal".into(),
            jump: "gate".into(),
            ..Host::default()
        });
    }
    let text = export(&library);
    assert!(!text.contains(",=") && !text.contains("\n="), "{text}");
    let mut back = Library::default();
    for host in table(&text).unwrap().hosts {
        back.bring(host);
    }
    assert_eq!(back, library);
}

#[test]
fn serial_hosts_survive_a_table() {
    let mut library = Library::default();
    let expected_board = SerialSettings {
        port: "/dev/ttyUSB0".into(),
        speed: 921600,
        data_bits: DataBits::Seven,
        stop_bits: StopBits::Two,
        parity: Parity::Even,
        flow_control: FlowControl::RtsCts,
        receive_newline: ReceiveNewline::Lf,
        send_newline: SendNewline::Cr,
        local_echo: false,
        sysfs_only: true,
    };
    library.put(Host {
        name: "Board".into(),
        folder: "Embedded".into(),
        protocol: Protocol::Serial,
        serial: Some(expected_board.clone()),
        ..Host::default()
    });
    library.put(Host {
        name: "Plain".into(),
        protocol: Protocol::Serial,
        serial: Some(SerialSettings {
            port: "COM4".into(),
            ..SerialSettings::default()
        }),
        ..Host::default()
    });
    let text = export(&library);
    assert!(text.contains("serial"), "{text}");
    let found = table(&text).unwrap();
    assert!(found.skipped.is_empty());
    assert_eq!(found.hosts.len(), 2);
    let back = found.hosts.iter().find(|h| h.title() == "Board").unwrap();
    assert_eq!(back.protocol, Protocol::Serial);
    assert_eq!(back.folder, "Embedded");
    // Compare the entire SerialSettings struct (including sysfs_only).
    assert_eq!(back.serial.as_ref().unwrap(), &expected_board);

    let plain = found.hosts.iter().find(|h| h.title() == "Plain").unwrap();
    assert_eq!(
        plain.serial.as_ref().unwrap(),
        &SerialSettings {
            port: "COM4".into(),
            ..SerialSettings::default()
        }
    );

    // Friendly column aliases (`serial port`, `baudrate`) are also accepted.
    let friendly = "name,serial port,baudrate,protocol,parity,flow control,sysfs only\n\
        Sensor,COM9,57600,serial,Odd,xon-xoff,yes\n";
    let parsed = table(friendly).unwrap();
    assert!(parsed.skipped.is_empty());
    assert_eq!(parsed.hosts.len(), 1);
    assert_eq!(
        parsed.hosts[0].serial.as_ref().unwrap(),
        &SerialSettings {
            port: "COM9".into(),
            speed: 57600,
            parity: Parity::Odd,
            flow_control: FlowControl::XonXoff,
            sysfs_only: true,
            ..SerialSettings::default()
        }
    );

    // Invalid non-empty serial parameters are skipped with diagnostics instead of silently defaulting.
    let broken = "name,address,port,protocol,data bits,stop bits,parity,flow control,receive newline,send newline,local echo,sysfs only\n\
        BadSpeed,COM3,typo,serial,,,,,,,,\n\
        BadParity,COM4,115200,serial,,,BAD,,,,,\n\
        BadFlow,COM5,115200,serial,,,,BAD,,,,\n\
        BadEcho,COM6,115200,serial,,,,,,,maybe,\n\
        BadSysfs,COM7,115200,serial,,,,,,,,maybe\n\
        Good,COM8,,serial,,,,,,,,\n";
    let checked = table(broken).unwrap();
    assert_eq!(checked.hosts.len(), 1);
    assert_eq!(checked.hosts[0].title(), "Good");
    assert_eq!(checked.skipped.len(), 5);
    assert!(checked.skipped[0].contains("BadSpeed") && checked.skipped[0].contains("line 2"));
    assert!(checked.skipped[1].contains("BadParity") && checked.skipped[1].contains("parity=BAD"));
    assert!(
        checked.skipped[2].contains("BadFlow") && checked.skipped[2].contains("flow control=BAD")
    );
    assert!(
        checked.skipped[3].contains("BadEcho") && checked.skipped[3].contains("local echo=maybe")
    );
    assert!(
        checked.skipped[4].contains("BadSysfs") && checked.skipped[4].contains("sysfs only=maybe")
    );

    // A serial row with an empty address keeps its name and an empty port, rather than turning the
    // name into a device path; exporting a serial host with `serial: None` fills default settings.
    let mut sparse = Library::default();
    sparse.put(Host {
        name: "Unassigned".into(),
        protocol: Protocol::Serial,
        serial: None,
        ..Host::default()
    });
    let csv = export(&sparse);
    let back = table(&csv).unwrap();
    assert_eq!(back.hosts.len(), 1);
    assert_eq!(back.hosts[0].name, "Unassigned");
    assert_eq!(back.hosts[0].serial.as_ref().unwrap().port, "");
    assert_eq!(back.hosts[0].serial.as_ref().unwrap().speed, 115200);
}

#[test]
fn sessions_kept_as_xml() {
    let crt = r#"<?xml version="1.0" encoding="UTF-8"?><VanDyke version="3.0">
        <key name="Other"/><key name="Sessions"><key name="Default"><dword name="Is Session">1</dword></key>
        <key name="Work"><key name="web"><dword name="Is Session">1</dword>
        <string name="Protocol Name">SSH2</string><string name="Hostname">web.example</string>
        <string name="Username">ops</string><dword name="[SSH2] Port">2222</dword>
        <string name="Password V2">02:hush</string><string name="Firewall Name">Session:Work/gate</string>
        </key><key name="tty"><dword name="Is Session">1</dword><string name="Protocol Name">Serial</string>
        </key></key></key></VanDyke>"#;
    let found = any("crt.xml", crt.as_bytes()).unwrap();
    assert_eq!(show(&found), ["Work|web|ops@web.example:2222 via gate"]);
    assert_eq!(found.skipped, ["tty"]);
    assert!(!format!("{found:?}").contains("hush"));

    let ng = r#"<mrng:Connections xmlns:mrng="http://mremoteng.org" FullFileEncryption="false">
        <Node Name="Web/DMZ" Type="Container"><Node Name="w" Type="Connection" Hostname="w.example"
        Protocol="SSH2" Port="22" Username="me" Password="hush"/><Node Name="d" Type="Connection"
        Hostname="d.example" Protocol="RDP" Port="3389" Username="me" Domain="CORP"/></Node>
        </mrng:Connections>"#;
    assert_eq!(
        read("confCons.xml", ng),
        ["Web-DMZ|w|me@w.example", "Web-DMZ|d|CORP\\me@d.example rdp"]
    );
    let locked = r#"<Connections FullFileEncryption="true">x</Connections>"#;
    assert_eq!(any("c.xml", locked.as_bytes()).unwrap().locked, 1);

    let rdg = r#"<RDCMan programVersion="2.93"><file><properties><name>Office</name></properties>
        <group><properties><name>DC</name></properties><server><properties><displayName>One</displayName>
        <name>dc1.example</name></properties><logonCredentials><userName>adm</userName>
        <domain>CORP</domain><password>hush</password></logonCredentials></server></group>
        <server><properties><name>dc2.example</name></properties></server></file></RDCMan>"#;
    assert_eq!(
        read("x.rdg", rdg),
        [
            "Office/DC|One|CORP\\adm@dc1.example rdp",
            "Office|dc2.example|dc2.example rdp"
        ]
    );
    // An entity that grows is not read at all.
    let bomb = r#"<!DOCTYPE a [<!ENTITY b "bbbbbbbbbb">]><VanDyke>&b;</VanDyke>"#;
    assert!(any("x.xml", bomb.as_bytes()).is_err());
}

#[test]
fn mobaxterm_in_other_letters_and_through_several_gates() {
    // "Сервер" in the letters of a Russian Windows.
    let mut file = b"[Bookmarks]\nSubRep=\n".to_vec();
    file.extend([0xd1, 0xe5, 0xf0, 0xe2, 0xe5, 0xf0]);
    file.extend(b"= #109#0%192.0.2.1%22%%%-1%-1%%a.example__PIPE__b.example%22__PIPE__2222%one__PIPE__two%0#x\n");
    let found = any("MobaXterm.ini", &file).unwrap();
    assert_eq!(
        show(&found),
        ["|Сервер|192.0.2.1 via one@a.example, two@b.example:2222"]
    );
}

#[test]
fn a_key_file_on_another_computer_is_left_out() {
    let text = r"name,address,key
a,a.example,\\evil.example\s\id
b,b.example,//evil.example/s/id
c,c.example,~//evil.example/s/id
d,d.example,\??\UNC\evil.example\s\id
e,e.example,~/.ssh/id_ed25519
f,f.example,C:\keys\id
";
    let found = any("hosts.csv", text.as_bytes()).unwrap();
    let keys: Vec<_> = found.hosts.iter().map(|h| h.key_file.as_str()).collect();
    assert_eq!(keys, ["", "", "", "", "~/.ssh/id_ed25519", r"C:\keys\id"]);
    assert_eq!(found.keys_elsewhere, 4);
}

#[test]
fn a_long_ssh_config_is_read_at_once_and_in_any_letters() {
    const HOSTS: usize = 1000;
    let dir = tempfile::tempdir().unwrap();
    let mut text = b"# caf\xe9\n".to_vec();
    let mut patterns = Vec::new();
    for n in 0..HOSTS {
        text.extend(format!("Host h{n}\n HostName h{n}.example\nHost h{n}*\n User u\n").bytes());
        patterns.extend([format!("h{n}"), format!("h{n}*")]);
    }
    let path = dir.path().join("config");
    std::fs::write(&path, text).unwrap();
    // The best of three, as other tests run at the same time.
    let best = |work: &dyn Fn()| {
        let once = |_| {
            let begin = std::time::Instant::now();
            work();
            begin.elapsed()
        };
        (0..3).map(once).min().unwrap()
    };
    let read = best(&|| assert_eq!(ssh_config_file(&path).unwrap().hosts.len(), HOSTS));
    // Each host once went through all of them for each setting. Going through them once is the least
    // it takes, so that is the measure, and not seconds: some computers are slow.
    let least = best(&|| {
        for name in patterns.iter().step_by(2) {
            let fits = |p: &&String| {
                p.find(['*', '?'])
                    .map_or(*p == name, |at| name.starts_with(&p[..at]))
            };
            assert!(patterns.iter().filter(fits).count() >= 2);
        }
    });
    println!("{read:?}, and {least:?} at least");
    assert!(read < least * 5 / 2, "{read:?}, and {least:?} at least");
}

// Made up after what other importers read: there was no real export to test with.
#[test]
fn a_remote_desktop_manager_export() {
    let text = r#"<?xml version="1.0" encoding="utf-8"?>
<RDMExport><Connections>
  <Connection><ConnectionType>Group</ConnectionType><Group>Work\Linux</Group><Name>Linux</Name></Connection>
  <Connection><ConnectionType>Credential</ConnectionType><ID>C-1</ID><Name>admins</Name>
    <Credentials><UserName>ann</UserName><Domain>CORP</Domain><Password>hush-1</Password></Credentials></Connection>
  <Connection><ConnectionType>SSHShell</ConnectionType><ID>g1</ID><Name>gate</Name><Group>Work</Group>
    <Terminal><Host>gate.example</Host><HostPort>22</HostPort><Username>jo</Username></Terminal></Connection>
  <Connection><ConnectionType>SSHShell</ConnectionType><Name>web</Name><Group>Work\Linux/Unix</Group>
    <Terminal><Host>web.example</Host><HostPort>2222</HostPort><Password>hush-2</Password>
      <SafePassword>hush-3</SafePassword><PrivateKeyFileName>C:\keys\id</PrivateKeyFileName>
      <UseSSHGateway>true</UseSSHGateway><LinkedSSHGateway>G1</LinkedSSHGateway></Terminal></Connection>
  <Connection><ConnectionType>SSHShell</ConnectionType><Name>deep</Name>
    <Terminal><Host>deep.example</Host><UseSSHGateway>true</UseSSHGateway><LinkedSSHGateway>g2</LinkedSSHGateway></Terminal></Connection>
  <Connection><ConnectionType>SSHShell</ConnectionType><ID>g2</ID><Name>inner</Name>
    <Terminal><Host>inner.example</Host><UseSSHGateway>true</UseSSHGateway><LinkedSSHGateway>g1</LinkedSSHGateway></Terminal></Connection>
  <Connection><ConnectionType>SSHShell</ConnectionType><ID>g3</ID><Name>loop</Name>
    <Terminal><Host>loop.example</Host><UseSSHGateway>true</UseSSHGateway><LinkedSSHGateway>g3</LinkedSSHGateway></Terminal></Connection>
  <Connection><ConnectionType>SSHShell</ConnectionType><Name>lost</Name>
    <Terminal><Host>lost.example</Host><PrivateKeyFileName>\\evil\share\id</PrivateKeyFileName>
      <UseSSHGateway>true</UseSSHGateway><LinkedSSHGateway>nowhere</LinkedSSHGateway></Terminal></Connection>
  <Connection><ConnectionType>RDPConfigured</ConnectionType><Name>dc</Name><Url>dc.example:3390</Url>
    <CredentialConnectionID>c-1</CredentialConnectionID></Connection>
  <Connection><ConnectionType>VNC</ConnectionType><Name>kiosk</Name><VNC><Host>kiosk.example</Host><Port>0</Port></VNC></Connection>
  <Connection><ConnectionType>WebBrowser</ConnectionType><Name>portal</Name><Url>https://x.example</Url></Connection>
  <Connection><ConnectionType>SSHShell</ConnectionType><Name>empty</Name></Connection>
</Connections></RDMExport>"#;
    let found = any("vault.rdm", text.as_bytes()).unwrap();
    assert_eq!(
        show(&found),
        [
            "Work|gate|jo@gate.example",
            r"Work/Linux-Unix|web|web.example:2222 via jo@gate.example key C:\keys\id",
            "|deep|deep.example via jo@gate.example, inner.example",
            "|inner|inner.example via jo@gate.example",
            "|loop|loop.example",
            "|lost|lost.example",
            r"|dc|CORP\ann@dc.example:3390 rdp",
            "|kiosk|kiosk.example",
        ]
    );
    assert_eq!(found.skipped, ["portal", "empty"]);
    assert_eq!(found.keys_elsewhere, 1);
    assert!(found.ignored.contains("the SSH gateway"));
    assert!(!format!("{found:?}").contains("hush"));
    // The other root it is written with, which mRemoteNG's must not be taken for.
    let one = "<Connection><ConnectionType>RDPConfigured</ConnectionType><Url>a.example</Url></Connection>";
    for root in ["ArrayOfConnection", "Connections"] {
        assert_eq!(
            read("x.xml", &format!("<{root}>{one}</{root}>")),
            ["|a.example|a.example rdp"]
        );
    }
}

#[test]
fn a_remote_desktop_manager_table() {
    let text = "Host,Name,ConnectionType,Group,Username,Domain,Password\n\
        ,Servers,Group,Work,,,\n\
        web.example,web,SSHShell,Work\\Linux,ann,CORP,hush\n\
        dc.example,dc,RDPConfigured,Work,ann,CORP,hush\n\
        ,admins,Credential,Work,ann,,hush\n";
    let found = any("hosts.csv", text.as_bytes()).unwrap();
    assert_eq!(
        show(&found),
        [
            "Work/Linux|web|ann@web.example",
            r"Work|dc|CORP\ann@dc.example rdp",
        ]
    );
    assert!(found.skipped.is_empty());
}

#[test]
fn remote_desktop_manager_files_that_can_not_be_read() {
    let message = |name: &str, bytes: &[u8]| any(name, bytes).unwrap_err();
    for (name, bytes) in [
        ("vault.rdm", &b"mZq3xJ0b9w=="[..]),
        ("vault.rdm", b"<RDMExport><Data>mZq3</Data></RDMExport>"),
    ] {
        assert!(message(name, bytes).contains("without password"));
    }
    assert!(message("v.json", br#"{"Connections":[{"ConnectionType":77}]}"#).contains("JSON"));
    assert!(message("v.zip", b"PK\x03\x04junk").contains("Zip"));
    assert!(message("v.rdm", b"<RDMExport><Connections><Connection>").contains("is damaged"));
    // Entities would let a small file grow huge, and deep nesting could end the program.
    let bomb = r#"<!DOCTYPE a [<!ENTITY b "bbbbbbbbbb">]><RDMExport>&b;</RDMExport>"#;
    assert!(message("v.rdm", bomb.as_bytes()).contains("is damaged"));
    let deep = format!(
        "<RDMExport>{}{}</RDMExport>",
        "<a>".repeat(200_000),
        "</a>".repeat(200_000)
    );
    any("v.rdm", deep.as_bytes()).unwrap_err();
}
