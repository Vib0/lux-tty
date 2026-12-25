use tty_core::{Host, Library, Tag, TagColor};

fn read(text: &str) -> Library {
    let mut library: Library = toml::from_str(text).unwrap();
    library.repair();
    library
}

fn host(name: &str, tag: &str) -> Host {
    Host {
        name: name.into(),
        address: format!("{name}.example"),
        tag: tag.into(),
        ..Host::default()
    }
}

fn names(library: &Library) -> Vec<&str> {
    library.tags().iter().map(|t| t.name.as_str()).collect()
}

fn marks(library: &Library) -> Vec<&str> {
    library.hosts().iter().map(|h| h.tag.as_str()).collect()
}

#[test]
fn a_list_from_before_keeps_its_tags() {
    let library = read(
        r#"
        [[host]]
        name = "web"
        protocol = "ssh"
        address = "10.0.0.1"
        tag = "prod"
        [[host]]
        address = "10.0.0.2"
        "#,
    );
    assert_eq!(names(&library), ["prod", "test", "home"]);
    let [web, other] = library.hosts() else {
        panic!("two hosts");
    };
    assert!(library.is_prod(web) && !library.is_prod(other));
    assert_eq!(library.tag_of(other), None);
    let colors: Vec<TagColor> = library.tags().iter().map(|t| t.color).collect();
    assert_eq!(colors, [TagColor::Red, TagColor::Yellow, TagColor::Blue]);
}

#[test]
fn tags_can_be_written_by_hand() {
    let library = read(
        r#"
        [[host]]
        address = "a"
        tag = "CUSTOMER a"
        [[host]]
        address = "b"
        tag = "prd-eu"
        [[host]]
        address = "c"
        tag = "preprod"
        [[host]]
        address = "d"
        tag = "none"
        [[tag]]
        name = " Customer A "
        color = "grey"
        production = true
        [[tag]]
        name = "Live"
        [[tag]]
        name = "calm prod"
        color = "no such colour"
        production = false
        [[tag]]
        name = "customer a"
        color = "red"
        [[tag]]
        color = "red"
        "#,
    );
    let tag = |name: &str, color, production| Tag {
        name: name.into(),
        color,
        production,
    };
    let made = library.tag("preprod").unwrap();
    assert_eq!((made.color, made.production), (TagColor::Yellow, false));
    assert_eq!(
        library.tags()[..4],
        [
            tag("Customer A", TagColor::Gray, true),
            tag("Live", TagColor::Red, true),
            tag("calm prod", TagColor::Gray, false),
            tag("prd-eu", TagColor::Red, true),
        ]
    );
    assert_eq!(marks(&library), ["Customer A", "prd-eu", "preprod", ""]);
}

#[test]
fn what_is_saved_comes_back() {
    let mut library = Library::default();
    library.put(host("a", "mine"));
    library.add_folder("Work");
    let text = toml::to_string_pretty(&library).unwrap();
    assert_eq!(read(&text), library, "{text}");
    // All of them removed is not the same as a list from before there were any.
    let all: Vec<String> = names(&library).into_iter().map(Into::into).collect();
    library.change_tags(&[], &all).unwrap();
    let text = toml::to_string_pretty(&library).unwrap();
    let back = read(&text);
    assert!(back.tags().is_empty(), "{text}");
    assert_eq!(marks(&back), [""]);
}

#[test]
fn names_are_short_and_hide_nothing() {
    let mut library = Library::default();
    let long = "x".repeat(100);
    library.put(host("a", "a\u{202e}b\n"));
    library.put(host("b", &long));
    assert_eq!(marks(&library), ["ab", &long[..32]]);
    for at in 0..300 {
        library.put(host("c", &format!("eu prod {at}")));
    }
    assert_eq!(library.tags().len(), 100);
    // Still as careful with the ones that are not in the list.
    assert!(library.is_prod(library.hosts().last().unwrap()));
}

#[test]
fn hosts_go_along_when_tags_change() {
    let mut library = Library::default();
    for tag in ["prod", "test", "home", "other"] {
        library.put(host(tag, tag));
    }
    let named = |old: &str, new: &str| (old.to_owned(), Tag::usual(new));
    let twice = [named("prod", "x"), named("test", "X")];
    assert!(library.change_tags(&twice, &[]).is_err());
    assert!(library.change_tags(&[named("", " ")], &[]).is_err());
    assert_eq!(marks(&library), ["prod", "test", "home", "other"]);

    // Two that swap names, a new one, and one this window knows nothing of.
    let edits = [
        named("prod", "test"),
        named("test", "prod"),
        named("", "new"),
    ];
    library.change_tags(&edits, &["home".into()]).unwrap();
    assert_eq!(marks(&library), ["test", "prod", "", "other"]);
    assert_eq!(names(&library), ["test", "prod", "new", "other"]);
}

#[test]
fn undoing_brings_removed_tags_back() {
    let mut library = Library::default();
    library.put(host("a", "prod"));
    let before = library.clone();
    library.change_tags(&[], &["prod".into()]).unwrap();
    let after = library.clone();
    assert!(library.put_back(&before, &after));
    assert_eq!(library, before);
}

#[test]
fn words_of_other_programs() {
    let mut library = Library::default();
    for tag in [
        "PRD",
        "Staging",
        "Development",
        "devices",
        "linux, live",
        "web;db",
        "n/a",
        "-",
    ] {
        library.bring(host("a", tag));
    }
    let after = ["prod", "test", "test", "devices", "prod", "web", "", ""];
    assert_eq!(marks(&library), after);
    // A tag of that very name comes first.
    library
        .change_tags(&[(String::new(), Tag::usual("Staging"))], &[])
        .unwrap();
    library.bring(host("b", "staging"));
    assert_eq!(marks(&library).last(), Some(&"Staging"));
}

#[test]
fn a_wrong_value_leaves_out_only_its_host() {
    let text = r#"
        [[host]]
        name = "fine"
        address = "a"
        tag = 7
        id = 1
        [[host]]
        name = "web"
        address = "b"
        port = 70000
        note = "kept"
        id = 2
        [[host]]
        address = "c"
        protocol = "telnet"
        [[host]]
        name = "several"
        address = "d"
        tag = ["web", "live"]
        [[host]]
        name = "odd"
        address = "e"
        tag = { a = 1 }
        [[tag]]
        name = "x"
        color = 5
        production = "yes"
        [[tag]]
        name = ["no"]
    "#;
    let mut library = read(text);
    let titles: Vec<&str> = library.hosts().iter().map(Host::title).collect();
    assert_eq!(titles, ["fine", "several", "odd"]);
    assert_eq!(marks(&library), ["7", "live", ""]);
    assert!(library.tag("x").unwrap().production);
    let problems = [
        "web: port can't be 70000",
        "c: protocol can't be \"telnet\"",
    ];
    assert_eq!(library.problems(), problems);

    // They stay in the file, and no other host gets their number.
    let new = library.put(host("new", ""));
    assert_ne!(new.0, 2);
    let saved = toml::to_string_pretty(&library).unwrap();
    assert!(saved.contains("70000") && saved.contains("kept"), "{saved}");
    let back = read(&saved);
    assert_eq!(back, library);
    let mended = read(&saved.replace("70000", "7000").replace("telnet", "ssh"));
    assert_eq!(mended.problems(), Vec::<String>::new());
    assert_eq!(mended.by_title("web").unwrap().id.0, 2);
}

#[test]
fn what_sounds_like_production_counts_as_it() {
    for name in [
        "prod",
        "PRD-eu",
        "eu-prod",
        "shop live",
        "home_prod",
        "prod1",
        "prod-test",
    ] {
        assert!(Tag::usual(name).production, "{name}");
    }
    for name in [
        "pre-prod",
        "non-prod",
        "not live",
        "test prod",
        "preprod",
        "product",
        "alive",
    ] {
        assert!(!Tag::usual(name).production, "{name}");
    }
}

#[test]
fn of_several_tags_the_most_careful_counts() {
    let mut text = String::from(
        r#"
        [[host]]
        address = "a"
        tag = ["eu", "Customer"]
        [[host]]
        address = "b"
        tag = ["eu", "prod"]
        [[tag]]
        name = "prod"
        production = false
        [[tag]]
        name = "customer"
        "#,
    );
    // A second description makes it production.
    text.push_str("[[tag]]\nname = \"customer\"\nproduction = true\n");
    let library = read(&text);
    assert_eq!(marks(&library), ["customer", "prod"]);
    assert!(library.is_prod(&library.hosts()[0]));
}

#[test]
fn no_tag_for_production_is_ever_dropped() {
    let mut text = String::new();
    for at in 0..300 {
        text.push_str(&format!("[[tag]]\nname = \"site {at}\"\n"));
    }
    text.push_str("[[tag]]\nname = \"last\"\nproduction = true\n");
    text.push_str("[[host]]\naddress = \"a\"\ntag = \"last\"\n");
    let library = read(&text);
    assert_eq!(library.tags().len(), 101);
    assert!(library.is_prod(&library.hosts()[0]));
}

#[test]
fn a_jump_host_that_is_left_out_is_not_looked_up() {
    let library = read(
        r#"
        [[host]]
        name = "gate"
        address = "10.0.0.1"
        port = 70000
        jump = "outer"
        id = 5
        [[host]]
        name = "web"
        address = "10.0.0.2"
        jump = "gate"
        id = 5
        "#,
    );
    let web = library.by_title("web").unwrap();
    assert_ne!(web.id.0, 5);
    let refusal = library.route(web).unwrap_err();
    assert!(refusal.contains("gate skipped"), "{refusal}");
    assert!(library.takes_over("gate") && library.takes_over("outer"));
    assert!(!library.takes_over("other"));
}
