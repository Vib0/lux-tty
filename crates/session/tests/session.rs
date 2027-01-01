#![cfg(unix)]

use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use tty_session::terminal::{Key, KeyPress, Mods, Rgb, Screen, Select, Theme};
use tty_session::{
    AbortReason, Direction, End, FromProgram, ModemKind, OUTPUT_QUEUE, Session, Shell, Size,
    ToProgram, TransferSummary, Update, Wire, ZmodemOptions, ZmodemUpdate, spawn_local,
};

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
    screen: Option<Screen>,
    ended: Option<End>,
}

/// Runs a script in `sh`.
fn run(script: &str) -> Run {
    run_with(script, ZmodemOptions::default())
}

fn run_with(script: &str, options: ZmodemOptions) -> Run {
    let shell = Shell {
        args: vec!["-c".into(), script.into()],
        ..Shell::at("/bin/sh")
    };
    let wire = spawn_local(&shell, SIZE).unwrap();
    let (tx, updates) = channel();
    let session = Session::start_with_options(wire, SIZE, &theme(), 1 << 20, options, move |u| {
        drop(tx.send(u))
    })
    .unwrap();
    Run {
        session,
        updates,
        text: String::new(),
        screen: None,
        ended: None,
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
            self.screen = Some(screen);
        }
        if let Update::Ended(end) = &update {
            self.ended = Some(end.clone());
        }
        update
    }

    fn again(&mut self, script: &str) {
        let shell = Shell {
            args: vec!["-c".into(), script.into()],
            ..Shell::at("/bin/sh")
        };
        let wire = spawn_local(&shell, SIZE).unwrap();
        let (tx, updates) = channel();
        self.session.again(wire, move |u| drop(tx.send(u)));
        self.updates = updates;
        self.ended = None;
    }

    fn until_text(&mut self, text: &str) {
        while !self.text.contains(text) {
            self.next();
        }
    }

    fn until_end(&mut self) -> End {
        if let Some(end) = self.ended.take() {
            return end;
        }
        loop {
            if let Update::Ended(end) = self.next() {
                self.ended = None;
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

#[test]
fn tells_programs_the_terminal_takes_kitty_images() {
    let mut run = run("printf '%s %s\\n' \"$TERM_PROGRAM\" \"$TERM\"");
    run.until_text("lux xterm-256color");
}

#[test]
fn mode_2048_reports_resize_while_the_program_waits() {
    let mut run = run(
        "stty -echo -icanon min 1 time 0; printf '\\033[?2048hREADY'; \
         head -c 39 | od -An -tx1 | tr -d ' \\n'; echo",
    );
    run.until_text("READY");
    run.session.resize(Size {
        cols: 100,
        rows: 30,
        ..SIZE
    });
    let want = "1b5b34383b33303b3130303b3438303b38303074";
    while !run.text.contains(want) {
        run.next();
    }
    assert!(
        run.text.contains("1b5b34383b32343b38303b3338343b36343074"),
        "{}",
        run.text
    );
}

#[test]
fn again_cancels_unfinished_kitty_upload_without_dropping_old_images() {
    // Completed blue image i=40, then an unfinished 2-pixel chunked upload i=47 (m=1).
    let mut run = run(
        "printf '\\033_Ga=T,f=24,s=1,v=1,c=1,r=1,i=40,p=1,q=2;AAD/\\033\\\\\\r\\n'; \
         printf '\\033_Ga=T,f=24,s=2,v=1,c=1,r=1,i=47,p=1,C=1,m=1;/wAA\\033\\\\'",
    );
    assert_eq!(run.until_end(), End::Exited(0));

    // New program sends an independent green 1x1 image i=42 and echoes the Kitty reply it gets.
    run.again(
        "stty -echo -icanon min 1 time 0; \
         printf '\\033_Ga=T,f=24,s=1,v=1,c=1,r=1,i=42,p=1,C=1;AP8A\\033\\\\'; \
         dd bs=64 count=1 2>/dev/null | od -An -tx1 | tr -d ' \\n'; echo ' DONE'",
    );
    run.until_text("DONE");
    assert_eq!(run.until_end(), End::Exited(0));

    // Reply must be `ESC _ G i=42,p=1;OK ESC \` (hex for `i=42,p=1;OK`).
    let ok_42 = "693d34322c703d313b4f4b";
    let ok_47 = "693d3437";
    assert!(run.text.contains(ok_42), "missing i=42 OK: {}", run.text);
    assert!(!run.text.contains(ok_47), "leaked old i=47: {}", run.text);

    let screen = run.screen.as_ref().expect("screen");
    let find = |id: u32| screen.images.iter().find(|img| img.id == id);
    let old = find(40).expect("completed old image should stay visible");
    assert_eq!(old.pixels.rgba.as_ref(), [0, 0, 255, 255]);
    assert!(
        find(47).is_none(),
        "unfinished old image must not be committed"
    );
    let new = find(42).expect("new program image should appear");
    assert_eq!((new.pixels.width, new.pixels.height), (1, 1));
    assert_eq!(new.pixels.rgba.as_ref(), [0, 255, 0, 255]);

    // Also verify a full-length pending `m=1` upload is aborted rather than committed on `again`.
    run.again("printf '\\033_Ga=T,f=24,s=1,v=1,c=1,r=1,i=48,p=1,C=1,m=1;/wAA\\033\\\\'");
    assert_eq!(run.until_end(), End::Exited(0));
    run.again("echo AFTER_FULL_PENDING");
    run.until_text("AFTER_FULL_PENDING");
    assert_eq!(run.until_end(), End::Exited(0));
    let screen = run.screen.as_ref().expect("screen");
    assert!(
        screen.images.iter().all(|img| img.id != 48),
        "pending full-length m=1 image must be aborted, not committed"
    );
}

#[test]
fn again_cancels_unfinished_alternate_screen_kitty_upload_from_both_screens() {
    // Both paths:
    // 1. Old program leaves an unfinished `m=1` upload on the alternate screen and switches back
    //    to the primary screen before exiting (tested across modes 1049, 1047 and 47).
    // 2. Old program exits while still on the alternate screen.
    let cases = [
        ("1049", true),
        ("1047", true),
        ("47", true),
        ("1049", false),
    ];
    for (mode, leaves_alt) in cases {
        let leave = if leaves_alt {
            format!("\\033[?{mode}l")
        } else {
            String::new()
        };
        // Completed primary image i=40 + primary text, then unfinished upload i=47 on alt screen.
        let old_script = format!(
            "printf 'PRIMARY_KEEP\\r\\n\\033_Ga=T,f=24,s=1,v=1,c=1,r=1,i=40,p=1,q=2;AAD/\\033\\\\'; \
             printf '\\033[?{mode}h\\033_Ga=T,f=24,s=2,v=1,c=1,r=1,i=47,p=1,C=1,m=1;/wAA\\033\\\\{leave}'"
        );
        let mut run = run(&old_script);
        assert_eq!(run.until_end(), End::Exited(0));

        // New program enters the alternate screen, sends an independent green 1x1 image i=42,
        // echoes the Kitty reply, and stays on the alternate screen long enough to inspect it.
        run.again(
            "stty -echo -icanon min 1 time 0; \
             printf '\\033[?1049h\\033_Ga=T,f=24,s=1,v=1,c=1,r=1,i=42,p=1,C=1;AP8A\\033\\\\'; \
             dd bs=64 count=1 2>/dev/null | od -An -tx1 | tr -d ' \\n'; echo ' ALT_DONE'; \
             read _",
        );
        run.until_text("ALT_DONE");

        // Reply must be `i=42,p=1;OK` (hex `693d34322c703d313b4f4b`), never old `i=47` (`693d3437`).
        let ok_42 = "693d34322c703d313b4f4b";
        let old_47 = "693d3437";
        assert!(
            run.text.contains(ok_42),
            "mode={mode} leaves_alt={leaves_alt}: missing i=42 OK in {}",
            run.text
        );
        assert!(
            !run.text.contains(old_47),
            "mode={mode} leaves_alt={leaves_alt}: leaked old i=47 in {}",
            run.text
        );
        let screen = run.screen.as_ref().expect("alt screen");
        assert_eq!(
            screen.images.len(),
            1,
            "mode={mode} leaves_alt={leaves_alt}: {:?}",
            screen.images
        );
        let img = &screen.images[0];
        assert_eq!(img.id, 42);
        assert_eq!((img.pixels.width, img.pixels.height), (1, 1));
        assert_eq!(img.pixels.rgba.as_ref(), [0, 255, 0, 255]);

        // Unblock and return to primary: primary text and completed image i=40 must remain intact.
        run.session.text("\r".into());
        assert_eq!(run.until_end(), End::Exited(0));
        run.again("echo BACK_PRIMARY");
        run.until_text("BACK_PRIMARY");
        assert_eq!(run.until_end(), End::Exited(0));
        assert!(
            run.text.contains("PRIMARY_KEEP"),
            "mode={mode} leaves_alt={leaves_alt}: lost primary text: {}",
            run.text
        );
        let screen = run.screen.as_ref().expect("primary screen");
        let kept = screen
            .images
            .iter()
            .find(|img| img.id == 40)
            .unwrap_or_else(|| panic!("mode={mode} leaves_alt={leaves_alt}: lost primary i=40"));
        assert_eq!(kept.pixels.rgba.as_ref(), [0, 0, 255, 255]);
    }
}

#[test]
fn again_turns_off_mode_2048_until_the_new_program_asks() {
    let mut run = run("printf '\\033[?2048hOLD'");
    run.until_text("OLD");
    assert_eq!(run.until_end(), End::Exited(0));

    // New program does not enable mode 2048: resizing must not inject a size report into stdin.
    run.again("printf 'READY\\n'; IFS= read -r line; printf 'GOT:%s\\n' \"$line\"");
    run.until_text("READY");
    run.session.resize(Size {
        cols: 100,
        rows: 30,
        ..SIZE
    });
    run.session.text("plain\r".into());
    run.until_text("GOT:plain");
    assert_eq!(run.until_end(), End::Exited(0));
    assert!(!run.text.contains("48;30;100"), "{}", run.text);

    // Re-subscribing after `again` must still report subsequent resizes promptly.
    run.again(
        "stty -echo -icanon min 1 time 0; printf '\\033[?2048hSUB'; \
         head -c 39 | od -An -tx1 | tr -d ' \\n'; echo",
    );
    run.until_text("SUB");
    run.session.resize(Size {
        cols: 90,
        rows: 28,
        ..SIZE
    });
    // `ESC [ 4 8 ; 2 8 ; 9 0 ; 4 4 8 ; 7 2 0 t`
    let want = "1b5b34383b32383b39303b3434383b37323074";
    while !run.text.contains(want) {
        run.next();
    }
}

#[test]
fn zmodem_pick_download_dir_saves_with_real_sz() {
    if std::process::Command::new("sz")
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_err()
    {
        return;
    }
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    let data: Vec<u8> = (0..=255u8).cycle().take(20_000).collect();
    let file = src.path().join("sent.bin");
    std::fs::write(&file, &data).unwrap();
    let script = format!("sz -b -q '{}'; echo AFTER", file.display());
    let mut run = run(&script);
    loop {
        match run.next() {
            Update::Zmodem(ZmodemUpdate::PickDownloadDir { token }) => {
                run.session
                    .zmodem_download_dir(token, Some(dst.path().to_path_buf()));
                break;
            }
            Update::Zmodem(ZmodemUpdate::Aborted { reason, .. }) => {
                panic!("aborted before picking: {reason:?}")
            }
            _ => {}
        }
    }
    loop {
        match run.next() {
            Update::Zmodem(ZmodemUpdate::Finished(summary)) => {
                assert_eq!(summary.direction, Direction::Download);
                assert_eq!(summary.completed, 1);
                assert_eq!(summary.total_bytes, data.len() as u64);
                assert_eq!(summary.paths, vec![dst.path().join("sent.bin")]);
                assert!(!summary.duration.is_zero());
                break;
            }
            Update::Zmodem(ZmodemUpdate::Aborted { reason, .. }) => {
                panic!("aborted during download: {reason:?}")
            }
            _ => {}
        }
    }
    let got = std::fs::read(dst.path().join("sent.bin")).unwrap();
    assert_eq!(got, data);
    run.until_text("AFTER");
}

#[test]
fn zmodem_cancelled_transfer_shows_following_output() {
    let mut run = run(
        "printf 'rz\\r**\\030B00000000000000\\r\\n\\212\\021'; IFS= read -r x; printf AFTER; sleep 1",
    );
    loop {
        if let Update::Zmodem(ZmodemUpdate::PickDownloadDir { .. }) = run.next() {
            break;
        }
    }
    run.session.key(KeyPress {
        key: Key::Char('c'),
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
        text: None,
    });
    loop {
        if let Update::Zmodem(ZmodemUpdate::Aborted { reason, .. }) = run.next() {
            assert_eq!(reason, AbortReason::UserCancelled);
            break;
        }
    }
    run.until_text("AFTER");
}

#[test]
fn zmodem_pick_upload_files_sends_with_real_rz() {
    if std::process::Command::new("rz")
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_err()
    {
        return;
    }
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    let data: Vec<u8> = (0..=255u8).cycle().take(30_000).collect();
    let file = src.path().join("up.bin");
    std::fs::write(&file, &data).unwrap();
    let script = format!("cd '{}' && rz -b -q", dst.path().display());
    let mut run = run(&script);
    loop {
        match run.next() {
            Update::Zmodem(ZmodemUpdate::PickUploadFiles { token }) => {
                run.session
                    .zmodem_upload_files(token, Some(vec![file.clone()]));
                break;
            }
            Update::Zmodem(ZmodemUpdate::Aborted { reason, .. }) => {
                panic!("aborted before picking: {reason:?}")
            }
            _ => {}
        }
    }
    loop {
        match run.next() {
            Update::Zmodem(ZmodemUpdate::Finished(summary)) => {
                assert_eq!(summary.direction, Direction::Upload);
                assert_eq!(summary.completed, 1);
                assert_eq!(summary.total_bytes, data.len() as u64);
                assert_eq!(summary.paths, vec![file.clone()]);
                assert!(!summary.duration.is_zero());
                break;
            }
            Update::Zmodem(ZmodemUpdate::Aborted { reason, .. }) => {
                panic!("aborted during upload: {reason:?}")
            }
            _ => {}
        }
    }
    let got = std::fs::read(dst.path().join("up.bin")).unwrap();
    assert_eq!(got, data);
}

#[test]
fn zmodem_idle_timeout_is_thirty_seconds_and_ignores_late_callbacks() {
    // The real default is 30 seconds; this uses a short one to test the same path.
    assert_eq!(
        ZmodemOptions::default().idle_timeout,
        Duration::from_secs(30)
    );
    let options = ZmodemOptions {
        enabled: true,
        idle_timeout: Duration::from_millis(200),
    };
    // A valid hex ZRQINIT, then silence.
    let mut run = run_with(
        "printf 'rz\\r**\\030B00000000000000\\r\\n\\212\\021'; sleep 5",
        options,
    );
    let token = loop {
        if let Update::Zmodem(ZmodemUpdate::PickDownloadDir { token }) = run.next() {
            break token;
        }
    };
    let start = Instant::now();
    loop {
        if let Update::Zmodem(ZmodemUpdate::Aborted {
            direction, reason, ..
        }) = run.next()
        {
            assert_eq!(direction, Direction::Download);
            assert_eq!(reason, AbortReason::IdleTimeout);
            break;
        }
    }
    assert!(start.elapsed() < Duration::from_secs(2));
    let dir = tempfile::tempdir().unwrap();
    // Late callback from a dialog left open after the timeout does nothing.
    run.session
        .zmodem_download_dir(token, Some(dir.path().to_path_buf()));
    std::thread::sleep(Duration::from_millis(100));
    let mut text = run.text.clone();
    for _ in 0..5 {
        if text.contains("ZMODEM") {
            break;
        }
        let _ = run.next();
        text = run.text.clone();
    }
    assert!(text.contains("ZMODEM"), "{text}");
}

#[test]
fn a_slow_split_zmodem_trigger_still_starts() {
    let mut run =
        run("printf 'rz\\r**'; sleep 0.2; printf '\\030B00000000000000\\r\\n\\212\\021'; sleep 5");
    let token = loop {
        match run.next() {
            Update::Zmodem(ZmodemUpdate::PickDownloadDir { token }) => break token,
            Update::Zmodem(ZmodemUpdate::Aborted { reason, .. }) => {
                panic!("aborted before picking: {reason:?}")
            }
            _ => {}
        }
    };
    run.session.zmodem_cancel(Some(token));
    loop {
        if let Update::Zmodem(ZmodemUpdate::Aborted { .. }) = run.next() {
            break;
        }
    }
}

#[test]
fn zmodem_dialog_failure_reports_its_reason() {
    let mut run = run("printf 'rz\\r**\\030B00000000000000\\r\\n\\212\\021'; sleep 5");
    let token = loop {
        match run.next() {
            Update::Zmodem(ZmodemUpdate::PickDownloadDir { token }) => break token,
            Update::Zmodem(ZmodemUpdate::Aborted { reason, .. }) => {
                panic!("aborted before picking: {reason:?}")
            }
            _ => {}
        }
    };
    run.session
        .zmodem_fail(token, "another dialog is open".into());
    loop {
        match run.next() {
            Update::Zmodem(ZmodemUpdate::Aborted {
                reason: AbortReason::DialogFailed(why),
                ..
            }) => {
                assert_eq!(why, "another dialog is open");
                break;
            }
            Update::Zmodem(ZmodemUpdate::Aborted { reason, .. }) => {
                panic!("wrong abort reason: {reason:?}")
            }
            _ => {}
        }
    }
}

#[test]
fn zmodem_ctrl_c_cancels_the_transfer() {
    let mut run = run("printf 'rz\\r**\\030B00000000000000\\r\\n\\212\\021'; sleep 5");
    loop {
        if let Update::Zmodem(ZmodemUpdate::PickDownloadDir { .. }) = run.next() {
            break;
        }
    }
    run.session.key(KeyPress {
        key: Key::Char('c'),
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
        text: None,
    });
    loop {
        if let Update::Zmodem(ZmodemUpdate::Aborted { reason, .. }) = run.next() {
            assert_eq!(reason, AbortReason::UserCancelled);
            break;
        }
    }
}

#[test]
fn a_lone_asterisk_is_still_shown() {
    let mut run = run("printf 'done *'; sleep 2");
    run.until_text("done *");
}

#[test]
fn zmodem_discards_queued_and_typed_text() {
    let options = ZmodemOptions {
        enabled: true,
        idle_timeout: Duration::from_millis(900),
    };
    let mut run = run_with(
        "printf 'hello'; sleep 0.25; printf 'rz\\r**\\030B00000000000000\\r\\n\\212\\021'; sleep 1.5; if IFS= read -r x; then printf 'GOT:%s' \"$x\"; else printf 'GOT:none'; fi; sleep 1",
        options,
    );
    // Queued before the handshake, during the quiet window after `hello`.
    run.session.text_when_ready("SECRET1".into());
    run.until_text("hello");
    loop {
        if let Update::Zmodem(ZmodemUpdate::PickDownloadDir { .. }) = run.next() {
            break;
        }
    }
    // Typed while ZMODEM owns the stream.
    run.session.text_when_ready("SECRET2".into());
    loop {
        if let Update::Zmodem(ZmodemUpdate::Aborted { reason, .. }) = run.next() {
            assert_eq!(reason, AbortReason::IdleTimeout);
            break;
        }
    }
    run.until_text("GOT:");
    assert!(!run.text.contains("SECRET"), "{}", run.text);
}

#[test]
fn zmodem_star_echoes_immediately_without_detector_delay() {
    let mut run = run("printf 'ls *'; sleep 2");
    let start = Instant::now();
    run.until_text("ls *");
    assert!(
        start.elapsed() < Duration::from_millis(500),
        "trailing '*' lagged by {:?}",
        start.elapsed()
    );
}

#[test]
fn zmodem_ctrl_shift_c_does_not_cancel_and_selection_copies_during_transfer() {
    let mut run = run("printf 'COPYME\\r\\nrz\\r**\\030B00000000000000\\r\\n\\212\\021'; sleep 5");
    loop {
        if let Update::Zmodem(ZmodemUpdate::PickDownloadDir { .. }) = run.next() {
            break;
        }
    }
    // Ctrl+Shift+C must not cancel ZMODEM.
    run.session.key(KeyPress {
        key: Key::Char('c'),
        mods: Mods {
            ctrl: true,
            shift: true,
            ..Mods::default()
        },
        text: None,
    });
    // Selecting text and pressing CopyOrKey (Ctrl+C with selection) copies instead of cancelling.
    run.session
        .select(Select::Word(tty_session::terminal::Point {
            col: 1,
            row: 0,
        }));
    run.session.copy_or_key(KeyPress {
        key: Key::Char('c'),
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
        text: None,
    });
    let copied = loop {
        match run.next() {
            Update::Copied(text) => break text,
            Update::Zmodem(ZmodemUpdate::Aborted { reason, .. }) => {
                panic!("copy should not cancel transfer: {reason:?}")
            }
            _ => {}
        }
    };
    assert_eq!(copied, "COPYME");
    // Plain Ctrl+C with no selection cancels the transfer.
    run.session.copy_or_key(KeyPress {
        key: Key::Char('c'),
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
        text: None,
    });
    loop {
        if let Update::Zmodem(ZmodemUpdate::Aborted { reason, .. }) = run.next() {
            assert_eq!(reason, AbortReason::UserCancelled);
            break;
        }
    }
}

#[test]
fn zmodem_options_can_be_toggled_for_live_sessions() {
    let mut run = run(
        "printf 'READY\\n'; IFS= read -r _; printf 'rz\\r**\\030B00000000000000\\r\\n\\212\\021DONE\\n'; sleep 1",
    );
    run.until_text("READY");
    run.session.set_zmodem_options(ZmodemOptions {
        enabled: false,
        idle_timeout: Duration::from_secs(120),
    });
    run.session.text("\r".into());
    run.until_text("DONE");
}

#[test]
fn reconnect_cancels_pending_download_commit() {
    use tty_session::{FromProgram, OUTPUT_QUEUE, ToProgram, Wire};
    use tty_zmodem::codec::{
        Header, ParseEvent, Parser, ZCBIN, ZCRCG, ZCRCW, ZDATA, ZFILE, ZRINIT, ZRPOS, ZRQINIT,
        encode_hex_header, encode_subpacket, with_pos,
    };

    let dst = tempfile::tempdir().unwrap();
    let (out_tx, out_rx) = tokio::sync::mpsc::channel(OUTPUT_QUEUE);
    let (in_tx, mut in_rx) = tokio::sync::mpsc::unbounded_channel();
    let wire = Wire {
        output: out_rx,
        input: in_tx,
        process: None,
    };
    let (tx, rx) = channel();
    let session = Session::start(wire, SIZE, &theme(), 1 << 20, move |u| {
        let _ = tx.send(u);
    })
    .unwrap();
    let mut run = Run {
        session,
        updates: rx,
        text: String::new(),
        screen: None,
        ended: None,
    };

    let mut parser = Parser::new();
    let mut wait_header =
        |want: u8| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                match in_rx.try_recv() {
                    Ok(ToProgram::Input(bytes)) => {
                        if parser.feed(&bytes).iter().any(
                            |e| matches!(e, ParseEvent::Header(Header { ty, .. }) if *ty == want),
                        ) {
                            return;
                        }
                    }
                    Ok(ToProgram::Resize(_)) => {}
                    Err(_) => std::thread::sleep(Duration::from_millis(5)),
                }
            }
            panic!("timed out waiting for ZMODEM header {want}");
        };

    // 1. Trigger download and choose destination folder.
    out_tx
        .blocking_send(FromProgram::Output(encode_hex_header(
            ZRQINIT,
            &with_pos(0),
        )))
        .unwrap();
    let token = loop {
        if let Update::Zmodem(ZmodemUpdate::PickDownloadDir { token }) = run.next() {
            break token;
        }
    };
    run.session
        .zmodem_download_dir(token, Some(dst.path().to_path_buf()));
    wait_header(ZRINIT);

    // 2. Send ZFILE and wait for ZRPOS(0), confirming `.part` was created on disk.
    let mut meta = b"mid-reconnect.bin\0".to_vec();
    meta.extend_from_slice(b"10 0 644 0 0\0");
    let mut zfile = encode_hex_header(ZFILE, &[0, 0, 0, ZCBIN]);
    zfile.extend(encode_subpacket(&meta, ZCRCW, false, false));
    out_tx.blocking_send(FromProgram::Output(zfile)).unwrap();
    wait_header(ZRPOS);

    // 3. Stream partial ZDATA and confirm bytes are written to `.part`.
    let mut zdata = encode_hex_header(ZDATA, &with_pos(0));
    zdata.extend(encode_subpacket(b"abc", ZCRCG, false, false));
    out_tx.blocking_send(FromProgram::Output(zdata)).unwrap();
    loop {
        if let Update::Zmodem(ZmodemUpdate::Progress(p)) = run.next()
            && p.transferred_bytes == 3
        {
            break;
        }
    }
    let has_part = std::fs::read_dir(dst.path())
        .unwrap()
        .filter_map(Result::ok)
        .any(|e| {
            e.file_name()
                .to_string_lossy()
                .ends_with(".lux-zmodem.part")
        });
    assert!(has_part, "expected .part file on disk before reconnect");

    // 4. Reconnect mid-download: old ZMODEM host must cancel, delete `.part`, and publish nothing.
    run.again("echo RECONNECTED");
    run.until_text("RECONNECTED");
    assert_eq!(run.until_end(), End::Exited(0));

    let deadline = Instant::now() + Duration::from_secs(2);
    while std::fs::read_dir(dst.path()).unwrap().count() != 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(std::fs::read_dir(dst.path()).unwrap().count(), 0);
}

fn wire_run() -> (
    Run,
    tokio::sync::mpsc::Sender<FromProgram>,
    tokio::sync::mpsc::UnboundedReceiver<ToProgram>,
) {
    wire_run_with(ZmodemOptions::default())
}

fn wire_run_with(
    options: ZmodemOptions,
) -> (
    Run,
    tokio::sync::mpsc::Sender<FromProgram>,
    tokio::sync::mpsc::UnboundedReceiver<ToProgram>,
) {
    let (out_tx, out_rx) = tokio::sync::mpsc::channel(OUTPUT_QUEUE);
    let (in_tx, in_rx) = tokio::sync::mpsc::unbounded_channel();
    let wire = Wire {
        output: out_rx,
        input: in_tx,
        process: None,
    };
    let (tx, updates) = channel();
    let session = Session::start_with_options(wire, SIZE, &theme(), 1 << 20, options, move |u| {
        let _ = tx.send(u);
    })
    .unwrap();
    (
        Run {
            session,
            updates,
            text: String::new(),
            screen: None,
            ended: None,
        },
        out_tx,
        in_rx,
    )
}

fn read_input(
    in_rx: &mut tokio::sync::mpsc::UnboundedReceiver<ToProgram>,
    deadline: Instant,
) -> Option<Vec<u8>> {
    while Instant::now() < deadline {
        match in_rx.try_recv() {
            Ok(ToProgram::Input(bytes)) => return Some(bytes),
            Ok(ToProgram::Resize(_)) => {}
            Err(tokio::sync::mpsc::error::TryRecvError::Empty) => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => return None,
        }
    }
    None
}

fn read_input_until(
    in_rx: &mut tokio::sync::mpsc::UnboundedReceiver<ToProgram>,
    needle: &[u8],
    timeout: Duration,
) -> Vec<u8> {
    let deadline = Instant::now() + timeout;
    let mut all = Vec::new();
    while Instant::now() < deadline {
        let Some(bytes) = read_input(in_rx, deadline) else {
            break;
        };
        all.extend_from_slice(&bytes);
        if all.windows(needle.len()).any(|window| window == needle) {
            return all;
        }
    }
    panic!("timed out waiting for protocol bytes {needle:?}; got {all:?}");
}

fn screen_text(screen: &Screen) -> String {
    screen
        .rows
        .iter()
        .map(|row| row.text.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn wait_screen_contains(run: &Run, needle: &str, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Some(screen) = run.session.take_screen()
            && screen_text(&screen).contains(needle)
        {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

fn wait_finished(run: &mut Run) -> TransferSummary {
    loop {
        match run.next() {
            Update::Zmodem(ZmodemUpdate::Finished(summary)) => return summary,
            Update::Zmodem(ZmodemUpdate::Aborted { reason, .. }) => {
                panic!("aborted: {reason:?}")
            }
            _ => {}
        }
    }
}

#[test]
fn manual_ymodem_receive_starts_without_remote_handshake() {
    let (mut run, out, mut input) = wire_run();
    run.session
        .zmodem_start(ModemKind::Ymodem, Direction::Download);
    let token = loop {
        if let Update::Zmodem(ZmodemUpdate::PickDownloadDir { token }) = run.next() {
            break token;
        }
    };
    let dst = tempfile::tempdir().unwrap();
    run.session
        .zmodem_download_dir(token, Some(dst.path().to_path_buf()));
    read_input_until(&mut input, b"C", Duration::from_secs(5));
    let mut payload = b"manual.txt\0".to_vec();
    payload.extend_from_slice(b"5 0 644\0");
    out.blocking_send(FromProgram::Output(tty_zmodem::xymodem::encode_block(
        0, &payload, 128, true,
    )))
    .unwrap();
    read_input_until(&mut input, b"C", Duration::from_secs(5));
    out.blocking_send(FromProgram::Output(tty_zmodem::xymodem::encode_block(
        1, b"hello", 128, true,
    )))
    .unwrap();
    read_input_until(&mut input, &[0x06], Duration::from_secs(5));
    out.blocking_send(FromProgram::Output(vec![0x04])).unwrap();
    read_input_until(&mut input, b"C", Duration::from_secs(5));
    out.blocking_send(FromProgram::Output(tty_zmodem::xymodem::encode_block(
        0,
        &[0u8; 128],
        128,
        true,
    )))
    .unwrap();
    let summary = wait_finished(&mut run);
    assert_eq!(summary.protocol, ModemKind::Ymodem);
    assert_eq!(summary.completed, 1);
    assert_eq!(
        std::fs::read(dst.path().join("manual.txt")).unwrap(),
        b"hello"
    );
}

#[test]
fn manual_xmodem_download_restores_a_prompt_that_arrived_with_eot() {
    let (mut run, out, mut input) = wire_run();
    run.session
        .zmodem_start(ModemKind::Xmodem, Direction::Download);
    let token = loop {
        if let Update::Zmodem(ZmodemUpdate::PickDownloadFile { token }) = run.next() {
            break token;
        }
    };
    let dst = tempfile::tempdir().unwrap();
    let target = dst.path().join("prompt.bin");
    run.session
        .zmodem_download_file(token, Some(target.clone()));
    read_input_until(&mut input, b"C", Duration::from_secs(5));
    out.blocking_send(FromProgram::Output(tty_zmodem::xymodem::encode_block(
        1, b"hello", 128, true,
    )))
    .unwrap();
    read_input_until(&mut input, &[0x06], Duration::from_secs(5));
    let mut tail = vec![0x04];
    tail.extend_from_slice(b"PROMPT$ ");
    out.blocking_send(FromProgram::Output(tail)).unwrap();
    let summary = wait_finished(&mut run);
    assert_eq!(summary.protocol, ModemKind::Xmodem);
    assert_eq!(std::fs::read(&target).unwrap(), b"hello");
    assert!(
        wait_screen_contains(&run, "PROMPT$", Duration::from_secs(2)),
        "the shell prompt after XMODEM EOT must be shown"
    );
}

#[test]
fn manual_ymodem_download_accepts_input_before_sender_starts() {
    let (mut run, out, mut input) = wire_run();
    run.session
        .zmodem_start(ModemKind::Ymodem, Direction::Download);
    let token = loop {
        if let Update::Zmodem(ZmodemUpdate::PickDownloadDir { token }) = run.next() {
            break token;
        }
    };
    let dst = tempfile::tempdir().unwrap();
    read_input_until(&mut input, b"C", Duration::from_secs(5));
    run.session
        .zmodem_download_dir(token, Some(dst.path().to_path_buf()));
    // The receiver's first C after choosing the folder means input is open again.
    read_input_until(&mut input, b"C", Duration::from_secs(5));
    run.session.text("sb manual.txt\r".into());
    let typed = read_input_until(&mut input, b"sb manual.txt\r", Duration::from_secs(5));
    assert!(
        typed
            .windows(b"sb manual.txt\r".len())
            .any(|w| w == b"sb manual.txt\r"),
        "{typed:?}"
    );
    out.blocking_send(FromProgram::Output(b"$ sb manual.txt\r\n".to_vec()))
        .unwrap();
    let mut payload = b"manual.txt\0".to_vec();
    payload.extend_from_slice(b"5 0 644\0");
    out.blocking_send(FromProgram::Output(tty_zmodem::xymodem::encode_block(
        0, &payload, 128, true,
    )))
    .unwrap();
    read_input_until(&mut input, b"C", Duration::from_secs(5));
    out.blocking_send(FromProgram::Output(tty_zmodem::xymodem::encode_block(
        1, b"hello", 128, true,
    )))
    .unwrap();
    read_input_until(&mut input, &[0x06], Duration::from_secs(5));
    out.blocking_send(FromProgram::Output(vec![0x04])).unwrap();
    read_input_until(&mut input, b"C", Duration::from_secs(5));
    out.blocking_send(FromProgram::Output(tty_zmodem::xymodem::encode_block(
        0,
        &[0u8; 128],
        128,
        true,
    )))
    .unwrap();
    let summary = wait_finished(&mut run);
    assert_eq!(summary.protocol, ModemKind::Ymodem);
    assert_eq!(summary.completed, 1);
    assert_eq!(
        std::fs::read(dst.path().join("manual.txt")).unwrap(),
        b"hello"
    );
}

#[test]
fn disabled_file_transfer_setting_rejects_manual_start() {
    let options = ZmodemOptions {
        enabled: false,
        idle_timeout: Duration::from_secs(30),
    };
    let (run, _out, _input) = wire_run_with(options);
    run.session
        .zmodem_start(ModemKind::Ymodem, Direction::Download);
    let deadline = Instant::now() + Duration::from_millis(200);
    while Instant::now() < deadline {
        match run
            .updates
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            Ok(Update::Zmodem(update)) => panic!("unexpected transfer update: {update:?}"),
            Ok(_) => {}
            Err(_) => break,
        }
    }
}

#[test]
fn manual_ymodem_download_saves_with_real_sb() {
    if std::process::Command::new("sb")
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_err()
    {
        return;
    }
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    let data: Vec<u8> = (0..=255u8).cycle().take(12_000).collect();
    let file = src.path().join("thirdpart.tgz");
    std::fs::write(&file, &data).unwrap();
    let script = format!("sb -b -q '{}'; echo AFTER", file.display());
    let mut run = run(&script);
    run.session
        .zmodem_start(ModemKind::Ymodem, Direction::Download);
    loop {
        match run.next() {
            Update::Zmodem(ZmodemUpdate::PickDownloadDir { token }) => {
                run.session
                    .zmodem_download_dir(token, Some(dst.path().to_path_buf()));
                break;
            }
            Update::Zmodem(ZmodemUpdate::Aborted { reason, .. }) => {
                panic!("aborted before picking: {reason:?}")
            }
            _ => {}
        }
    }
    loop {
        match run.next() {
            Update::Zmodem(ZmodemUpdate::Finished(summary)) => {
                assert_eq!(summary.protocol, ModemKind::Ymodem);
                assert_eq!(summary.direction, Direction::Download);
                assert_eq!(summary.completed, 1);
                assert_eq!(summary.total_bytes, data.len() as u64);
                break;
            }
            Update::Zmodem(ZmodemUpdate::Aborted { reason, .. }) => {
                panic!("aborted during download: {reason:?}")
            }
            _ => {}
        }
    }
    let got = std::fs::read(dst.path().join("thirdpart.tgz")).unwrap();
    assert_eq!(got, data);
    run.until_text("AFTER");
}

#[test]
fn manual_ymodem_upload_waits_for_receiver_and_passes_input() {
    let (mut run, out, mut input) = wire_run();
    let src = tempfile::tempdir().unwrap();
    let file = src.path().join("up.bin");
    std::fs::write(&file, b"hello").unwrap();
    run.session
        .zmodem_start(ModemKind::Ymodem, Direction::Upload);
    let token = loop {
        if let Update::Zmodem(ZmodemUpdate::PickUploadFiles { token }) = run.next() {
            break token;
        }
    };
    run.session.zmodem_upload_files(token, Some(vec![file]));
    // The file is prepared, but nothing may go out until the receiver asks with C.
    assert!(
        read_input(&mut input, Instant::now() + Duration::from_millis(200)).is_none(),
        "a manual upload must wait for the receiver handshake"
    );
    // Ctrl+C reaches the remote shell too while waiting for the receiver.
    run.session.text("\u{3}".into());
    let interrupt = read_input_until(&mut input, &[0x03], Duration::from_secs(5));
    assert_eq!(interrupt, vec![0x03]);
    // Typing still reaches the remote shell so the user can start rb.
    run.session.text("rb --ymodem\r".into());
    let typed = read_input_until(&mut input, b"rb --ymodem\r", Duration::from_secs(5));
    assert_eq!(typed, b"rb --ymodem\r");
    out.blocking_send(FromProgram::Output(b"rb: ready to receive\r\nC".to_vec()))
        .unwrap();
    let header = read_input_until(&mut input, &[0x01], Duration::from_secs(5));
    assert!(header.starts_with(&[0x01, 0x00, 0xff]), "{header:?}");
    assert!(header.windows(7).any(|window| window == b"up.bin\0"));
    let deadline = Instant::now() + Duration::from_secs(5);
    out.blocking_send(FromProgram::Output(vec![0x06, b'C']))
        .unwrap();
    let data = read_input(&mut input, deadline).unwrap();
    assert_eq!(&data[..3], &[0x01, 0x01, 0xfe], "{data:?}");
    assert_eq!(&data[3..8], b"hello");
    out.blocking_send(FromProgram::Output(vec![0x06])).unwrap();
    let eot = read_input(&mut input, deadline).unwrap();
    assert_eq!(eot, vec![0x04]);
    out.blocking_send(FromProgram::Output(vec![0x06, b'C']))
        .unwrap();
    let end = read_input(&mut input, deadline).unwrap();
    assert_eq!(&end[..3], &[0x01, 0x00, 0xff]);
    out.blocking_send(FromProgram::Output(vec![0x06])).unwrap();
    let summary = wait_finished(&mut run);
    assert_eq!(summary.protocol, ModemKind::Ymodem);
    assert_eq!(summary.direction, Direction::Upload);
    assert_eq!(summary.completed, 1);
}

#[test]
fn manual_ymodem_upload_saves_with_real_rb() {
    if std::process::Command::new("rb")
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_err()
    {
        return;
    }
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    let data: Vec<u8> = (0..=255u8).cycle().take(9_000).collect();
    let file = src.path().join("thirdpart.tgz");
    std::fs::write(&file, &data).unwrap();
    let mut run = run("exec bash --norc --noprofile -i");
    run.session
        .zmodem_start(ModemKind::Ymodem, Direction::Upload);
    let token = loop {
        if let Update::Zmodem(ZmodemUpdate::PickUploadFiles { token }) = run.next() {
            break token;
        }
    };
    run.session.zmodem_upload_files(token, Some(vec![file]));
    run.session
        .text(format!("cd '{}' && rb --ymodem -q\r", dst.path().display()));
    loop {
        match run.next() {
            Update::Zmodem(ZmodemUpdate::Finished(summary)) => {
                assert_eq!(summary.protocol, ModemKind::Ymodem);
                assert_eq!(summary.direction, Direction::Upload);
                assert_eq!(summary.completed, 1);
                assert_eq!(summary.total_bytes, data.len() as u64);
                break;
            }
            Update::Zmodem(ZmodemUpdate::Aborted { reason, .. }) => {
                panic!("aborted during upload: {reason:?}")
            }
            _ => {}
        }
    }
    assert_eq!(
        std::fs::read(dst.path().join("thirdpart.tgz")).unwrap(),
        data
    );
}

#[test]
fn manual_start_is_ignored_after_session_ended() {
    let (mut run, out, _input) = wire_run();
    out.blocking_send(FromProgram::Ended(End::Exited(0)))
        .unwrap();
    assert_eq!(run.until_end(), End::Exited(0));
    run.session
        .zmodem_start(ModemKind::Ymodem, Direction::Download);
    let deadline = Instant::now() + Duration::from_millis(200);
    while Instant::now() < deadline {
        match run
            .updates
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            Ok(Update::Zmodem(update)) => {
                panic!("ended session must not start a manual transfer: {update:?}")
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
}
