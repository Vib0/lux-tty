#![cfg(unix)]

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use tty_zmodem::host::Event;
use tty_zmodem::{Direction, DiskIo, Host};

fn has(program: &str) -> bool {
    Command::new(program)
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok()
}

fn reader(child: &mut std::process::Child) -> Receiver<Vec<u8>> {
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

fn drive(
    host: &mut Host,
    io: &mut DiskIo,
    child: &mut std::process::Child,
    rx: &Receiver<Vec<u8>>,
    done: &mut bool,
) {
    let start = Instant::now();
    let mut stdin = child.stdin.take().unwrap();
    while start.elapsed() < Duration::from_secs(15) {
        let now = Instant::now();
        host.tick(now);
        io.drive_sync(host, now);
        let out = host.take_output();
        if !out.is_empty() {
            if stdin.write_all(&out).is_err() {
                break;
            }
            let _ = stdin.flush();
        }
        for e in host.take_events() {
            match e {
                Event::Finished(_) => *done = true,
                Event::Aborted { reason, .. } => panic!("aborted: {reason:?}"),
                _ => {}
            }
        }
        if *done && host.stage() == tty_zmodem::Stage::Done {
            break;
        }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(bytes) => {
                host.receive(&bytes, Instant::now());
                loop {
                    let now = Instant::now();
                    host.tick(now);
                    io.drive_sync(host, now);
                    let out = host.take_output();
                    if out.is_empty() {
                        break;
                    }
                    if stdin.write_all(&out).is_err() {
                        return;
                    }
                    let _ = stdin.flush();
                    host.receive(&[], now);
                    for e in host.take_events() {
                        match e {
                            Event::Finished(_) => *done = true,
                            Event::Aborted { reason, .. } => panic!("aborted: {reason:?}"),
                            _ => {}
                        }
                    }
                    if *done {
                        break;
                    }
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => break,
        }
        if *done {
            // Give the peer a moment to finish and collect any final bytes.
            while let Ok(bytes) = rx.recv_timeout(Duration::from_millis(100)) {
                host.receive(&bytes, Instant::now());
            }
            break;
        }
    }
    assert!(*done, "did not finish, stage {:?}", host.stage());
}

#[test]
fn real_sz_downloads_through_zmodem() {
    if !has("sz") {
        return;
    }
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    let data: Vec<u8> = (0..=255u8).cycle().take(50_000).collect();
    let file = src.path().join("real file.bin");
    std::fs::write(&file, &data).unwrap();
    let mut child = Command::new("sz")
        .args(["-b", "-q"])
        .arg(&file)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let rx = reader(&mut child);
    let mut io = DiskIo::new();
    let mut host = Host::start(
        Direction::Download,
        1,
        Duration::from_secs(120),
        Instant::now(),
    );
    host.take_events();
    // Take the first output so the ZRQINIT has arrived, then choose a folder.
    let first = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    host.receive(&first, Instant::now());
    host.choose_download_dir(1, Some(dst.path().to_path_buf()), Instant::now());
    let mut done = false;
    drive(&mut host, &mut io, &mut child, &rx, &mut done);
    let _ = child.kill();
    let got = std::fs::read(dst.path().join("real file.bin")).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(got, data);
}

#[test]
fn real_rz_uploads_through_zmodem() {
    if !has("rz") {
        return;
    }
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    let data: Vec<u8> = (0..=255u8).cycle().take(60_000).collect();
    let file = src.path().join("upload.bin");
    std::fs::write(&file, &data).unwrap();
    let mut child = Command::new("rz")
        .args(["-b", "-q"])
        .current_dir(dst.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let rx = reader(&mut child);
    let mut io = DiskIo::new();
    let mut host = Host::start(
        Direction::Upload,
        1,
        Duration::from_secs(120),
        Instant::now(),
    );
    host.take_events();
    let first = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    host.receive(&first, Instant::now());
    host.choose_upload_files(1, Some(vec![file]), Instant::now());
    let mut done = false;
    drive(&mut host, &mut io, &mut child, &rx, &mut done);
    let _ = child.kill();
    let got = std::fs::read(dst.path().join("upload.bin")).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(got, data);
}
