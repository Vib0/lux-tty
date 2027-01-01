//! The detector's buffer and held-back bytes, and the parser's stream. Both see small pieces, so all
//! three states of the detector are reached, and host runs arbitrary protocol input to a real folder.
#![no_main]

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use libfuzzer_sys::fuzz_target;
use tty_zmodem::{
    Detector, Direction, DiskIo, Host, ModemKind, Parser, Stage, XymodemHost,
};

static RUN: AtomicU64 = AtomicU64::new(0);

/// A valid hex ZRQINIT, the way `sz` starts a download.
const ZRQINIT: &[u8] = b"rz\r**\x18B00000000000000\r\n\x8a\x11";
/// A valid hex ZRINIT with CANFDX|CANOVIO|CANFC32, the way `rz` starts an upload.
const ZRINIT: &[u8] = b"**\x18B0100000023be50\r\n\x8a\x11";

fn feed_host(host: &mut Host, io: &mut DiskIo, bytes: &[u8], now: &mut Instant) {
    let mut rest = bytes;
    while !rest.is_empty() {
        let take = 1 + (usize::from(rest[0]) % 31).min(rest.len() - 1);
        let (part, tail) = rest.split_at(take);
        *now += Duration::from_millis(u64::from(rest[0]) % 40);
        let _ = host.receive(part, *now);
        io.drive_sync(host, *now);
        host.tick(*now);
        io.drive_sync(host, *now);
        let _ = host.take_output();
        let _ = host.take_events();
        let _ = host.take_progress_dirty();
        let _ = host.snapshot(*now);
        let _ = host.next_deadline(*now);
        let _ = host.stage();
        rest = tail;
    }
    if let Some(due) = host.next_deadline(*now) {
        // Walk toward a deadline in a short step, so a fuzzed handshake is not
        // immediately aged past its 120 s idle timeout before the next phase.
        let next = due.min(*now + Duration::from_millis(500));
        *now = next + Duration::from_millis(1);
        host.tick(*now);
        io.drive_sync(host, *now);
        let _ = host.take_output();
        let _ = host.take_events();
    }
}

fn drive_xy(host: &mut XymodemHost, io: &mut DiskIo, now: Instant) {
    for _ in 0..64 {
        let reqs = host.take_io_requests();
        if reqs.is_empty() {
            break;
        }
        for req in reqs {
            if let Some(resp) = io.execute(req) {
                host.handle_io_response(resp, now);
            }
        }
    }
}

fn feed_xy(host: &mut XymodemHost, io: &mut DiskIo, bytes: &[u8], now: &mut Instant) {
    let mut rest = bytes;
    while !rest.is_empty() {
        let take = 1 + (usize::from(rest[0]) % 29).min(rest.len() - 1);
        let (part, tail) = rest.split_at(take);
        *now += Duration::from_millis(u64::from(rest[0]) % 40);
        let _ = host.receive(part, *now);
        drive_xy(host, io, *now);
        host.tick(*now);
        drive_xy(host, io, *now);
        let _ = host.take_output();
        let _ = host.take_events();
        let _ = host.take_progress_dirty();
        let _ = host.snapshot(*now);
        let _ = host.next_deadline(*now);
        let _ = host.stage();
        rest = tail;
    }
    if let Some(due) = host.next_deadline(*now) {
        let next = due.min(*now + Duration::from_millis(500));
        *now = next + Duration::from_millis(1);
        host.tick(*now);
        drive_xy(host, io, *now);
        let _ = host.take_output();
        let _ = host.take_events();
    }
}

fuzz_target!(|bytes: &[u8]| {
    // The parser alone: every byte and every cut of the stream.
    let mut parser = Parser::new();
    let mut rest = bytes;
    while !rest.is_empty() {
        let take = 1 + (usize::from(rest[0]) % 37).min(rest.len() - 1);
        let (part, tail) = rest.split_at(take);
        let _ = parser.feed(part);
        rest = tail;
    }

    // The detector: a trigger, the bytes held back before it, and pieces around it.
    let mut detector = Detector::new();
    let mut pass = Vec::new();
    let _ = detector.feed(bytes, &mut pass);
    detector.flush(&mut pass);

    // A download host: valid handshake, a folder, then the rest as broken protocol input.
    let run = RUN.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "tty-fuzz-zmodem-{}-{run}",
        std::process::id()
    ));
    if std::fs::create_dir_all(&dir).is_ok() {
        let mut now = Instant::now();
        let mut io = DiskIo::new();
        let mut host = Host::start(Direction::Download, 1, Duration::from_secs(120), now);
        feed_host(&mut host, &mut io, ZRQINIT, &mut now);
        host.choose_download_dir(1, Some(dir.clone()), now);
        io.drive_sync(&mut host, now);
        let _ = host.take_output();
        let _ = host.take_events();
        feed_host(&mut host, &mut io, bytes, &mut now);
        if bytes.first().is_some_and(|b| b % 5 == 0) {
            // Also reach the disconnect path, even mid-file.
            let mut io = DiskIo::new();
            let mut host = Host::start(
                Direction::Download,
                3,
                Duration::from_millis(1),
                Instant::now(),
            );
            let mut now = Instant::now();
            feed_host(&mut host, &mut io, ZRQINIT, &mut now);
            host.choose_download_dir(3, Some(dir.clone()), now);
            feed_host(&mut host, &mut io, bytes, &mut now);
            host.disconnect();
        }
        drop(host);

        // An XMODEM/YMODEM download host, with arbitrary bytes after choosing a destination.
        let kind = if bytes.first().is_some_and(|b| b % 2 == 0) {
            ModemKind::Ymodem
        } else {
            ModemKind::Xmodem
        };
        let mut xy_now = Instant::now();
        let mut xy = XymodemHost::start(kind, Direction::Download, 4, Duration::from_secs(120), xy_now);
        let _ = xy.take_events();
        xy.note_manual_download();
        let _ = xy.confirm(4, true, xy_now);
        let _ = xy.announce_download(xy_now);
        let mut xy_io = DiskIo::with_cancel(xy.cancel_flag());
        if kind == ModemKind::Ymodem {
            let _ = xy.choose_download_dir(4, Some(dir.clone()), xy_now);
        } else {
            let _ = xy.choose_download_file(4, Some(dir.join("fuzz-xy.bin")), xy_now);
        }
        drive_xy(&mut xy, &mut xy_io, xy_now);
        feed_xy(&mut xy, &mut xy_io, bytes, &mut xy_now);
        let _ = xy.cancel(Some(4), xy_now);
        drive_xy(&mut xy, &mut xy_io, xy_now);
        let _ = xy.take_output();
        let _ = xy.take_events();
        drop(xy);

        // An XMODEM/YMODEM upload host, with arbitrary receiver replies.
        let xy_file = dir.join("fuzz-xy-upload.bin");
        if std::fs::write(&xy_file, b"xymodem fuzz").is_ok() {
            let mut now = Instant::now();
            let mut host = XymodemHost::start(kind, Direction::Upload, 5, Duration::from_secs(120), now);
            let _ = host.take_events();
            host.note_manual_upload();
            let _ = host.confirm(5, true, now);
            let mut io = DiskIo::with_cancel(host.cancel_flag());
            let _ = host.choose_upload_files(5, Some(vec![xy_file]), now);
            drive_xy(&mut host, &mut io, now);
            let _ = host.take_output();
            let _ = host.take_events();
            feed_xy(&mut host, &mut io, bytes, &mut now);
            let _ = host.cancel(Some(5), now);
            drive_xy(&mut host, &mut io, now);
            let _ = host.take_output();
            let _ = host.take_events();
            drop(host);
        }

        // An upload host: valid handshake, a file, and broken protocol input.
        let file = dir.join("fuzz-upload.bin");
        if std::fs::write(&file, b"zmodem fuzz").is_ok() {
            let mut now = Instant::now();
            let mut io = DiskIo::new();
            let mut host = Host::start(Direction::Upload, 2, Duration::from_secs(120), now);
            feed_host(&mut host, &mut io, ZRINIT, &mut now);
            host.choose_upload_files(2, Some(vec![file.clone()]), now);
            io.drive_sync(&mut host, now);
            let _ = host.take_output();
            let _ = host.take_events();
            feed_host(&mut host, &mut io, bytes, &mut now);
            // Random input may already have ended or cancelled the host; only a live
            // transfer answers a cancel with Aborted.
            if host.stage() == Stage::Sending && bytes.len() > 3 && bytes[3] % 7 == 0 {
                host.cancel(Some(2), now);
                assert!(host.take_events().iter().any(|e| matches!(
                    e,
                    tty_zmodem::HostEvent::Aborted { .. }
                )));
            }
            drop(host);
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
});
