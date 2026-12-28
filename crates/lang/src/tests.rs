use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use super::*;

/// The texts in the code by key, and the file one is in.
struct Used {
    keys: BTreeMap<String, String>,
    /// Texts whose places and values don't match.
    odd: Vec<String>,
    /// Texts that are shown without asking for a translation.
    bare: Vec<String>,
}

fn sources(folder: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The string literal that `code` starts with, as the compiler reads it, and what is behind it.
fn literal(code: &str) -> Option<(String, &str)> {
    let code = code.trim_start().strip_prefix('"')?;
    let mut end = 0;
    let bytes = code.as_bytes();
    while bytes.get(end)? != &b'"' {
        end += if bytes[end] == b'\\' { 2 } else { 1 };
    }
    let mut text = String::new();
    let mut rest = &code[..end];
    // A line that ends with a backslash goes on at the next word.
    while let Some((before, after)) = rest.split_once("\\\n") {
        text.push_str(before);
        rest = after.trim_start();
    }
    text.push_str(rest);
    let mut plain = text;
    while let Some(at) = plain.find("\\u{") {
        let end = at + plain[at..].find('}')?;
        let c = u32::from_str_radix(&plain[at + 3..end], 16).ok()?;
        plain.replace_range(at..=end, &char::from_u32(c)?.to_string());
    }
    Some((unescaped(&plain), &code[end + 1..]))
}

/// The names in braces.
fn places(text: &str) -> BTreeSet<String> {
    let parts = text.split('{').skip(1);
    let names = parts.filter_map(|p| p.split_once('}'));
    names.map(|(name, _)| name.to_owned()).collect()
}

/// The names of the values behind the text of a `tf!`.
fn values(code: &str) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let (mut depth, mut start, mut quoted) = (0, true, false);
    let mut chars = code.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        match c {
            '\\' if quoted => {
                chars.next();
            }
            '"' => quoted = !quoted,
            _ if quoted => {}
            '(' | '[' | '{' => depth += 1,
            ')' if depth == 0 => break,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => start = true,
            c if start && (c.is_alphabetic() || c == '_') => {
                let name = code[at..].split(|c: char| !c.is_alphanumeric() && c != '_');
                names.extend(name.take(1).map(str::to_owned));
                start = false;
            }
            _ => {}
        }
    }
    names
}

fn used() -> Used {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    for one in fs::read_dir(crates).unwrap() {
        let source = one.unwrap().path().join("src");
        if source.is_dir() && !source.starts_with(env!("CARGO_MANIFEST_DIR")) {
            sources(&source, &mut files);
        }
    }
    files.sort();
    let mut out = Used {
        keys: BTreeMap::new(),
        odd: Vec::new(),
        bare: Vec::new(),
    };
    for file in files {
        if file.ends_with("demo.rs") {
            continue;
        }
        let code = fs::read_to_string(&file).unwrap().replace("\r\n", "\n");
        let code = code.split("\n#[cfg(test)]\nmod ").next().unwrap();
        let code = code.split("\n#[cfg(all(test").next().unwrap();
        let name = file.strip_prefix(crates).unwrap().display().to_string();
        let mut add = |key: String| {
            out.keys.entry(key).or_insert_with(|| name.clone());
        };
        // The names of what takes a text, and the bracket behind.
        let calls = code.match_indices('(').map(|(at, _)| {
            let before = &code[..at];
            let word = before.rfind(|c: char| !c.is_alphanumeric() && c != '_' && c != '!');
            (&before[word.map_or(0, |w| w + 1)..], &code[at + 1..])
        });
        for (call, inside) in calls {
            let Some((text, behind)) = literal(inside) else {
                continue;
            };
            match call {
                "t" | "later" => add(text),
                "tf!" => {
                    if places(&text) != values(behind) {
                        out.odd.push(format!("{name}: {text}"));
                    }
                    add(text);
                }
                "t_in" => {
                    let behind = behind.trim_start().strip_prefix(',');
                    let (of, _) = behind.and_then(literal).expect("a place and a text");
                    add(format!("{text}|{of}"));
                }
                "text" | "say" | "label" | "help" | "placeholder" | "hint" => {
                    let is_name = matches!(text.as_str(), "CPU" | "root");
                    if !is_name && text.matches(|c: char| c.is_ascii_alphabetic()).count() > 1 {
                        out.bare.push(format!("{name}: {call}({text:?})"));
                    }
                }
                _ => {}
            }
        }
    }
    out
}

fn line(key: &str) -> String {
    let key = key.replace('\\', "\\\\").replace('"', "\\\"");
    let key = key.replace('\n', "\\n").replace('\r', "\\r");
    format!("\"{key}\" = \"\"")
}

#[test]
fn the_table_fits_the_code() {
    let used = used();
    assert!(
        used.keys.len() > 900,
        "only {} texts found",
        used.keys.len()
    );
    let mut wrong = Vec::new();
    let mut seen = BTreeSet::new();
    for (at, line) in ZH.lines().enumerate() {
        let at = at + 1;
        let Some((key, text)) = read(line).next() else {
            if !line.is_empty() && !line.starts_with('#') {
                wrong.push(format!("line {at} is not `\"English\" = \"Chinese\"`"));
            }
            continue;
        };
        if !seen.insert(key) {
            wrong.push(format!("line {at} is there twice: {key}"));
        }
        if !used.keys.contains_key(key) {
            wrong.push(format!("line {at} is not in the code any more: {key}"));
        }
        if !text.is_empty() && places(key) != places(text) {
            wrong.push(format!("line {at} has other names in braces: {key}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "crates/lang/src/zh.toml:\n{}",
        wrong.join("\n")
    );
}

#[test]
fn values_have_a_place_and_places_a_value() {
    let odd = used().odd;
    assert!(
        odd.is_empty(),
        "tf! with names that don't match:\n{}",
        odd.join("\n")
    );
}

#[test]
fn texts_ask_for_their_translation() {
    let bare = used().bare;
    assert!(
        bare.is_empty(),
        "put t(...) around the text:\n{}",
        bare.join("\n")
    );
}

/// Never fails, as not everyone who adds a text speaks Chinese. The text shows in English then.
#[test]
fn list_what_is_not_translated() {
    let used = used();
    let missing = used.keys.iter().filter(|(k, _)| chinese(k).is_none());
    for (key, file) in missing {
        println!("# {file}\n{}", line(key));
    }
}

#[test]
fn the_system_decides_only_for_simplified_chinese() {
    let of = |tag: &str| Language::of_system(&[tag]);
    for tag in [
        "zh",
        "zh-CN",
        "zh_CN",
        "zh-SG",
        "zh-Hans",
        "zh-Hans-CN",
        "zh-Hans-HK",
    ] {
        assert_eq!(of(tag), Language::Chinese, "{tag}");
    }
    for tag in [
        "zh-TW",
        "zh-HK",
        "zh-MO",
        "zh-Hant",
        "zh-Hant-CN",
        "en-US",
        "de",
        "zha",
        "",
    ] {
        assert_eq!(of(tag), Language::English, "{tag}");
    }
    assert_eq!(Language::of_system(&["en-US", "zh-CN"]), Language::English);
    assert_eq!(Language::of_system(&[] as &[&str]), Language::English);
}

#[test]
fn values_go_where_their_names_are() {
    let (one, two) = ("{two}", 2);
    let filled = fill("{two}: {one} {three} {", &[("one", &one), ("two", &two)]);
    assert_eq!(filled, "2: {two} {three} {");
    assert_eq!(tf!("{one} and {n}", one, n = two + 1), "{two} and 3");
}

#[test]
fn a_table_is_read_line_by_line() {
    let table = "# about\n\"a \\\"b\\\"\\n\" = \"c = d\"\n\nnothing\n";
    let read: Vec<_> = read(table).collect();
    assert_eq!(read, [("a \"b\"\n", "c = d")]);
}
