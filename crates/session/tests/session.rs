#![cfg(unix)]

use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use tty_session::terminal::{Key, KeyPress, Mods, Rgb, Select, Theme};
use tty_session::{End, Session, Shell, Size, Update, spawn_local};

const SIZE: Size = Size {
    cols: 80,
    rows: 24,
    cell_width: 8,
    cell_height: 16,
};

fn theme() -> Theme {
    Theme {
        fg: Rgb::hex(0xffffff),
        bg: Rgb::hex(0),
        cursor: Rgb::hex(0xffffff),
        ansi: [Rgb::hex(0x808080); 16],
    }
}

struct Run {
    session: Session,
    updates: Receiver<Update>,
    text: String,
}

/// Runs a script in `sh`.
fn run(script: &str) -> Run {
    let shell = Shell {
        args: vec!["-c".into(), script.into()],
        ..Shell::at("/bin/sh")
    };
    let wire = spawn_local(&shell, SIZE).unwrap();
    let (tx, updates) = channel();
    let session = Session::start(wire, SIZE, &theme(), 1 << 20, move |u| drop(tx.send(u))).unwrap();
    Run {
        session,
        updates,
        text: String::new(),
    }
}

impl Run {
    fn next(&mut self) -> Update {
        let update = self
            .updates
            .recv_timeout(Duration::from_secs(10))
            .unwrap_or_else(|_| panic!("no update after: {}", self.text));
        if let Some(screen) = self.session.take_screen() {
            let rows: Vec<&str> = screen.rows.iter().map(|r| r.text.trim_end()).collect();
            self.text = rows.join("\n");
        }
        update
    }

    fn until_text(&mut self, text: &str) {
        while !self.text.contains(text) {
            self.next();
        }
    }

    fn until_end(&mut self) -> End {
        loop {
            if let Update::Ended(end) = self.next() {
                return end;
            }
        }
    }
}

#[test]
fn shows_output_and_the_exit_code() {
    let mut run = run("echo hello; exit 3");
    assert_eq!(run.until_end(), End::Exited(3));
    run.until_text("hello");
}

#[test]
fn a_program_started_again_goes_below_what_the_last_one_printed() {
    // Ends in the middle of a sequence, in a full-screen view and with the mouse and pastes on.
    let mut run = run("echo before; printf '\\033[?1049h\\033[?1000h\\033[?2004hfull\\033]0;cut'");
    assert_eq!(run.until_end(), End::Exited(0));
    let shell = Shell {
        args: vec![
            "-c".into(),
            "echo after; stty size; read x; echo \"<$x>\"".into(),
        ],
        ..Shell::at("/bin/sh")
    };
    let wire = spawn_local(&shell, SIZE).unwrap();
    let (tx, updates) = channel();
    run.session.again(wire, move |u| drop(tx.send(u)));
    run.updates = updates;
    run.until_text("24 80");
    let at = |what: &str| {
        run.text
            .find(what)
            .unwrap_or_else(|| panic!("{}", run.text))
    };
    assert!(at("before") < at("started again") && at("started again") < at("after"));
    assert!(!run.text.contains("full"));
    run.session.paste("x".into(), false);
    run.session.text("\r".into());
    run.until_text("<x>");
}

#[test]
fn what_filled_the_screen_stays_when_a_program_starts_again() {
    let mut run = run("for i in $(seq 100 140); do echo line-$i; done; printf last");
    assert_eq!(run.until_end(), End::Exited(0));
    let shell = Shell {
        args: vec!["-c".into(), "echo after; read x".into()],
        ..Shell::at("/bin/sh")
    };
    let (tx, updates) = channel();
    let wire = spawn_local(&shell, SIZE).unwrap();
    run.session.again(wire, move |u| drop(tx.send(u)));
    run.updates = updates;
    run.until_text("after");
    let text = &run.text;
    let lines: Vec<_> = text.lines().map(str::trim_end).collect();
    let at = lines.iter().position(|l| l.ends_with("last")).expect(text);
    assert_eq!(lines[at - 1], "line-140", "{text}");
    assert!(lines[at + 1].contains("started again"), "{text}");
    assert_eq!(lines[at + 2], "after", "{text}");
}

#[test]
fn a_program_sees_typing_and_resizes() {
    let mut run = run("read line; echo got $line; read line; stty size");
    run.session.text("abc\r".into());
    run.until_text("got abc");
    run.session.resize(Size {
        cols: 100,
        rows: 30,
        ..SIZE
    });
    run.session.text("\r".into());
    run.until_text("30 100");
}

#[test]
fn ctrl_c_stops_a_flood_at_once() {
    let mut run = run("yes flood");
    run.until_text("flood");
    std::thread::sleep(Duration::from_millis(300));
    let start = Instant::now();
    let mods = Mods {
        ctrl: true,
        ..Mods::default()
    };
    run.session.key(KeyPress {
        key: Key::Char('c'),
        mods,
        text: None,
    });
    run.until_end();
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "took {:?}",
        start.elapsed()
    );
}

#[test]
fn an_untaken_screen_is_offered_once() {
    let run = run("for i in 1 2 3 4 5 6; do echo $i; sleep 0.05; done; sleep 0.2");
    std::thread::sleep(Duration::from_millis(800));
    let screens = run
        .updates
        .try_iter()
        .filter(|u| *u == Update::Screen)
        .count();
    assert_eq!(screens, 1);
}

#[test]
fn pasting_lines_that_would_run_asks_first() {
    let mut run = run("read a; echo got $a");
    run.session.paste("one\ntwo\n".into(), false);
    loop {
        if let Update::RiskyPaste(text) = run.next() {
            assert_eq!(text, "one\ntwo");
            break;
        }
    }
    // One line loses its line end instead, and waits for Enter.
    run.session.paste("three\n".into(), false);
    run.until_text("three");
    std::thread::sleep(Duration::from_millis(100));
    assert!(!run.text.contains("got"));
    run.session.text("\r".into());
    run.until_text("got three");
}

#[test]
fn copies_the_selection() {
    let mut run = run("echo hello world; sleep 5");
    run.until_text("hello world");
    run.session
        .select(Select::Word(tty_session::terminal::Point {
            col: 1,
            row: 0,
        }));
    run.session.copy();
    loop {
        if let Update::Copied(text) = run.next() {
            assert_eq!(text, "hello");
            break;
        }
    }
}

#[test]
fn dropping_the_session_ends_the_program() {
    let mut run = run("echo pid $$ end; sleep 100");
    run.until_text("end");
    let pid = run.text.split_whitespace().nth(1).unwrap().to_owned();
    drop(run);
    let start = Instant::now();
    while std::path::Path::new(&format!("/proc/{pid}")).exists() {
        assert!(start.elapsed() < Duration::from_secs(5), "still running");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn copies_what_is_selected_and_pastes_otherwise() {
    let mut run = run("echo hello world; read a; echo got $a");
    run.until_text("hello world");
    let at = tty_session::terminal::Point { col: 1, row: 0 };
    run.session.select(Select::Word(at));
    run.session.copy_or_paste("pasted".into(), false);
    while run.next() != Update::Copied("hello".into()) {}
    // The selection is over, so the same again pastes, and a key reaches the program.
    run.session.copy_or_paste("pasted".into(), false);
    run.session.copy_or_key(KeyPress {
        key: Key::Enter,
        mods: Mods::default(),
        text: None,
    });
    run.until_text("got pasted");
}

#[test]
fn text_waits_for_the_program_to_be_ready() {
    // Throws away what came before its prompt, as `lxc-attach` does.
    let mut run = run(
        "echo warning; sleep 0.1; stty -icanon min 0 time 0; dd bs=64 count=1 >/dev/null 2>&1; \
         stty icanon; printf 'ready$ '; read x; echo \"<$x>\"",
    );
    run.session.text_when_ready("sudo -i\r".into());
    run.until_text("<sudo -i>");
}
