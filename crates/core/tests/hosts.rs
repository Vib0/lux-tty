use tty_core::import::{mobaxterm, ssh_config};
use tty_core::*;

fn host(name: &str, folder: &str) -> Host {
    Host {
        name: name.into(),
        folder: folder.into(),
        address: name.into(),
        ..Host::default()
    }
}

/// The tree as text: folders end in `/` (or `/+` when closed), indented by depth.
fn show(library: &Library, filter: &str) -> Vec<String> {
    let line = |row: TreeRow| match row {
        TreeRow::Folder {
            name, depth, open, ..
        } => {
            format!(
                "{}{name}/{}",
                " ".repeat(depth),
                if open { "" } else { "+" }
            )
        }
        TreeRow::Host { id, depth } => {
            format!("{}{}", " ".repeat(depth), library.host(id).unwrap().title())
        }
    };
    library.tree(filter).into_iter().map(line).collect()
}

#[test]
fn several_move_at_once_and_go_back() {
    let mut l = library();
    let before = l.clone();
    let id = |l: &Library, name: &str| l.by_title(name).unwrap().id;
    // `web-2` goes along with its folder and does not count on its own.
    let hosts = [id(&l, "web-2"), id(&l, "Loose"), id(&l, "nas")];
    let folders = ["Work/Web".to_owned()];
    assert_eq!(l.move_all(&hosts, &folders, "Home"), 2);
    let moved = [
        "Home/", " Web/", "  web-2", "  web-10", " Loose", " nas", "Work/", " db",
    ];
    assert_eq!(show(&l, ""), moved);
    assert_eq!(
        l.move_all(&hosts, &["Home/Web".into()], "Home"),
        0,
        "all there"
    );
    assert_eq!(
        l.move_all(&[], &["Home".into()], "Home/Web"),
        0,
        "not into itself"
    );
    let after = l.clone();
    l.toggle_folder("Home/Web");
    assert!(l.put_back(&before, &after));
    assert_eq!(show(&l, ""), show(&before, ""));
    assert!(!l.put_back(&before, &after), "it changed since");
}

#[test]
fn several_are_removed_and_the_rest_moves_up() {
    let mut l = library();
    let gone = [
        l.by_title("web-2").unwrap().id,
        l.by_title("nas").unwrap().id,
    ];
    l.remove_all(&gone, &["Work".into(), "Work/Web".into()]);
    assert_eq!(show(&l, ""), ["Home/", "db", "Loose", "web-10"]);
}

fn library() -> Library {
    let mut l = Library::default();
    for (name, folder) in [
        ("web-10", "Work/Web"),
        ("web-2", "Work/Web"),
        ("db", "Work"),
        ("nas", "Home"),
        ("Loose", ""),
    ] {
        l.put(host(name, folder));
    }
    l
}

#[test]
fn shows_folders_first_and_counts_numbers() {
    let l = library();
    assert_eq!(
        show(&l, ""),
        [
            "Home/", " nas", "Work/", " Web/", "  web-2", "  web-10", " db", "Loose"
        ]
    );
}

#[test]
fn closing_a_folder_hides_what_is_in_it_until_a_filter_needs_it() {
    let mut l = library();
    l.toggle_folder("Work");
    assert_eq!(show(&l, ""), ["Home/", " nas", "Work/+", "Loose"]);
    assert_eq!(show(&l, "web 2"), ["Work/", " Web/", "  web-2"]);
    assert_eq!(show(&l, "nothing"), [""; 0]);
}

#[test]
fn folder_counts_include_closed_descendants_and_leave_out_pinned_hosts() {
    let mut l = Library::default();
    l.add_folder("Zone-2/empty");
    let pinned = l.put(host("top", "Zone-2/A/B"));
    let inside = l.put(host("worker", "Zone-2/A/B"));
    l.put(host("side", "Zone-2"));
    l.put(host("other", "Zone-20"));
    l.pin(&[pinned], true);
    l.toggle_folder("Zone-2/A");
    let counts = |rows: Vec<TreeRow>| {
        rows.into_iter()
            .filter_map(|r| match r {
                TreeRow::Folder { name, hosts, .. } => Some((name, hosts)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        counts(l.tree("")),
        [
            ("Zone-2".into(), 2),
            ("A".into(), 1),
            ("empty".into(), 0),
            ("Zone-20".into(), 1)
        ]
    );
    assert_eq!(show(&l, "top"), ["top"]);
    // A match on a guest brings back its host, with just its own folders, all open.
    let rows = l.tree_and("guest", |h| h.id == inside);
    assert_eq!(
        rows.last(),
        Some(&TreeRow::Host {
            id: inside,
            depth: 3
        })
    );
    assert_eq!(
        counts(rows),
        [("Zone-2".into(), 1), ("A".into(), 1), ("B".into(), 1)]
    );
}

#[test]
fn moving_a_folder_takes_its_contents_along() {
    let mut l = library();
    assert!(l.move_folder("Work/Web", "Home/Sites"));
    assert_eq!(show(&l, "web"), ["Home/", " Sites/", "  web-2", "  web-10"]);
    assert!(
        !l.move_folder("Home", "Home/Sites/Inside"),
        "not into itself"
    );
    assert!(!l.move_folder("Work", " / "), "not to an empty name");
}

#[test]
fn a_name_that_only_starts_the_same_is_not_inside() {
    let mut l = Library::default();
    l.put(host("a", "Web"));
    l.put(host("b", "Website"));
    l.move_folder("Web", "Net");
    assert_eq!(show(&l, ""), ["Net/", " a", "Website/", " b"]);
}

#[test]
fn removing_a_folder_never_loses_a_host() {
    let mut l = library();
    l.remove_folder("Work");
    assert_eq!(
        show(&l, ""),
        ["Home/", " nas", "Web/", " web-2", " web-10", "db", "Loose"]
    );
    l.remove_folder("Web");
    assert_eq!(l.hosts().len(), 5);
    assert_eq!(l.folders().collect::<Vec<_>>(), ["Home"]);
}

#[test]
fn search_puts_the_closest_name_first() {
    let mut l = library();
    l.put(Host {
        address: "10.0.0.1".into(),
        ..host("api", "web")
    });
    let names: Vec<_> = l.search("web").iter().map(|h| h.title()).collect();
    assert_eq!(names, ["web-2", "web-10", "api"]);
}

#[test]
fn the_best_host_is_the_first_in_the_palette_even_in_a_tie() {
    let mut l = Library::default();
    let first = l.put(host("Web-02", "北京"));
    let tied = l.put(host("web-2", "北京"));
    let exact = l.put(host("WEB", "Elsewhere"));
    let other = l.put(host("in-web", ""));
    let folder = l.put(host("abc", "Web"));
    let ids: Vec<_> = l.search("web").iter().map(|h| h.id).collect();
    assert_eq!(ids, [exact, first, tied, other, folder]);
    for query in ["web", "WEB-2", "北京 web", "elsewhere", "absent", "", "   "] {
        assert_eq!(
            l.best_host(query),
            l.search(query).first().copied(),
            "{query}"
        );
    }
    assert_eq!(l.best_host("北京").unwrap().id, first);
    assert!(l.best_host("absent").is_none());
}

#[test]
fn reads_and_writes_targets() {
    for text in [
        "web",
        "me@web",
        "me@web:2222",
        "me@realm@bastion",
        "me@[fe80::1]:22222",
        "[::1]",
    ] {
        assert_eq!(Host::parse_target(text).unwrap().target(), text);
    }
    assert_eq!(Host::parse_target("fe80::1").unwrap().address, "fe80::1");
    assert_eq!(
        Host::parse_target("ssh://me@web:22/").unwrap().target(),
        "me@web"
    );
    for text in [
        "",
        "me@",
        "-oProxyCommand=x",
        "web:0",
        "web:port",
        "a b",
        "me@-x",
    ] {
        assert_eq!(Host::parse_target(text), None, "{text}");
    }
}

#[test]
fn a_file_keeps_everything_and_one_edited_by_hand_is_repaired() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::in_dir(&dir.path().join("new"));
    let mut l = library();
    l.toggle_folder("Home");
    save(&paths.hosts, &l).unwrap();
    assert_eq!(load::<Library>(&paths.hosts).unwrap(), l);

    let text = "[[host]]\naddress = \"a\"\nfolder = \" X / Y/\"\n[[host]]\naddress = \"b\"\n";
    std::fs::write(&paths.hosts, text).unwrap();
    let mut l: Library = load(&paths.hosts).unwrap();
    l.repair();
    assert_eq!(show(&l, ""), ["X/", " Y/", "  a", "b"]);
    assert_ne!(l.hosts()[0].id, l.hosts()[1].id);

    std::fs::write(&paths.hosts, "host = 3").unwrap();
    let error = load::<Library>(&paths.hosts).unwrap_err().to_string();
    assert!(error.contains("hosts.toml"), "{error}");
}

#[test]
fn hosts_behind_a_renamed_one_still_go_through_it() {
    let host = |name: &str, address: &str, jump: &str| Host {
        name: name.into(),
        address: address.into(),
        jump: jump.into(),
        ..Host::default()
    };
    let mut l = Library::default();
    let web = l.put(host("web", "192.0.2.1", ""));
    let db = l.put(host("db", "192.0.2.2", "ops@bastion.example, web"));
    l.put(host("own", "192.0.2.3", "webmail"));
    let jump = |l: &Library| l.by_title("db").unwrap().jump.clone();

    let behind: Vec<_> = l.behind(&[web]).iter().map(|h| h.id).collect();
    assert_eq!(behind, [db]);
    assert!(l.behind(&[web, db]).is_empty());

    let mut changed = l.host(web).unwrap().clone();
    changed.name = "gateway".into();
    l.put(changed.clone());
    assert_eq!(jump(&l), "ops@bastion.example, gateway");
    assert_eq!(l.by_title("own").unwrap().jump, "webmail");

    // Without a name, it is called by its address.
    changed.name.clear();
    l.put(changed.clone());
    assert_eq!(jump(&l), "ops@bastion.example, 192.0.2.1");

    // A name that means another host, or two, leaves the address.
    changed.name = "a, b".into();
    changed.user = "me".into();
    l.put(changed);
    assert_eq!(jump(&l), "ops@bastion.example, me@192.0.2.1");
}

#[test]
fn a_mobaxterm_key_comes_along() {
    let session = |key: &str| {
        let text = format!(
            "[Bookmarks]\nSubRep=\nImgNum=42\n\
             a= #109#0%192.0.2.1%22%me%%-1%-1%%%%%0%0%0%{key}%%-1%0%0%0%%1080%%0%0%1#x#0# #-1\n"
        );
        let got = mobaxterm(text.as_bytes());
        let host = &got.hosts[0];
        assert!(got.ignored.is_empty());
        (
            host.key_file.clone(),
            host.import_notes.join(", "),
            got.keys_elsewhere,
        )
    };
    let key = |path: &str| (path.to_owned(), String::new(), 0);
    assert_eq!(session(""), key(""));
    assert_eq!(
        session(r"_CurrentDrive_:\keys\a.ppk"),
        key(r"C:\keys\a.ppk")
    );
    assert_eq!(session(r"_ProfileDir_\.ssh\id"), key(r"~\.ssh\id"));
    let none = |note: &str, elsewhere| (String::new(), note.to_owned(), elsewhere);
    assert_eq!(
        session(r"_Elsewhere_\id"),
        none(r"Key file not imported: _Elsewhere_\id", 0)
    );
    assert_eq!(
        session(r"\\files\share\id"),
        none(
            r"Key file on a network path not imported: \\files\share\id",
            1
        )
    );
}

#[test]
fn a_mobaxterm_command_comes_along() {
    let session = |command: &str, gateway_key: &str| {
        let text = format!(
            "[Bookmarks]\nSubRep=\nImgNum=42\n\
             a= #109#0%192.0.2.1%22%me%%-1%-1%{command}%%%%0%0%0%%{gateway_key}%-1%0%0%0%%1080%%0%0%1#x#0# #-1\n"
        );
        let mut got = mobaxterm(text.as_bytes());
        let host = got.hosts.remove(0);
        (host.start, host.import_notes)
    };
    assert_eq!(session("", ""), (String::new(), vec![]));
    assert_eq!(
        session("cd /srv__PTVIRG__ ls __PIPE__ wc", ""),
        ("cd /srv; ls | wc".to_owned(), vec![])
    );
    // Hidden characters could make it read like another one.
    for hidden in ["ls\u{202e}x", "ls\u{2028}x"] {
        assert_eq!(
            session(hidden, ""),
            (
                String::new(),
                vec!["Not imported: the command at login".to_owned()]
            )
        );
    }
    assert_eq!(
        session("", "C:\\gate"),
        (
            String::new(),
            vec!["Not imported: the gateway's private key".to_owned()]
        )
    );
}

#[test]
fn imports_mobaxterm_folders_ssh_rdp_and_vnc() {
    let file = b"[Bookmarks]\r\nSubRep=\r\nImgNum=42\r\n\
        top= #109#0%192.0.2.1%22%<default>%%-1%-1%%%%%0%0#MobaFont%10#0# #-1\r\n\
        [Bookmarks_1]\r\nSubRep=B\xfcro\\Web\r\nImgNum=41\r\n\
        web= #109#0%192.0.2.2%2222%ops%%-1%-1%%gate.example%22%jump%0%0#MobaFont%10#0# #-1\r\n\
        win= #91#4%192.0.2.3%3389%CORP__PIPE__me%0%0#MobaFont%10#0# #-1\r\n\
        screen= #128#5%192.0.2.5%5901%-1%0%0#MobaFont%10#0# #-1\r\n\
        console= #98#1%192.0.2.4%23%#x#0# #-1\r\n\
        evil= #109#0%-oProxyCommand=x%22%me%#x#0# #-1\r\n\
        [Passwords]\r\nssh22:ops@192.0.2.2=c2VjcmV0\r\n";
    let got = mobaxterm(file);
    let list: Vec<_> = got
        .hosts
        .iter()
        .map(|h| (h.folder.as_str(), h.title(), h.target(), h.jump.as_str()))
        .collect();
    assert_eq!(
        list,
        [
            ("", "top", "192.0.2.1".to_owned(), ""),
            (
                "Büro/Web",
                "web",
                "ops@192.0.2.2:2222".to_owned(),
                "jump@gate.example"
            ),
            ("Büro/Web", "win", "CORP|me@192.0.2.3".to_owned(), ""),
            ("Büro/Web", "screen", "192.0.2.5:5901".to_owned(), ""),
        ]
    );
    assert_eq!(got.hosts[2].protocol, Protocol::Rdp);
    assert_eq!(got.hosts[3].protocol, Protocol::Vnc);
    assert_eq!(got.skipped, ["console", "evil"]);
    assert!(!format!("{got:?}").contains("c2VjcmV0"));
}

#[test]
fn imports_ssh_config_without_patterns() {
    let got = ssh_config(
        "User everyone\nHost web w\n  HostName web.example\n  Port=2200\n  User me\n\
         Host *.internal\n  User nobody\nhost nas\n IdentityFile \"~/.ssh/nas key\"\n ProxyJump web\n\
         Match user x\n  Port 1\n",
    );
    let list: Vec<_> = got.hosts.iter().map(|h| (h.title(), h.target())).collect();
    assert_eq!(
        list,
        [
            ("web", "everyone@web.example:2200".into()),
            ("nas", "everyone@nas".into())
        ]
    );
    assert_eq!(got.hosts[1].key_file, "~/.ssh/nas key");
    assert_eq!(got.hosts[1].jump, "web");
}

#[test]
fn a_route_goes_through_every_jump_host_and_never_in_a_circle() {
    let mut library = Library::default();
    let mut through = |name: &str, jump: &str| {
        let host = Host {
            name: name.into(),
            address: format!("{name}.example"),
            jump: jump.into(),
            ..Host::default()
        };
        library.put(host.clone());
        host
    };
    through("gate", "");
    through("inner", "gate");
    let far = through("far", "inner, me@other.example:2222");
    let lost = through("lost", "not a host");
    through("a", "b");
    let circle = through("b", "a");

    let route = library.route(&far).unwrap();
    let names: Vec<String> = route.iter().map(|h| h.title().to_string()).collect();
    assert_eq!(names[..2], ["gate", "inner"]);
    assert_eq!(
        (
            route[2].address.as_str(),
            route[2].port,
            route[2].user.as_str()
        ),
        ("other.example", 2222, "me")
    );
    assert_eq!(names[3], "far");
    assert!(library.route(&circle).unwrap_err().contains("loop"));
    assert!(library.route(&lost).is_err());
}

#[test]
fn a_desktop_is_only_reached_through_ssh_or_on_this_computer() {
    let vnc = |address: &str, jump: &str, user: &str| Host {
        protocol: Protocol::Vnc,
        address: address.into(),
        jump: jump.into(),
        user: user.into(),
        ..Host::default()
    };
    let mut l = Library::default();
    let ssh = |address: &str, user: &str, port| Host {
        name: format!("{user}-{address}"),
        address: address.into(),
        user: user.into(),
        port,
        ..Host::default()
    };
    l.put(ssh("desk.example", "me", 2222));
    l.put(ssh("desk.example", "root", 0));
    let way = |host: &Host| match l.tunnel(host).unwrap() {
        Tunnel::Here { port } => format!("here:{port}"),
        Tunnel::Ssh {
            route,
            address,
            port,
        } => {
            let route: Vec<_> = route.iter().map(Host::target).collect();
            format!("{} > {address}:{port}", route.join(" > "))
        }
    };
    // The computer itself, as it is saved, or as it is when it isn't.
    let desk = |user| way(&vnc("desk.example", "", user));
    assert_eq!(desk(""), "me@desk.example:2222 > localhost:5900");
    assert_eq!(desk("root"), "root@desk.example > localhost:5900");
    assert_eq!(desk("eve"), "eve@desk.example > localhost:5900");
    let new = Host {
        port: 5901,
        ..vnc("new.example", "", "")
    };
    assert_eq!(way(&new), "new.example > localhost:5901");
    // Another one, which looks the address up itself.
    let through = |address| way(&vnc(address, "root-desk.example,b@gate:2200", ""));
    let route = "root@desk.example > b@gate:2200";
    assert_eq!(through("10.0.0.5"), format!("{route} > 10.0.0.5:5900"));
    assert_eq!(through("localhost"), format!("{route} > localhost:5900"));
    for here in ["localhost", "127.0.0.1", "127.8.9.1", "::1"] {
        assert_eq!(way(&vnc(here, "", "")), "here:5900");
    }
    // These only look like this computer.
    for there in ["localhost.example", "127.0.0.1.example", "0.0.0.0"] {
        assert!(way(&vnc(there, "", "")).starts_with(there), "{there}");
    }
    assert!(l.tunnel(&vnc("10.0.0.5", "nobody knows", "")).is_err());
}

#[test]
fn a_forward_is_read_as_it_is_typed() {
    let read = |here: &str, to: &str| {
        let forward = Forward::parse(here, to).ok()?;
        Some((forward.here, forward.target()))
    };
    let is = |here, to: &str| Some((here, to.to_owned()));
    assert_eq!(read("", " 8006 "), is(8006, "localhost:8006"));
    assert_eq!(
        read("15432", "db.example:5432"),
        is(15432, "db.example:5432")
    );
    assert_eq!(read("", "[fd00::1]:80"), is(80, "[fd00::1]:80"));
    assert_eq!(read("", " SOCKS "), is(1080, "socks"));
    assert_eq!(read("9050", "socks"), is(9050, "socks"));
    for to in [
        "",
        "db",
        "db:",
        ":80",
        "0",
        "db:70000",
        "fd00::1:80",
        "a b:80",
        "a@b:80",
    ] {
        assert_eq!(read("", to), None, "{to}");
    }
    assert_eq!((read("0", "80"), read("x", "80")), (None, None));
}

#[test]
fn a_host_keeps_its_ports() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("hosts.toml");
    let mut l = Library::default();
    let ports = vec![Forward::parse("", "db:5432").unwrap()];
    l.put(Host {
        ports,
        ..host("web", "Work")
    });
    l.put(host("other", ""));
    save(&path, &l).unwrap();
    assert_eq!(load::<Library>(&path).unwrap(), l);
}

#[test]
fn marks_several_hosts() {
    let mut library = Library::default();
    let ids: Vec<HostId> = ["a", "b", "c"]
        .into_iter()
        .map(|address| {
            library.put(Host {
                address: address.into(),
                ..Host::default()
            })
        })
        .collect();
    library.mark(&ids[..2], "PROD");
    let tags: Vec<&str> = library.hosts().iter().map(|h| h.tag.as_str()).collect();
    assert_eq!(tags, ["prod", "prod", ""]);
}

#[test]
fn knows_where_to_knock() {
    let mut library = Library::default();
    let mut put = |protocol, address: &str, port, jump: &str| {
        let host = Host {
            address: address.into(),
            protocol,
            port,
            jump: jump.into(),
            ..Host::default()
        };
        let id = library.put(host);
        library.host(id).cloned().unwrap()
    };
    let web = put(Protocol::Ssh, "web", 2222, "");
    let inner = put(Protocol::Ssh, "inner", 0, "web");
    let office = put(Protocol::Rdp, "office", 0, "");
    let desk = put(Protocol::Vnc, "web", 0, "");
    let hidden = put(Protocol::Vnc, "inner", 0, "web");
    let here = put(Protocol::Vnc, "localhost", 5901, "");
    let door = |host: &Host| library.door(host);
    assert_eq!(door(&web), Some(("web".into(), 2222)));
    assert_eq!(door(&office), Some(("office".into(), 3389)));
    // Its desktop goes through SSH, so that is what counts.
    assert_eq!(door(&desk), Some(("web".into(), 2222)));
    assert_eq!(door(&here), Some(("localhost".into(), 5901)));
    assert_eq!((door(&inner), door(&hidden)), (None, None));
}

#[test]
fn the_clipboard_is_shared_unless_the_file_says_no() {
    let read = |line: &str| {
        let text = format!("[[host]]\nprotocol = \"rdp\"\naddress = \"pc\"\n{line}");
        toml::from_str::<Library>(&text).unwrap().hosts()[0].clone()
    };
    assert!(!read("").own_clipboard);
    assert!(!read("clipboard = true").own_clipboard);
    assert!(read("clipboard = false").own_clipboard);
    let mut library = Library::default();
    library.put(read("clipboard = false"));
    assert!(
        toml::to_string(&library)
            .unwrap()
            .contains("clipboard = false")
    );
}

#[test]
fn a_host_is_looked_at_unless_the_file_says_no() {
    let read = |line: &str| {
        let text = format!("[[host]]\naddress = \"web\"\n{line}");
        toml::from_str::<Library>(&text).unwrap()
    };
    let mut library = read("");
    assert!(!library.hosts()[0].undetected);
    assert!(!toml::to_string(&library).unwrap().contains("detect"));
    assert!(!read("detect = true").hosts()[0].undetected);
    let id = library.put(Host {
        undetected: true,
        ..library.hosts()[0].clone()
    });
    let text = toml::to_string(&library).unwrap();
    assert!(text.contains("detect = false"), "{text}");
    let again: Library = toml::from_str(&text).unwrap();
    assert_eq!(again, library);
    assert!(again.host(id).unwrap().undetected);
    let broken = read("detect = \"no\"");
    assert_eq!(broken.problems(), ["web: detect can't be \"no\""]);
}

#[test]
fn a_pinned_host_is_first_and_keeps_its_folder() {
    let mut l = library();
    let id = l.by_title("web-10").unwrap().id;
    let before = show(&l, "");
    l.pin(&[id], true);
    let pinned = show(&l, "");
    assert_eq!(pinned[0], "web-10");
    assert_eq!(pinned.iter().filter(|r| r.trim() == "web-10").count(), 1);
    assert_eq!(show(&l, "web")[0], "web-10");
    let text = toml::to_string(&l).unwrap();
    assert!(text.contains("pinned = true"), "{text}");
    let mut read: Library = toml::from_str(&text).unwrap();
    assert!(read.host(id).unwrap().pinned);
    assert_eq!(read.host(id).unwrap().folder, "Work/Web");
    read.pin(&[id], false);
    assert_eq!(show(&read, ""), before);
    // Files from before have no mention of it, and get none.
    assert!(!toml::to_string(&read).unwrap().contains("pinned"));
}

/// Puts what is called `names` before `next`, or last in `folder`.
fn put(l: &mut Library, names: &[&str], folder: &str, next: Option<&str>) -> usize {
    let item = |l: &Library, name: &str| match l.by_title(name) {
        Some(host) => Item::Host(host.id),
        None => Item::Folder(name.rsplit('/').next().unwrap().into()),
    };
    let next = next.map(|name| item(l, name));
    let hosts = names.iter().filter_map(|n| l.by_title(n)).map(|h| h.id);
    let hosts: Vec<HostId> = hosts.collect();
    let folders = names.iter().filter(|n| l.by_title(n).is_none());
    let folders: Vec<String> = folders.map(|n| n.to_string()).collect();
    let folder = folder.to_owned();
    l.place(&hosts, &folders, &Spot::Before { folder, next })
}

fn again(l: &Library) -> Library {
    let mut l: Library = toml::from_str(&toml::to_string(l).unwrap()).unwrap();
    l.repair();
    l
}

#[test]
fn folders_and_hosts_stay_where_they_are_put() {
    let mut l = library();
    let by_name = [
        "Home/", " nas", "Work/", " Web/", "  web-2", "  web-10", " db", "Loose",
    ];
    assert_eq!(show(&l, ""), by_name);
    assert_eq!(put(&mut l, &["Home"], "", None), 0, "in no other folder");
    let last = [
        "Work/", " Web/", "  web-2", "  web-10", " db", "Loose", "Home/", " nas",
    ];
    assert_eq!(show(&l, ""), last);
    assert_eq!(show(&again(&l), ""), last);
    assert_eq!(again(&l), l);

    // Out of a folder, between two others.
    assert_eq!(put(&mut l, &["web-10", "db"], "", Some("Home")), 2);
    let between = [
        "Work/", " Web/", "  web-2", "Loose", "web-10", "db", "Home/", " nas",
    ];
    assert_eq!(show(&l, ""), between);
    // What is new comes last, and a renamed folder stays.
    l.put(host("a-new", ""));
    assert!(l.move_folder("Work", "Zoo"));
    let renamed = [
        "Zoo/", " Web/", "  web-2", "Loose", "web-10", "db", "Home/", " nas", "a-new",
    ];
    assert_eq!(show(&l, ""), renamed);
    // What was in a folder takes its place.
    l.remove_folder("Zoo");
    assert_eq!(show(&l, "")[..3], ["Web/", " web-2", "Loose"]);
    assert_eq!(show(&again(&l), ""), show(&l, ""));
    l.sort_by_name("");
    let sorted = [
        "Home/", " nas", "Web/", " web-2", "a-new", "db", "Loose", "web-10",
    ];
    assert_eq!(show(&l, ""), sorted);
    assert!(!l.has_order(""));
}

#[test]
fn an_order_by_name_is_none() {
    let mut l = library();
    let before = l.clone();
    put(&mut l, &["Home"], "", None);
    assert!(l.has_order(""));
    let after = l.clone();
    put(&mut l, &["Home"], "", Some("Work"));
    assert_eq!(l, before);
    assert!(!l.put_back(&before, &after), "it changed since");
    let mut l = after.clone();
    assert!(l.put_back(&before, &after));
    assert_eq!(l, before);
    assert_eq!(put(&mut l, &["Work"], "Work/Web", None), 0);
    assert_eq!(l, before, "not into itself");
}

#[test]
fn pinned_hosts_have_an_order() {
    let mut l = library();
    let id = |l: &Library, name: &str| l.by_title(name).unwrap().id;
    let (db, nas, loose) = (id(&l, "db"), id(&l, "nas"), id(&l, "Loose"));
    l.pin(&[db, nas], true);
    let next = Some(db);
    assert_eq!(l.place(&[loose, nas], &[], &Spot::Pinned { next }), 1);
    assert_eq!(show(&l, "")[..3], ["nas", "Loose", "db"]);
    assert_eq!(show(&again(&l), ""), show(&l, ""));
    // Out of there it is no longer pinned.
    put(&mut l, &["nas"], "", None);
    assert!(!l.host(nas).unwrap().pinned);
    assert_eq!(show(&l, "").last().unwrap(), "nas");
}

#[test]
fn a_wrong_order_in_the_file_does_no_harm() {
    let text = r#"
        folders = ["A", "B"]
        [[order]]
        items = ["B", 7, 7, true, "Gone", 99, "A"]
        [[order]]
        folder = "Gone"
        items = [7]
        [[order]]
        pinned = "yes"
        items = 3
        [[host]]
        id = 7
        address = "one"
        [[host]]
        address = "two"
    "#;
    let mut l: Library = toml::from_str(text).unwrap();
    l.repair();
    assert_eq!(show(&l, ""), ["B/", "one", "A/", "two"]);
    let mut l: Library = toml::from_str("order = 5\n[[host]]\naddress = 'one'").unwrap();
    l.repair();
    assert_eq!(show(&l, ""), ["one"]);
    // Without tags too, which are written as an empty list.
    let mut l: Library = toml::from_str("tag = []\n[[host]]\naddress = 'one'").unwrap();
    l.repair();
    l.put(host("two", ""));
    put(&mut l, &["two"], "", Some("one"));
    assert_eq!(again(&l), l);
}

#[test]
fn local_is_first_until_it_is_moved() {
    let folder = |name: &str| Some(Item::Folder(name.into()));
    let mut l = library();
    let before = l.clone();
    assert_eq!(l.below_local(), folder("Home"));
    l.place_local(None);
    assert_eq!(l.below_local(), None);
    // What is new comes last here too.
    l.put(host("zoo", ""));
    let zoo = l.by_title("zoo").unwrap().id;
    assert_eq!(again(&l).below_local(), Some(Item::Host(zoo)));
    l.remove(zoo);
    l.place_local(folder("Work").as_ref());
    assert_eq!(again(&l).below_local(), folder("Work"));
    l.place_local(folder("Home").as_ref());
    assert_eq!(l, before);

    // Something else goes above it, and a pinned host above it makes no difference.
    put(&mut l, &["Work"], "", None);
    assert_eq!(l.below_local(), folder("Home"));
    let next = Some(Item::Local);
    let spot = Spot::Before {
        folder: "".into(),
        next,
    };
    l.place(&[], &["Work".into()], &spot);
    assert_eq!(again(&l).below_local(), folder("Home"));
    assert_eq!(show(&l, "")[0], "Work/");
    l.sort_by_name("");
    let loose = l.by_title("Loose").unwrap().id;
    l.pin(&[loose], true);
    l.place_local(folder("Home").as_ref());
    assert!(!l.has_order(""));
}

#[test]
fn folders_that_are_joined_are_listed_once() {
    let new = || {
        let mut l = Library::default();
        for (name, folder) in [("a", "A/P"), ("b", "B/P"), ("m", ""), ("z", "B/Q")] {
            l.put(host(name, folder));
        }
        l
    };
    let mut l = new();
    put(&mut l, &["A/P", "m", "B/P"], "", None);
    assert_eq!(show(&again(&l), ""), show(&l, ""));
    // Onto the place of the one it is joined with.
    let mut l = new();
    put(&mut l, &["A/P"], "B", Some("P"));
    assert_eq!(
        show(&l, ""),
        ["A/", "B/", " P/", "  a", "  b", " Q/", "  z", "m"]
    );
}

#[test]
fn a_huge_number_in_the_file_leaves_it_readable() {
    let text = "[[order]]\nitems = [9223372036854775807]\n[[host]]\naddress = 'one'";
    let mut l: Library = toml::from_str(text).unwrap();
    l.repair();
    l.put(host("two", ""));
    assert_eq!(show(&again(&l), ""), ["one", "two"]);
}

#[test]
fn serial_hosts_round_trip_and_old_files_still_load() {
    let serial = SerialSettings {
        port: "/dev/ttyUSB0".into(),
        speed: 115200,
        data_bits: DataBits::Seven,
        stop_bits: StopBits::Two,
        parity: Parity::Even,
        flow_control: FlowControl::RtsCts,
        receive_newline: ReceiveNewline::Cr,
        send_newline: SendNewline::Lf,
        local_echo: false,
        sysfs_only: true,
    };
    let mut l = Library::default();
    l.put(Host {
        name: "ESP32-S3 Console".into(),
        folder: "Embedded".into(),
        protocol: Protocol::Serial,
        tag: "dev".into(),
        serial: Some(serial.clone()),
        ..Host::default()
    });
    let text = toml::to_string(&l).unwrap();
    assert!(text.contains("protocol = \"serial\""), "{text}");
    assert!(text.contains("data_bits = \"7\""), "{text}");
    assert!(text.contains("stop_bits = \"2\""), "{text}");
    assert!(text.contains("flow_control = \"rts-cts\""), "{text}");
    // A setting that is off or not the default is kept; a default one is left out.
    assert!(text.contains("receive_newline = \"cr\""), "{text}");
    assert!(text.contains("send_newline = \"lf\""), "{text}");
    assert!(text.contains("local_echo = false"), "{text}");
    assert!(!text.contains("local_echo = true"), "{text}");
    assert!(text.contains("sysfs_only = true"), "{text}");
    let again: Library = toml::from_str(&text).unwrap();
    assert_eq!(again.hosts()[0].protocol, Protocol::Serial);
    assert_eq!(again.hosts()[0].serial.as_ref(), Some(&serial));
    assert_eq!(again.hosts()[0].title(), "ESP32-S3 Console");

    // A file from before serial hosts existed has no serial field.
    let old: Library = toml::from_str("[[host]]\naddress = \"web\"\nprotocol = \"ssh\"\n").unwrap();
    assert!(old.hosts()[0].serial.is_none());
    assert!(!toml::to_string(&old).unwrap().contains("serial"));

    // Keys left out of [host.serial] keep their defaults.
    let minimal: Library =
        toml::from_str("[[host]]\nprotocol = \"serial\"\n[host.serial]\nport = \"COM3\"\n")
            .unwrap();
    let read = minimal.hosts()[0].serial.as_ref().unwrap();
    assert_eq!(read.speed, 115200);
    assert_eq!(read.data_bits, DataBits::Eight);
    assert_eq!(read.stop_bits, StopBits::One);
    assert_eq!(read.parity, Parity::None);
    assert_eq!(read.flow_control, FlowControl::None);
    assert_eq!(read.receive_newline, ReceiveNewline::Auto);
    assert_eq!(read.send_newline, SendNewline::CrLf);
    assert!(read.local_echo);
    assert!(!read.sysfs_only);

    // A broken serial entry without a name still reports its port in problems().
    let broken: Library = toml::from_str(
        "[[host]]\nprotocol = \"serial\"\n[host.serial]\nport = \"COM9\"\nparity = \"bogus\"\n",
    )
    .unwrap();
    let problems = broken.problems();
    assert_eq!(problems.len(), 1);
    assert!(problems[0].starts_with("COM9:"), "{problems:?}");
}

#[test]
fn serial_hosts_are_checked_and_named_by_their_port() {
    let serial = |port: &str, speed| Host {
        protocol: Protocol::Serial,
        serial: Some(SerialSettings {
            port: port.into(),
            speed,
            ..SerialSettings::default()
        }),
        ..Host::default()
    };
    // Empty port means "choose at session start", which is fine.
    assert!(serial("", 9600).check().is_ok());
    assert!(serial("COM3", 115200).check().is_ok());
    assert!(serial("/dev/ttyUSB0", 12_000_000).check().is_ok());
    for speed in [0, 49, 12_000_001, u32::MAX] {
        assert_eq!(
            serial("COM3", speed).check().unwrap_err(),
            "Serial speed must be from 50 to 12000000"
        );
    }
    for port in ["COM\n3", "COM\u{0}3", "/dev/tty\r"] {
        assert_eq!(
            serial(port, 9600).check().unwrap_err(),
            "Invalid serial port"
        );
    }
    assert_eq!(serial("COM3", 9600).title(), "COM3");
    assert_eq!(serial("", 9600).title(), "Serial");
    let named = Host {
        name: "Board".into(),
        ..serial("/dev/ttyUSB0", 9600)
    };
    assert_eq!(named.title(), "Board");
    assert_eq!(named.target(), "/dev/ttyUSB0");
    assert_eq!(serial("", 9600).target(), "");
    assert_eq!(
        SerialSettings {
            port: r"\\.\com12".into(),
            ..SerialSettings::default()
        }
        .port_key(),
        "COM12"
    );
    assert_eq!(
        SerialSettings {
            port: "/dev/ttyUSB0".into(),
            ..SerialSettings::default()
        }
        .port_key(),
        "/dev/ttyUSB0"
    );
    // A serial host has no network address, and its port does not make one.
    let mut library = Library::default();
    let id = library.put(serial("/dev/ttyUSB0", 115200));
    let saved = library.host(id).unwrap();
    assert_eq!(library.door(saved), None);
    assert_eq!(saved.port(), 0);
}

#[test]
fn serial_summary_reads_like_a_terminal_setting() {
    let settings = SerialSettings::default();
    assert_eq!(settings.summary(), "115200 8N1");
    let xon_xoff = SerialSettings {
        flow_control: FlowControl::XonXoff,
        ..SerialSettings::default()
    };
    assert_eq!(xon_xoff.summary(), "115200 8N1 · XON/XOFF");
    let eight_e_one = SerialSettings {
        port: "/dev/ttyUSB0".into(),
        speed: 9600,
        parity: Parity::Even,
        flow_control: FlowControl::None,
        ..SerialSettings::default()
    };
    assert_eq!(eight_e_one.summary(), "9600 8E1");
    let one_point_five = SerialSettings {
        speed: 300,
        data_bits: DataBits::Seven,
        stop_bits: StopBits::OnePointFive,
        parity: Parity::Mark,
        flow_control: FlowControl::DsrDtr,
        ..SerialSettings::default()
    };
    assert_eq!(one_point_five.summary(), "300 7M1.5 · DSR/DTR");
}

#[test]
fn imports_mobaxterm_serial_sessions() {
    let file = "[Bookmarks]\r\nSubRep=Embedded\r\nImgNum=42\r\n\
        board= #131#8%0%100115200%3%0%0%1%2%COM3 (USB-SERIAL CH340 (COM3))#MobaFont%10%0%0%-1\r\n\
        console= #131#8%-2%1009600%3%0%0%1%2%COM7#MobaFont%10%0%0%-1\r\n\
        fast= #131#8%0%1000500%3%0%0%1%2%COM8#MobaFont%10%0%0%-1\r\n\
        odd= #131#8%0%not-a-baud%%%%%%COM9#MobaFont%10%0%0%-1\r\n";
    let got = mobaxterm(file.as_bytes());
    assert_eq!(got.skipped, [""; 0]);
    let list: Vec<_> = got
        .hosts
        .iter()
        .map(|h| {
            let serial = h.serial.as_ref().unwrap();
            (
                h.folder.as_str(),
                h.title(),
                h.protocol,
                serial.port.as_str(),
                serial.speed,
            )
        })
        .collect();
    assert_eq!(
        list,
        [
            ("Embedded", "board", Protocol::Serial, "COM3", 115200),
            ("Embedded", "console", Protocol::Serial, "COM7", 9600),
            ("Embedded", "fast", Protocol::Serial, "COM8", 1_000_500),
            ("Embedded", "odd", Protocol::Serial, "COM9", 115200),
        ]
    );
    assert!(got.ignored.contains("serial line settings"));
    assert!(got.ignored.contains("serial speed"));
    let board = got.hosts.iter().find(|h| h.title() == "board").unwrap();
    assert_eq!(board.import_notes, ["Not imported: serial line settings"]);
    let odd = got.hosts.iter().find(|h| h.title() == "odd").unwrap();
    assert_eq!(odd.import_notes, ["Not imported: serial speed"]);
}
