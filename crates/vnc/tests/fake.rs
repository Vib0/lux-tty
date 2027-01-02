//! Against servers that do what a test tells them, down to the bytes.

use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream, duplex};
use tokio::time::timeout;
use tty_vnc::{Desktop, Error, Mods, News, buttons, keys, open};

const VERSION: &[u8; 12] = b"RFB 003.008\n";

#[derive(Debug, PartialEq)]
enum Seen {
    /// The size, the red of every pixel, and the changed parts.
    Picture([u32; 2], Vec<u8>, Vec<[u32; 4]>),
    Cursor([u32; 2], [u32; 2], Vec<u8>),
    Bell,
    Copied(String),
    Ended(String),
}

async fn connect(
    stream: DuplexStream,
    password: Option<&str>,
) -> (Result<Desktop, Error>, Receiver<Seen>) {
    let (tell, seen) = channel();
    let news = move |news: News<'_>| {
        let _ = tell.send(match news {
            News::Picture {
                width,
                height,
                rgba,
                changed,
            } => {
                assert_eq!(rgba.len(), (width * height * 4) as usize);
                assert!(rgba.iter().skip(3).step_by(4).all(|a| *a == 255));
                let reds = rgba.iter().step_by(4).copied().collect();
                Seen::Picture([width, height], reds, changed.to_vec())
            }
            News::Cursor(c) => Seen::Cursor([c.width, c.height], c.hot, c.rgba),
            News::Bell => Seen::Bell,
            News::Copied(text) => Seen::Copied(text),
            News::Ended(why) => Seen::Ended(why),
        });
    };
    let password = password.map(str::to_owned);
    (open(stream, async { password }, news).await, seen)
}

/// Lets anybody in, to a desktop of this size, and reads what every client says first.
async fn let_in(server: &mut DuplexStream, width: u16, height: u16) {
    server.write_all(VERSION).await.unwrap();
    read(server, 12).await;
    server.write_all(&[1, 1]).await.unwrap();
    assert_eq!(read(server, 1).await, [1]);
    server.write_all(&[0; 4]).await.unwrap();
    assert_eq!(read(server, 1).await, [1], "shares the desktop");
    let mut init = Vec::new();
    init.extend(width.to_be_bytes());
    init.extend(height.to_be_bytes());
    init.extend([32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0]);
    init.extend([0, 0, 0, 4]);
    init.extend(b"QEMU");
    server.write_all(&init).await.unwrap();
    assert_eq!(read(server, 20).await[0], 0, "sets the format");
    let encodings = read(server, 4).await;
    assert_eq!(encodings[..3], [2, 0, 0]);
    read(server, usize::from(encodings[3]) * 4).await;
    assert_eq!(
        read(server, 10).await[..2],
        [3, 0],
        "asks for everything once"
    );
}

async fn read(server: &mut DuplexStream, count: usize) -> Vec<u8> {
    let mut bytes = vec![0; count];
    let read = server.read_exact(&mut bytes);
    timeout(Duration::from_secs(5), read)
        .await
        .expect("the client says something")
        .unwrap();
    bytes
}

/// The next key or pointer message, past the questions for pictures.
async fn read_input(server: &mut DuplexStream) -> Vec<u8> {
    loop {
        match read(server, 1).await[0] {
            3 => read(server, 9).await,
            4 => return [vec![4], read(server, 7).await].concat(),
            5 => return [vec![5], read(server, 5).await].concat(),
            other => panic!("message {other}"),
        };
    }
}

fn update(rects: &[(&[u16; 4], i32, &[u8])]) -> Vec<u8> {
    let mut out = vec![0, 0];
    out.extend((rects.len() as u16).to_be_bytes());
    for (place, encoding, data) in rects {
        place.iter().for_each(|v| out.extend(v.to_be_bytes()));
        out.extend(encoding.to_be_bytes());
        out.extend(*data);
    }
    out
}

fn next(seen: &Receiver<Seen>) -> Seen {
    let next = seen.recv_timeout(Duration::from_secs(5));
    next.expect("something is told")
}

async fn desktop(width: u16, height: u16) -> (DuplexStream, Desktop, Receiver<Seen>) {
    let (client, mut server) = duplex(1 << 20);
    let ((), (desktop, seen)) =
        tokio::join!(let_in(&mut server, width, height), connect(client, None));
    (server, desktop.unwrap(), seen)
}

#[tokio::test(flavor = "multi_thread")]
async fn shows_what_arrives() {
    let (mut server, _desktop, seen) = desktop(3, 2).await;
    let first = Seen::Picture([3, 2], vec![0; 6], vec![[0, 0, 3, 2]]);
    assert_eq!(next(&seen), first);
    let pixels = [5, 0, 0, 0, 6, 0, 0, 0];
    server
        .write_all(&update(&[
            (&[1, 0, 2, 1], 0, &pixels),
            (&[0, 1, 2, 1], 1, &[0, 1, 0, 0]),
        ]))
        .await
        .unwrap();
    let mut last = next(&seen);
    if let Ok(newer) = seen.recv_timeout(Duration::from_millis(200)) {
        last = newer;
    }
    let Seen::Picture(_, reds, _) = last else {
        panic!("{last:?}");
    };
    assert_eq!(reds, [0, 5, 6, 5, 6, 0]);

    let mask = [0b1000_0000];
    let cursor = [&pixels[..], &mask].concat();
    server
        .write_all(&update(&[(&[1, 0, 2, 1], -239, &cursor)]))
        .await
        .unwrap();
    let image = vec![5, 0, 0, 255, 6, 0, 0, 0];
    assert_eq!(next(&seen), Seen::Cursor([2, 1], [1, 0], image));
    server.write_all(&[2]).await.unwrap();
    assert_eq!(next(&seen), Seen::Bell);
    server.write_all(b"\x03\0\0\0\0\0\0\x02hi").await.unwrap();
    assert_eq!(next(&seen), Seen::Copied("hi".into()));

    // Another size starts over.
    server
        .write_all(&update(&[(&[0, 0, 1, 2], -223, &[])]))
        .await
        .unwrap();
    let small = Seen::Picture([1, 2], vec![0; 2], vec![[0, 0, 1, 2]]);
    assert_eq!(next(&seen), small);
    drop(server);
    assert!(matches!(next(&seen), Seen::Ended(_)));
}

#[tokio::test(flavor = "multi_thread")]
async fn asks_again_only_while_somebody_looks() {
    let (mut server, desktop, _seen) = desktop(3, 2).await;
    desktop.show(false);
    // One may be on its way already.
    let mut one = [0; 10];
    let _ = timeout(Duration::from_millis(300), server.read_exact(&mut one)).await;
    let quiet = timeout(Duration::from_millis(1500), server.read_exact(&mut one)).await;
    assert!(quiet.is_err());
    desktop.show(true);
    assert_eq!(read(&mut server, 10).await, [3, 1, 0, 0, 0, 0, 0, 3, 0, 2]);
}

fn key(key: u32, down: bool) -> Vec<u8> {
    let mut out = vec![4, down.into(), 0, 0];
    out.extend(key.to_be_bytes());
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn presses_keys_and_buttons() {
    let (mut server, desktop, _seen) = desktop(300, 200).await;
    let point = |x: u16, y: u16, buttons: u8| {
        let mut out = vec![5, buttons];
        out.extend(x.to_be_bytes());
        out.extend(y.to_be_bytes());
        out
    };
    let (ctrl, alt, shift) = (0xffe3, 0xffe9, 0xffe1);
    desktop.press(Mods::CTRL_ALT, keys::DELETE);
    desktop.type_text("a?\u{1b}\u{7f}é".into());
    let typed = [
        key(ctrl, true),
        key(alt, true),
        key(0xffff, true),
        key(0xffff, false),
        key(ctrl, false),
        key(alt, false),
        key(0x61, true),
        key(0x61, false),
        key(shift, true),
        key(0x3f, true),
        key(0x3f, false),
        key(shift, false),
        key(0xe9, true),
        key(0xe9, false),
    ];
    for expected in typed {
        assert_eq!(read_input(&mut server).await, expected);
    }
    // Shift stays down from the press of the button to its release, through a key as well.
    desktop.point(5, 6, buttons::LEFT, Mods::SHIFT);
    desktop.press(Mods::NONE, keys::ENTER);
    desktop.point(70_000, 7, 0, Mods::SHIFT);
    let pressed = [
        key(shift, true),
        point(5, 6, 1),
        key(shift, false),
        key(0xff0d, true),
        key(0xff0d, false),
        key(shift, true),
        point(299, 7, 0),
        key(shift, false),
    ];
    for expected in pressed {
        assert_eq!(read_input(&mut server).await, expected);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn alt_tab_keeps_alt_down_for_three_steps_and_releases_it_once() {
    let (mut server, desktop, _seen) = desktop(300, 200).await;
    let (alt, shift) = (0xffe9, 0xffe1);
    desktop.alt_tab_step(false);
    desktop.alt_tab_step(false);
    desktop.alt_tab_step(true);
    for expected in [
        key(alt, true),
        key(keys::TAB, true),
        key(keys::TAB, false),
        key(keys::TAB, true),
        key(keys::TAB, false),
        key(shift, true),
        key(keys::TAB, true),
        key(keys::TAB, false),
        key(shift, false),
    ] {
        assert_eq!(read_input(&mut server).await, expected);
    }
    // No Alt-up is sent before the explicit session end.
    assert!(
        timeout(Duration::from_millis(60), read_input(&mut server))
            .await
            .is_err()
    );
    desktop.alt_tab_end();
    desktop.alt_tab_end();
    desktop.press(Mods::NONE, keys::ENTER);
    for expected in [
        key(alt, false),
        key(keys::ENTER, true),
        key(keys::ENTER, false),
    ] {
        assert_eq!(read_input(&mut server).await, expected);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn alt_tab_releases_alt_before_other_typing_or_hiding_the_desktop() {
    let (mut server, desktop, _seen) = desktop(300, 200).await;
    let alt = 0xffe9;
    desktop.alt_tab_step(false);
    desktop.press(Mods::NONE, keys::ENTER);
    for expected in [
        key(alt, true),
        key(keys::TAB, true),
        key(keys::TAB, false),
        key(alt, false),
        key(keys::ENTER, true),
        key(keys::ENTER, false),
    ] {
        assert_eq!(read_input(&mut server).await, expected);
    }
    desktop.alt_tab_step(false);
    desktop.show(false);
    for expected in [
        key(alt, true),
        key(keys::TAB, true),
        key(keys::TAB, false),
        key(alt, false),
    ] {
        assert_eq!(read_input(&mut server).await, expected);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_click_waits_for_a_paced_switchers_alt_release() {
    let (mut server, desktop, _seen) = desktop(300, 200).await;
    // More than the QEMU initial key budget: the last Tab and Alt-up are still queued.
    for _ in 0..180 {
        desktop.alt_tab_step(false);
    }
    desktop.alt_tab_end();
    desktop.point(5, 6, buttons::LEFT, Mods::NONE);
    desktop.point(5, 6, 0, Mods::NONE);
    assert_eq!(read_input(&mut server).await, key(0xffe9, true));
    for _ in 0..180 {
        assert_eq!(read_input(&mut server).await, key(keys::TAB, true));
        assert_eq!(read_input(&mut server).await, key(keys::TAB, false));
    }
    assert_eq!(read_input(&mut server).await, key(0xffe9, false));
    assert_eq!(
        read_input(&mut server).await,
        [5, buttons::LEFT, 0, 5, 0, 6]
    );
    assert_eq!(read_input(&mut server).await, [5, 0, 0, 5, 0, 6]);
}

#[tokio::test(flavor = "multi_thread")]
async fn escape_does_not_discard_mouse_releases_queued_behind_a_switcher() {
    let (mut server, desktop, _seen) = desktop(300, 200).await;
    for _ in 0..180 {
        desktop.alt_tab_step(false);
    }
    desktop.alt_tab_end();
    desktop.point(5, 6, buttons::LEFT, Mods::NONE);
    desktop.point(5, 6, 0, Mods::NONE);
    desktop.press(Mods::NONE, keys::ESCAPE);
    let mut seen = Vec::new();
    let mut alt_down = false;
    while let Ok(message) = timeout(Duration::from_millis(400), read_input(&mut server)).await {
        if message[0] == 4 && message[4..] == 0xffe9u32.to_be_bytes() {
            alt_down = message[1] != 0;
        }
        if message[0] == 5 {
            assert!(!alt_down, "pointer overtook Alt-up");
            seen.push(message[1]);
        }
        if message[0] == 4 && message[1] == 0 && message[4..] == keys::ESCAPE.to_be_bytes() {
            break;
        }
    }
    assert_eq!(seen, [buttons::LEFT, 0]);
    assert!(!alt_down);
}

#[tokio::test(flavor = "multi_thread")]
async fn types_no_faster_than_a_virtual_machine_takes_it_and_stops_with_escape() {
    let (mut server, desktop, _seen) = desktop(3, 2).await;
    desktop.type_text("ab".repeat(5000));
    let mut count = 0;
    let started = std::time::Instant::now();
    while started.elapsed() < Duration::from_millis(500) {
        if let Ok(message) = timeout(Duration::from_millis(100), read_input(&mut server)).await {
            assert_eq!(message[0], 4);
            count += 1;
        }
    }
    assert!((300..360).contains(&count), "{count} at once");
    desktop.press(Mods::NONE, keys::ESCAPE);
    let mut rest = Vec::new();
    while let Ok(message) = timeout(Duration::from_millis(300), read_input(&mut server)).await {
        rest.push(message);
    }
    assert!(rest.len() < 30, "{} more", rest.len());
    assert!(rest.ends_with(&[
        vec![4, 1, 0, 0, 0, 0, 0xff, 0x1b],
        vec![4, 0, 0, 0, 0, 0, 0xff, 0x1b]
    ]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_lies_ends_the_connection_and_nothing_else() {
    let big = [0; 64];
    let lies = [
        // Outside the desktop, a copy from outside, and a size nobody has.
        update(&[(&[2, 1, 2, 1], 0, &big)]),
        update(&[(&[0, 0, 2, 1], 1, &[0, 2, 0, 0])]),
        update(&[(&[0, 0, 60_000, 60_000], -223, &[])]),
        update(&[(&[0, 0, 0, 0], -223, &[])]),
        // A picture nobody asked for, and one that isn't what it says.
        update(&[(&[0, 0, 1, 1], 7, &big)]),
        update(&[(&[0, 0, 3, 2], 16, &[0, 0, 0, 4, 9, 9, 9, 9])]),
        update(&[(&[0, 0, 3, 2], 16, &[0xff; 8])]),
        // Three gigabytes of text, and a message that does not exist.
        vec![3, 0, 0, 0, 0xc0, 0, 0, 0],
        vec![99],
    ];
    for lie in lies {
        let (mut server, _desktop, seen) = desktop(3, 2).await;
        server.write_all(&lie).await.unwrap();
        let ended = |s: Seen| matches!(s, Seen::Ended(_));
        let mut told = std::iter::from_fn(|| seen.recv_timeout(Duration::from_secs(5)).ok());
        assert!(told.any(ended), "{lie:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn says_what_went_wrong_while_signing_in() {
    async fn meets(says: &[&[u8]], password: Option<&str>) -> Error {
        let (client, mut server) = duplex(1 << 16);
        let script = async {
            for bytes in says {
                let _ = server.write_all(bytes).await;
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
            // Hangs up only once the client has said its part.
            let _ = server.shutdown().await;
            let mut said = Vec::new();
            let _ = server.read_to_end(&mut said).await;
        };
        let ((), (result, _)) = tokio::join!(script, connect(client, password));
        result.err().expect("no desktop")
    }
    let ssh = meets(&[b"SSH-2.0-OpenSSH_9.6\r\n"], None).await;
    assert!(matches!(ssh, Error::NotVnc | Error::SignIn), "{ssh:?}");
    assert_eq!(meets(&[], None).await, Error::NotVnc);
    let reason = b"\0\0\0\0\x09too\x1b many";
    let refused = meets(&[VERSION, reason], None).await;
    assert_eq!(refused, Error::Refused("too  many".into()));
    // Only TLS.
    assert_eq!(meets(&[VERSION, &[1, 19]], None).await, Error::SignIn);
    let wants = [&VERSION[..], &[1, 2], &[7; 16]];
    assert_eq!(meets(&wants, None).await, Error::Cancelled);
    let said = [&wants[..], &[b"\0\0\0\x01\0\0\0\x02no"]].concat();
    let no = meets(&said, Some("secret")).await;
    assert_eq!(no, Error::Password("no".into()));
    let hung_up = meets(&wants, Some("secret")).await;
    assert_eq!(hung_up, Error::Password(String::new()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_flood_of_bells_pointers_and_text_is_told_in_small_doses() {
    let (mut server, _desktop, seen) = desktop(3, 2).await;
    let cursor = |red| update(&[(&[0, 0, 1, 1], -239, &[red, 0, 0, 0, 0x80])]);
    let once = [&[2][..], &cursor(1), b"\x03\0\0\0\0\0\0\x02hi"].concat();
    let many = once.repeat(1000);
    let started = std::time::Instant::now();
    let rounds = 50_000;
    for _ in 0..rounds / 1000 {
        server.write_all(&many).await.unwrap();
    }
    // The last of each arrives all the same.
    server.write_all(&cursor(9)).await.unwrap();
    server.write_all(b"\x03\0\0\0\0\0\0\x03end").await.unwrap();
    let last = [
        Seen::Cursor([1, 1], [0, 0], vec![9, 0, 0, 255]),
        Seen::Copied("end".into()),
    ];
    let mut told = Vec::new();
    while !last.iter().all(|l| told.contains(l)) {
        told.push(next(&seen));
    }
    // Three kinds, 62 times a second, for as long as it took to read them all.
    let most = 3 * (started.elapsed().as_millis() as usize / 16 + 2) + 70;
    assert!(rounds > 5 * most, "{rounds} is no flood");
    assert!(told.len() < most, "{} of {rounds} rounds", told.len());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pointer_larger_than_any_is_none() {
    let (mut server, _desktop, seen) = desktop(3, 2).await;
    next(&seen);
    let pixels = vec![255; 257 * 4 + 33];
    let large = update(&[(&[0, 0, 257, 1], -239, &pixels)]);
    server.write_all(&large).await.unwrap();
    assert_eq!(next(&seen), Seen::Cursor([0, 0], [0, 0], Vec::new()));
}

#[tokio::test(flavor = "multi_thread")]
async fn closes_even_when_the_server_reads_nothing() {
    let (client, mut server) = duplex(1 << 10);
    let ((), (desktop, seen)) = tokio::join!(let_in(&mut server, 64, 64), connect(client, None));
    let desktop = desktop.unwrap();
    for i in 0..20_000 {
        desktop.point(i % 64, 1, (i % 2) as u8, Mods::NONE);
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    drop(desktop);
    // More than there is room for, so this only ends when the other side lets go. Nothing is read.
    let writing = timeout(Duration::from_secs(5), server.write_all(&[2; 4096]));
    let written = writing.await.expect("the connection is closed");
    assert!(written.is_err());
    assert!(!seen.iter().any(|s| matches!(s, Seen::Ended(_))));
}

#[tokio::test(start_paused = true)]
async fn gives_up_on_a_silent_server_but_not_on_someone_looking_for_the_password() {
    let (client, _server) = duplex(1 << 16);
    let result = open(client, async { None }, |_| {}).await;
    assert_eq!(result.err(), Some(Error::Silent));

    let (client, mut server) = duplex(1 << 16);
    server.write_all(VERSION).await.unwrap();
    server.write_all(&[1, 2]).await.unwrap();
    server.write_all(&[7; 16]).await.unwrap();
    let slow = async {
        tokio::time::sleep(Duration::from_secs(300)).await;
        None
    };
    let result = open(client, slow, |_| {}).await;
    assert_eq!(result.err(), Some(Error::Cancelled));
}
