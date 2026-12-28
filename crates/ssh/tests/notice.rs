//! Text that a server sends without a question, such as where to sign in with a browser. Against a
//! server that says what the test wants.

use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use russh::MethodKind;
use russh::keys::PrivateKey;
use russh::keys::ssh_key::private::Ed25519Keypair;
use russh::server::{self, Auth, Response};
use tokio::io::{AsyncReadExt, AsyncWriteExt, copy, duplex, split};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::time::sleep;
use tty_core::Host;
use tty_ssh::{Ask, Connection, Error, Saved, Zeroizing};

/// Set in a run of its own, with a key in the home folder.
const INSIDE: &str = "TTY_TEST_KEY_INSIDE";
const LINK: &str = "Open https://login.example.com/device?code=AB-12 to sign in";
const LONG: Duration = Duration::from_millis(1500);
const SHORT: Duration = Duration::from_millis(100);

/// What the server says to the message of this number, with the answers in it, and when.
type Script = fn(usize, Vec<String>) -> (Duration, Auth);

struct Server {
    port: u16,
    dir: tempfile::TempDir,
    /// How many messages it got.
    count: Arc<AtomicUsize>,
    connections: Arc<AtomicUsize>,
    /// The client closed a connection.
    left: Arc<AtomicBool>,
}

struct Handler {
    script: Script,
    at: usize,
    count: Arc<AtomicUsize>,
}

impl server::Handler for Handler {
    type Error = russh::Error;

    async fn auth_publickey_offered(
        &mut self,
        _: &str,
        _: server::PublicKeyOffer<'_>,
    ) -> Result<Auth, russh::Error> {
        Ok(Auth::reject())
    }

    /// Hangs up at a wrong one.
    async fn auth_password(&mut self, _: &str, typed: &str) -> Result<Auth, russh::Error> {
        match typed {
            "123" => Ok(Auth::Accept),
            _ => Err(russh::Error::Disconnect),
        }
    }

    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        _: &str,
        _: &str,
        response: Option<Response<'a>>,
    ) -> Result<Auth, russh::Error> {
        let answers = response.into_iter().flatten();
        let answers = answers.map(|a| String::from_utf8(a.to_vec()).unwrap());
        let (pause, say) = (self.script)(self.at, answers.collect());
        self.at += 1;
        self.count.fetch_add(1, Ordering::Relaxed);
        sleep(pause).await;
        Ok(say)
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: russh::Channel<server::Msg>,
        host: &str,
        port: u32,
        _: &str,
        _: u32,
        reply: server::ChannelOpenHandle,
        _: &mut server::Session,
    ) -> Result<(), russh::Error> {
        let mut to = TcpStream::connect((host, port as u16)).await?;
        reply.accept().await;
        tokio::spawn(async move {
            let _ = tokio::io::copy_bidirectional(&mut channel.into_stream(), &mut to).await;
        });
        Ok(())
    }
}

impl Server {
    async fn start(script: Script) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = Server {
            port: listener.local_addr().unwrap().port(),
            dir: tempfile::tempdir().unwrap(),
            count: Arc::default(),
            connections: Arc::default(),
            left: Arc::default(),
        };
        let key = PrivateKey::from(Ed25519Keypair::from_seed(&[42; 32]));
        let mut config = server::Config::default();
        config.keys = vec![key];
        let mut methods = vec![MethodKind::KeyboardInteractive, MethodKind::Password];
        if std::env::var_os(INSIDE).is_some() {
            methods.push(MethodKind::PublicKey);
        }
        config.methods = methods.as_slice().into();
        config.auth_rejection_time = Duration::ZERO;
        config.max_auth_attempts = 1000;
        config.inactivity_timeout = None;
        let config = Arc::new(config);
        let (count, left) = (server.count.clone(), server.left.clone());
        let connections = server.connections.clone();
        tokio::spawn(async move {
            while let Ok((client, _)) = listener.accept().await {
                connections.fetch_add(1, Ordering::Relaxed);
                let (count, left) = (count.clone(), left.clone());
                let at = 0;
                let handler = Handler { script, at, count };
                // The library doesn't read while the script waits, so this sees who leaves.
                let (inside, outside) = duplex(1 << 16);
                let (mut from_server, mut to_server) = split(outside);
                let (mut from_client, mut to_client) = client.into_split();
                tokio::spawn(async move {
                    let _ = copy(&mut from_server, &mut to_client).await;
                });
                tokio::spawn(async move {
                    let mut bytes = [0; 4096];
                    while let Ok(n @ 1..) = from_client.read(&mut bytes).await {
                        let _ = to_server.write_all(&bytes[..n]).await;
                    }
                    left.store(true, Ordering::Relaxed);
                });
                let config = config.clone();
                tokio::spawn(async move {
                    if let Ok(session) = server::run_stream(config, inside, handler).await {
                        let _ = session.await;
                    }
                });
            }
        });
        server
    }

    fn host(&self) -> Host {
        Host {
            address: "127.0.0.1".into(),
            port: self.port,
            user: "kim".into(),
            // Without it, the keys of whoever runs the tests would be tried.
            key_file: self.dir.path().join("none").display().to_string(),
            ..Host::default()
        }
    }

    async fn open(&self, person: &Person) -> Result<Connection, Error> {
        self.open_all(vec![self.host()], person).await
    }

    async fn open_all(&self, route: Vec<Host>, person: &Person) -> Result<Connection, Error> {
        let known_hosts = self.dir.path().join("known_hosts");
        let opening = Connection::open(route, known_hosts, None, person.ask());
        let opened = tokio::time::timeout(Duration::from_secs(30), opening).await;
        opened.expect("an end")
    }
}

fn text(words: impl Into<Cow<'static, str>>) -> Auth {
    Auth::Partial {
        name: "".into(),
        instructions: words.into(),
        prompts: Cow::Borrowed(&[]),
    }
}

fn question(words: &'static str) -> Auth {
    Auth::Partial {
        name: "".into(),
        instructions: words.into(),
        prompts: vec![("Code: ".into(), true)].into(),
    }
}

fn only_password() -> Auth {
    Auth::Reject {
        proceed_with_methods: Some([MethodKind::Password][..].into()),
        partial_success: false,
    }
}

fn password(words: &'static str) -> Auth {
    Auth::Partial {
        name: "".into(),
        instructions: words.into(),
        prompts: vec![("Password: ".into(), false)].into(),
    }
}

/// Notes what is shown, and types "123" into every question.
#[derive(Clone, Default)]
struct Person {
    /// The password in the safe.
    keeps: Option<&'static str>,
    seen: Arc<Mutex<Vec<String>>>,
    /// The notice that shows.
    open: Arc<Mutex<Option<oneshot::Sender<()>>>>,
    /// In place of "123".
    types: Option<&'static str>,
    /// Closes a notice as soon as it shows.
    closes: bool,
}

impl Person {
    fn ask(&self) -> impl Fn(Ask) + Send + Sync + 'static {
        let person = self.clone();
        move |ask| {
            let seen = match ask {
                Ask::NewHost { answer, .. } => return answer.send(true).unwrap(),
                Ask::Account { answer, .. } => {
                    let saved = person.keeps.map(|password| Saved {
                        user: "kim".into(),
                        password: Zeroizing::new(password.into()),
                        typed: false,
                        sent: Arc::default(),
                    });
                    return assert!(answer.send(saved).is_ok());
                }
                Ask::Secrets {
                    note, said, answer, ..
                } => {
                    let _ = answer.send(vec![Zeroizing::new(
                        person.types.unwrap_or("123").to_owned(),
                    )]);
                    let said = said.map_or(String::new(), |said| said.text);
                    format!("question [{note}] {said}")
                }
                Ask::Notice { said, answer, .. } => {
                    *person.open.lock().unwrap() = (!person.closes).then_some(answer);
                    format!("notice {}: {}", said.host, said.text)
                }
                Ask::NoticeNow(Some(said)) => format!("now {}", said.text),
                Ask::NoticeNow(None) => "over".into(),
            };
            person.seen.lock().unwrap().push(seen);
        }
    }

    fn seen(&self) -> Vec<String> {
        std::mem::take(&mut self.seen.lock().unwrap())
    }
}

fn notice(words: &str) -> String {
    format!("notice 127.0.0.1: {words}")
}

#[tokio::test]
async fn a_link_shows_while_the_server_waits_and_goes_when_it_is_done() {
    let server = Server::start(|at, answers| {
        assert!(answers.is_empty());
        match at {
            0 => (SHORT, text(LINK)),
            _ => (LONG, Auth::Accept),
        }
    });
    let (server, person) = (server.await, Person::default());
    server.open(&person).await.unwrap();
    assert_eq!(person.seen(), [notice(LINK), "over".into()]);
}

#[tokio::test]
async fn a_greeting_opens_nothing() {
    let server = Server::start(|at, _| match at {
        0 => (SHORT, text("Welcome")),
        _ => (SHORT, Auth::Accept),
    });
    let (server, person) = (server.await, Person::default());
    server.open(&person).await.unwrap();
    assert_eq!(person.seen(), [""; 0]);
}

#[tokio::test]
async fn what_was_said_comes_with_the_next_question() {
    let server = Server::start(|at, _| match at {
        0 => (SHORT, text("Welcome")),
        1 => (SHORT, question("Second factor")),
        2 => (SHORT, text(LINK)),
        3 => (LONG, question("")),
        // A wrong code after a greeting is asked for again, but not after a link was shown.
        _ => (SHORT, Auth::reject()),
    });
    let (server, person) = (server.await, Person::default());
    let refused = server.open(&person).await.err();
    assert!(matches!(refused, Some(Error::Refused { .. })));
    let seen = person.seen();
    let first = "question [] Welcome\nSecond factor".to_owned();
    let second = format!("question [] {LINK}");
    assert_eq!(seen, [first, notice(LINK), "over".into(), second]);
}

#[tokio::test]
async fn a_wrong_code_after_a_greeting_is_asked_for_again() {
    let server = Server::start(|at, _| match at {
        0 | 4 => (SHORT, text("Welcome")),
        1 | 5 => (SHORT, question("")),
        2 => (SHORT, text("Wrong code")),
        3 => (SHORT, Auth::reject()),
        _ => (SHORT, Auth::Accept),
    });
    let (server, person) = (server.await, Person::default());
    server.open(&person).await.unwrap();
    let again = "question [Failed. Try again.] Wrong code\nWelcome";
    assert_eq!(person.seen(), ["question [] Welcome", again]);
}

#[tokio::test]
async fn a_server_may_repeat_itself_for_as_long_as_it_takes() {
    let server = Server::start(|at, _| match at {
        0..70 => (Duration::from_millis(30), text(LINK)),
        70 => (SHORT, text("Almost there")),
        _ => (SHORT, Auth::Accept),
    });
    let (server, person) = (server.await, Person::default());
    let start = Instant::now();
    server.open(&person).await.unwrap();
    // The same text is not shown again.
    let now = format!("now {LINK}\nAlmost there");
    assert_eq!(person.seen(), [notice(LINK), now, "over".into()]);
    // The last ones were answered slowly.
    assert!(start.elapsed() > Duration::from_secs(20));
}

#[tokio::test]
async fn a_flood_is_slowed_down_and_can_be_ended() {
    let server = Server::start(|at, _| {
        let words = format!("{at} {}", "x".repeat(20_000));
        (Duration::ZERO, text(words))
    });
    let (server, person) = (server.await, Person::default());
    let host = server.host();
    let known_hosts = server.dir.path().join("known_hosts");
    let opening = Connection::open(vec![host], known_hosts, None, person.ask());
    let opening = tokio::spawn(opening);
    sleep(Duration::from_secs(4)).await;
    assert!(server.count.load(Ordering::Relaxed) < 60);
    let seen = person.seen();
    assert!((2..6).contains(&seen.len()), "{}", seen.len());
    // Only the last ones are kept, and each is cut with a sign that it was.
    for seen in &seen {
        assert!(seen.len() < 8300);
        assert!(seen.lines().all(|line| line.ends_with("x…")));
    }
    *person.open.lock().unwrap() = None;
    let ended = opening.await.unwrap();
    assert!(matches!(ended, Err(Error::Cancelled)));
}

#[tokio::test]
async fn closing_the_notice_ends_the_wait_at_once() {
    let server = Server::start(|at, _| match at {
        0 => (SHORT, text(LINK)),
        _ => (Duration::from_secs(600), Auth::Accept),
    });
    let person = Person {
        closes: true,
        ..Person::default()
    };
    let server = server.await;
    let start = Instant::now();
    let ended = server.open(&person).await;
    assert!(matches!(ended, Err(Error::Cancelled)));
    sleep(SHORT).await;
    assert!(start.elapsed() < Duration::from_secs(5));
    assert!(server.left.load(Ordering::Relaxed));
    assert_eq!(server.connections.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn a_failure_after_a_link_is_not_tried_again() {
    let slow: Script = |at, _| match at {
        0 => (SHORT, text(LINK)),
        _ => (LONG, Auth::reject()),
    };
    let quick: Script = |at, _| match at {
        0 => (SHORT, text(LINK)),
        _ => (SHORT, Auth::reject()),
    };
    for (script, shown) in [(slow, 2), (quick, 0)] {
        let (server, person) = (Server::start(script).await, Person::default());
        let refused = server.open(&person).await.err();
        assert!(matches!(refused, Some(Error::Refused { .. })));
        assert_eq!(person.seen().len(), shown);
        assert_eq!(server.count.load(Ordering::Relaxed), 2);
        assert_eq!(server.connections.load(Ordering::Relaxed), 1);
    }
}

#[tokio::test]
async fn a_stored_password_that_is_wrong_is_asked_for_after_a_text() {
    // The text before the question, and the reason after it.
    let before: Script = |at, _| match at {
        0 => (SHORT, text("Welcome")),
        1 => (LONG, password("")),
        2 => (SHORT, Auth::reject()),
        3 => (SHORT, password("")),
        _ => (SHORT, Auth::Accept),
    };
    let after: Script = |at, _| match at {
        0 | 3 => (SHORT, password("")),
        1 => (SHORT, text("Wrong, wait")),
        2 => (LONG, Auth::reject()),
        _ => (SHORT, Auth::Accept),
    };
    for script in [before, after] {
        let server = Server::start(script).await;
        let person = Person {
            keeps: Some("old"),
            ..Person::default()
        };
        server.open(&person).await.unwrap();
        let seen = person.seen();
        let last = seen.last().unwrap();
        assert!(
            last.starts_with("question [Stored password rejected.]"),
            "{seen:?}"
        );
    }
}

/// The key is refused first, so that a server that hangs up later would get a second connection.
#[tokio::test]
async fn no_second_connection_follows_a_link() {
    if std::env::var_os(INSIDE).is_none() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().join(".ssh");
        std::fs::create_dir(&folder).unwrap();
        let key = PrivateKey::from(Ed25519Keypair::from_seed(&[7; 32]));
        let key = key.to_openssh(Default::default()).unwrap();
        std::fs::write(folder.join("id_ed25519"), key.as_bytes()).unwrap();
        let mut again = std::process::Command::new(std::env::current_exe().unwrap());
        let again = again.args(["no_second_connection_follows_a_link", "--exact"]);
        let again = again.env(INSIDE, "1").env("HOME", home.path());
        let again = again.env("USERPROFILE", home.path());
        assert!(
            again
                .env_remove("SSH_AUTH_SOCK")
                .status()
                .unwrap()
                .success()
        );
        return;
    }
    let link: Script = |at, _| match at {
        0 => (SHORT, text(LINK)),
        _ => (LONG, only_password()),
    };
    let plain: Script = |_, _| (SHORT, only_password());
    // Without a link, there is one, as ever.
    for (script, connections) in [(link, 1), (plain, 2)] {
        let server = Server::start(script).await;
        let person = Person {
            types: Some("wrong"),
            ..Person::default()
        };
        let mut host = server.host();
        host.key_file.clear();
        assert!(server.open_all(vec![host], &person).await.is_err());
        assert_eq!(server.connections.load(Ordering::Relaxed), connections);
    }
}

/// That is no second try, and brings no other link.
#[tokio::test]
async fn a_server_that_goes_on_to_the_password_gets_it() {
    let server = Server::start(|at, _| match at {
        0 => (SHORT, text("Use your password")),
        _ => (SHORT, only_password()),
    });
    let (server, person) = (server.await, Person::default());
    server.open(&person).await.unwrap();
    assert_eq!(person.seen(), ["question [] "]);
}

#[tokio::test]
async fn what_could_deceive_is_taken_out() {
    let server = Server::start(|at, _| match at {
        0 => (
            SHORT,
            text(
                "\u{202e}\x1b[1mOpen\r\nhttps://a.exa\u{200b}mple/x\x1b[0m \
                 \u{2066}https://b.example/\tcode\u{7} \u{61c}12-\u{ad}34",
            ),
        ),
        _ => (LONG, Auth::Accept),
    });
    let (server, person) = (server.await, Person::default());
    server.open(&person).await.unwrap();
    let words = "[1mOpen\nhttps://a.example/x [0m https://b.example/ code  12-34";
    assert_eq!(person.seen()[0], notice(words));
}

/// The text of a jump host is over before the next host is asked, which speaks for itself.
#[tokio::test]
async fn each_host_on_the_way_speaks_for_itself() {
    let script: Script = |at, _| match at {
        0 => (SHORT, text(LINK)),
        _ => (LONG, Auth::Accept),
    };
    let (jump, last) = (Server::start(script).await, Server::start(script).await);
    let person = Person::default();
    let mut behind = last.host();
    behind.address = "localhost".into();
    jump.open_all(vec![jump.host(), behind], &person)
        .await
        .unwrap();
    let other = format!("notice localhost: {LINK}");
    let over = || "over".to_owned();
    assert_eq!(person.seen(), [notice(LINK), over(), other, over()]);
}
