//! What a server sends, with things a user does in between. The input is what is written to the
//! terminal. After each 0xff comes something the user does: one byte for what, four with values.
#![no_main]

use libfuzzer_sys::fuzz_target;
use tty_ghostty::{
    Key, KeyPress, Mods, MouseButton, MouseEvent, MouseKind, Point, Rgb, Scroll, Select, Terminal,
    Theme,
};

/// Much less than a user can choose, so that lines drop out of it here too.
const SCROLLBACK: usize = 64 << 10;
/// Rounds a search may take here. The app goes on until it is done.
const ROUNDS: usize = 50;

fn act(t: &mut Terminal, what: u8, [a, b, c, d]: [u8; 4], text: &str) {
    let (from, to) = (
        Point {
            col: a.into(),
            row: b.into(),
        },
        Point {
            col: c.into(),
            row: d.into(),
        },
    );
    let mods = Mods {
        shift: d & 1 != 0,
        ctrl: d & 2 != 0,
        alt: d & 4 != 0,
        logo: d & 8 != 0,
    };
    match what {
        b'r' => t.resize(u16::from(a % 100), u16::from(b % 40), c.into(), d.into()),
        b's' => t.scroll(match a % 4 {
            0 => Scroll::Lines(isize::from(b as i8)),
            1 => Scroll::Top,
            2 => Scroll::Bottom,
            _ => Scroll::Row(usize::from(b) << (c % 48)),
        }),
        b'c' => {
            t.select(match a % 6 {
                0 => Select::Range(from, to),
                1 => Select::From {
                    col: a.into(),
                    row: u32::from(b) << (a % 24),
                    to,
                },
                2 => Select::Word(to),
                3 => Select::Line(to),
                4 => Select::All,
                _ => Select::Clear,
            });
            t.selected_text();
        }
        b'f' => {
            t.search(text);
            (0..ROUNDS).any(|_| !t.search_on());
        }
        b'n' => t.search_step(a % 2 == 0),
        b'k' => {
            let key = match a {
                0..=31 => Key::F(a),
                32..=126 => Key::Char(a.into()),
                127 => Key::Backspace,
                128 => Key::Up,
                129 => Key::Home,
                130 => Key::Delete,
                131 => Key::Tab,
                132 => Key::Escape,
                _ => Key::Enter,
            };
            let text = (b % 2 == 0).then(|| text.to_owned());
            t.encode_key(&KeyPress { key, mods, text });
        }
        b'm' => {
            let kinds = [MouseKind::Press, MouseKind::Release, MouseKind::Move];
            let buttons = [
                None,
                Some(MouseButton::Left),
                Some(MouseButton::Right),
                Some(MouseButton::WheelUp),
            ];
            t.encode_mouse(MouseEvent {
                kind: kinds[usize::from(c % 3)],
                button: buttons[usize::from(c >> 6)],
                x: f32::from(a) * 8.0 - 20.0,
                y: f32::from(b) * 8.0 - 20.0,
                mods,
            });
        }
        b'p' => {
            t.encode_paste(text);
        }
        _ => {}
    }
}

fn look(t: &mut Terminal) {
    let screen = t.screen();
    assert_eq!(screen.rows.len(), usize::from(t.size().1));
    for row in &screen.rows {
        assert_eq!(row.text.chars().count(), usize::from(screen.cols));
    }
    t.take_replies();
    t.take_events();
}

fuzz_target!(|bytes: &[u8]| {
    let theme = Theme {
        fg: Rgb::hex(0xdddddd),
        bg: Rgb::hex(0x101010),
        cursor: Rgb::hex(0xffffff),
        ansi: std::array::from_fn(|i| Rgb(i as u8 * 10, 0, 0)),
    };
    let mut t = Terminal::new(40, 12, &theme).expect("a terminal");
    // Only at the start, as in the app.
    t.set_scrollback(SCROLLBACK);
    let mut parts = bytes.split(|b| *b == 0xff);
    t.write(parts.next().unwrap_or_default());
    look(&mut t);
    for part in parts {
        let (action, text) = part.split_at(part.len().min(5));
        let at = |i: usize| action.get(i).copied().unwrap_or(0);
        let values = [at(1), at(2), at(3), at(4)];
        act(&mut t, at(0), values, &String::from_utf8_lossy(text));
        t.write(text);
        look(&mut t);
    }
});
