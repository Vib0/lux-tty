//! Against TigerVNC's server, where it is installed.

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::time::sleep;
use tty_vnc::{Desktop, Error, News, buttons, connect_here, open};

/// A desktop of its own, that ends with the test.
struct Server {
    port: u16,
    display: String,
    child: Child,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

async fn server(number: u16, more: &[&str]) -> Option<Server> {
    if !Path::new("/usr/bin/Xtigervnc").exists() {
        eprintln!("skipped: Xtigervnc is not installed");
        return None;
    }
    let (port, display) = (5900 + number, format!(":{number}"));
    let child = Command::new("/usr/bin/Xtigervnc")
        .args([&display, "-rfbport", &port.to_string()])
        .args(["-localhost", "-geometry", "640x480", "-depth", "24"])
        .args(more)
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let server = Server {
        port,
        display,
        child,
    };
    for _ in 0..100 {
        if connect_here(port).await.is_ok() {
            return Some(server);
        }
        sleep(Duration::from_millis(100)).await;
    }
    panic!("the server did not start");
}

#[derive(Default)]
struct Seen {
    size: [u32; 2],
    rgba: Vec<u8>,
    copied: String,
    ended: Option<String>,
}

type Shared = Arc<Mutex<Seen>>;

async fn connect(server: &Server, password: &str) -> Result<(Desktop, Shared), Error> {
    let shared = Shared::default();
    let seen = shared.clone();
    let news = move |news: News<'_>| {
        let mut seen = seen.lock().unwrap();
        match news {
            News::Picture {
                width,
                height,
                rgba,
                ..
            } => (seen.size, seen.rgba) = ([width, height], rgba.to_vec()),
            News::Copied(text) => seen.copied = text,
            News::Ended(why) => seen.ended = Some(why),
            _ => {}
        }
    };
    let password = password.to_owned();
    let stream = connect_here(server.port).await.unwrap();
    let desktop = open(stream, async { Some(password) }, news).await?;
    Ok((desktop, shared))
}

async fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(10), "{what}");
        sleep(Duration::from_millis(30)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn shows_a_real_desktop_and_types_into_it() {
    let Some(server) = server(71, &["-SecurityTypes", "None"]).await else {
        return;
    };
    let (desktop, seen) = connect(&server, "").await.unwrap();
    let run = |program: &str, args: &[&str]| {
        let mut command = Command::new(program);
        command.args(args).env("DISPLAY", &server.display);
        command.env("LC_ALL", "C.UTF-8");
        command
    };
    let paint = |color: &str| {
        let done = run("xsetroot", &["-solid", color]).status();
        assert!(done.unwrap().success());
    };
    let is = |rgb: [u8; 3]| {
        let seen = seen.lock().unwrap();
        let all = |p: &[u8; 4]| p[..3] == rgb && p[3] == 255;
        !seen.rgba.is_empty() && seen.rgba.as_chunks::<4>().0.iter().all(all)
    };
    paint("#102030");
    wait_for("the colour", || is([0x10, 0x20, 0x30])).await;

    let resized = run("xrandr", &["--fb", "800x600"]).status();
    assert!(resized.unwrap().success());
    wait_for("the new size", || seen.lock().unwrap().size == [800, 600]).await;
    paint("#a0b0c0");
    wait_for("all of the new size", || is([0xa0, 0xb0, 0xc0])).await;

    let file = std::env::temp_dir().join(format!("lux-vnc-{}", std::process::id()));
    let command = format!("cat > {}", file.display());
    let mut xterm = run("xterm", &["-u8", "-geometry", "80x24+0+0", "-e", &command])
        .spawn()
        .unwrap();
    wait_for("the terminal", || file.exists() && !is([0xa0, 0xb0, 0xc0])).await;
    desktop.point(100, 100, 0, Default::default());
    desktop.point(100, 100, buttons::LEFT, Default::default());
    desktop.point(100, 100, 0, Default::default());
    let text = "Hello, World! {[|]} \\ @ ~ äÖß €\n";
    desktop.type_text(text.into());
    let typed = || std::fs::read_to_string(&file).unwrap_or_default();
    wait_for("the text", || typed().ends_with('\n')).await;
    let _ = xterm.kill();
    let _ = xterm.wait();
    let typed = typed();
    let _ = std::fs::remove_file(&file);
    assert_eq!(typed, text);
}

#[tokio::test(flavor = "multi_thread")]
async fn needs_the_right_password() {
    let file = std::env::temp_dir().join(format!("lux-vnc-password-{}", std::process::id()));
    let path = file.to_str().unwrap().to_owned();
    let Some(server) = server(72, &["-PasswordFile", &path]).await else {
        return;
    };
    // The password "right", as VNC keeps it.
    std::fs::write(&file, [103, 148, 180, 27, 22, 26, 129, 247]).unwrap();
    let wrong = connect(&server, "wrong").await.err();
    assert!(matches!(wrong, Some(Error::Password(_))), "{wrong:?}");
    let (desktop, seen) = connect(&server, "right").await.unwrap();
    wait_for("a picture", || seen.lock().unwrap().size == [640, 480]).await;
    drop(server);
    wait_for("the end", || seen.lock().unwrap().ended.is_some()).await;
    drop(desktop);
    let _ = std::fs::remove_file(&file);
}
