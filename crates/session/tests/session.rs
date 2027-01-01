#![cfg(unix)]

use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use tty_session::terminal::{Key, KeyPress, Mods, Rgb, Screen, Select, Theme};
use tty_session::{End, ReceiveNewline, SendNewline, Session, Shell, Size, Update, spawn_local};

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
    run_with(script, false)
}

/// The same, with bare line ends of a serial device made whole when `auto_crlf` is on.
fn run_with(script: &str, auto_crlf: bool) -> Run {
    run_options(script, auto_crlf, false)
}

/// Runs a script with the terminal options given.
fn run_options(script: &str, auto_crlf: bool, local_echo: bool) -> Run {
    let receive_newline = auto_crlf.then_some(ReceiveNewline::Auto);
    run_with_options(script, receive_newline, local_echo, None)
}

/// The same, with what Enter sends on a serial line.
fn run_newline(script: &str, send_newline: SendNewline) -> Run {
    run_with_options(script, None, false, Some(send_newline))
}

fn run_with_options(
    script: &str,
    receive_newline: Option<ReceiveNewline>,
    local_echo: bool,
    send_newline: Option<SendNewline>,
) -> Run {
    let shell = Shell {
        args: vec!["-c".into(), script.into()],
        ..Shell::at("/bin/sh")
    };
    let wire = spawn_local(&shell, SIZE).unwrap();
    let (tx, updates) = channel();
    let options = tty_session::Options {
        local_echo,
        receive_newline,
        send_newline,
    };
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

/// A serial device that prints bare `\n` would leave the next line at the old column.
fn rows_of(run: &Run) -> Vec<String> {
    let screen = run.screen.as_ref().expect("a screen");
    screen
        .rows
        .iter()
        .map(|r| r.text.trim_end().to_owned())
        .collect()
}

#[test]
fn bare_line_ends_can_be_made_whole_in_the_terminal() {
    let script = "stty -onlcr; printf 'one\\ntwo\\n'";
    let mut plain = run_with(script, false);
    assert_eq!(plain.until_end(), End::Exited(0));
    plain.until_text("two");
    let rows = rows_of(&plain);
    assert!(rows.iter().any(|r| r == "one"), "{rows:?}");
    assert!(
        rows.iter().any(|r| r.contains("  two") && r != "two"),
        "{rows:?}"
    );

    let mut fixed = run_with(script, true);
    assert_eq!(fixed.until_end(), End::Exited(0));
    fixed.until_text("two");
    let rows = rows_of(&fixed);
    assert!(rows.iter().any(|r| r == "one"), "{rows:?}");
    assert!(rows.iter().any(|r| r == "two"), "{rows:?}");
}

#[test]
fn local_echo_shows_what_is_typed_when_the_program_does_not() {
    let script = "stty -echo; printf 'ready>'; read x; printf '\\nDONE'";
    let mut shown = run_options(script, false, true);
    shown.until_text("ready>");
    // Backspace erases the character before it on the screen too.
    shown.session.text("ax\x7fbc\r".into());
    shown.until_text("DONE");
    assert!(shown.text.contains("ready>abc"), "{}", shown.text);
    assert!(!shown.text.contains("ax"), "{}", shown.text);
    assert_eq!(shown.until_end(), End::Exited(0));

    let mut silent = run_options(script, false, false);
    silent.until_text("ready>");
    silent.session.text("abc\r".into());
    silent.until_text("DONE");
    assert!(!silent.text.contains("abc"), "{}", silent.text);
    assert_eq!(silent.until_end(), End::Exited(0));
}

#[test]
fn enter_sends_the_chosen_line_ending() {
    let crlf_script = "stty raw -echo; printf 'ready>'; dd bs=3 count=1 2>/dev/null | od -An -tx1";
    let mut crlf = run_newline(crlf_script, SendNewline::CrLf);
    crlf.until_text("ready>");
    crlf.session.text("a\r".into());
    crlf.until_text("61 0d 0a");
    assert_eq!(crlf.until_end(), End::Exited(0));

    let cr_script = "stty raw -echo; printf 'ready>'; dd bs=2 count=1 2>/dev/null | od -An -tx1";
    let mut cr = run_newline(cr_script, SendNewline::Cr);
    cr.until_text("ready>");
    cr.session.text("a\r".into());
    cr.until_text("61 0d");
    assert_eq!(cr.until_end(), End::Exited(0));

    let lf_script = "stty raw -echo; printf 'ready>'; dd bs=2 count=1 2>/dev/null | od -An -tx1";
    let mut lf = run_newline(lf_script, SendNewline::Lf);
    lf.until_text("ready>");
    lf.session.text("a\r".into());
    lf.until_text("61 0a");
    assert_eq!(lf.until_end(), End::Exited(0));
}

#[test]
fn carriage_return_line_ends_from_the_device_start_new_lines() {
    // AUTO is the default and handles a device that ends lines with CR alone.
    let script = "stty raw -echo; printf 'one\rtwo\r'; sleep 0.05";
    let mut auto = run_with_options(script, Some(ReceiveNewline::Auto), false, None);
    auto.until_text("two");
    let _ = auto.until_end();
    let rows = rows_of(&auto);
    assert!(rows.iter().any(|r| r == "one"), "{rows:?}");
    assert!(rows.iter().any(|r| r == "two"), "{rows:?}");
}

#[test]
fn again_with_options_applies_new_echo_and_line_ending_settings() {
    let mut run = run_with_options(
        "stty -echo; printf 'first>'; read x; printf '\\nEND1'",
        Some(ReceiveNewline::Auto),
        true,
        Some(SendNewline::CrLf),
    );
    run.until_text("first>");
    run.session.text("hi\r".into());
    run.until_text("END1");
    assert!(run.text.contains("first>hi"), "{}", run.text);
    assert_eq!(run.until_end(), End::Exited(0));

    // Reconnect with local echo off and send_newline = LF.
    let shell = Shell {
        args: vec![
            "-c".into(),
            "stty raw -echo; printf 'second>'; dd bs=2 count=1 2>/dev/null | od -An -tx1".into(),
        ],
        ..Shell::at("/bin/sh")
    };
    let wire = spawn_local(&shell, SIZE).unwrap();
    let (tx, updates) = channel();
    run.updates = updates;
    run.session.again_with_options(
        wire,
        tty_session::Options {
            local_echo: false,
            receive_newline: Some(ReceiveNewline::Auto),
            send_newline: Some(SendNewline::Lf),
        },
        move |u| drop(tx.send(u)),
    );
    run.until_text("second>");
    run.session.text("z\r".into());
    run.until_text("7a 0a");
    assert!(!run.text.contains("second>z"), "{}", run.text);
    assert_eq!(run.until_end(), End::Exited(0));
}

#[test]
fn local_echo_handles_tabs_combining_marks_wide_chars_wrap_and_device_output() {
    let (out_tx, out_rx) = tokio::sync::mpsc::channel(32);
    let (in_tx, _in_rx) = tokio::sync::mpsc::unbounded_channel();
    let wire = tty_session::Wire {
        output: out_rx,
        input: tty_session::WireInput::unbounded(in_tx),
        process: None,
        close_guard: None,
    };
    let (tx, updates) = channel();
    let narrow = Size {
        cols: 12,
        rows: 8,
        cell_width: 8,
        cell_height: 16,
    };
    let session = Session::start_with_options(
        wire,
        narrow,
        &theme(),
        1024 * 64,
        tty_session::Options {
            local_echo: true,
            receive_newline: Some(ReceiveNewline::Auto),
            send_newline: Some(SendNewline::CrLf),
        },
        move |u| drop(tx.send(u)),
    )
    .unwrap();
    let mut run = Run {
        session,
        updates,
        text: String::new(),
        screen: None,
        ended: None,
    };

    // Device prints a prompt; excessive backspaces must never erase it.
    out_tx
        .blocking_send(tty_session::FromProgram::Output(b"dev> ".to_vec()))
        .unwrap();
    run.until_text("dev>");

    // Tab + char, then two backspaces must return cleanly to right after `a`.
    run.session.text("a\tb\x7f\x7fZ".into());
    run.until_text("dev> aZ");

    // Erase back to prompt, plus extra backspaces that must stop at `dev> `.
    run.session.text("\x7f\x7f\x7f\x7f".into());
    // Combining mark (`e` + combining acute) + `x`, erase `x` then erase accented `e`.
    run.session.text("e\u{0301}x\x7f\x7f!".into());
    run.until_text("dev> !");

    // Erase `!`, type two wide CJK chars, erase the second, append `K`.
    // In `tty_ghostty::Row`, wide glyphs live in `pinned` with spaces under them in `text`.
    run.session.text("\x7f中文\x7fK".into());
    run.until_text("dev>   K");
    let pinned: Vec<(u16, u16, &str)> = run.screen.as_ref().unwrap().rows[0]
        .pinned
        .iter()
        .map(|p| (p.col, p.width, p.text.as_str()))
        .collect();
    assert_eq!(pinned, [(5, 2, "中")]);

    // Async RX from the device clears the local-echo line so backspace won't erase the new prompt.
    out_tx
        .blocking_send(tty_session::FromProgram::Output(b"\r\nlog\n> ".to_vec()))
        .unwrap();
    run.until_text("log");
    run.session.text("\x7f\x7fok".into());
    run.until_text("> ok");

    // Soft wrap across 12 columns: `> ok` (4) + `1234567890` (10) wraps onto the next row;
    // backspacing across the wrap boundary erases cleanly.
    run.session.text("1234567890\x7f\x7f\x7fQ".into());
    run.until_text("1234567Q");
    assert!(!run.text.contains("890"), "{}", run.text);
}

#[test]
fn local_echo_backspace_preserves_device_characters_to_the_right() {
    let (out_tx, out_rx) = tokio::sync::mpsc::channel(32);
    let (in_tx, _in_rx) = tokio::sync::mpsc::unbounded_channel();
    let wire = tty_session::Wire {
        output: out_rx,
        input: tty_session::WireInput::unbounded(in_tx),
        process: None,
        close_guard: None,
    };
    let (tx, updates) = channel();
    let session = Session::start_with_options(
        wire,
        SIZE,
        &theme(),
        1024 * 64,
        tty_session::Options {
            local_echo: true,
            // LF preserves lone CR cursor positioning from device redraws.
            receive_newline: Some(ReceiveNewline::Lf),
            send_newline: Some(SendNewline::CrLf),
        },
        move |u| drop(tx.send(u)),
    )
    .unwrap();
    let mut run = Run {
        session,
        updates,
        text: String::new(),
        screen: None,
        ended: None,
    };

    out_tx
        .blocking_send(tty_session::FromProgram::Output(b"abcDEF\r".to_vec()))
        .unwrap();
    run.until_text("abcDEF");

    run.session.text("X".into());
    run.until_text("XbcDEF");

    run.session.text("\x7f".into());
    run.until_text(" bcDEF");
    assert_eq!(rows_of(&run)[0], " bcDEF");
}

#[test]
fn serial_tx_backpressure_notifies_and_allows_urgent_ctrl_c() {
    let (_out_tx, out_rx) = tokio::sync::mpsc::channel(32);
    let (input, mut in_rx) = tty_session::WireInput::bounded(64, 64);
    let budget = input.tx_budget().unwrap().clone();
    let wire = tty_session::Wire {
        output: out_rx,
        input,
        process: None,
        close_guard: None,
    };
    let (tx, updates) = channel();
    let session = Session::start_with_options(
        wire,
        SIZE,
        &theme(),
        1024 * 64,
        tty_session::Options {
            local_echo: true,
            receive_newline: Some(ReceiveNewline::Auto),
            send_newline: Some(SendNewline::CrLf),
        },
        move |u| drop(tx.send(u)),
    )
    .unwrap();
    let mut run = Run {
        session,
        updates,
        text: String::new(),
        screen: None,
        ended: None,
    };

    // First 60 bytes fit in the 64-byte budget and are echoed locally.
    run.session.text("A".repeat(60));
    run.until_text(&"A".repeat(60));
    assert_eq!(budget.queued(), 60);

    // Next 10 bytes exceed the budget: a Notice is emitted and "REJECTED" is NOT echoed.
    run.session.text("REJECTED!!".into());
    let notice = loop {
        if let Update::Notice(text) = run.next() {
            break text;
        }
    };
    assert!(notice.contains("buffer is full"), "{notice}");
    assert!(!run.text.contains("REJECTED"), "{}", run.text);

    // Urgent 1-byte Ctrl+C still fits in the urgent FIFO reserve above the normal limit.
    run.session.text("\x03".into());
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut saw_ctrl_c = false;
    while Instant::now() < deadline {
        match in_rx.try_recv() {
            Ok(chunk) => {
                if chunk.bytes() == b"\x03" {
                    saw_ctrl_c = true;
                    break;
                }
            }
            Err(_) => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    assert!(saw_ctrl_c, "urgent Ctrl+C should fit in urgent TX reserve");

    // Draining queued chunks drops their RAII permits and lets normal input resume.
    while in_rx.try_recv().is_ok() {}
    assert_eq!(budget.queued(), 0);
    run.session.text("RESUMED".into());
    run.until_text("RESUMED");
}

#[test]
fn copy_or_paste_still_copies_selection_when_clipboard_exceeds_serial_budget() {
    let (out_tx, out_rx) = tokio::sync::mpsc::channel(32);
    let (input, _in_rx) =
        tty_session::WireInput::bounded(tty_session::SERIAL_TX_LIMIT, tty_session::SERIAL_TX_QUEUE);
    let wire = tty_session::Wire {
        output: out_rx,
        input,
        process: None,
        close_guard: None,
    };
    let (tx, updates) = channel();
    let session = Session::start_with_options(
        wire,
        SIZE,
        &theme(),
        1024 * 64,
        tty_session::Options {
            local_echo: true,
            receive_newline: Some(ReceiveNewline::Auto),
            send_newline: Some(SendNewline::CrLf),
        },
        move |u| drop(tx.send(u)),
    )
    .unwrap();
    let mut run = Run {
        session,
        updates,
        text: String::new(),
        screen: None,
        ended: None,
    };

    out_tx
        .blocking_send(tty_session::FromProgram::Output(b"abcDEF".to_vec()))
        .unwrap();
    run.until_text("abcDEF");

    // Select `abcDEF`, then trigger right-click copy-or-paste with an oversized 1 MiB clipboard:
    // copying the active selection must succeed without being blocked by TX backpressure.
    run.session
        .select(Select::Word(tty_session::terminal::Point {
            col: 1,
            row: 0,
        }));
    run.session.copy_or_paste("A".repeat(1_048_576), true);
    let copied = loop {
        match run.next() {
            Update::Copied(text) => break text,
            Update::Notice(msg) => panic!("copy should not be blocked by TX notice: {msg}"),
            _ => {}
        }
    };
    assert_eq!(copied, "abcDEF");

    // Now that the selection is cleared, calling copy-or-paste again tries to paste the oversized
    // clipboard and reports the TX buffer notice instead of queuing 1 MiB.
    run.session.copy_or_paste("A".repeat(1_048_576), true);
    let notice = loop {
        if let Update::Notice(msg) = run.next() {
            break msg;
        }
    };
    assert!(notice.contains("buffer is full"), "{notice}");

    // Flooding many oversized copy-or-paste requests must coalesce overflow fallbacks and must
    // never starve subsequent RX output or session End notifications.
    for _ in 0..200 {
        run.session.copy_or_paste("A".repeat(1_048_576), true);
    }
    out_tx
        .blocking_send(tty_session::FromProgram::Output(b"STILL_ALIVE".to_vec()))
        .unwrap();
    out_tx
        .blocking_send(tty_session::FromProgram::Ended(End::Lost("done".into())))
        .unwrap();
    run.until_text("STILL_ALIVE");
    assert_eq!(run.until_end(), End::Lost("done".into()));
}

#[test]
fn fairness_delivers_explicit_end_and_sender_drop_under_command_backlog() {
    for explicit_end in [true, false] {
        let (out_tx, out_rx) = tokio::sync::mpsc::channel(32);
        let (input, _in_rx) = tty_session::WireInput::bounded(4096, 512);
        let budget = input.tx_budget().unwrap().clone();
        let wire = tty_session::Wire {
            output: out_rx,
            input,
            process: None,
            close_guard: None,
        };

        // Hold the worker deterministically on its initial Screen offer so the 256-command
        // backlog and channel end are both already ready before the worker resumes.
        let paused = std::sync::Arc::new(std::sync::Barrier::new(2));
        let release = std::sync::Arc::new(std::sync::Barrier::new(2));
        let paused_cb = paused.clone();
        let release_cb = release.clone();
        let armed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let armed_cb = armed.clone();

        let (tx, updates) = channel();
        let session = Session::start_with_options(
            wire,
            SIZE,
            &theme(),
            1024 * 64,
            tty_session::Options {
                local_echo: false,
                receive_newline: Some(ReceiveNewline::Auto),
                send_newline: Some(SendNewline::CrLf),
            },
            move |u| {
                let hold = matches!(u, Update::Screen)
                    && armed_cb.swap(false, std::sync::atomic::Ordering::AcqRel);
                let _ = tx.send(u);
                if hold {
                    paused_cb.wait();
                    release_cb.wait();
                }
            },
        )
        .unwrap();

        paused.wait();
        for _ in 0..256 {
            session.text("x".into());
        }
        if explicit_end {
            out_tx
                .blocking_send(tty_session::FromProgram::Ended(End::Lost(
                    "explicit".into(),
                )))
                .unwrap();
        }
        drop(out_tx);
        release.wait();

        let deadline = Instant::now() + Duration::from_secs(2);
        let (ended, queued_at_end) = loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match updates.recv_timeout(left) {
                Ok(Update::Ended(end)) => break (end, budget.queued()),
                Ok(_) => {}
                Err(e) => panic!("explicit_end={explicit_end}: timed out waiting for End: {e}"),
            }
        };
        let expected = if explicit_end {
            End::Lost("explicit".into())
        } else {
            End::Lost("Disconnected".into())
        };
        assert_eq!(ended, expected);
        assert!(
            queued_at_end <= 32,
            "explicit_end={explicit_end}: expected End before draining all 256 commands, got {queued_at_end} queued"
        );
    }
}

#[test]
fn copy_or_paste_overflow_preserves_distinct_ordered_selections() {
    let (out_tx, out_rx) = tokio::sync::mpsc::channel(32);
    let (input, _in_rx) =
        tty_session::WireInput::bounded(tty_session::SERIAL_TX_LIMIT, tty_session::SERIAL_TX_QUEUE);
    let wire = tty_session::Wire {
        output: out_rx,
        input,
        process: None,
        close_guard: None,
    };

    // Pause the worker on the second Screen offer (right after "alpha beta" renders) so we can
    // deterministically queue two distinct selections each followed by an oversized copy-or-paste.
    let paused = std::sync::Arc::new(std::sync::Barrier::new(2));
    let release = std::sync::Arc::new(std::sync::Barrier::new(2));
    let paused_cb = paused.clone();
    let release_cb = release.clone();
    let screens = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let screens_cb = screens.clone();

    let (tx, updates) = channel();
    let session = Session::start_with_options(
        wire,
        SIZE,
        &theme(),
        1024 * 64,
        tty_session::Options {
            local_echo: true,
            receive_newline: Some(ReceiveNewline::Auto),
            send_newline: Some(SendNewline::CrLf),
        },
        move |u| {
            let hold = matches!(u, Update::Screen)
                && screens_cb.fetch_add(1, std::sync::atomic::Ordering::AcqRel) == 1;
            let _ = tx.send(u);
            if hold {
                paused_cb.wait();
                release_cb.wait();
            }
        },
    )
    .unwrap();

    // Consume initial empty screen so the next output triggers the 2nd Screen offer.
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if matches!(updates.recv_timeout(left).unwrap(), Update::Screen) {
            let _ = session.take_screen();
            break;
        }
    }

    out_tx
        .blocking_send(tty_session::FromProgram::Output(b"alpha beta".to_vec()))
        .unwrap();
    paused.wait();

    // Queue two distinct selections, each followed by repeated oversized copy-or-paste requests:
    // repeated calls on the same selection coalesce, while the distinct second selection still
    // produces its own Copied update.
    session.select(Select::Word(tty_session::terminal::Point {
        col: 1,
        row: 0,
    }));
    session.copy_or_paste("A".repeat(1_048_576), true);
    session.copy_or_paste("A".repeat(1_048_576), true);
    session.select(Select::Word(tty_session::terminal::Point {
        col: 7,
        row: 0,
    }));
    session.copy_or_paste("B".repeat(1_048_576), true);
    release.wait();

    let mut copied = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(2);
    while copied.len() < 2 {
        let left = deadline.saturating_duration_since(Instant::now());
        match updates.recv_timeout(left) {
            Ok(Update::Copied(text)) => copied.push(text),
            Ok(Update::Notice(msg)) => {
                panic!("copy of distinct selections should not emit TX notice: {msg}")
            }
            Ok(Update::Screen) => {
                let _ = session.take_screen();
            }
            Ok(_) => {}
            Err(e) => panic!("timed out waiting for both copies, got {copied:?}: {e}"),
        }
    }
    assert_eq!(copied, vec!["alpha".to_owned(), "beta".to_owned()]);
}
