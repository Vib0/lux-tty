use std::sync::Arc;

use tty_ghostty::*;

fn theme() -> Theme {
    Theme {
        fg: Rgb::hex(0xdddddd),
        bg: Rgb::hex(0x101010),
        cursor: Rgb::hex(0xffffff),
        ansi: std::array::from_fn(|i| Rgb(i as u8 * 10, 0, 0)),
    }
}

fn terminal(cols: u16, rows: u16) -> Terminal {
    Terminal::new(cols, rows, &theme()).unwrap()
}

fn line(t: &mut Terminal, row: usize) -> String {
    t.screen().rows[row].text.trim_end().to_owned()
}

fn press(key: Key, mods: Mods, text: Option<&str>) -> KeyPress {
    KeyPress {
        key,
        mods,
        text: text.map(str::to_owned),
    }
}

#[test]
fn shows_text_colours_and_the_cursor() {
    let mut t = terminal(20, 3);
    t.write(b"plain \x1b[31;1mred\x1b[0m \x1b[44mon blue\x1b[0m");
    let screen = t.screen();
    let row = &screen.rows[0];
    assert_eq!(row.text, "plain red on blue   ");
    let red = row.runs.iter().find(|r| r.start == 6).unwrap();
    assert_eq!((red.end, red.fg, red.attrs.bold), (9, Rgb(10, 0, 0), true));
    assert_eq!(
        row.fills,
        [Fill {
            start: 10,
            end: 17,
            color: Rgb(40, 0, 0)
        }]
    );
    assert_eq!(screen.cursor.unwrap().col, 17);
    assert_eq!(screen.bg, Rgb::hex(0x101010));
}

#[test]
fn every_row_has_one_character_per_column() {
    let mut t = terminal(12, 2);
    t.write("a漢b🙂é│x".as_bytes());
    let row = t.screen().rows[0].clone();
    assert_eq!(row.text.chars().count(), 12);
    assert_eq!(row.text.trim_end(), "a  b  é x");
    let pinned: Vec<_> = row
        .pinned
        .iter()
        .map(|p| (p.col, p.width, p.text.as_str()))
        .collect();
    assert_eq!(pinned, [(1, 2, "漢"), (4, 2, "🙂"), (7, 1, "│")]);
}

#[test]
fn inverse_swaps_colours() {
    let mut t = terminal(4, 1);
    t.write(b"\x1b[7mx");
    let row = t.screen().rows[0].clone();
    assert_eq!(row.fills[0].color, theme().fg);
    assert_eq!(row.runs[0].fg, theme().bg);
}

#[test]
fn unchanged_rows_keep_their_arc_also_when_they_scroll() {
    let mut t = terminal(10, 3);
    t.write(b"one\r\ntwo\r\nthree");
    let before = t.screen();
    t.write(b"\r\nfour");
    let after = t.screen();
    assert!(Arc::ptr_eq(&before.rows[1], &after.rows[0]));
    assert!(Arc::ptr_eq(&before.rows[2], &after.rows[1]));
}

#[test]
fn answers_a_cursor_report() {
    let mut t = terminal(10, 3);
    t.write(b"ab\x1b[6n");
    assert_eq!(t.take_replies(), b"\x1b[1;3R");
    assert!(t.take_replies().is_empty());
}

#[test]
fn reports_a_folder_as_windows_terminal_wants_it() {
    let mut t = terminal(10, 3);
    for (said, told) in [("D:\\x", "D:\\x"), ("\"C:\\a b\"", "\"C:\\a b\"")] {
        t.write(format!("\x1b]9;9;{said}\x1b\\").as_bytes());
        assert!(t.take_events().contains(&Event::Directory(told.into())));
    }
}

#[test]
fn reports_title_directory_bell_and_clipboard() {
    let mut t = terminal(10, 3);
    t.write(b"\x1b]2;hello\x07\x1b]7;file://web/srv\x07\x07\x1b]52;c;aGk=\x07");
    let events = t.take_events();
    assert!(events.contains(&Event::Title("hello".into())));
    assert!(
        events.contains(&Event::Directory("file://web/srv".into())),
        "{events:?}"
    );
    assert!(events.contains(&Event::Bell));
    assert!(
        events.contains(&Event::Clipboard("hi".into())),
        "{events:?}"
    );
}

#[test]
fn encodes_keys_for_the_mode_the_program_chose() {
    let mut t = terminal(10, 3);
    let none = Mods::default();
    let ctrl = Mods { ctrl: true, ..none };
    let shift = Mods {
        shift: true,
        ..none
    };
    assert_eq!(t.encode_key(&press(Key::Char('a'), none, Some("a"))), b"a");
    assert_eq!(t.encode_key(&press(Key::Char('a'), shift, Some("A"))), b"A");
    assert_eq!(t.encode_key(&press(Key::Char('c'), ctrl, None)), b"\x03");
    assert_eq!(t.encode_key(&press(Key::Enter, none, None)), b"\r");
    assert_eq!(t.encode_key(&press(Key::Backspace, none, None)), b"\x7f");
    assert_eq!(t.encode_key(&press(Key::Up, none, None)), b"\x1b[A");
    t.write(b"\x1b[?1h");
    assert_eq!(t.encode_key(&press(Key::Up, none, None)), b"\x1bOA");
    assert_eq!(t.encode_key(&press(Key::F(5), none, None)), b"\x1b[15~");
}

/// On Windows AltGr arrives as Ctrl+Alt. The character it typed must win, or `@`, `{` and `\`
/// can't be typed on a German keyboard.
#[test]
fn altgr_characters_are_sent_as_typed_without_modifiers() {
    let mut t = terminal(10, 3);
    assert_eq!(
        t.encode_key(&press(Key::Char('q'), Mods::default(), Some("@"))),
        b"@"
    );
    assert_eq!(
        t.encode_key(&press(Key::Char('ö'), Mods::default(), Some("ö"))),
        "ö".as_bytes()
    );
}

#[test]
fn a_paste_cannot_leave_its_brackets() {
    let mut t = terminal(10, 3);
    assert_eq!(t.encode_paste("a\r\nb"), b"a\rb");
    t.write(b"\x1b[?2004h");
    let out = t.encode_paste("x\x1b[201~rm");
    assert!(out.starts_with(b"\x1b[200~") && out.ends_with(b"\x1b[201~"));
    let inner = &out[6..out.len() - 6];
    assert!(
        !inner.contains(&0x1b),
        "{:?}",
        String::from_utf8_lossy(inner)
    );
}

#[test]
fn mouse_events_are_sent_only_when_asked_for() {
    let mut t = terminal(10, 3);
    t.resize(10, 3, 10, 20);
    let click = MouseEvent {
        kind: MouseKind::Press,
        button: Some(MouseButton::Left),
        x: 25.0,
        y: 21.0,
        mods: Mods::default(),
    };
    assert!(t.encode_mouse(click).is_empty());
    t.write(b"\x1b[?1000h\x1b[?1006h");
    assert!(t.screen().mouse);
    assert_eq!(t.encode_mouse(click), b"\x1b[<0;3;2M");
    // Moves without a button are for programs that ask for all, and once for each cell.
    let hover = |x| MouseEvent {
        kind: MouseKind::Move,
        button: None,
        x,
        ..click
    };
    assert!(t.encode_mouse(hover(45.0)).is_empty());
    t.write(b"\x1b[?1003h");
    assert_eq!(t.encode_mouse(hover(45.0)), b"\x1b[<35;5;2M");
    assert!(t.encode_mouse(hover(46.0)).is_empty());
    assert_eq!(t.encode_mouse(hover(55.0)), b"\x1b[<35;6;2M");
}

#[test]
fn selects_and_copies() {
    let mut t = terminal(10, 3);
    t.write(b"hello brave new world");
    let at = |col, row| Point { col, row };
    t.select(Select::Word(at(7, 0)));
    assert_eq!(t.selected_text().as_deref(), Some("brave"));
    t.select(Select::Range(at(6, 0), at(4, 1)));
    assert_eq!(
        t.selected_text().as_deref(),
        Some("brave new"),
        "a wrapped line copies as one"
    );
    assert_eq!(t.screen().rows[0].selection, Some((6, 10)));
    t.select(Select::Clear);
    assert_eq!(t.selected_text(), None);
}

#[test]
fn scrolls_back_and_reflows() {
    let mut t = terminal(10, 2);
    for i in 0..50 {
        t.write(format!("line {i}\r\n").as_bytes());
    }
    assert!(t.screen().scrollbar.at_bottom());
    t.scroll(Scroll::Top);
    assert_eq!(line(&mut t, 0), "line 0");
    assert!(t.screen().cursor.is_none());
    t.scroll(Scroll::Lines(3));
    assert_eq!(line(&mut t, 0), "line 3");
    t.scroll(Scroll::Bottom);
    t.resize(4, 2, 8, 16);
    t.resize(10, 2, 8, 16);
    assert_eq!(line(&mut t, 0), "line 49");
}

#[test]
fn survives_garbage() {
    let mut t = terminal(20, 5);
    let mut x = 0x2545_f491_4f6c_dd1du64;
    for _ in 0..300 {
        let chunk: Vec<u8> = (0..500)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect();
        t.write(&chunk);
        for row in &t.screen().rows {
            assert_eq!(row.text.chars().count(), 20);
        }
    }
}

/// Searches to the end.
fn search(t: &mut Terminal, needle: &str) -> Found {
    t.search(needle);
    while t.search_on() {}
    t.screen().found.unwrap()
}

#[test]
fn more_scrollback_keeps_more() {
    let kept = |bytes: usize| {
        let mut t = terminal(80, 24);
        t.set_scrollback(bytes);
        let some = "a line of output\r\n".repeat(1000);
        (0..50).for_each(|_| t.write(some.as_bytes()));
        t.screen().scrollbar.total
    };
    let (little, usual) = (kept(1 << 20), kept(24 << 20));
    assert!(little > 500 && usual > 10 * little, "{little}, {usual}");
}

#[test]
fn finds_text_in_the_scrollback_and_shows_it() {
    let mut t = terminal(20, 4);
    for n in 0..500 {
        t.write(format!("line {n}\r\n").as_bytes());
    }
    let found = search(&mut t, "LINE 7");
    // 7, 70 to 79, and no 7xx.
    assert_eq!((found.total, found.at), (11, Some(10)));
    let screen = t.screen();
    let row = screen.rows.iter().find(|r| !r.marks.is_empty()).unwrap();
    assert_eq!(row.text.trim_end(), "line 79");
    let mark = row.marks.last().unwrap();
    assert_eq!((mark.start, mark.end, mark.current), (0, 6, true));
    t.search_step(true);
    assert_eq!(t.screen().found.unwrap().at, Some(9));
    t.search_step(false);
    t.search_step(false);
    let screen = t.screen();
    assert_eq!(screen.found.unwrap().at, Some(0), "it starts over");
    assert!(screen.rows.iter().any(|r| r.text.trim_end() == "line 7"));
}

#[test]
fn a_search_follows_new_output_and_ends() {
    let mut t = terminal(20, 4);
    t.write(b"one error\r\n");
    assert_eq!(search(&mut t, "error").total, 1);
    t.write(b"another error\r\n");
    while t.search_on() {}
    assert_eq!(t.screen().found.unwrap().total, 2);
    assert_eq!(search(&mut t, "nowhere").total, 0);
    t.search("");
    assert!(!t.search_on());
    let screen = t.screen();
    assert!(screen.found.is_none() && screen.rows.iter().all(|r| r.marks.is_empty()));
}

#[test]
fn a_search_that_finds_too_much_is_given_up() {
    let mut t = terminal(200, 4);
    t.search("a");
    let line = ["a".repeat(199), "\r\n".into()].concat();
    t.write(line.repeat(2000).as_bytes());
    while t.search_on() {}
    let found = t.screen().found.unwrap();
    assert_eq!((found.total, found.at, found.too_many), (0, None, true));
    // New output does not begin it again, and another search does.
    t.write(line.as_bytes());
    assert!(!t.search_on() && t.screen().found.unwrap().too_many);
    let found = search(&mut t, "nowhere");
    assert_eq!((found.total, found.too_many), (0, false));
}

#[test]
fn a_match_goes_on_in_the_next_row() {
    let mut t = terminal(10, 4);
    t.write(b"12345678needle");
    assert_eq!(search(&mut t, "needle").total, 1);
    let rows = t.screen().rows;
    let place = |row: usize| rows[row].marks.last().map(|m| (m.start, m.end));
    assert_eq!((place(0), place(1)), (Some((8, 10)), Some((0, 4))));
}

#[test]
fn a_search_survives_all_that_happens_to_the_scrollback() {
    let mut t = terminal(40, 5);
    t.search("needle");
    for round in 0..60 {
        for n in 0..400 {
            t.write(
                format!("{round} {n} needle \x1b]8;;https://a.example/{n}\x07x\x1b]8;;\x07\r\n")
                    .as_bytes(),
            );
        }
        t.search_on();
        t.search_step(round % 2 == 0);
        t.scroll(Scroll::Lines(-30));
        t.screen();
        t.resize(20 + round % 30, 3 + round % 7, 8, 16);
        t.screen();
        match round % 10 {
            3 => t.write(b"\x1b[?1049h needle"),
            5 => t.write(b"\x1b[?1049l"),
            7 => t.write(b"\x1b[3J\x1b[2J"),
            9 => t.write(b"\x1bc"),
            _ => {}
        }
        t.screen();
    }
    while t.search_on() {}
    assert!(t.screen().found.is_some());
}

#[test]
fn tells_the_address_behind_text() {
    let mut t = terminal(20, 2);
    t.write(b"see \x1b]8;;https://a.example/x\x1b\\here\x1b]8;;\x1b\\ now");
    let links = t.screen().rows[0].links.clone();
    let url = "https://a.example/x".into();
    let link = Link {
        start: 4,
        end: 8,
        url,
    };
    assert_eq!(links, [link]);
    let long = "x".repeat(5000);
    t.write(format!("\r\n\x1b]8;;https://a.example/{long}\x07here").as_bytes());
    assert!(t.screen().rows[1].links.is_empty());
}

/// Anything a server sends must be survived. The engine's releases before 1.1.0 crashed or never came
/// back on some of this.
#[test]
fn hostile_output_is_survived() {
    let mut t = terminal(200, 50);
    let mut out = String::new();
    // A link and a stack of accents in every cell, then lines pushed in and out between them.
    for i in 0..30_000 {
        out.push_str(&format!(
            "\x1b]8;id={i};http://a.example/{i}\x1b\\e\u{301}\u{302}\u{303}\u{304}\u{305}"
        ));
    }
    t.write(out.as_bytes());
    t.write(
        "\x1b[5;40r\x1b[10;1H\x1b[7L\x1b[9M\x1b[3S\x1b[3T\x1b[r"
            .repeat(40)
            .as_bytes(),
    );
    for cols in [20, 190, 7, 400, 2, 1000, 80] {
        t.resize(cols, 40, 8, 16);
        t.screen();
    }
    t.write(b"\x1b[?1049h");
    t.write(out.as_bytes());
    for cols in [30, 900, 80] {
        t.resize(cols, 40, 8, 16);
        t.screen();
    }
    // Pictures that never end, wrong numbers, and text that is cut off.
    let part = format!(
        "\x1b_Ga=t,f=32,s=9999,v=9999,m=1;{}\x1b\\",
        "AAAA".repeat(1000)
    );
    t.write(part.repeat(200).as_bytes());
    t.write(
        b"\x1b[99999999999;99999999999H\x1b[2147483647L\x1b[65535P\x1b[4294967295b\xff\xfe\xf0\x9f",
    );
    t.write(b"\x1b[?1049l\x1bcstill here");
    assert_eq!(line(&mut t, 0), "still here");
}

#[test]
fn a_selection_keeps_its_start_when_that_scrolls_away() {
    let mut t = terminal(10, 3);
    for n in 0..8 {
        t.write(format!("line {n}\r\n").as_bytes());
    }
    // From the second letter of "line 1" to the end of what is in view.
    let to = Point { col: 9, row: 1 };
    t.select(Select::From { col: 1, row: 1, to });
    let text = t.selected_text().unwrap();
    assert!(text.starts_with("ine 1\nline 2\n"), "{text:?}");
    assert!(text.ends_with("line 7"), "{text:?}");
}
