//! Starts the real X server and shows a window. Needs Windows and a build with `LUX_X11`, as
//! `.github/workflows/x11.yml` makes it, and is skipped elsewhere.
#![cfg(windows)]

use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tty_x11::{Cookie, Server};
use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, IsWindowVisible};

const PROTOCOL: &[u8] = b"MIT-MAGIC-COOKIE-1\0\0";

/// Introduces a program, and reads what the server says about itself.
async fn introduce(stream: &mut TcpStream, cookie: &Cookie) -> Result<Vec<u8>, String> {
    let mut hello = vec![b'l', 0, 11, 0, 0, 0, 18, 0, 16, 0, 0, 0];
    hello.extend_from_slice(PROTOCOL);
    hello.extend_from_slice(cookie);
    stream.write_all(&hello).await.unwrap();
    let mut head = [0; 8];
    stream.read_exact(&mut head).await.unwrap();
    let mut rest = vec![0; 4 * usize::from(u16::from_le_bytes([head[6], head[7]]))];
    stream.read_exact(&mut rest).await.unwrap();
    match head[0] {
        1 => Ok(rest),
        _ => Err(String::from_utf8_lossy(&rest).into_owned()),
    }
}

fn number(from: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(from[at..at + 4].try_into().unwrap())
}

/// The words that make a window with a title and show it.
fn window(about: &[u8], title: &str) -> Vec<u8> {
    let id = number(about, 4);
    let vendor = usize::from(u16::from_le_bytes([about[16], about[17]]));
    let formats = usize::from(about[21]);
    let root = number(about, 32 + vendor.next_multiple_of(4) + 8 * formats);
    let mut out = Vec::new();
    // CreateWindow: 10 words, everything from the parent, 200 x 100.
    out.extend_from_slice(&[1, 0, 8, 0]);
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&root.to_le_bytes());
    for half in [50u16, 50, 200, 100, 0, 1] {
        out.extend_from_slice(&half.to_le_bytes());
    }
    out.extend_from_slice(&[0; 8]);
    // ChangeProperty: WM_NAME (39) of type STRING (31).
    let size = (6 + title.len().div_ceil(4)) as u16;
    out.extend_from_slice(&[18, 0]);
    out.extend_from_slice(&size.to_le_bytes());
    for word in [id, 39, 31, 8, title.len() as u32] {
        out.extend_from_slice(&word.to_le_bytes());
    }
    out.extend_from_slice(title.as_bytes());
    out.resize(out.len().next_multiple_of(4), 0);
    // MapWindow.
    out.extend_from_slice(&[8, 0, 2, 0]);
    out.extend_from_slice(&id.to_le_bytes());
    out
}

/// Waits for a window with this title to be there, or to be gone.
async fn is_shown(title: &str, wanted: bool) -> bool {
    let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(15) {
        // SAFETY: a zero-terminated text, and a window that may be gone by the second call.
        let there = unsafe {
            let window = FindWindowW(std::ptr::null(), title.as_ptr());
            !window.is_null() && IsWindowVisible(window) != 0
        };
        if there == wanted {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

#[tokio::test]
async fn windows_show_and_two_hosts_have_nothing_in_common() {
    if !tty_x11::is_here() {
        eprintln!("skipped: built without an X server");
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let place = home.path().join("x11");
    let (one, two) = (
        Server::new(place.clone(), "one"),
        Server::new(place.clone(), "two"),
    );
    let begin = Instant::now();
    let (mut first, cookie) = one.clone().open().await.unwrap();
    eprintln!("the first one started in {:?}", begin.elapsed());
    let begin = Instant::now();
    let (mut second, other) = two.clone().open().await.unwrap();
    eprintln!("the second one started in {:?}", begin.elapsed());
    assert_ne!(cookie, other);

    let about = introduce(&mut first, &cookie).await.unwrap();
    first
        .write_all(&window(&about, "lux test one"))
        .await
        .unwrap();
    assert!(is_shown("[one] lux test one", true).await);
    let about = introduce(&mut second, &other).await.unwrap();
    second
        .write_all(&window(&about, "lux test two"))
        .await
        .unwrap();
    assert!(is_shown("[two] lux test two", true).await);

    // The password of one is worth nothing at the other.
    let (mut third, _) = two.clone().open().await.unwrap();
    assert!(introduce(&mut third, &cookie).await.is_err());

    if let Ok(seconds) = std::env::var("LUX_X11_LINGER") {
        tokio::time::sleep(Duration::from_secs(seconds.parse().unwrap())).await;
    }
    drop(one);
    assert!(is_shown("[one] lux test one", false).await);
    assert!(is_shown("[two] lux test two", true).await);
    drop(two);
    assert!(is_shown("[two] lux test two", false).await);
    // Nothing stays behind, not even their folders.
    assert_eq!(std::fs::read_dir(place.join("running")).unwrap().count(), 0);
}
