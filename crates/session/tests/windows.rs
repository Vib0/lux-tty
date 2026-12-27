//! Command Prompt in Windows' own console host, which the other tests can't reach.

#![cfg(windows)]

use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use tty_session::terminal::{Rgb, Theme};
use tty_session::{End, Session, Shell, Size, Update, local_shells, spawn_local};

const SIZE: Size = Size {
    cols: 80,
    rows: 24,
    cell_width: 8,
    cell_height: 16,
};

struct Run {
    session: Session,
    updates: Receiver<Update>,
    text: String,
}

fn run(args: &[&str]) -> Run {
    let cmd = local_shells()
        .into_iter()
        .find(|s| s.name == "Command Prompt");
    let mut shell: Shell = cmd.expect("Windows has it");
    shell.args = args.iter().map(|a| (*a).into()).collect();
    let theme = Theme {
        fg: Rgb::hex(0xffffff),
        bg: Rgb::hex(0),
        cursor: Rgb::hex(0xffffff),
        ansi: [Rgb::hex(0x808080); 16],
    };
    let (tx, updates) = channel();
    let wire = spawn_local(&shell, SIZE).unwrap();
    let session = Session::start(wire, SIZE, &theme, 1 << 20, move |u| drop(tx.send(u))).unwrap();
    Run {
        session,
        updates,
        text: String::new(),
    }
}

impl Run {
    fn next(&mut self) -> Update {
        let wait = Duration::from_secs(10);
        let update = self.updates.recv_timeout(wait);
        let update = update.unwrap_or_else(|_| panic!("no update after: {}", self.text));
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
}

#[test]
fn shows_output_and_the_exit_code() {
    let mut run = run(&["/d", "/c", "echo hello& exit 3"]);
    let end = loop {
        if let Update::Ended(end) = run.next() {
            break end;
        }
    };
    assert_eq!(end, End::Exited(3));
    assert!(run.text.contains("hello"), "{}", run.text);
}

#[test]
fn a_program_sees_typing_and_resizes() {
    let mut run = run(&["/d", "/q", "/k", "prompt $g"]);
    run.until_text(">");
    run.session.text("set /a 6*7\r".into());
    run.until_text("42");
    run.session.resize(Size {
        cols: 100,
        rows: 30,
        ..SIZE
    });
    run.session.text("mode con\r".into());
    run.until_text("100");
}
