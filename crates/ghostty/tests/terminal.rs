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

fn png_of(width: u32, height: u32, color: png::ColorType, raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(color);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(raw).unwrap();
    }
    out
}

fn kitty_png_sequence(png: &[u8], id: u32, placement: u32, chunk: usize) -> Vec<u8> {
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD.encode(png);
    let chunk = chunk.max(1);
    let mut out = Vec::new();
    let mut start = 0;
    let mut first = true;
    loop {
        let end = (start + chunk).min(b64.len());
        let more = u8::from(end < b64.len());
        if first {
            out.extend_from_slice(
                format!("\x1b_Gf=100,a=T,c=4,r=2,C=1,q=2,i={id},p={placement},m={more};")
                    .as_bytes(),
            );
            first = false;
        } else {
            out.extend_from_slice(format!("\x1b_Gm={more};").as_bytes());
        }
        out.extend_from_slice(&b64.as_bytes()[start..end]);
        out.extend_from_slice(b"\x1b\\");
        start = end;
        if start >= b64.len() {
            break;
        }
    }
    out
}

#[test]
fn decodes_png_kitty_images_into_screen_images() {
    let mut t = terminal(20, 5);
    let pixels: [[u8; 4]; 4] = [
        [255, 0, 0, 255],
        [0, 255, 0, 255],
        [0, 0, 255, 255],
        [255, 255, 0, 255],
    ];
    let raw: Vec<u8> = pixels.iter().flatten().copied().collect();
    let png = png_of(2, 2, png::ColorType::Rgba, &raw);
    t.write(&kitty_png_sequence(&png, 42, 7, 1 << 20));
    let screen = t.screen();
    assert_eq!(screen.images.len(), 1, "PNG should become a drawable image");
    let image = &screen.images[0];
    assert_eq!(image.id, 42);
    assert_eq!(image.placement, 7);
    assert_eq!(image.layer, ImageLayer::AboveText);
    assert_eq!(image.z, 0);
    assert_eq!((image.col, image.row), (0, 0));
    assert_eq!((image.pixel_width, image.pixel_height), (32, 32));
    assert_eq!(
        (
            image.source_x,
            image.source_y,
            image.source_width,
            image.source_height
        ),
        (0, 0, 2, 2)
    );
    assert_eq!((image.pixels.width, image.pixels.height), (2, 2));
    assert_eq!(image.pixels.rgba.as_ref(), &raw[..]);
}

#[test]
fn joins_chunked_pngs_across_writes_and_apc_boundaries() {
    let mut t = terminal(20, 5);
    let raw = [
        255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
    ];
    let png = png_of(2, 2, png::ColorType::Rgba, &raw);
    let seq = kitty_png_sequence(&png, 43, 8, 16);
    let mut cuts = vec![0];
    let first = seq.iter().position(|&b| b == 0x1b).unwrap();
    cuts.push(first + 1);
    let last = seq.windows(2).rposition(|w| w == b"\x1b\\").unwrap();
    cuts.push(last + 1);
    for at in (3..seq.len()).step_by(11) {
        cuts.push(at);
    }
    cuts.push(seq.len());
    cuts.sort_unstable();
    cuts.dedup();
    for pair in cuts.windows(2) {
        assert!(pair[0] < pair[1]);
        t.write(&seq[pair[0]..pair[1]]);
    }
    let screen = t.screen();
    assert_eq!(screen.images.len(), 1, "all chunks should make one image");
    assert_eq!(screen.images[0].pixels.rgba.as_ref(), &raw[..]);
}

#[test]
fn converts_rgb_and_gray_pngs_to_rgba() {
    use base64::Engine as _;
    let mut t = terminal(20, 4);
    let rgb = png_of(1, 1, png::ColorType::Rgb, &[10, 20, 30]);
    let gray = png_of(1, 1, png::ColorType::Grayscale, &[7]);
    let gray_alpha = png_of(1, 1, png::ColorType::GrayscaleAlpha, &[200, 128]);
    for (id, png) in [(50, &rgb), (51, &gray), (52, &gray_alpha)] {
        let b64 = base64::engine::general_purpose::STANDARD.encode(png);
        let seq = format!("\x1b_Gf=100,a=T,c=1,r=1,i={id},p=1;{b64}\x1b\\");
        t.write(seq.as_bytes());
    }
    let screen = t.screen();
    let sample = |id: u32| {
        screen
            .images
            .iter()
            .find(|image| image.id == id)
            .expect("image exists")
            .pixels
            .rgba
            .to_vec()
    };
    assert_eq!(sample(50), [10, 20, 30, 255]);
    assert_eq!(sample(51), [7, 7, 7, 255]);
    assert_eq!(sample(52), [200, 200, 200, 128]);
}

#[test]
fn converts_raw_rgb_kitty_images_to_rgba() {
    use base64::Engine as _;
    let mut t = terminal(10, 3);
    let b64 = base64::engine::general_purpose::STANDARD.encode([10u8, 20, 30]);
    let seq = format!("\x1b_Gf=24,s=1,v=1,a=T,c=1,r=1,i=52,p=1;{b64}\x1b\\");
    t.write(seq.as_bytes());
    let screen = t.screen();
    assert_eq!(screen.images.len(), 1);
    assert_eq!(screen.images[0].pixels.rgba.as_ref(), &[10, 20, 30, 255]);
}

#[test]
fn invalid_png_falls_back_to_the_engine_error() {
    let mut t = terminal(10, 3);
    let seq = b"\x1b_Gf=100,a=T,c=1,r=1,i=60;AAAA\x1b\\";
    t.write(seq);
    assert!(t.screen().images.is_empty());
    let replies = String::from_utf8(t.take_replies()).unwrap();
    assert!(replies.contains("EINVAL"), "{replies:?}");
}

#[test]
fn raw_placements_keep_source_rect_layer_and_z() {
    use base64::Engine as _;
    let mut t = terminal(10, 4);
    let raw = [
        255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
    ];
    let b64 = base64::engine::general_purpose::STANDARD.encode(raw);
    let seq = format!(
        "\x1b_Gf=32,s=2,v=2,a=T,c=2,r=1,x=1,y=1,w=1,h=1,z=-2000000000,i=50,p=3;{b64}\x1b\\"
    );
    t.write(seq.as_bytes());
    let screen = t.screen();
    assert_eq!(screen.images.len(), 1);
    let image = &screen.images[0];
    assert_eq!(image.layer, ImageLayer::BelowBackground);
    assert_eq!(image.z, -2_000_000_000);
    assert_eq!(
        (
            image.source_x,
            image.source_y,
            image.source_width,
            image.source_height
        ),
        (1, 1, 1, 1)
    );
    assert_eq!(image.pixels.rgba.as_ref(), &raw[..]);
}

#[test]
fn utf8_text_with_0x9f_bytes_is_not_taken_for_apc() {
    let mut t = terminal(20, 2);
    t.write("a😀b中文".as_bytes());
    t.write(b"\r\nOK");
    let screen = t.screen();
    let row = &screen.rows[0];
    let pinned: Vec<&str> = row.pinned.iter().map(|p| p.text.as_str()).collect();
    assert_eq!(pinned, ["😀", "中", "文"]);
    assert!(row.text.starts_with("a  b"), "{:?}", row.text);
    assert_eq!(screen.rows[1].text.trim_end(), "OK");
}

#[test]
fn answers_size_queries_with_resized_cells() {
    let mut t = terminal(102, 35);
    t.resize(102, 35, 11, 23);
    t.write(b"\x1b[16t\x1b[14t\x1b[18t\x1b[c");
    let replies = String::from_utf8(t.take_replies()).unwrap();
    assert!(replies.contains("\x1b[6;23;11t"), "{replies:?}");
    assert!(replies.contains("\x1b[4;805;1122t"), "{replies:?}");
    assert!(replies.contains("\x1b[8;35;102t"), "{replies:?}");
    assert!(replies.contains("\x1b[?62;22c"), "{replies:?}");
}

#[test]
fn decompresses_zlib_compressed_png_payloads() {
    use base64::Engine as _;
    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use std::io::Write as _;
    let raw = [
        255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
    ];
    let png = png_of(2, 2, png::ColorType::Rgba, &raw);
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&png).unwrap();
    let compressed = encoder.finish().unwrap();
    let b64 = base64::engine::general_purpose::STANDARD.encode(&compressed);
    let seq = format!("\x1b_Gf=100,o=z,a=T,c=4,r=2,i=70,p=1;{b64}\x1b\\");
    let mut t = terminal(20, 5);
    t.write(seq.as_bytes());
    let screen = t.screen();
    assert_eq!(screen.images.len(), 1);
    assert_eq!(screen.images[0].pixels.rgba.as_ref(), &raw[..]);
}

fn indexed_png() -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, 2, 2);
        encoder.set_color(png::ColorType::Indexed);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_palette(vec![255, 0, 0, 0, 255, 0, 0, 0, 255]);
        encoder.set_trns(vec![0, 128, 255]);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[0, 1, 2, 0]).unwrap();
    }
    out
}

fn sixteen_bit_png() -> Vec<u8> {
    let values: [u16; 16] = [
        65535, 0, 0, 65535, 0, 65535, 0, 65535, 0, 0, 65535, 65535, 65535, 65535, 0, 65535,
    ];
    let raw: Vec<u8> = values.iter().flat_map(|v| v.to_be_bytes()).collect();
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, 2, 2);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Sixteen);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&raw).unwrap();
    }
    out
}

fn once_png(png: &[u8], id: u32, placement: u32, extra: &str) -> Vec<u8> {
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD.encode(png);
    format!("\x1b_Gf=100,a=T,{extra}q=2,i={id},p={placement};{b64}\x1b\\").into_bytes()
}

#[test]
fn decodes_palette_trns_and_sixteen_bit_pngs() {
    let mut t = terminal(20, 5);
    t.write(&once_png(&indexed_png(), 80, 1, "c=4,r=2,"));
    t.write(&once_png(&sixteen_bit_png(), 81, 1, "c=4,r=2,"));
    let screen = t.screen();
    let rgba = |id: u32| {
        screen
            .images
            .iter()
            .find(|image| image.id == id)
            .expect("image exists")
            .pixels
            .rgba
            .to_vec()
    };
    assert_eq!(
        rgba(80),
        [255, 0, 0, 0, 0, 255, 0, 128, 0, 0, 255, 255, 255, 0, 0, 0]
    );
    assert_eq!(
        rgba(81),
        [
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255
        ]
    );
}

#[test]
fn kitty_unicode_placeholders_are_not_painted_as_text() {
    let red = [255, 0, 0, 255].repeat(4);
    let png = png_of(2, 2, png::ColorType::Rgba, &red);
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
    let mut seq = format!("\x1b_Gf=100,q=2,a=T,U=1,i=42,c=2,r=2;{b64}\x1b\\");
    seq.push_str("\x1b[38;5;42m");
    seq.push_str("\u{10EEEE}\u{0305}\u{0305}\u{10EEEE}\u{0305}\u{030D}\r\n");
    seq.push_str("\u{10EEEE}\u{030D}\u{0305}\u{10EEEE}\u{030D}\u{030D}");
    seq.push_str("\x1b[39m");
    let mut t = terminal(10, 3);
    t.write(seq.as_bytes());
    let screen = t.screen();
    assert_eq!(screen.images.len(), 2);
    for image in screen.images.iter() {
        assert_eq!(image.id, 42);
        assert_eq!(image.layer, ImageLayer::BelowText);
        assert_eq!(image.z, -1);
    }
    for row in &screen.rows {
        assert!(!row.text.contains('\u{10EEEE}'), "{:?}", row.text);
        assert!(
            !row.pinned.iter().any(|p| p.text.contains('\u{10EEEE}')),
            "{:?}",
            row.pinned
        );
    }
}

#[test]
fn literal_kitty_placeholder_codepoint_is_not_kept_as_text() {
    let mut t = terminal(12, 2);
    t.write("\u{10EEEE}abc".as_bytes());
    let screen = t.screen();
    assert!(screen.rows[0].pinned.is_empty());
    assert!(
        screen.rows[0].text.starts_with(" abc"),
        "{:?}",
        screen.rows[0].text
    );
}

#[test]
fn reuses_unchanged_images_and_refreshes_replace_and_delete() {
    let mut t = terminal(20, 4);
    let red = png_of(1, 1, png::ColorType::Rgba, &[255, 0, 0, 255]);
    let green = png_of(1, 1, png::ColorType::Rgba, &[0, 255, 0, 255]);
    t.write(&once_png(&red, 90, 1, "C=1,"));
    let first = t.screen();
    assert_eq!(first.images.len(), 1);
    assert_eq!(first.images[0].pixels.rgba.as_ref(), [255, 0, 0, 255]);
    let again = t.screen();
    assert!(Arc::ptr_eq(&first.images, &again.images));
    t.write(&once_png(&green, 90, 1, "C=1,"));
    let replaced = t.screen();
    assert_eq!(replaced.images.len(), 1);
    assert_eq!(replaced.images[0].pixels.rgba.as_ref(), [0, 255, 0, 255]);
    assert!(!Arc::ptr_eq(&first.images, &replaced.images));
    t.write(b"\x1b_Ga=d,d=i,i=90,q=2\x1b\\");
    assert!(t.screen().images.is_empty());
}

#[test]
fn alternate_screen_keeps_images_separate() {
    let mut t = terminal(20, 4);
    let red = png_of(1, 1, png::ColorType::Rgba, &[255, 0, 0, 255]);
    t.write(&once_png(&red, 91, 1, "c=1,r=1,"));
    assert_eq!(t.screen().images.len(), 1);
    t.write(b"\x1b[?1049h");
    assert!(t.screen().images.is_empty());
    t.write(b"\x1b[?1049l");
    assert_eq!(t.screen().images.len(), 1);
}

#[test]
fn resize_emits_in_band_size_report_in_mode_2048() {
    let mut t = terminal(20, 5);
    t.resize(20, 5, 10, 20);
    t.write(b"\x1b[?2048h");
    let _ = t.take_replies();
    t.resize(30, 8, 10, 20);
    let replies = String::from_utf8(t.take_replies()).unwrap();
    assert!(replies.contains("\x1b[48;8;30;160;300t"), "{replies:?}");
}

fn png_chunk(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut crc = 0xffff_ffffu32;
    for &byte in kind.iter().chain(body) {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    let mut out = Vec::with_capacity(12 + body.len());
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    out.extend_from_slice(&(!crc).to_be_bytes());
    out
}

/// Builds a valid 2x2 Adam7 interlaced RGB PNG (passes 1, 6, 7).
fn interlaced_rgb_2x2_png(px: [[u8; 3]; 4]) -> Vec<u8> {
    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use std::io::Write as _;

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&2u32.to_be_bytes());
    ihdr.extend_from_slice(&2u32.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 1]); // 8-bit RGB, Adam7 interlace

    let mut scanlines = Vec::new();
    // Pass 1: (0,0)
    scanlines.push(0);
    scanlines.extend_from_slice(&px[0]);
    // Pass 6: (1,0)
    scanlines.push(0);
    scanlines.extend_from_slice(&px[1]);
    // Pass 7: (0,1), (1,1)
    scanlines.push(0);
    scanlines.extend_from_slice(&px[2]);
    scanlines.extend_from_slice(&px[3]);

    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&scanlines).unwrap();
    let idat = encoder.finish().unwrap();

    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    out.extend_from_slice(&png_chunk(b"IHDR", &ihdr));
    out.extend_from_slice(&png_chunk(b"IDAT", &idat));
    out.extend_from_slice(&png_chunk(b"IEND", &[]));
    out
}

#[test]
fn decodes_multi_pixel_rgb_gray_interlaced_and_rejects_truncated_png() {
    let mut t = terminal(20, 6);
    let rgb = [
        10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120, 130, 140, 150, 160, 170, 180,
    ];
    let gray = [1, 2, 3, 4, 5, 6];
    let gray_alpha = [11, 255, 22, 128, 33, 64, 44, 0, 55, 200, 66, 10];
    let interlaced_px = [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 0]];

    let rgb_png = png_of(3, 2, png::ColorType::Rgb, &rgb);
    let gray_png = png_of(3, 2, png::ColorType::Grayscale, &gray);
    let ga_png = png_of(3, 2, png::ColorType::GrayscaleAlpha, &gray_alpha);
    let interlaced_png = interlaced_rgb_2x2_png(interlaced_px);

    // Valid IHDR (4x4 RGBA) so `read_info` and `ghostty_alloc` succeed, then truncated IDAT so
    // `next_frame` fails and must free the allocated buffer cleanly.
    let mut truncated_png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&4u32.to_be_bytes());
    ihdr.extend_from_slice(&4u32.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    truncated_png.extend_from_slice(&png_chunk(b"IHDR", &ihdr));
    truncated_png.extend_from_slice(&png_chunk(b"IDAT", &[0x78, 0x9c, 0x01]));
    truncated_png.extend_from_slice(&png_chunk(b"IEND", &[]));

    t.write(&once_png(&rgb_png, 92, 1, "c=2,r=1,C=1,"));
    t.write(&once_png(&gray_png, 93, 1, "c=2,r=1,C=1,"));
    t.write(&once_png(&ga_png, 94, 1, "c=2,r=1,C=1,"));
    t.write(&once_png(&interlaced_png, 95, 1, "c=2,r=1,C=1,"));
    let _ = t.take_replies();
    {
        use base64::Engine as _;
        let b64 = base64::engine::general_purpose::STANDARD.encode(&truncated_png);
        let seq = format!("\x1b_Gf=100,a=T,c=2,r=1,C=1,i=96,p=1;{b64}\x1b\\");
        t.write(seq.as_bytes());
    }
    let replies = String::from_utf8(t.take_replies()).unwrap();
    assert!(replies.contains("i=96"), "{replies:?}");
    assert!(!replies.contains(";OK"), "{replies:?}");

    let screen = t.screen();
    let rgba = |id: u32| {
        screen
            .images
            .iter()
            .find(|img| img.id == id)
            .unwrap_or_else(|| panic!("missing image {id}"))
            .pixels
            .rgba
            .to_vec()
    };
    assert!(screen.images.iter().all(|img| img.id != 96));
    assert_eq!(
        rgba(92),
        [
            10, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255, 100, 110, 120, 255, 130, 140, 150,
            255, 160, 170, 180, 255,
        ]
    );
    assert_eq!(
        rgba(93),
        [
            1, 1, 1, 255, 2, 2, 2, 255, 3, 3, 3, 255, 4, 4, 4, 255, 5, 5, 5, 255, 6, 6, 6, 255,
        ]
    );
    assert_eq!(
        rgba(94),
        [
            11, 11, 11, 255, 22, 22, 22, 128, 33, 33, 33, 64, 44, 44, 44, 0, 55, 55, 55, 200, 66,
            66, 66, 10,
        ]
    );
    assert_eq!(
        rgba(95),
        [
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
        ]
    );
}

#[test]
fn a_png_with_a_broken_palette_is_refused() {
    use base64::Engine as _;
    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use std::io::Write as _;
    let mut broken = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = [1u32.to_be_bytes(), 1u32.to_be_bytes()].concat();
    ihdr.extend_from_slice(&[8, 3, 0, 0, 0]);
    broken.extend_from_slice(&png_chunk(b"IHDR", &ihdr));
    // Two bytes, where a colour takes three.
    broken.extend_from_slice(&png_chunk(b"PLTE", &[1, 2]));
    broken.extend_from_slice(&png_chunk(b"tRNS", &[0]));
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&[0, 0]).unwrap();
    broken.extend_from_slice(&png_chunk(b"IDAT", &encoder.finish().unwrap()));
    broken.extend_from_slice(&png_chunk(b"IEND", &[]));
    let b64 = base64::engine::general_purpose::STANDARD.encode(&broken);
    let mut t = terminal(10, 3);
    t.write(format!("\x1b_Gf=100,a=T,i=61;{b64}\x1b\\still here").as_bytes());
    let replies = String::from_utf8(t.take_replies()).unwrap();
    assert!(replies.contains("EINVAL"), "{replies:?}");
    let screen = t.screen();
    assert!(screen.images.is_empty());
    assert!(screen.rows[0].text.starts_with("still here"));
}

#[test]
fn kitty_unicode_placeholder_drops_text_decorations_only() {
    let red = [255, 0, 0, 255];
    let png = png_of(1, 1, png::ColorType::Rgba, &red);
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
    let mut seq = format!("\x1b_Gf=100,q=2,a=T,U=1,i=42,c=1,r=1;{b64}\x1b\\");
    seq.push_str("\x1b[4;9mA\x1b[38;5;42;44m\u{10EEEE}\u{0305}\u{0305}\x1b[39;49mB\x1b[0m");
    let mut t = terminal(10, 2);
    t.write(seq.as_bytes());
    let screen = t.screen();
    assert_eq!(screen.images.len(), 1);
    let row = &screen.rows[0];
    assert!(row.text.starts_with("A B"), "{:?}", row.text);
    assert!(row.pinned.is_empty(), "{:?}", row.pinned);
    assert!(
        row.fills.iter().any(|f| f.start == 1 && f.end == 2),
        "placeholder cell background must stay: {:?}",
        row.fills
    );
    let attrs_at = |col: u16| {
        row.runs
            .iter()
            .find(|r| (r.start..r.end).contains(&col))
            .expect("run covers column")
            .attrs
    };
    assert!(attrs_at(0).underline && attrs_at(0).strike);
    assert!(!attrs_at(1).underline && !attrs_at(1).strike);
    assert!(attrs_at(2).underline && attrs_at(2).strike);
}

#[test]
fn kitty_delete_zero_cancels_unfinished_chunked_uploads_without_committing() {
    use base64::Engine as _;
    let png = png_of(1, 1, png::ColorType::Rgba, &[255, 0, 0, 255]);
    let full_png = format!(
        "\x1b_Ga=T,f=100,c=1,r=1,i=47,p=1,C=1,m=1;{}\x1b\\",
        base64::engine::general_purpose::STANDARD.encode(&png)
    );
    let unfinished: &[&[u8]] = &[
        b"\x1b_Ga=T,f=24,s=2,v=1,c=1,r=1,i=47,p=1,C=1,m=1;/wAA\x1b\\",
        b"\x1b_Ga=T,f=24,s=1,v=1,c=1,r=1,i=47,p=1,C=1,m=1;/wAA\x1b\\",
        b"\x1b_Ga=T,f=100,c=1,r=1,i=47,p=1,C=1,m=1;iVBORw0K\x1b\\",
        full_png.as_bytes(),
    ];
    for pending in unfinished {
        let mut t = terminal(20, 4);
        t.write(b"\x1b_Ga=T,f=24,s=1,v=1,c=1,r=1,i=40,p=1,q=2;AAD/\x1b\\");
        t.write(pending);
        let _ = t.take_replies();
        t.write(b"\x1b_Ga=d,d=i,i=0,q=2\x1b\\");
        let _ = t.take_replies();
        t.write(b"\x1b_Ga=T,f=24,s=1,v=1,c=1,r=1,i=42,p=1,C=1;AP8A\x1b\\");
        let reply = String::from_utf8(t.take_replies()).unwrap();
        assert!(reply.contains("i=42,p=1;OK"), "{reply:?}");
        let screen = t.screen();
        assert!(screen.images.iter().any(|img| img.id == 40));
        assert!(screen.images.iter().any(|img| img.id == 42));
        assert!(screen.images.iter().all(|img| img.id != 47));
    }
}
