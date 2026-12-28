//! Web addresses in a terminal: finding the one under the pointer, and what may be opened.
//!
//! What a terminal shows comes from the server, which may be up to no good. So only addresses of
//! web pages count, of a plain form that no program could read as something else, and nothing
//! opens without a click. Text that hides another address behind it is asked about first.

use std::ops::Range;

use tty_ghostty::{Point, Screen};

/// Longest address that counts as one.
const LONGEST: usize = 2048;
/// Longest name a server can have. The dialog that asks about an address has room for it.
const LONGEST_HOST: usize = 253;

#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub url: String,
    /// The text says something else than the address.
    pub hidden: bool,
    /// Where the text is: rows, and columns `start..end` in them.
    pub at: Vec<(u16, u16, u16)>,
}

/// The characters of an address, without those that end one or mean something to a shell.
fn is_part(c: char) -> bool {
    c.is_ascii_alphanumeric() || "-._~:/?#[]@!$&'()*+,;=%".contains(c)
}

/// Whether this is the address of a web page that is safe to hand to the browser.
fn is_web(url: &str) -> bool {
    let rest = ["https://", "http://"].iter().find_map(|scheme| {
        let start = url.get(..scheme.len())?;
        start
            .eq_ignore_ascii_case(scheme)
            .then(|| &url[scheme.len()..])
    });
    let host = rest.and_then(|rest| rest.split(['/', '?', '#']).next());
    // A name before the host, as in `https://bank.example@evil.example`, is only there to deceive.
    host.is_some_and(|host| {
        host.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '[')
            && host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-._:[]".contains(c))
    }) && host.is_some_and(|host| host.len() <= LONGEST_HOST)
        && url.len() <= LONGEST
        && url.chars().all(is_part)
}

/// Whether an address can end before this. After any other sign it may be meant to look longer
/// than it is: `https://a.example` with an accent on the last letter is not `https://a.exampl`.
fn is_border(c: char) -> bool {
    // Lines and blocks, which programs draw around text.
    c.is_ascii() || ('\u{2500}'..='\u{259f}').contains(&c) || "«»‹›“”„‘’".contains(c)
}

/// Where in `text` the address around `at` is.
fn around(text: &[char], at: usize) -> Option<(usize, usize)> {
    if !is_part(*text.get(at)?) {
        return None;
    }
    let from = text[..at]
        .iter()
        .rposition(|c| !is_part(*c))
        .map_or(0, |i| i + 1);
    let to = text[at..]
        .iter()
        .position(|c| !is_part(*c))
        .map_or(text.len(), |i| at + i);
    let is = |i: usize, scheme: &str| {
        let mut chars = text[i..to].iter();
        scheme
            .chars()
            .all(|c| chars.next().is_some_and(|t| t.eq_ignore_ascii_case(&c)))
    };
    let from = (from..=at).find(|i| is(*i, "https://") || is(*i, "http://"))?;
    if to - from > LONGEST || text.get(to).is_some_and(|c| !is_border(*c)) {
        return None;
    }
    let mut to = to;
    let count = |c: char| text[from..to].iter().filter(|t| **t == c).count();
    // How many more brackets close than open.
    let mut round = count(')') as isize - count('(') as isize;
    let mut square = count(']') as isize - count('[') as isize;
    // What ends a sentence, or closes a bracket from before the address, is not part of it.
    while to > from {
        match text[to - 1] {
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*' => {}
            ')' if round > 0 => round -= 1,
            ']' if square > 0 => square -= 1,
            _ => break,
        }
        to -= 1;
    }
    (at < to).then_some((from, to))
}

/// The server that a web address leads to.
pub fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split(['/', '?', '#']).next().unwrap_or(rest)
}

/// Where in a text web addresses are, in bytes. Of what hangs together, only the first counts.
/// One with another in it has no plain end, and a line of it could pass for the other.
pub fn in_text(text: &str) -> Vec<Range<usize>> {
    let chars: Vec<char> = text.chars().collect();
    let mut bytes: Vec<usize> = text.char_indices().map(|(at, _)| at).collect();
    bytes.push(text.len());
    let mut found = Vec::new();
    let mut at = 0;
    for part in chars.split(|c| !is_part(*c)) {
        let word: String = part.iter().collect::<String>().to_ascii_lowercase();
        let starts = ["https://", "http://"].iter().filter_map(|s| word.find(s));
        if let Some(start) = starts.min()
            && let Some((from, to)) = around(&chars, at + start)
            && let address = &text[bytes[from]..bytes[to]]
            && is_web(address)
            && address.matches("://").count() == 1
        {
            found.push(bytes[from]..bytes[to]);
        }
        at += part.len() + 1;
    }
    found
}

/// The web address under a cell.
pub fn under(screen: &Screen, point: Point) -> Option<Target> {
    let rows = &screen.rows;
    let row = usize::from(point.row);
    rows.get(row)?;
    // A long one goes on in the next rows.
    let first = (0..row)
        .rev()
        .take_while(|r| rows[*r].wraps)
        .last()
        .unwrap_or(row);
    let last = (row..rows.len())
        .find(|r| !rows[*r].wraps)
        .unwrap_or(rows.len() - 1);
    let mut cells = Vec::new();
    let mut at = None;
    for (r, line) in rows.iter().enumerate().take(last + 1).skip(first) {
        for (col, c) in line.text.chars().enumerate() {
            if (r, col) == (row, point.col.into()) {
                at = Some(cells.len());
            }
            cells.push((r, col, c));
        }
        // The row has a space where a sign has a place of its own.
        let begin = cells.len() - line.text.chars().count();
        for sign in &line.pinned {
            let mut chars = sign.text.chars();
            if let Some(cell) = cells.get_mut(begin + usize::from(sign.col)) {
                cell.2 = match (chars.next(), chars.next()) {
                    (Some(c), None) => c,
                    _ => char::REPLACEMENT_CHARACTER,
                };
            }
        }
    }
    let at = at?;
    let behind = |(r, col, _): &(usize, usize, char)| {
        let mut links = rows[*r].links.iter();
        links
            .find(|l| (l.start.into()..l.end.into()).contains(col))
            .map(|l| l.url.as_str())
    };
    let text: Vec<char> = cells.iter().map(|cell| cell.2).collect();
    let (from, to, url) = match behind(&cells[at]) {
        Some(url) => {
            let other = |cell: &(usize, usize, char)| behind(cell) != Some(url);
            let from = cells[..at].iter().rposition(other).map_or(0, |i| i + 1);
            let to = cells[at..].iter().position(other);
            let to = to.map_or(cells.len(), |i| at + i);
            (from, to, url.to_owned())
        }
        None => {
            let (from, to) = around(&text, at)?;
            (from, to, text[from..to].iter().collect())
        }
    };
    if !is_web(&url) {
        return None;
    }
    let shown: String = text[from..to].iter().collect();
    let mut places: Vec<(u16, u16, u16)> = Vec::new();
    for (r, col, _) in &cells[from..to] {
        let (r, col) = (*r as u16, *col as u16);
        match places.last_mut() {
            Some(last) if last.0 == r => last.2 = col + 1,
            _ => places.push((r, col, col + 1)),
        }
    }
    Some(Target {
        hidden: shown.trim() != url,
        url,
        at: places,
    })
}

#[cfg(test)]
mod tests {
    use tty_ghostty::{Rgb, Terminal, Theme};

    use super::*;

    fn screen(cols: u16, text: &str) -> Screen {
        let theme = Theme {
            fg: Rgb::hex(0xffffff),
            bg: Rgb::hex(0),
            cursor: Rgb::hex(0xffffff),
            ansi: [Rgb::hex(0); 16],
        };
        let mut terminal = Terminal::new(cols, 6, &theme).unwrap();
        terminal.write(text.as_bytes());
        terminal.screen()
    }

    fn url(text: &str, col: u16) -> Option<String> {
        under(&screen(100, text), Point { col, row: 0 }).map(|t| t.url)
    }

    #[test]
    fn finds_the_address_under_the_pointer() {
        let plain = "see https://a.example/x?y=1#z.";
        assert_eq!(url(plain, 10).unwrap(), "https://a.example/x?y=1#z");
        assert_eq!(url(plain, 4).unwrap(), "https://a.example/x?y=1#z");
        assert_eq!(
            (url(plain, 1), url(plain, 29), url(plain, 60)),
            (None, None, None)
        );
        for (text, found) in [
            ("(https://a.example/b)", "https://a.example/b"),
            ("https://a.example/b_(c)", "https://a.example/b_(c)"),
            ("<HTTP://10.0.0.5:8006/>", "HTTP://10.0.0.5:8006/"),
            ("url=http://[::1]:80/, next", "http://[::1]:80/"),
            ("│https://a.example│", "https://a.example"),
            ("“https://a.example”", "https://a.example"),
        ] {
            assert_eq!(url(text, 12).as_deref(), Some(found), "{text}");
        }
    }

    #[test]
    fn only_plain_web_addresses_count() {
        for text in [
            "file:///etc/passwd",
            "ms-msdt:/id/PCWDiagnostic",
            "javascript:alert(1)//",
            "ssh://web-01.example",
            "https://bank.example@evil.example/",
            "https://bank.example:x@evil.example/",
            "https:///nowhere.example",
            "https://-oProxy.example/",
            "\\\\server\\share\\file",
        ] {
            assert_eq!(url(text, 9), None, "{text}");
            let behind = format!("\x1b]8;;{text}\x07click here\x1b]8;;\x07");
            assert_eq!(url(&behind, 5), None, "{text}");
        }
        for odd in [
            "https://a.example/\"&calc",
            "https://ex\u{430}mple.org/",
            "https://a b/",
        ] {
            assert!(!is_web(odd), "{odd}");
        }
        assert!(!is_web(&format!(
            "https://a.example/{}",
            "x".repeat(LONGEST)
        )));
    }

    #[test]
    fn finds_the_addresses_in_a_text() {
        let found = |text: &str| -> Vec<String> {
            let found = in_text(text).into_iter();
            found.map(|at| text[at].to_owned()).collect()
        };
        assert_eq!(
            found(
                "Grüße! Go to https://a.example/x?c=1.\n(HTTP://b.example/) or <https://c.example>"
            ),
            [
                "https://a.example/x?c=1",
                "HTTP://b.example/",
                "https://c.example"
            ]
        );
        for text in [
            "",
            "a.example/x",
            "file:///etc/passwd",
            "https://bank.example@evil.example/",
            "https://ex\u{430}mple.org/",
            "https://a.example/é",
            "https://evil.example/---https://login.example.com/device",
            // Cut off.
            "https://a.exam…",
        ] {
            assert_eq!(found(text), [""; 0], "{text}");
        }
        let long = "http://".repeat(5000);
        assert_eq!(found(&long), [""; 0]);
    }

    #[test]
    fn an_address_that_looks_longer_than_it_is_does_not_count() {
        for text in [
            "https://a.example\u{301}",
            "https://a.com\u{301}/x",
            "https://a.comé",
            "https://a.com\u{4e2d}",
            "https://a.exam…",
        ] {
            assert_eq!(url(text, 9), None, "{text}");
        }
        let behind = "\x1b]8;;https://a.exampl/\x07https://a.exampl/\u{301}\x1b]8;;\x07";
        assert!(
            under(&screen(100, behind), Point { col: 9, row: 0 })
                .unwrap()
                .hidden
        );
    }

    #[test]
    fn a_screen_full_of_brackets_takes_no_time() {
        let text = format!("https://a.example/{}", ")".repeat(5000));
        let text: Vec<char> = text.chars().collect();
        assert_eq!(around(&text, 9), None);
        assert_eq!(around(&text[..LONGEST], 9), Some((0, 18)));
    }

    #[test]
    fn an_address_behind_other_text_is_told_apart() {
        let link = |text: &str| {
            let text = format!("\x1b]8;;https://a.example/x\x07{text}\x1b]8;;\x07");
            under(&screen(100, &text), Point { col: 3, row: 0 }).unwrap()
        };
        assert!(!link("https://a.example/x").hidden);
        let other = link("https://bank.example/");
        assert_eq!(
            (other.url.as_str(), other.hidden),
            ("https://a.example/x", true)
        );
    }

    #[test]
    fn an_address_goes_on_in_the_next_rows() {
        let text = "at https://a.example/a/long/way now";
        let screen = screen(10, text);
        for row in [0, 1, 2, 3] {
            let point = Point {
                col: if row == 0 { 5 } else { 0 },
                row,
            };
            let target = under(&screen, point).unwrap();
            assert_eq!(target.url, "https://a.example/a/long/way");
            assert_eq!(target.at, [(0, 3, 10), (1, 0, 10), (2, 0, 10), (3, 0, 1)]);
        }
    }
}
