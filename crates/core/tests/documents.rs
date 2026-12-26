//! What the documents say about `hosts.toml` has to be true.

use std::path::Path;

use tty_core::import::any;
use tty_core::{Library, load};

fn blocks<'a>(page: &'a str, kind: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    for part in page.split(&format!("```{kind}\n")).skip(1) {
        out.push(part.split("```").next().unwrap());
    }
    out
}

fn page(name: &str) -> String {
    let docs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/hosts");
    // Git may write Windows' line ends.
    std::fs::read_to_string(docs.join(name))
        .unwrap()
        .replace("\r\n", "\n")
}

#[test]
fn the_examples_of_a_host_list_can_be_used() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hosts.toml");
    let mut seen = 0;
    let pages = [page("README.md"), page("fields.md")];
    let example = page("examples/hosts.toml");
    let written = pages.iter().flat_map(|p| blocks(p, "toml"));
    for text in written.chain([example.as_str()]) {
        std::fs::write(&path, text).unwrap();
        let mut library: Library = load(&path).unwrap();
        library.repair();
        assert!(!library.hosts().is_empty(), "{text}");
        assert!(library.problems().is_empty(), "{text}");
        for host in library.hosts() {
            assert_eq!(host.check(), Ok(()), "{text}");
            assert!(library.route(host).is_ok(), "{text}");
        }
        // A key with a typing error would be missing when it is written again.
        let known: toml::Table = toml::from_str(&toml::to_string(&library).unwrap()).unwrap();
        let written: toml::Table = toml::from_str(text).unwrap();
        for (here, there) in tables(&written).zip(tables(&known)) {
            assert!(here.keys().all(|k| there.contains_key(k)), "{text}");
        }
        seen += 1;
    }
    assert_eq!(seen, 7);
}

fn tables(library: &toml::Table) -> impl Iterator<Item = &toml::Table> {
    let hosts = library["host"].as_array().unwrap();
    hosts.iter().map(|h| h.as_table().unwrap())
}

#[test]
fn the_examples_of_an_import_can_be_imported() {
    let page = page("generate.md");
    for (kind, hosts) in [("csv", 3), ("text", 2), ("ini", 2)] {
        let found = any("list", blocks(&page, kind)[0].as_bytes()).unwrap();
        assert_eq!(
            (found.hosts.len(), found.skipped.len()),
            (hosts, 0),
            "{kind}"
        );
    }
    let table = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/hosts/examples/servers.csv"),
    );
    assert_eq!(
        blocks(&page, "csv")[0],
        table.unwrap().replace("\r\n", "\n")
    );
}
