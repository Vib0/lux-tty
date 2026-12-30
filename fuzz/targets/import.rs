//! A file somebody picked in "Import from a file", read and merged as the app does it.
#![no_main]

use libfuzzer_sys::fuzz_target;
use tty_core::{Host, Library, Settings, Theme, import, setup};

/// One line of an inventory can stand for thousands of hosts, and the app looks at one of them at a time.
const LOOKED_AT: usize = 20;

fn here() -> Library {
    let mut library = Library::default();
    for (name, address, folder, tag) in [
        ("web", "web.example", "Work", "prod"),
        ("gate", "192.0.2.1", "", ""),
        ("old", "old.example", "Work/Old", "test"),
    ] {
        library.put(Host {
            name: name.into(),
            address: address.into(),
            folder: folder.into(),
            tag: tag.into(),
            jump: if name == "old" { "gate" } else { "" }.into(),
            ..Host::default()
        });
    }
    library
}

/// What the list of hosts does with its hosts.
fn show(library: &Library) {
    library.tree("");
    library.tree("we");
    for host in library.hosts().iter().take(LOOKED_AT) {
        let _ = library.route(host);
        let _ = library.tunnel(host);
        library.tag_of(host);
    }
}

fn merge(found: &setup::Setup) {
    let (here, settings, themes) = (here(), Settings::default(), Theme::built_in());
    found.compare_hosts(&here);
    found.compare_tags(&here);
    found.compare_themes(&themes);
    found.new_commands(&settings);
    for replace in [false, true] {
        found.arriving(&here, replace);
        found.arriving_themes(&themes, replace);
        found.warnings(&here, replace);
        let mut after = here.clone();
        found.merge_hosts(&mut after, replace);
        show(&after);
        let text = setup::write(&after, &found.settings_for(&settings), &themes);
        setup::read(text.expect("can be written").as_bytes()).expect("can be read again");
    }
}

fuzz_target!(|bytes: &[u8]| {
    if setup::is_setup(bytes) || setup::is_host_list(bytes) {
        let found = match setup::is_setup(bytes) {
            true => setup::read(bytes),
            false => setup::read_host_list(bytes),
        };
        if let Ok(found) = found {
            merge(&found);
        }
        return;
    }
    if let Ok(found) = import::any("Office PC.rdp", bytes) {
        let here = here();
        let mut library = here.clone();
        for host in found.hosts {
            assert!(host.check().is_ok(), "a host that can't be used");
            here.takes_over(host.title());
            library.bring(host);
        }
        show(&library);
        import::export(&library);
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        import::ssh_config(text);
        if let Some(theme) = Theme::parse("x", text) {
            let again = Theme::parse("x", &theme.to_text());
            assert_eq!(again.as_ref(), Some(&theme));
        }
    }
});
