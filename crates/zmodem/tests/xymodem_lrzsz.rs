#![cfg(unix)]

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use tty_zmodem::host::Event;
use tty_zmodem::{Direction, DiskIo, ModemKind, TransferSummary, XymodemHost};

fn has(program: &str) -> bool {
    Command::new(program)
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok()
}

fn reader(child: &mut Child) -> Receiver<Vec<u8>> {
    let mut out = child.stdout.take().unwrap();
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            match out.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if tx.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
            }
        }
    });
    rx
}

fn drive_io(io: &mut DiskIo, host: &mut XymodemHost, now: Instant) {
    for _ in 0..64 {
        host.pump(now, host.pump_budget());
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

fn flush(host: &mut XymodemHost, child: &mut Child) -> bool {
    let out = host.take_output();
    if out.is_empty() {
        return true;
    }
    let Some(stdin) = child.stdin.as_mut() else {
        return false;
    };
    if stdin.write_all(&out).is_err() {
        return false;
    }
    let _ = stdin.flush();
    true
}

fn drive(
    host: &mut XymodemHost,
    io: &mut DiskIo,
    child: &mut Child,
    rx: &Receiver<Vec<u8>>,
) -> TransferSummary {
    let start = Instant::now();
    let mut finished = None;
    while start.elapsed() < Duration::from_secs(20) && finished.is_none() {
        let now = Instant::now();
        host.tick(now);
        drive_io(io, host, now);
        if !flush(host, child) {
            break;
        }
        for e in host.take_events() {
            match e {
                Event::Finished(summary) => finished = Some(summary),
                Event::Aborted { reason, .. } => panic!("aborted: {reason:?}"),
                _ => {}
            }
        }
        if finished.is_some() {
            break;
        }
        match rx.recv_timeout(Duration::from_millis(20)) {
            Ok(bytes) => {
                host.receive(&bytes, Instant::now());
                loop {
                    let now = Instant::now();
                    drive_io(io, host, now);
                    if !flush(host, child) {
                        break;
                    }
                    for e in host.take_events() {
                        match e {
                            Event::Finished(summary) => finished = Some(summary),
                            Event::Aborted { reason, .. } => panic!("aborted: {reason:?}"),
                            _ => {}
                        }
                    }
                    if finished.is_some() || host.is_done() {
                        break;
                    }
                    match rx.recv_timeout(Duration::from_millis(10)) {
                        Ok(more) => {
                            let _ = host.receive(&more, Instant::now());
                        }
                        Err(RecvTimeoutError::Timeout) => break,
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => std::thread::sleep(Duration::from_millis(5)),
        }
        if finished.is_none() && host.is_done() {
            // Pick up a possible final event queued by the last I/O response.
            drive_io(io, host, Instant::now());
            for e in host.take_events() {
                if let Event::Finished(summary) = e {
                    finished = Some(summary);
                }
            }
        }
    }
    // Let the tool see our final ACK and exit before killing it.
    let until = Instant::now() + Duration::from_secs(2);
    while Instant::now() < until {
        drive_io(io, host, Instant::now());
        if !flush(host, child) {
            break;
        }
        for e in host.take_events() {
            if let Event::Finished(summary) = e {
                finished = Some(summary);
            }
        }
        if matches!(child.try_wait(), Ok(Some(_))) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = child.kill();
    let _ = child.wait();
    finished.unwrap_or_else(|| panic!("did not finish, stage {:?}", host.stage()))
}

fn spawn(program: &str, args: &[&str], cwd: Option<&Path>) -> Child {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    command.spawn().unwrap()
}

fn pattern(len: usize) -> Vec<u8> {
    (0..=255u8).cycle().take(len).collect()
}

#[test]
fn real_rb_uploads_batch_with_empty_file() {
    if !has("rb") {
        return;
    }
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    let first = pattern(60_000);
    let second = pattern(321);
    let empty = Vec::new();
    for (name, data) in [
        ("first.bin", &first),
        ("second.bin", &second),
        ("empty.bin", &empty),
    ] {
        std::fs::write(src.path().join(name), data).unwrap();
    }
    let files = vec![
        src.path().join("first.bin"),
        src.path().join("second.bin"),
        src.path().join("empty.bin"),
    ];
    let mut child = spawn("rb", &["--ymodem", "-q"], Some(dst.path()));
    let rx = reader(&mut child);
    let now = Instant::now();
    let mut host = XymodemHost::start(
        ModemKind::Ymodem,
        Direction::Upload,
        1,
        Duration::from_secs(120),
        now,
    );
    host.take_events();
    // lrzsz rb sends its first C after about a second.
    assert!(rx.recv_timeout(Duration::from_secs(5)).is_ok());
    assert!(host.confirm(1, true, now));
    assert!(host.choose_upload_files(1, Some(files), now));
    let mut io = DiskIo::new();
    let summary = drive(&mut host, &mut io, &mut child, &rx);
    assert_eq!(std::fs::read(dst.path().join("first.bin")).unwrap(), first);
    assert_eq!(
        std::fs::read(dst.path().join("second.bin")).unwrap(),
        second
    );
    assert_eq!(std::fs::read(dst.path().join("empty.bin")).unwrap(), empty);
    assert_eq!(summary.protocol, ModemKind::Ymodem);
    assert_eq!(summary.direction, Direction::Upload);
    assert_eq!(summary.completed, 3);
    assert_eq!(summary.skipped, 0);
    assert_eq!(summary.total_bytes, (first.len() + second.len()) as u64);
}

#[test]
fn real_rx_receives_xmodem_upload() {
    if !has("rx") {
        return;
    }
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    let data = pattern(5_000);
    let file = src.path().join("upload.bin");
    std::fs::write(&file, &data).unwrap();
    let mut child = spawn("rx", &["--xmodem", "-q", "got.bin"], Some(dst.path()));
    let rx = reader(&mut child);
    let now = Instant::now();
    let mut host = XymodemHost::start(
        ModemKind::Xmodem,
        Direction::Upload,
        1,
        Duration::from_secs(120),
        now,
    );
    host.take_events();
    // rx starts with a NAK asking for checksum-mode blocks.
    let init = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(init.contains(&0x15), "init {init:?}");
    assert!(host.confirm(1, true, now));
    assert!(host.choose_upload_files(1, Some(vec![file]), now));
    let mut io = DiskIo::new();
    let summary = drive(&mut host, &mut io, &mut child, &rx);
    let got = std::fs::read(dst.path().join("got.bin")).unwrap();
    // XMODEM has no file length, so lrzsz keeps the 0x1a padding of the last block.
    assert!(got.len() >= data.len());
    assert_eq!(&got[..data.len()], data.as_slice());
    assert!(got[data.len()..].iter().all(|&b| b == 0x1a));
    assert_eq!(summary.protocol, ModemKind::Xmodem);
    assert_eq!(summary.completed, 1);
    assert_eq!(summary.total_bytes, data.len() as u64);
}

#[test]
fn real_sx_downloads_through_xmodem() {
    if !has("sx") {
        return;
    }
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    let data = pattern(5_000);
    let file = src.path().join("sent.bin");
    std::fs::write(&file, &data).unwrap();
    let path = file.to_str().unwrap();
    let mut child = spawn("sx", &["-q", path], None);
    let rx = reader(&mut child);
    let now = Instant::now();
    let mut host = XymodemHost::start(
        ModemKind::Xmodem,
        Direction::Download,
        1,
        Duration::from_secs(120),
        now,
    );
    host.take_events();
    assert!(host.confirm(1, true, now));
    assert!(host.choose_download_file(1, Some(dst.path().join("got.bin")), now));
    let mut io = DiskIo::new();
    let summary = drive(&mut host, &mut io, &mut child, &rx);
    assert_eq!(std::fs::read(dst.path().join("got.bin")).unwrap(), data);
    assert_eq!(summary.protocol, ModemKind::Xmodem);
    assert_eq!(summary.direction, Direction::Download);
    assert_eq!(summary.completed, 1);
    assert_eq!(summary.total_bytes, data.len() as u64);
}

#[test]
fn real_sb_downloads_batch_through_ymodem() {
    if !has("sb") {
        return;
    }
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    let first = pattern(5_000);
    let second = pattern(300);
    std::fs::write(src.path().join("one.bin"), &first).unwrap();
    std::fs::write(src.path().join("two.bin"), &second).unwrap();
    let one = src.path().join("one.bin");
    let two = src.path().join("two.bin");
    let mut child = spawn(
        "sb",
        &["-q", one.to_str().unwrap(), two.to_str().unwrap()],
        None,
    );
    let rx = reader(&mut child);
    let now = Instant::now();
    let mut host = XymodemHost::start(
        ModemKind::Ymodem,
        Direction::Download,
        1,
        Duration::from_secs(120),
        now,
    );
    host.take_events();
    assert!(host.confirm(1, true, now));
    assert!(host.choose_download_dir(1, Some(dst.path().to_path_buf()), now));
    let mut io = DiskIo::new();
    let summary = drive(&mut host, &mut io, &mut child, &rx);
    assert_eq!(std::fs::read(dst.path().join("one.bin")).unwrap(), first);
    assert_eq!(std::fs::read(dst.path().join("two.bin")).unwrap(), second);
    assert_eq!(summary.protocol, ModemKind::Ymodem);
    assert_eq!(summary.direction, Direction::Download);
    assert_eq!(summary.completed, 2);
    assert_eq!(summary.total_bytes, (first.len() + second.len()) as u64);
}

#[test]
fn real_rx_c_receives_xmodem_crc_upload() {
    if !has("rx") {
        return;
    }
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    let data = pattern(5_000);
    let file = src.path().join("upload-crc.bin");
    std::fs::write(&file, &data).unwrap();
    let mut child = spawn("rx", &["-c", "-q", "got-crc.bin"], Some(dst.path()));
    let rx = reader(&mut child);
    let now = Instant::now();
    let mut host = XymodemHost::start(
        ModemKind::Xmodem,
        Direction::Upload,
        1,
        Duration::from_secs(120),
        now,
    );
    host.take_events();
    // rx -c starts by asking for 16-bit CRC blocks with C.
    let init = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(init.contains(&b'C'), "init {init:?}");
    host.receive(&init, now);
    assert!(host.confirm(1, true, now));
    assert!(host.choose_upload_files(1, Some(vec![file]), now));
    let mut io = DiskIo::new();
    let summary = drive(&mut host, &mut io, &mut child, &rx);
    let got = std::fs::read(dst.path().join("got-crc.bin")).unwrap();
    assert!(got.len() >= data.len());
    assert_eq!(&got[..data.len()], data.as_slice());
    assert!(got[data.len()..].iter().all(|&b| b == 0x1a));
    assert_eq!(summary.protocol, ModemKind::Xmodem);
    assert_eq!(summary.completed, 1);
    assert_eq!(summary.total_bytes, data.len() as u64);
}
