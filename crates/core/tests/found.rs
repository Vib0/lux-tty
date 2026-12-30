use tty_core::{
    Finds, Guest, GuestKind, Host, HostId, Library, Lxc, Mux, look_without, read_look,
    read_sessions,
};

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

/// With 24-bit colours where tmux can be told of them.
const ATTACH: &str = "/bin/sh -c 'tmux -T RGB -V >/dev/null 2>&1 && \
    exec tmux -u -T RGB attach-session -t \"$1\"; exec tmux -u attach-session -t \"$1\"' sh";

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
    finds.put(&host, read_look(PROXMOX).unwrap(), &[]);
    finds.toggle(host.id);
    finds.put(&host, read_look(PROXMOX).unwrap(), &[]);
    assert!(finds.of(&host).unwrap().closed);
    let saved: Finds = toml::from_str(&toml::to_string_pretty(&finds).unwrap()).unwrap();
    let again = saved.of(&host).unwrap();
    assert!(!again.fresh);
    assert_eq!(again.guests, finds.of(&host).unwrap().guests);
    let lookup = saved.indexed();
    assert_eq!(lookup(&host), Some(again));
    host.address = "pve2.lan".into();
    assert_eq!(finds.of(&host), None);
    assert_eq!(lookup(&host), None);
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

#[test]
fn reads_sessions_with_odd_names() {
    let text = "==look 1\n==tmux\n$0 my \"work\" 'it' ;$(x)\n$12 a\u{202e}b\u{7}\n$3 \n\
                @4 window\n$x bad\n$5; bad\nno server\n==end 0\n==herdr\n\
                {\"sessions\":[{\"name\":\"api\",\"running\":true},{\"name\":\"old\",\"running\":false},\
                {\"name\":\"a b\"},{\"name\":\"$(x)\"},{\"name\":\"-rf\"},{\"name\":\"a'b\"},\
                {\"name\":\"a\\nb\"},{\"name\":7},3]}\n==end 0\n==done\n";
    let found = read_look(text).unwrap();
    let names: Vec<_> = found
        .sessions
        .iter()
        .map(|s| (s.mux, s.id(), s.name.as_str()))
        .collect();
    assert_eq!(
        names,
        [
            (Mux::Tmux, "$3", "$3"),
            (Mux::Tmux, "$12", "ab"),
            (Mux::Tmux, "$0", "my \"work\" 'it' ;$(x)"),
            (Mux::Herdr, "api", "api"),
        ]
    );
    assert_eq!(
        found.sessions[2].command().unwrap(),
        format!("{ATTACH} '$0'")
    );
    assert_eq!(
        found.sessions[3].command().unwrap(),
        "/bin/sh -c 'PATH=\"$PATH:$HOME/.local/bin\"; exec herdr session attach api'"
    );
}

const SCREENS: &str = "There are screens on:\r\n\t30387.pts-0.web\t(12/28/26 19:55:43)\t(Attached)\r\n\
                       \t30374.a b;$(x)\u{202e}\t(Detached)\r\n\t1.\t(Multi, detached)\r\n\
                       \t44.gone\t(Dead ???)\r\n\t45.far\t(Remote or dead)\r\n\t-5.x\t(Detached)\r\n\
                       \t1234567890.x\t(Detached)\r\n\tno.number\t(Detached)\r\n\
                       Remove dead screens with 'screen -wipe'.\r\n8 Sockets in /run/screen/S-me.\r\n";

fn screens(code: u32, said: &str) -> String {
    format!("==look 1\n\n==screen\n{said}\n==end {code}\n==done\n")
}

#[test]
fn reads_the_list_of_screen_whatever_its_exit_code() {
    for code in [0, 1, 9] {
        let found = read_look(&screens(code, SCREENS)).unwrap();
        let list: Vec<_> = found
            .sessions
            .iter()
            .map(|s| (s.id(), s.name.as_str()))
            .collect();
        let expected = [("1", "1"), ("30374", "a b;$(x)"), ("30387", "pts-0.web")];
        assert_eq!(list, expected);
        assert_eq!(found.sessions[1].command().unwrap(), "screen -U -x 30374.");
    }
    let none = screens(1, "No Sockets found in /run/screen/S-me.\r\n");
    let none = read_sessions(&none).unwrap();
    assert!(none.list.is_empty() && none.has_program);
}

#[test]
fn a_failed_look_keeps_the_sessions_and_an_empty_one_does_not() {
    let host = Host::parse_target("me@one.example").unwrap();
    const TMUX: &str = "$1 work\n==end 0";
    const SCREEN: &str = "1 Socket in x.\n\t7.log\t(Detached)\n==end 0";
    let part = |name: &str, code: u32, body: &str| {
        let both = format!("==look 1\n==tmux\n{TMUX}\n==screen\n{SCREEN}\n==done\n");
        let changed = if name == "tmux" { TMUX } else { SCREEN };
        both.replace(changed, &format!("{body}\n==end {code}"))
    };
    let both = part("tmux", 0, "$1 work");
    // Which are left after a second look that said this.
    let after = |text: &str| {
        let mut finds = Finds::default();
        assert!(finds.put_sessions(&host, read_sessions(&both).unwrap()));
        assert!(!finds.put_sessions(&host, read_sessions(&both).unwrap()));
        let mut whole = finds.clone();
        finds.put_sessions(&host, read_sessions(text).unwrap());
        whole.put(&host, read_look(text).unwrap(), &[]);
        let names = |f: &Finds| -> Vec<String> {
            let sessions = &f.of(&host).unwrap().sessions;
            sessions.iter().map(|s| s.name.clone()).collect()
        };
        assert_eq!(names(&finds), names(&whole));
        names(&finds).join(" ")
    };
    assert_eq!(after(&both), "work log");
    // Without a server tmux says so and fails, which is an answer.
    assert_eq!(after(&part("tmux", 1, "")), "log");
    assert_eq!(after(&part("tmux", 124, "")), "work log");
    assert_eq!(after(&part("screen", 124, "")), "work log");
    let refused = "Directory '/run/screen' must have mode 777.";
    assert_eq!(after(&part("screen", 1, refused)), "work log");
    let none = "No Sockets found in /run/screen/S-me.";
    assert_eq!(after(&part("screen", 1, none)), "work");
    // Uninstalled.
    assert_eq!(after("==look 1\n==done\n"), "");
    assert!(read_sessions(&both.replace("==done", "")).is_none());
}

#[test]
fn a_look_at_sessions_leaves_all_else_and_the_other_way_round() {
    let host = Host::parse_target("me@one.example").unwrap();
    let mut finds = Finds::default();
    finds.put(&host, read_look(PROXMOX).unwrap(), &[]);
    let guests = finds.of(&host).unwrap().guests.clone();
    let text = look("==tmux\n$1 work\n==end 0\n");
    finds.put_sessions(&host, read_sessions(&text).unwrap());
    let found = finds.of(&host).unwrap();
    assert_eq!((&found.guests, found.sessions.len()), (&guests, 1));
    // Refused before and not asked again: what it is called stays, and so does the refusal.
    let system = found.system.clone();
    let skipped = ["Proxmox".to_owned()];
    finds.put(&host, read_look(&look("")).unwrap(), &skipped);
    let found = finds.of(&host).unwrap();
    assert_eq!((&found.system, &found.refused[..]), (&system, &skipped[..]));

    let docker = |code: u32, body: &str| {
        let text = look(&format!("==docker\n{body}\n==end {code}\n"));
        read_look(&text).unwrap()
    };
    let runs = "0123456789ab|shop-db|postgres:18|Up 3 days";
    assert!(finds.put(&host, docker(0, runs), &[]));
    assert!(!finds.put(&host, docker(0, runs), &[]));
    // Too slow is not the same as none.
    assert!(!finds.put(&host, docker(124, ""), &[]));
    assert_eq!(finds.of(&host).unwrap().guests.len(), 1);
    assert!(finds.put(&host, docker(0, &runs.replace("Up", "Exited (0)")), &[]));
    assert!(!finds.of(&host).unwrap().guests[0].running);
    assert!(finds.put(&host, docker(1, ""), &[]));
    assert!(finds.of(&host).unwrap().guests.is_empty());
}

#[test]
fn programs_are_skipped_only_by_their_names() {
    let names = ["Docker", "x'; rm -rf /", "Podman"].map(str::to_owned);
    let script = look_without(&names);
    assert!(script.starts_with("skip='Docker Podman'\n{\n"));
}

/// Runs a script with a `docker` that only writes down that it was called.
#[cfg(unix)]
#[test]
fn a_program_that_refused_is_not_called() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    let dir = std::env::temp_dir().join(format!("lux-docker-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let program = dir.join("docker");
    let calls = dir.join("calls");
    let text = format!("#!/bin/sh\necho \"$1\" >> {}\nexit 1\n", calls.display());
    std::fs::write(&program, text).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let run = |script: &str| {
        let path = format!("{}:/usr/bin:/bin", dir.display());
        let mut command = Command::new("/bin/sh");
        let out = command.args(["-c", script]).env("PATH", path).output();
        String::from_utf8_lossy(&out.unwrap().stdout).into_owned()
    };
    let first = read_look(&run(&look_without(&[]))).unwrap();
    assert_eq!(first.refused, ["Docker"]);
    let count = || std::fs::read_to_string(&calls).unwrap().lines().count();
    let before = count();
    assert!(before > 0);
    read_look(&run(&look_without(&first.refused))).unwrap();
    read_sessions(&run(tty_core::LOOK_AT_SESSIONS)).unwrap();
    assert_eq!(count(), before);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn no_sessions_without_a_server_and_not_too_many() {
    let none = read_look("==look 1\n==tmux\n\n==end 1\n==herdr\nhuh\n==end 0\n==done\n").unwrap();
    assert!(none.sessions.is_empty() && none.refused.is_empty());
    let lines: String = (0..80).map(|n| format!("${n} s{n}\n")).collect();
    let many = read_look(&format!("==look 1\n==tmux\n{lines}==end 0\n==done\n")).unwrap();
    assert_eq!(many.sessions.len(), 50);
}

#[cfg(unix)]
#[test]
fn lists_the_sessions_of_a_real_tmux() {
    use std::process::Command;

    if Command::new("tmux").arg("-V").output().is_err() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("lux-tmux-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // Its own server, so that the sessions of whoever runs this are left alone.
    let run = |program: &str, args: &[&str]| {
        let mut command = Command::new(program);
        command
            .args(args)
            .env("TMUX_TMPDIR", &dir)
            .env_remove("TMUX");
        command.output().unwrap()
    };
    let before = read_look(&String::from_utf8_lossy(
        &run("/bin/sh", &["-c", tty_core::LOOK]).stdout,
    ));
    let started = run("tmux", &["has-session"]).status.success();
    let name = "né 'q' \"d\" ;$(x)\n==done";
    let made = run("tmux", &["new-session", "-d", "-s", name, "sleep 60"]);
    let after = read_look(&String::from_utf8_lossy(
        &run("/bin/sh", &["-c", tty_core::LOOK]).stdout,
    ));
    run("tmux", &["kill-server"]);
    std::fs::remove_dir_all(&dir).ok();

    assert!(before.unwrap().sessions.is_empty());
    assert!(!started, "looking started a server");
    assert!(made.status.success());
    let sessions = after.unwrap().sessions;
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].id(), "$0");
    assert!(
        sessions[0].name.starts_with("né 'q' \"d\" ;$(x)"),
        "{:?}",
        sessions[0].name
    );
}

#[cfg(unix)]
#[test]
fn lists_the_sessions_of_a_real_screen() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    if Command::new("screen").arg("-v").output().is_err() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("lux-screen-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let run = |program: &str, args: &[&str]| {
        let mut command = Command::new(program);
        command.args(args).env("SCREENDIR", &dir).env_remove("STY");
        command.output().unwrap()
    };
    let look = || {
        let said = run("/bin/sh", &["-c", tty_core::LOOK_AT_SESSIONS]).stdout;
        read_sessions(&String::from_utf8_lossy(&said)).unwrap()
    };
    let before = look();
    run("screen", &["-dmS", "né 'q' ;$(x)", "sleep", "60"]);
    let after = look();
    for session in &after.list {
        run("screen", &["-S", session.id(), "-X", "quit"]);
    }
    std::fs::remove_dir_all(&dir).ok();
    assert!(before.list.is_empty() && before.has_program);
    assert_eq!(after.list.len(), 1);
    assert_eq!(after.list[0].name, "né 'q' ;$(x)");
}

const ROOTS: &str = "==podman\n0123456789ba|web|caddy|Up 6 days\n$(reboot)|evil|x|Up\n==end 0\n\
                     ==docker\n0123456789ab|db|postgres|Up 3 days\n==end 0\n\
                     ==guests\n[{\"type\":\"lxc\",\"vmid\":7,\"name\":\"x\",\"node\":\"\"}]\n==end 0";

#[test]
fn root_sees_more_and_what_the_user_sees_stays_theirs() {
    let user = "==podman\n1123456789ba|web|nginx|Up 1 day\n==end 0\n";
    let docker = "==docker\n0123456789ab|db|postgres|Up 3 days\n==end 0\n";
    let list = |f: &tty_core::Found| {
        let line = |g: &Guest| format!("{} {}", g.name, if g.root { "root" } else { "user" });
        f.guests.iter().map(line).collect::<Vec<_>>().join(", ")
    };
    let host = Host::parse_target("me@one.example").unwrap();
    let by = |finds: &mut Finds, user: &str, root: &str| {
        finds.put(&host, read_look(&look(user)).unwrap(), &[]);
        finds.put_root(&host, Some(&look(root)));
        finds.of(&host).unwrap().clone()
    };
    let both = by(&mut Finds::default(), &format!("{user}{docker}"), ROOTS);
    assert_eq!(list(&both), "web user, web root, db user");
    let mut finds = Finds::default();
    let refused = by(&mut finds, &format!("{user}==docker\n==end 1\n"), ROOTS);
    assert_eq!(list(&refused), "web user, web root, db root");
    assert!(refused.fresh_root);

    let web = &refused.guests[1];
    let command = web.command("7-1").unwrap();
    assert!(command.starts_with("sudo podman exec -it "), "{command}");
    assert!(command.contains(" 0123456789ba /bin/sh "), "{command}");
    assert_eq!((web.inside(), web.inside_as_root()), (None, None));
    assert!(refused.guests[0].inside().is_some());

    // A look of the user leaves them alone. Without an answer they stay as they were last seen.
    assert!(!finds.put(&host, read_look(&look(user)).unwrap(), &[]));
    assert!(finds.of(&host).unwrap().fresh_root);
    for text in [None, Some("==look 1\n==podman\n0123456789bc|half|x|Up")] {
        assert!(!finds.put_root(&host, text));
        let found = finds.of(&host).unwrap();
        assert_eq!(list(found), "web user, web root, db root");
        assert!(found.fresh && !found.fresh_root);
    }
    let saved: Finds = toml::from_str(&toml::to_string_pretty(&finds).unwrap()).unwrap();
    assert_eq!(
        list(saved.of(&host).unwrap()),
        "web user, web root, db root"
    );
    // One program that takes too long is not one without containers.
    let slow = "==podman\n==end 124\n==docker\n==end 0\n";
    assert_eq!(list(&by(&mut finds, user, slow)), "web user, web root");
    // Now the user may see them.
    assert_eq!(
        list(&by(&mut finds, &format!("{user}{docker}"), ROOTS)),
        "web user, web root, db user"
    );
    let none = by(&mut finds, docker, "==podman\n==end 0\n");
    assert_eq!(list(&none), "db user");
}

#[test]
fn an_endless_list_of_root_takes_no_time() {
    let line = |n: u32| format!("{n:012x}|c{n}|x|Up\n");
    let many: String = (0..60_000).map(line).collect();
    let text = look(&format!("==docker\n{many}==end 0\n"));
    let begin = std::time::Instant::now();
    let host = Host::parse_target("me@one.example").unwrap();
    let mut finds = Finds::default();
    finds.put(&host, read_look(&text).unwrap(), &[]);
    finds.put_root(&host, Some(&text));
    assert_eq!(finds.of(&host).unwrap().guests.len(), 500);
    assert!(begin.elapsed().as_secs() < 5, "{:?}", begin.elapsed());
}

/// Through the real shell, as root's loop does it.
#[cfg(unix)]
#[test]
fn the_look_of_root_only_lists() {
    use std::io::{BufRead, Write};
    let mut shell = std::process::Command::new("/bin/sh")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut pipe = shell.stdin.take().unwrap();
    write!(pipe, "n=7\n{}", tty_core::LOOK_AS_ROOT).unwrap();
    let mut said = String::new();
    let mut lines = std::io::BufReader::new(shell.stdout.take().unwrap());
    while !said.ends_with("==done 7\n") {
        assert!(lines.read_line(&mut said).unwrap() > 0, "{said}");
    }
    drop(pipe);
    assert!(shell.wait().is_ok());
    let said = said.replace("==done 7", "==done");
    let found = read_look(&said).unwrap();
    assert!(
        found.system.is_empty() && found.sessions.is_empty(),
        "{said}"
    );
    let runs = |line: &str| line.trim_start().starts_with("part ");
    let mut runs: Vec<_> = tty_core::LOOK_AS_ROOT.lines().filter(|l| runs(l)).collect();
    runs.sort_unstable();
    assert_eq!(
        runs,
        [
            "  part docker $limit docker ps -a --format \"$list\"",
            "  part podman $limit podman ps -a --format \"$list\"",
        ]
    );
}

/// A Docker container and a tmux session, as any system lists them.
fn inner(name: &str) -> String {
    look(&format!(
        "==docker\n0123456789ab|{name}|nginx|Up 2 days\n==end 0\n==tmux\n$0 work\n==end 0"
    ))
}

#[test]
fn what_runs_in_a_container_is_only_reached_through_it() {
    let host = Host {
        id: HostId(4),
        address: "pve1.lan".into(),
        ..Host::default()
    };
    let mut finds = Finds::default();
    finds.put(&host, read_look(PROXMOX).unwrap(), &[]);
    let cloud = || Lxc::new("102", "cloud");
    assert!(finds.put_in(&host, cloud(), read_look(&inner("web")).unwrap(), &[]));
    assert!(!finds.put_in(&host, cloud(), read_look(&inner("web")).unwrap(), &[]));
    // What a nested Proxmox says would be numbers of this one.
    assert!(!finds.put_in(
        &host,
        cloud(),
        {
            let mut found = read_look(&inner("web")).unwrap();
            found.guests.extend(read_look(PROXMOX).unwrap().guests);
            found
        },
        &[]
    ));
    assert!(finds.of(&host).unwrap().sessions.is_empty());

    let saved: Finds = toml::from_str(&toml::to_string_pretty(&finds).unwrap()).unwrap();
    for finds in [&finds, &saved] {
        let found = finds.of_in(&host, Some("102")).unwrap();
        assert_eq!((found.guests.len(), found.sessions.len()), (1, 1));
        let (web, work) = (&found.guests[0], &found.sessions[0]);
        let through = "/usr/sbin/pct exec 102 -- ";
        for command in [
            web.command("7-1").unwrap(),
            web.inside().unwrap(),
            web.inside_as_root().unwrap(),
            work.command().unwrap(),
        ] {
            assert!(command.starts_with(through), "{command}");
        }
        assert_eq!(
            work.command().unwrap(),
            format!("{through}env TERM=xterm-256color {ATTACH} '$0'")
        );
        assert_eq!(finds.of_in(&host, Some("110")), None);
    }

    // The same name on the host is another container.
    let mut starts = host.clone();
    let there = finds.of_in(&host, Some("102")).unwrap().guests[0].clone();
    let here = read_look(&inner("web")).unwrap().guests.remove(0);
    starts.set_start_in(&there, "cd /srv");
    assert_eq!(starts.containers[0].guest, "102/web");
    assert_eq!(
        (starts.start_in(&there), starts.start_in(&here)),
        ("cd /srv", "")
    );
    starts.set_start_in(&here, "htop");
    assert_eq!(
        (starts.start_in(&there), starts.start_in(&here)),
        ("cd /srv", "htop")
    );
}

#[test]
fn a_changed_file_does_not_bring_what_is_in_a_container_to_its_host() {
    let host = Host {
        id: HostId(4),
        address: "pve1.lan".into(),
        ..Host::default()
    };
    let mut finds = Finds::default();
    finds.put_in(
        &host,
        Lxc::new("102", "cloud"),
        read_look(&inner("web")).unwrap(),
        &[],
    );
    let text = toml::to_string(&finds).unwrap();
    let changed = |from: &str, to: &str| {
        assert!(text.contains(from), "{text}");
        toml::from_str::<Finds>(&text.replace(from, to)).unwrap()
    };
    let elsewhere = changed("[lxc.guests.lxc]", "[lxc.guests.other]");
    assert_eq!(elsewhere.of_in(&host, Some("102")), None);
    // Another look does not make it right, either.
    let mut again = elsewhere.clone();
    again.put_sessions_in(
        &host,
        Lxc::new("102", "cloud"),
        read_sessions(&look("==tmux\n==end 124")).unwrap(),
    );
    assert_eq!(again.of_in(&host, Some("102")), None);
    let wrong = changed("\"102\"", "\"102; reboot\"");
    let found = wrong.of_in(&host, Some("102; reboot")).unwrap();
    let (web, work) = (&found.guests[0], &found.sessions[0]);
    assert!(web.command("").is_err() && work.command().is_err());
    assert_eq!((web.inside(), web.inside_as_root()), (None, None));
}

#[test]
fn what_runs_in_a_container_goes_with_it() {
    let mut host = Host {
        id: HostId(4),
        address: "pve1.lan".into(),
        ..Host::default()
    };
    let mut finds = Finds::default();
    finds.put(&host, read_look(PROXMOX).unwrap(), &[]);
    finds.put_in(
        &host,
        Lxc::new("102", "cloud"),
        read_look(&inner("web")).unwrap(),
        &[],
    );
    let is_there = |finds: &Finds, host: &Host| finds.of_in(host, Some("102")).is_some();
    finds.put(&host, read_look(PROXMOX).unwrap(), &[]);
    assert!(is_there(&finds, &host));
    // Proxmox gave no list this time.
    finds.put(&host, read_look(&look("==guests\n==end 2")).unwrap(), &[]);
    assert!(is_there(&finds, &host));
    // It has moved to another node.
    let moved = PROXMOX.replace("\"cloud\",\"node\":\"pve1\"", "\"cloud\",\"node\":\"pve2\"");
    let mut other = finds.clone();
    other.put(&host, read_look(&moved).unwrap(), &[]);
    assert!(!is_there(&other, &host));

    let before = host.clone();
    host.user = "root".into();
    finds.follow(&before, &host);
    assert!(is_there(&finds, &host) && !is_there(&finds, &before));
    assert!(finds.keep(|_| false) && finds.is_empty());
}
