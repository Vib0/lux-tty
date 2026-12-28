//! The X server that a connection gets on a Wayland desktop. Needs Linux, `Xwayland` and `weston`,
//! which stands for the desktop, and is skipped without.
//!
//! Without the usual test runner, because Lux starts this same file again.

#[cfg(target_os = "linux")]
mod program;

#[cfg(not(target_os = "linux"))]
fn main() {}

#[cfg(target_os = "linux")]
fn main() {
    let what = std::env::args().nth(1);
    if what.as_deref() == Some(tty_x11::ARGUMENT) {
        return tty_x11::run();
    }
    let mut runtime = tokio::runtime::Builder::new_current_thread();
    let runtime = runtime.enable_all().build().unwrap();
    match what.as_deref() {
        Some(linux::CRASH) => runtime.block_on(linux::wait_for_the_crash()),
        Some(linux::INSIDE) => runtime.block_on(linux::inside()),
        _ => linux::with_a_desktop(),
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::Arc;
    use std::time::Duration;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::UnixStream;
    use tokio::time::sleep;
    use tty_x11::Server;

    use crate::program::{Program, number};

    pub const INSIDE: &str = "inside";
    pub const CRASH: &str = "crash";
    const TITLE: u32 = 39;

    fn again(what: &str) -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.arg(what);
        command
    }

    pub fn with_a_desktop() {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let desktop = Command::new("weston")
            .args(["--backend=headless", "--socket=desktop", "--idle-time=0"])
            .env("XDG_RUNTIME_DIR", dir.path())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        let there = Command::new("Xwayland").arg("-version").output().is_ok();
        let Ok(mut desktop) = desktop else {
            return eprintln!("skipped: no weston");
        };
        for _ in 0..100 {
            if dir.path().join("desktop").exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let passed = there.then(|| {
            again(INSIDE)
                .env("XDG_RUNTIME_DIR", dir.path())
                .env("WAYLAND_DISPLAY", "desktop")
                .env_remove("DISPLAY")
                .status()
                .unwrap()
                .success()
        });
        let _ = desktop.kill();
        let _ = desktop.wait();
        match passed {
            Some(passed) => assert!(passed),
            None => eprintln!("skipped: no Xwayland"),
        }
    }

    fn home() -> PathBuf {
        PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap())
    }

    /// The folders of the X servers that run.
    fn places() -> Vec<PathBuf> {
        let all = fs::read_dir(home().join("lux-x11/running"));
        let all = all.into_iter().flatten().map(|item| item.unwrap().path());
        all.collect()
    }

    /// The processes that have a folder in their command line.
    fn processes(place: &Path) -> usize {
        let place = place.to_str().unwrap();
        let all = fs::read_dir("/proc").unwrap().flatten();
        all.filter(|process| {
            let line = fs::read(process.path().join("cmdline")).unwrap_or_default();
            String::from_utf8_lossy(&line).contains(place)
        })
        .count()
    }

    async fn gone(place: &Path) {
        for _ in 0..100 {
            if places().is_empty() && processes(place) == 0 {
                return;
            }
            sleep(Duration::from_millis(50)).await;
        }
        panic!("{:?}, {} processes", places(), processes(place));
    }

    fn sockets() -> Vec<String> {
        let all = fs::read_dir("/tmp/.X11-unix").into_iter().flatten();
        let mut all: Vec<String> = all.map(|f| format!("{:?}", f.unwrap().path())).collect();
        // Those without a file, which begin with an @, too.
        let list = fs::read_to_string("/proc/net/unix").unwrap();
        let names = list.lines().filter_map(|l| l.split_whitespace().nth(7));
        all.extend(names.filter(|n| n.contains("X11")).map(str::to_owned));
        all.sort();
        all.dedup();
        all
    }

    pub async fn inside() {
        assert!(tty_x11::is_here());
        let before = sockets();
        let one = Server::new(home().join("unused"), "one");
        assert!(places().is_empty(), "nothing starts before a program");
        let mut first = Program::open(&one).await;
        let place = places().into_iter().find(|p| p.is_dir()).unwrap();
        assert_eq!(processes(&place), 2);
        assert_eq!(sockets(), before);
        let mode = |file: &str| {
            let about = fs::metadata(place.join(file)).unwrap();
            about.permissions().mode() & 0o777
        };
        assert_eq!((mode(""), mode("auth")), (0o700, 0o600));

        // Not without the password, for no other program of this computer either.
        let mut stranger = UnixStream::connect(place.join("socket")).await.unwrap();
        let hello = [b'l', 0, 11, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        stranger.write_all(&hello).await.unwrap();
        assert_eq!(stranger.read_u8().await.unwrap(), 0);

        for name in ["MIT-SHM", "GLX", "XTEST", "RECORD"] {
            assert_eq!(first.name(98, name).await[8], 0, "{name}");
        }

        // Programs of one connection share windows and a clipboard, but not the desktop's.
        let mut friend = Program::open(&one).await;
        first.write(first.window, TITLE, *b"mine").await;
        let clipboard = first.atom("CLIPBOARD").await;
        first.say(22, 0, &[first.window, clipboard, 0]).await;
        assert_eq!(first.owner(clipboard).await, first.window);
        assert_eq!(friend.read(first.window, TITLE).await, b"mine");
        assert_eq!(friend.owner(clipboard).await, first.window);
        let inside = first.atom("_LUX_CLIPBOARD").await;
        assert_eq!(first.owner(inside).await, first.window);
        // Those that tell of the desktop's scaling are what they are.
        let settings = first.atom("_XSETTINGS_S0").await;
        let owner = first.owner(settings).await;
        assert!(owner != 0 && owner != first.window);

        // Those of another connection are elsewhere.
        let two = Server::new(home().join("unused"), "two");
        let mut second = Program::open(&two).await;
        let tree = second.ask(15, 0, &[second.root]).await;
        let children = tree[32..].chunks(4).map(|c| number(c, 0));
        for child in children {
            assert_ne!(second.read(child, TITLE).await, b"mine");
        }
        let clipboard = second.atom("CLIPBOARD").await;
        assert_eq!(second.owner(clipboard).await, 0);
        drop((second, two));

        // It stays when the last program ends, and goes with the connection.
        drop((first, friend));
        sleep(Duration::from_millis(300)).await;
        assert_eq!(processes(&place), 2);
        drop(one);
        gone(&place).await;

        // Lux crashes.
        let mut lux = again(CRASH).stdout(Stdio::piped()).spawn().unwrap();
        let mut ready = [0];
        std::io::Read::read_exact(lux.stdout.as_mut().unwrap(), &mut ready).unwrap();
        let place = places().into_iter().find(|p| p.is_dir()).unwrap();
        assert_eq!(processes(&place), 2);
        lux.kill().unwrap();
        lux.wait().unwrap();
        gone(&place).await;

        // The process beside Lux crashes. The X server ends too, and the next program gets a new one.
        let one = Server::new(home().join("unused"), "one");
        let first = Program::open(&one).await;
        let place = places().into_iter().find(|p| p.is_dir()).unwrap();
        let name = format!("{} {}", tty_x11::ARGUMENT, place.display());
        let ended = Command::new("pkill")
            .args(["-KILL", "-f", "--", &name])
            .status();
        assert!(ended.unwrap().success());
        for _ in 0..100 {
            if processes(&place) == 0 {
                break;
            }
            sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(processes(&place), 0);
        drop(first);
        Program::open(&one).await;
        assert!(!place.exists());
    }

    pub async fn wait_for_the_crash() {
        let server: Arc<Server> = Server::new(home().join("unused"), "one");
        let _program = Program::open(&server).await;
        println!("ready");
        sleep(Duration::from_secs(60)).await;
    }
}
