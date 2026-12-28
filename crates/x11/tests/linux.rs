//! Tries what a hostile program could, against a real display. Needs Linux and `Xvfb`, and is
//! skipped without.
#![cfg(target_os = "linux")]

mod program;

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;

use program::{PROTOCOL, Program, STRING, number};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::time::{Duration, timeout};
use tty_x11::{Cookie, Server};

const COOKIE: Cookie = *b"the-real-secret!";
const TITLE: u32 = 39;
const CUT_BUFFER: u32 = 9;

struct Screen {
    child: Child,
    number: String,
    dir: tempfile::TempDir,
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Screen {
    fn start(options: &[&str]) -> Option<Screen> {
        let dir = tempfile::tempdir().unwrap();
        let auth = dir.path().join("auth");
        // For every address and every number.
        let mut entry = vec![0xff, 0xff, 0, 0, 0, 0, 0, 18];
        entry.extend_from_slice(PROTOCOL);
        entry.extend_from_slice(&[0, 16]);
        entry.extend_from_slice(&COOKIE);
        std::fs::write(&auth, entry).unwrap();
        let child = Command::new("Xvfb")
            .args(["-displayfd", "1", "-nolisten", "tcp", "-noreset", "-auth"])
            .arg(&auth)
            .args(options)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut child) = child else {
            eprintln!("skipped: no Xvfb");
            return None;
        };
        let mut number = String::new();
        let mut said = BufReader::new(child.stdout.take().unwrap());
        said.read_line(&mut number).unwrap();
        let number = number.trim().to_owned();
        Some(Screen { child, number, dir })
    }

    fn server(&self) -> Arc<Server> {
        let display = format!(":{}", self.number);
        let dir = self.dir.path();
        Server::at(&display, dir.join("auth"), dir.join("home"))
    }

    async fn trusted(&self) -> Program {
        let socket = PathBuf::from(format!("/tmp/.X11-unix/X{}", self.number));
        Program::greet(UnixStream::connect(socket).await.unwrap(), COOKIE).await
    }
}

#[tokio::test]
async fn a_program_is_kept_from_those_of_the_desktop() {
    // The second one lets in everyone, with any password or none.
    for options in [&[][..], &["-ac"]] {
        let Some(screen) = Screen::start(options) else {
            return;
        };
        let mut desktop = screen.trusted().await;
        let clipboard = desktop.atom("CLIPBOARD").await;
        desktop.write(desktop.window, TITLE, *b"mine").await;
        desktop.write(desktop.root, CUT_BUFFER, *b"copy").await;
        desktop.say(22, 0, &[desktop.window, clipboard, 0]).await;
        assert_eq!(desktop.owner(clipboard).await, desktop.window);

        let server = screen.server();
        let mut program = Program::open(&server).await;
        let (window, root) = (program.window, program.root);
        for extension in ["SECURITY", "XTEST", "RECORD", "XInputExtension", "MIT-SHM"] {
            assert_eq!(desktop.name(98, extension).await[8], 1);
            assert_eq!(program.name(98, extension).await[8], 0, "{extension}");
        }
        assert_eq!(desktop.read(desktop.window, TITLE).await, b"mine");
        assert_eq!(program.read(desktop.window, TITLE).await, b"");
        assert_eq!(program.read(root, CUT_BUFFER).await, b"");
        // Pictures of the screen and of a window.
        for from in [root, desktop.window] {
            let picture = [from, 0, 9 | 9 << 16, u32::MAX];
            assert_eq!(desktop.ask(73, 2, &picture).await[0], 1);
            assert_eq!(program.ask(73, 2, &picture).await[0], 0);
        }

        // The clipboard, which has nobody in there until a program takes it.
        assert_eq!(program.owner(clipboard).await, 0);
        let want = [window, clipboard, STRING, TITLE, 0];
        program.say(24, 0, &want).await;
        let told = program.hear(31).await;
        assert_eq!((number(&told, 12), number(&told, 20)), (clipboard, 0));
        program.say(22, 0, &[window, clipboard, 0]).await;
        assert_eq!(program.owner(clipboard).await, window);
        assert_eq!(desktop.owner(clipboard).await, desktop.window);
        // Another program of the same server gets at it.
        let mut other = Program::open(&server).await;
        assert_eq!(other.owner(clipboard).await, window);
        let want = [other.window, clipboard, STRING, TITLE, 0];
        other.say(24, 0, &want).await;
        let asked = program.hear(30).await;
        assert_eq!(number(&asked, 12), other.window);
        assert_eq!(number(&asked, 16), clipboard);
        program.write(other.window, TITLE, *b"text").await;
        assert_eq!(program.read(other.window, TITLE).await, b"text");

        // Stopping the display for all others.
        program.say(36, 0, &[]).await;
        program.ask(43, 0, &[]).await;
        assert_eq!(desktop.ask(43, 0, &[]).await[0], 1);
    }
}

#[tokio::test]
async fn programs_of_two_servers_never_meet() {
    let Some(screen) = Screen::start(&["-ac"]) else {
        return;
    };
    let mut desktop = screen.trusted().await;
    let (one, two) = (screen.server(), screen.server());
    let mut first = Program::open(&one).await;
    let second = Program::open(&one).await;
    let no = two.clone().open().await.err().unwrap();
    assert!(no.to_string().contains("another connection"), "{no}");
    drop(second);
    assert!(two.clone().open().await.is_err());
    assert_eq!(first.ask(43, 0, &[]).await[0], 1);
    drop(first);
    let mut third = Program::open(&two).await;
    assert!(one.clone().open().await.is_err());

    // What keeps the password from expiring can't be ended by a program.
    for client in 1..30 {
        if client << 21 != third.window - 1 {
            third.say(113, 0, &[client << 21]).await;
        }
    }
    let mut fourth = Program::open(&two).await;
    assert_eq!(fourth.name(98, "SECURITY").await[8], 0);
    // The desktop takes back every password there is. This display would now let anyone in who
    // shows the old one, and trust them.
    let security = desktop.name(98, "SECURITY").await[9];
    for id in 0..2000 {
        desktop.say(security, 2, &[1 << 30 | id]).await;
    }
    while desktop.ask(43, 0, &[]).await[0] == 0 {}
    let mut fifth = Program::open(&two).await;
    assert_eq!(fifth.name(98, "SECURITY").await[8], 0);
}

#[tokio::test]
async fn odd_lengths_end_a_program() {
    let Some(screen) = Screen::start(&[]) else {
        return;
    };
    let _desktop = screen.trusted().await;
    let server = screen.server();
    // Without a length, then with a long one that would have been short enough.
    for allow in [false, true] {
        let mut program = Program::open(&server).await;
        if allow {
            let long = program.name(98, "BIG-REQUESTS").await[9];
            assert_eq!(program.ask(long, 0, &[]).await[0], 1);
        }
        let hidden = [43, 0, 0, 0, 2, 0, 0, 0];
        program.pipe.write_all(&hidden).await.unwrap();
        let mut left = Vec::new();
        let end = program.pipe.read_to_end(&mut left);
        timeout(Duration::from_secs(5), end).await.unwrap().unwrap();
    }
    // A real one passes: a picture of 300 by 300 points.
    let mut program = Program::open(&server).await;
    let long = program.name(98, "BIG-REQUESTS").await[9];
    program.ask(long, 0, &[]).await;
    let (window, context) = (program.window, program.window + 1);
    program.say(55, 0, &[context, window, 0]).await;
    let mut request = vec![72, 2, 0, 0];
    let words = [7 + 90_000, window, context, 300 | 300 << 16, 0, 24 << 8];
    request.extend(words.iter().flat_map(|w: &u32| w.to_le_bytes()));
    request.resize(4 * (7 + 90_000), 0);
    program.pipe.write_all(&request).await.unwrap();
    assert_eq!(program.ask(43, 0, &[]).await[0], 1);
}

#[tokio::test]
async fn nothing_opens_without_the_extension() {
    let Some(screen) = Screen::start(&["-ac", "-extension", "SECURITY"]) else {
        return;
    };
    let no = screen.server().open().await.err().unwrap();
    assert!(no.to_string().contains("can't isolate"), "{no}");
    let home = screen.dir.path().join("home");
    for display in ["", "localhost:0", "127.0.0.1:0"] {
        let server = Server::at(display, "/dev/null".into(), home.clone());
        assert!(server.open().await.is_err());
    }
}
