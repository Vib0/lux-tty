use tty_core::{Finds, Guest, GuestKind, Host, HostId, Library, read_look};

const PROXMOX: &str = r#"Welcome!
==look 1

==system
PRETTY_NAME="Debian GNU/Linux 13 (trixie)"
NAME="Debian GNU/Linux"
VERSION_ID="13"
ID=debian

==end 0

==node
pve1.lan

==end 0

==proxmox
pve-manager/9.1.6/71482d1833ded40a (running kernel: 6.17.2-1-pve)

==end 0

==guests
[{"id":"lxc/110","name":"build","node":"pve1","status":"stopped","type":"lxc","vmid":110,"template":0},
{"id":"lxc/102","name":"cloud","node":"pve1","status":"running","type":"lxc","vmid":102},
{"id":"qemu/200","name":"win","node":"pve1","status":"running","type":"qemu","vmid":200},
{"id":"qemu/201","name":"router","node":"pve1","status":"running","type":"qemu","vmid":201},
{"id":"lxc/300","name":"far","node":"pve2","status":"running","type":"lxc","vmid":300},
{"id":"qemu/900","name":"mould","node":"pve1","status":"stopped","type":"qemu","vmid":900,"template":1},
{"id":"lxc/x","name":"bad","node":"pve1","status":"running","type":"lxc","vmid":"1; reboot"}]
==end 0

==config /etc/pve/lxc/102.conf
ostype: debian

==end 0

==config /etc/pve/qemu-server/200.conf
ostype: win11

==end 0

==config /etc/pve/qemu-server/201.conf
ostype: l26
serial0: socket

==end 0
==done
"#;

fn look(parts: &str) -> String {
    format!("==look 1\n{parts}\n==done\n")
}

#[test]
fn proxmox_guests_are_listed_by_number() {
    let found = read_look(PROXMOX).unwrap();
    assert_eq!(found.system, "Proxmox 9.1.6");
    assert_eq!(
        found.system_name,
        "Proxmox VE 9.1.6 on Debian GNU/Linux 13 (trixie)"
    );
    let line = |g: &Guest| format!("{} {} {} {}", g.id(), g.name, g.about, g.running);
    assert_eq!(
        found.guests.iter().map(line).collect::<Vec<_>>(),
        [
            "102 cloud Debian true",
            "110 build  false",
            "200 win Windows 11, 2022 or 2025 true",
            "201 router Linux true",
            "300 far  true",
        ]
    );
    let command = |at: usize| found.guests[at].command("7-1");
    let signs_in = "/usr/sbin/pct exec 102 -- env TERM=xterm-256color su -l root";
    assert_eq!(command(0).unwrap(), signs_in);
    assert!(command(2).unwrap_err().contains("no serial console"));
    assert_eq!(command(3).unwrap(), "/usr/sbin/qm terminal 201");
    assert!(command(4).unwrap_err().contains("pve2"));
}

#[test]
fn containers_are_listed_and_strange_ones_left_out() {
    let text = look(
        "==podman\n\
         0123456789ab|web|docker.io/library/nginx:1.29|Up 3 hours\n\
         1123456789ab|old\u{202e}\u{1b}[31m|quay.io/old|Exited (0) 2 days ago\n\
         2123456789ab|3-infra|localhost/podman-pause:5.4|Up 3 hours\n\
         $(reboot)|evil|x|Up\n\
         0123456789ab; reboot|evil|x|Up\n\
         warning: something else\n\
         ==end 0\n\
         ==docker\n==end 1",
    );
    let found = read_look(&text).unwrap();
    let names: Vec<_> = found
        .guests
        .iter()
        .map(|g| (g.name.as_str(), g.running))
        .collect();
    assert_eq!(names, [("old[31m", false), ("web", true)]);
    let command = found.guests[1].command("7-1").unwrap();
    assert!(command.starts_with("podman exec -it "), "{command}");
    assert!(command.contains(" -e LUX_TERMINAL=7-1 "), "{command}");
    assert_eq!(found.refused, ["Docker"]);
}

#[test]
fn systems_have_short_names() {
    for (name, id, version, short) in [
        ("Red Hat Enterprise Linux", "rhel", "9.4", "RHEL 9.4"),
        ("Rocky Linux", "rocky", "9.5", "Rocky 9.5"),
        ("Debian GNU/Linux", "debian", "12", "Debian 12"),
        ("Ubuntu", "ubuntu", "24.04", "Ubuntu 24.04"),
        ("Arch Linux", "arch", "", "Arch"),
    ] {
        let text = look(&format!(
            "==system\nNAME=\"{name}\"\nID=\"{id}\"\nVERSION_ID=\"{version}\"\n==end 0"
        ));
        assert_eq!(read_look(&text).unwrap().system, short);
    }
}

#[test]
fn half_an_answer_is_none() {
    assert_eq!(read_look("'sh' is not recognized as a command"), None);
    let cut = PROXMOX.find("==config").unwrap();
    assert_eq!(read_look(&PROXMOX[..cut]), None);
}

#[test]
fn an_id_changed_in_the_file_is_not_run() {
    let text = "kind = \"podman\"\nid = \"x; reboot\"\nname = \"web\"";
    let guest: Guest = toml::from_str(text).unwrap();
    assert_eq!(guest.kind, GuestKind::Podman);
    assert!(guest.command("7-1").is_err());
}

#[test]
fn finds_belong_to_the_address_they_were_made_at() {
    let mut host = Host {
        id: HostId(4),
        address: "pve1.lan".into(),
        ..Host::default()
    };
    let mut finds = Finds::default();
    finds.put(&host, read_look(PROXMOX).unwrap());
    finds.toggle(host.id);
    finds.put(&host, read_look(PROXMOX).unwrap());
    assert!(finds.of(&host).unwrap().closed);
    let saved: Finds = toml::from_str(&toml::to_string_pretty(&finds).unwrap()).unwrap();
    let again = saved.of(&host).unwrap();
    assert!(!again.fresh);
    assert_eq!(again.guests, finds.of(&host).unwrap().guests);
    host.address = "pve2.lan".into();
    assert_eq!(finds.of(&host), None);
}

#[test]
fn what_is_typed_in_a_container_stays_with_its_number_or_name() {
    let found = |json: &str| {
        let text = format!("==look 1\n==docker\n{json}\n==end 0\n==done\n");
        read_look(&text).unwrap().guests.remove(0)
    };
    let web = found("0123456789ab|web|nginx|Up 2 days");
    let mut host = Host {
        address: "pve".into(),
        ..Host::default()
    };
    host.set_start_in(&web, " cd /srv && echo 'a \"b\"' ");
    // Made again, it has another id and the same name.
    let again = found("ba9876543210|web|nginx|Exited (0)");
    assert_eq!(host.start_in(&again), "cd /srv && echo 'a \"b\"'");
    assert_eq!(host.start_in(&found("0123456789ab|db|nginx|Up")), "");
    // It is typed, never part of a command for the host.
    assert!(!web.command("").unwrap().contains("srv"));

    let mut library = Library::default();
    library.put(host.clone());
    let text = toml::to_string(&library).unwrap();
    assert!(text.contains("[[host.container]]"), "{text}");
    let back: Library = toml::from_str(&text).unwrap();
    assert_eq!(back.hosts()[0].containers, host.containers);

    let by_hand = "[[host]]\naddress = \"pve\"\n[[host.container]]\nkind = \"lxc\"\nguest = 102\nstart = \"htop\"\n";
    let back: Library = toml::from_str(by_hand).unwrap();
    assert_eq!(back.hosts()[0].containers[0].guest, "102");
    host.set_start_in(&again, "");
    assert!(host.containers.is_empty());
}

#[test]
fn nothing_is_typed_at_the_login_of_a_vm() {
    let json = r#"[{"type":"qemu","vmid":200,"name":"win","node":"pve","status":"running"}]"#;
    let text = format!("==look 1\n==node\npve\n==end 0\n==guests\n{json}\n==end 0\n==done\n");
    let vm = read_look(&text).unwrap().guests.remove(0);
    let by_hand = "[[host]]\naddress = \"pve\"\n[[host.container]]\nkind = \"vm\"\nguest = 200\nstart = \"root\"\n";
    let library: Library = toml::from_str(by_hand).unwrap();
    assert_eq!(library.hosts()[0].start_in(&vm), "");
}
