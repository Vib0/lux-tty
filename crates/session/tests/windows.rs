//! The shells of Windows, for real.
#![cfg(windows)]

use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use tty_session::terminal::{Event, Rgb, Theme};
use tty_session::{Session, Size, Update, local_shells, spawn_local};

const SIZE: Size = Size {
    cols: 100,
    rows: 24,
    cell_width: 8,
    cell_height: 16,
};

/// Waits until the shell says that it is in `folder`. Gives what is on the screen if it doesn't.
fn says(session: &Session, updates: &Receiver<Update>, folder: &str) -> Result<(), String> {
    let begin = Instant::now();
    let mut said = Vec::new();
    while begin.elapsed() < Duration::from_secs(40) {
        match updates.recv_timeout(Duration::from_millis(200)) {
            Ok(Update::Program(Event::Directory(at))) if at.eq_ignore_ascii_case(folder) => {
                return Ok(());
            }
            Ok(Update::Program(Event::Directory(at))) => said.push(at),
            _ => {}
        }
    }
    let screen = session.take_screen();
    let rows = screen.iter().flat_map(|s| s.rows.iter());
    let rows: Vec<_> = rows.map(|r| r.text.trim_end().to_owned()).collect();
    Err(format!("{said:?} on:\n{}", rows.join("\n")))
}

#[test]
fn shells_say_where_they_are_whatever_their_prompt() {
    let theme = Theme {
        fg: Rgb::hex(0xffffff),
        bg: Rgb::hex(0),
        cursor: Rgb::hex(0xffffff),
        ansi: [Rgb::hex(0x808080); 16],
    };
    let mut tried = 0;
    for shell in local_shells() {
        if !["PowerShell", "Windows PowerShell", "Command Prompt"].contains(&&*shell.name) {
            continue;
        }
        tried += 1;
        let wire = spawn_local(&shell, SIZE).unwrap();
        let (tx, updates) = channel();
        let session = Session::start(wire, SIZE, &theme, 1 << 20, move |u| drop(tx.send(u)));
        let session = session.unwrap();
        for folder in [r"C:\Windows", r"C:\Program Files"] {
            session.text(format!("cd \"{folder}\"\r"));
            if let Err(e) = says(&session, &updates, folder) {
                panic!("{} did not say {folder}: {e}", shell.name);
            }
        }
    }
    assert!(tried >= 2);
}
