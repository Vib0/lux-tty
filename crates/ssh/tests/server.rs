//! Against a real OpenSSH server, started here on a port of its own. Skipped without one.
//!
//! Password tests need an account: set `TTY_TEST_USER` and `TTY_TEST_PASSWORD`, and run the
//! tests as root.
#![cfg(unix)]

use std::fs;
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tty_core::{Forward, Host};
use tty_session::{End, FromProgram, Size, ToProgram, Wire};
use tty_ssh::{
    Ask, Connection, Cookie, Display, Error, Files, Finder, Pipe, Progress, RemotePath, Replace,
    Saved, Tunnel, Zeroizing,
};

const SIZE: Size = Size {
    cols: 80,
    rows: 24,
    cell_width: 8,
    cell_height: 16,
};

struct Server {
    child: Child,
    port: u16,
    dir: tempfile::TempDir,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn keygen(path: &Path, kind: &str, passphrase: &str) {
    let status = Command::new("ssh-keygen")
        .args(["-q", "-t", kind, "-N", passphrase, "-f"])
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
}

fn me() -> String {
    let out = Command::new("id").arg("-un").output().unwrap().stdout;
    String::from_utf8(out).unwrap().trim().into()
}

impl Server {
    fn start(extra: &str) -> Option<Server> {
        let sshd = Path::new("/usr/sbin/sshd");
        if !sshd.exists() {
            eprintln!("skipped: no {}", sshd.display());
            return None;
        }
        // Privilege separation needs this folder when run as root.
        let _ = fs::create_dir_all("/run/sshd");
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        keygen(&at("host_ed25519"), "ed25519", "");
        keygen(&at("host_ecdsa"), "ecdsa", "");
        keygen(&at("key"), "ed25519", "");
        keygen(&at("locked"), "ed25519", "open sesame");
        keygen(&at("rsa"), "rsa", "");
        let keys: Vec<String> = ["key.pub", "locked.pub", "rsa.pub"]
            .iter()
            .map(|k| fs::read_to_string(at(k)).unwrap())
            .collect();
        fs::write(at("authorized"), keys.concat()).unwrap();
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let d = dir.path().display();
        // The first setting of a name is the one that counts.
        let config = format!(
            "{extra}\nListenAddress 127.0.0.1:{port}\nHostKey {d}/host_ed25519\nHostKey {d}/host_ecdsa\n\
             HostKey {d}/rsa\n\
             AuthorizedKeysFile {d}/authorized\nPidFile none\nStrictModes no\nUsePAM no\n\
             PermitRootLogin yes\nSubsystem sftp internal-sftp\n"
        );
        fs::write(at("config"), config).unwrap();
        let log = fs::File::create(at("log")).unwrap();
        let child = Command::new(sshd)
            .args(["-D", "-e", "-f"])
            .arg(at("config"))
            .stderr(Stdio::from(log))
            .spawn()
            .unwrap();
        let start = Instant::now();
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "sshd did not start"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        Some(Server { child, port, dir })
    }

    fn at(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn host(&self, key: &str) -> Host {
        Host {
            address: "127.0.0.1".into(),
            port: self.port,
            user: me(),
            key_file: self.at(key).to_string_lossy().into_owned(),
            ..Host::default()
        }
    }

    async fn open(&self, route: Vec<Host>, user: &Person) -> Result<Arc<Connection>, Error> {
        let ask = user.ask();
        Connection::open(route, self.at("known_hosts"), None, ask)
            .await
            .map(Arc::new)
    }
}

/// Answers questions, and remembers them.
#[derive(Clone, Default)]
struct Person {
    asked: Arc<Mutex<Vec<String>>>,
    answers: Arc<Mutex<Vec<&'static str>>>,
    /// What the questions said besides.
    notes: Arc<Mutex<Vec<String>>>,
    distrusts: bool,
    /// User name and password in the safe.
    keeps: Option<(String, &'static str)>,
    /// Hosts whose account was wanted.
    wanted: Arc<Mutex<Vec<String>>>,
}

impl Person {
    fn who_types(answers: &[&'static str]) -> Person {
        let answers = Arc::new(Mutex::new(answers.iter().rev().copied().collect()));
        Person {
            answers,
            ..Person::default()
        }
    }

    fn ask(&self) -> impl Fn(Ask) + Send + Sync + 'static {
        let person = self.clone();
        move |ask| match ask {
            Ask::NewHost {
                fingerprint,
                answer,
                ..
            } => {
                person.asked.lock().unwrap().push(fingerprint);
                let _ = answer.send(!person.distrusts);
            }
            Ask::Account { host, answer } => {
                person.wanted.lock().unwrap().push(host.address.clone());
                let saved = person.keeps.clone().map(|(user, password)| Saved {
                    user,
                    password: Zeroizing::new(password.to_owned()),
                    typed: false,
                    sent: Arc::default(),
                });
                let _ = answer.send(saved);
            }
            Ask::Secrets {
                fields,
                answer,
                note,
                ..
            } => {
                person.notes.lock().unwrap().push(note);
                let mut typed = Vec::new();
                for field in fields {
                    person.asked.lock().unwrap().push(field.label);
                    let Some(text) = person.answers.lock().unwrap().pop() else {
                        return;
                    };
                    typed.push(Zeroizing::new(text.to_owned()));
                }
                let _ = answer.send(typed);
            }
            Ask::Notice { .. } | Ask::NoticeNow(_) => panic!("{ask:?}"),
        }
    }

    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.asked.lock().unwrap())
    }
}

async fn until(wire: &mut Wire, text: &str) -> String {
    let mut seen = String::new();
    while !seen.contains(text) {
        let next = tokio::time::timeout(Duration::from_secs(10), wire.output.recv()).await;
        match next.unwrap_or_else(|_| panic!("no {text:?} in {seen:?}")) {
            Some(FromProgram::Output(bytes)) => seen.push_str(&String::from_utf8_lossy(&bytes)),
            other => panic!("{other:?} before {text:?} in {seen:?}"),
        }
    }
    seen
}

async fn end(wire: &mut Wire) -> End {
    loop {
        match wire.output.recv().await.expect("an end") {
            FromProgram::Ended(end) => return end,
            FromProgram::Output(_) => {}
        }
    }
}

fn say(wire: &Wire, text: &str) {
    wire.input
        .send(ToProgram::Input(text.as_bytes().to_vec()))
        .unwrap();
}

#[tokio::test]
async fn a_shell_runs_resizes_and_exits() {
    let Some(server) = Server::start("") else {
        return;
    };
    let person = Person::default();
    let connection = server
        .open(vec![server.host("key")], &person)
        .await
        .unwrap();
    let mut wire = connection.shell(SIZE).await.unwrap();
    say(&wire, "echo $((6*7))-$TERM; stty size\r");
    // Both answers may come at once.
    let seen = until(&mut wire, "24 80").await;
    assert!(seen.contains("42-xterm-256color"), "{seen:?}");
    wire.input
        .send(ToProgram::Resize(Size {
            cols: 120,
            rows: 40,
            ..SIZE
        }))
        .unwrap();
    say(&wire, "stty size; exit 7\r");
    until(&mut wire, "40 120").await;
    assert_eq!(end(&mut wire).await, End::Exited(7));
}

#[tokio::test]
async fn scripts_and_commands_run_beside_a_shell() {
    let Some(server) = Server::start("") else {
        return;
    };
    let person = Person::who_types(&[]);
    let connection = server.open(vec![server.host("key")], &person).await;
    let connection = connection.unwrap();
    let said = connection.script("{ cat; echo \"it's\"; } </dev/null\n");
    assert_eq!(said.await.unwrap(), "it's\n");
    let found = connection.script(tty_core::LOOK).await.unwrap();
    let found = tty_core::read_look(&found).expect("a whole answer");
    assert_ne!(found.system, "");
    let command = "sh -c 'test -t 0 && echo with a terminal; exit 3'";
    let mut wire = connection.terminal(Some(command), SIZE).await.unwrap().0;
    until(&mut wire, "with a terminal").await;
    assert_eq!(end(&mut wire).await, End::Exited(3));
}

/// The names of the sessions that a look finds.
async fn sessions(connection: &Arc<Connection>) -> Vec<tty_core::MuxSession> {
    let time = Duration::from_secs(8);
    let said = connection.short_script(String::new(), tty_core::LOOK_AT_SESSIONS, time);
    tty_core::read_sessions(&said.await.unwrap()).unwrap().list
}

#[tokio::test]
async fn real_sessions_are_found_and_attached_to() {
    for program in ["tmux", "screen"] {
        if Command::new(program).arg("-V").output().is_err() {
            eprintln!("skipped: no {program}");
            return;
        }
    }
    // Folders of its own, so that the sessions of whoever runs this are left alone.
    let own = tempfile::tempdir().unwrap();
    let screens = own.path().join("screens");
    fs::create_dir(&screens).unwrap();
    fs::set_permissions(&screens, PermissionsExt::from_mode(0o700)).unwrap();
    let env = format!(
        "SetEnv TMUX_TMPDIR={} SCREENDIR={}",
        own.path().display(),
        screens.display()
    );
    let Some(server) = Server::start(&env) else {
        return;
    };
    let person = Person::who_types(&[]);
    let connection = server.open(vec![server.host("key")], &person).await;
    let connection = connection.unwrap();
    assert_eq!(sessions(&connection).await, []);
    let make = "tmux new-session -d -s 'a \"b\" $(x)' 'echo in tm\"\"ux; sleep 60'\n\
                screen -dmS 'c d;$(x)' sh -c 'echo in scr\"\"een; sleep 60'\n";
    connection.script(make).await.unwrap();
    let found = sessions(&connection).await;
    let names: Vec<&str> = found.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["a \"b\" $(x)", "c d;$(x)"]);
    // One that another only begins with is not mistaken for it.
    let more = format!("screen -dmS {}5 sleep 60\n", found[1].id());
    connection.script(&more).await.unwrap();
    for (session, shows) in found.iter().zip(["in tmux", "in screen"]) {
        let command = session.command().unwrap();
        // Twice, as others that are attached stay.
        let mut first = connection.terminal(Some(&command), SIZE).await.unwrap().0;
        until(&mut first, shows).await;
        let mut second = connection.terminal(Some(&command), SIZE).await.unwrap().0;
        until(&mut second, shows).await;
        say(&first, "\r");
    }
    let end = "tmux kill-server; for s in $(screen -ls | sed -n 's/^\t\\([0-9]*\\)\\..*/\\1/p'); do screen -S \"$s.\" -X quit; done\n";
    connection.script(end).await.unwrap();
    let begin = Instant::now();
    while !sessions(&connection).await.is_empty() {
        assert!(begin.elapsed() < Duration::from_secs(10));
    }
}

#[tokio::test]
async fn a_short_script_gives_its_channel_back() {
    let Some(server) = Server::start("MaxSessions 2") else {
        return;
    };
    let person = Person::who_types(&[]);
    let connection = server.open(vec![server.host("key")], &person).await;
    let connection = connection.unwrap();
    let terminal = async || connection.terminal(None, SIZE).await;
    let mut wire = terminal().await.unwrap().0;
    let time = Duration::from_secs(1);
    for _ in 0..2 {
        assert_eq!(
            connection
                .short_script(String::new(), "echo a\n", time)
                .await
                .unwrap(),
            "a\n"
        );
        let begin = Instant::now();
        let slow = connection
            .short_script(String::new(), "sleep 2\n", time)
            .await;
        assert!(slow.is_err() && begin.elapsed() < time * 2);
        // The server counts the channel until what runs in it has ended.
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    // With all channels in use it is refused, and what is open goes on.
    let _second = terminal().await.unwrap().0;
    assert!(
        connection
            .short_script(String::new(), "echo a\n", time)
            .await
            .is_err()
    );
    let watch = connection.watch(None, "read -r x").await;
    assert!(watch.is_err_and(|e| e.is_no_room()));
    say(&wire, "echo still$((40 + 2))\r");
    until(&mut wire, "still42").await;
}

#[tokio::test]
async fn a_watch_answers_until_it_is_let_go() {
    use tty_core::usage::{ANSWERED, ASK_DISKS, ASK_USAGE, WATCH};
    let Some(server) = Server::start("") else {
        return;
    };
    let person = Person::who_types(&[]);
    let connection = server.open(vec![server.host("key")], &person).await;
    let connection = connection.unwrap();
    // `env` stands in for what runs a command in a container.
    for inside in [None, Some("env")] {
        let mut watch = connection.watch(inside, WATCH).await.unwrap();
        let mut usage = tty_core::Usage::default();
        for question in [ASK_DISKS, ASK_USAGE, ASK_USAGE] {
            let answer = watch.ask(question, ANSWERED).await.unwrap();
            assert!(usage.read(&answer, std::time::Instant::now()), "{answer}");
        }
        assert!(usage.memory.used > 0 && usage.net.is_some());
        assert!(usage.root().is_some_and(|d| d.size > 0));
    }
    let mut gone = connection.watch(None, "exit 0").await.unwrap();
    assert!(gone.ask(ASK_USAGE, ANSWERED).await.is_err());
    // Dropped, it ends on the server too.
    let mark = "watch-that-ends";
    let watch = connection.watch(None, &format!("read -r x # {mark}")).await;
    drop(watch.unwrap());
    let count = "sleep 1; ps -eo args | grep -c '[w]atch-that-ends'\n";
    assert_eq!(connection.script(count).await.unwrap().trim(), "0");
}

#[tokio::test]
async fn a_new_key_is_asked_about_once_and_a_changed_one_stops() {
    let Some(server) = Server::start("") else {
        return;
    };
    let host = || vec![server.host("key")];
    let wary = Person {
        distrusts: true,
        ..Person::default()
    };
    assert!(matches!(
        server.open(host(), &wary).await,
        Err(Error::Cancelled)
    ));
    assert!(!server.at("known_hosts").exists());

    let person = Person::default();
    server.open(host(), &person).await.unwrap();
    assert!(person.asked()[0].starts_with("SHA256:"));
    server.open(host(), &person).await.unwrap();
    assert_eq!(person.asked(), [""; 0]);

    // The server now also has an ECDSA key. With only that on record, it is asked for that one.
    let name = format!("[127.0.0.1]:{} ", server.port);
    let ecdsa = fs::read_to_string(server.at("host_ecdsa.pub")).unwrap();
    fs::write(server.at("known_hosts"), format!("{name}{ecdsa}")).unwrap();
    server.open(host(), &person).await.unwrap();
    assert_eq!(person.asked(), [""; 0]);

    let other = fs::read_to_string(server.at("key.pub")).unwrap();
    fs::write(server.at("known_hosts"), format!("{name}{other}")).unwrap();
    person.wanted.lock().unwrap().clear();
    let result = server.open(host(), &person).await;
    assert!(matches!(result, Err(Error::HostKeyChanged { line: 1, .. })));
    assert_eq!(person.asked(), [""; 0]);
    // The safe is not even asked for a password then.
    assert!(person.wanted.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_key_that_is_only_proven_with_sha1_is_refused() {
    let Some(server) = Server::start("HostKeyAlgorithms ssh-rsa") else {
        return;
    };
    let person = Person::default();
    let refused = server.open(vec![server.host("key")], &person).await;
    let refused = refused.err().unwrap().to_string();
    assert!(refused.contains("outdated encryption"), "{refused}");
    assert!(person.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_stopped_upload_leaves_nothing_under_the_name() {
    let Some(server) = Server::start("") else {
        return;
    };
    let person = Person::default();
    let connection = server.open(vec![server.host("key")], &person);
    let files = connection.await.unwrap().files().await.unwrap();
    let (mine, there) = (server.at("big.iso"), server.at("there"));
    fs::write(&mine, vec![7; 30_000_000]).unwrap();
    fs::create_dir(&there).unwrap();
    let (tell, mut started) = tokio::sync::watch::channel(0);
    let report = |p: Progress| {
        let _ = tell.send(p.done);
    };
    let to = RemotePath::absolute(there.to_str().unwrap()).unwrap();
    let items = [mine];
    let upload = files.upload(&items, &to, Replace::Never, &report);
    tokio::select! {
        _ = upload => panic!("it was too fast"),
        _ = started.wait_for(|done| *done > 0) => {}
    }
    assert!(!there.join("big.iso").exists());
    settles(|| fs::read_dir(&there).unwrap().count() == 0).await;

    // A file of that name is someone else's.
    fs::write(there.join("big.iso.part"), "mine").unwrap();
    files
        .upload(&items, &to, Replace::Never, QUIET)
        .await
        .unwrap();
    assert_eq!(
        fs::metadata(there.join("big.iso")).unwrap().len(),
        30_000_000
    );
    assert_eq!(fs::read_dir(&there).unwrap().count(), 2);
    assert_eq!(fs::read(there.join("big.iso.part")).unwrap(), b"mine");
}

#[tokio::test]
async fn what_a_broken_upload_left_is_removed_over_the_next_connection() {
    let Some(server) = Server::start("") else {
        return;
    };
    let person = Person::default();
    let connection = server.open(vec![server.host("key")], &person);
    let files = connection.await.unwrap().files().await.unwrap();
    let (mine, there) = (server.at("big.iso"), server.at("there"));
    fs::write(&mine, vec![7; 30_000_000]).unwrap();
    fs::create_dir(&there).unwrap();
    let (tell, mut started) = tokio::sync::watch::channel(0);
    let report = |p: Progress| {
        let _ = tell.send(p.done);
    };
    let to = RemotePath::absolute(there.to_str().unwrap()).unwrap();
    let items = [mine];
    let upload = files.upload(&items, &to, Replace::Never, &report);
    let cut = async {
        started.wait_for(|done| *done > 0).await.unwrap();
        let pid = server.child.id().to_string();
        let mut kill = Command::new("pkill");
        assert!(kill.args(["-KILL", "-P", &pid]).status().unwrap().success());
    };
    let (result, ()) = tokio::join!(upload, cut);
    assert!(result.is_err());
    let part = there.join("big.iso.part");
    settles(|| part.exists()).await;
    let left = files.left();
    assert_eq!(left.len(), 1);

    let connection = server.open(vec![server.host("key")], &person);
    let again = connection.await.unwrap().files().await.unwrap();
    // Something else under that name stays.
    let whole = fs::read(&part).unwrap();
    fs::write(&part, "someone's own").unwrap();
    assert!(again.clear_leftover(&left[0]).await.is_err());
    assert!(part.exists());
    fs::write(&part, whole).unwrap();
    again.clear_leftover(&left[0]).await.unwrap();
    assert!(!part.exists());
}

#[tokio::test]
async fn rsa_keys_and_locked_keys_sign_in() {
    // Keys only, or a password would be asked for at the end.
    let keys = "PasswordAuthentication no\nKbdInteractiveAuthentication no";
    let Some(server) = Server::start(keys) else {
        return;
    };
    let person = Person::who_types(&["wrong", "open sesame"]);
    server
        .open(vec![server.host("rsa")], &person)
        .await
        .unwrap();
    person.asked();
    server
        .open(vec![server.host("locked")], &person)
        .await
        .unwrap();
    assert_eq!(person.asked(), ["Passphrase for locked"; 2]);

    // A key the server would not take is not worth a passphrase.
    fs::write(server.at("authorized"), "").unwrap();
    let result = server.open(vec![server.host("locked")], &person).await;
    assert!(matches!(result, Err(Error::Refused { .. })));
    assert_eq!(person.asked(), [""; 0]);
}

/// Made with puttygen for this test, with the passphrase "pass".
const PUTTY_KEY: &str = "\
PuTTY-User-Key-File-2: ssh-ed25519
Encryption: aes256-cbc
Comment: ed25519-key-20261224
Public-Lines: 2
AAAAC3NzaC1lZDI1NTE5AAAAILoC+VURaOTOsiBeEE/rKFf2RsrVdOHbKXohltUM
ZpUK
Private-Lines: 1
JIVrPS/KxQuk1qXPDBWInL29NFM6aSuGU+ZV7SXjVONOxsD4l78B8PsreiJgwCde
Private-MAC: 68a97e929752c4558c0430b7ba26ef61980a42a1
";

#[tokio::test]
async fn putty_keys_sign_in() {
    let Some(server) = Server::start("") else {
        return;
    };
    fs::write(server.at("putty.ppk"), PUTTY_KEY).unwrap();
    let public: String = PUTTY_KEY.lines().skip(4).take(2).collect();
    fs::write(server.at("authorized"), format!("ssh-ed25519 {public}\n")).unwrap();
    let person = Person::who_types(&["wrong", "pass"]);
    server
        .open(vec![server.host("putty.ppk")], &person)
        .await
        .unwrap();
    let asked = person.asked();
    assert_eq!(asked[asked.len() - 2..], ["Passphrase for putty.ppk"; 2]);
}

#[tokio::test]
async fn goes_through_a_jump_host() {
    let (Some(jump), Some(server)) = (Server::start(""), Server::start("")) else {
        return;
    };
    let mut first = jump.host("key");
    first.user = me();
    let person = Person::default();
    let connection = server
        .open(vec![first, server.host("key")], &person)
        .await
        .unwrap();
    assert_eq!(person.asked().len(), 2, "each host's key is checked");
    let mut wire = connection.shell(SIZE).await.unwrap();
    say(&wire, "echo $SSH_CONNECTION | cut -d' ' -f4\r");
    until(&mut wire, &server.port.to_string()).await;
}

#[tokio::test]
async fn a_lost_connection_is_told_apart_from_an_exit() {
    let Some(mut server) = Server::start("") else {
        return;
    };
    let connection = server
        .open(vec![server.host("key")], &Person::default())
        .await
        .unwrap();
    let mut wire = connection.shell(SIZE).await.unwrap();
    say(&wire, "echo $((6*7))\r");
    until(&mut wire, "42").await;
    let pid = server.child.id().to_string();
    assert!(
        Command::new("pkill")
            .args(["-P", &pid])
            .status()
            .unwrap()
            .success()
    );
    let _ = server.child.kill();
    assert!(matches!(end(&mut wire).await, End::Lost(_)));
}

#[tokio::test]
async fn nobody_listening_is_said_plainly() {
    let Some(server) = Server::start("") else {
        return;
    };
    let closed = Host {
        port: 1,
        ..server.host("key")
    };
    let nameless = Host {
        address: "nobody.invalid".into(),
        ..server.host("key")
    };
    let jump = Host {
        name: "gate".into(),
        ..server.host("key")
    };
    let error = async |route| {
        let opened = server.open(route, &Person::default()).await;
        opened.err().unwrap().to_string()
    };
    let refused = "no answer or refused";
    assert_eq!(
        error(vec![closed.clone()]).await,
        format!("Can't reach 127.0.0.1, port 1: {refused}")
    );
    let port = jump.port();
    assert_eq!(
        error(vec![nameless]).await,
        format!("Can't reach nobody.invalid, port {port}: unknown host name")
    );
    // On a way through another host, it says which of them is meant.
    assert_eq!(
        error(vec![closed.clone(), jump.clone()]).await,
        format!("Can't reach the jump host 127.0.0.1, port 1: {refused}")
    );
    assert_eq!(
        error(vec![jump, closed]).await,
        "Can't get further from gate. No answer from 127.0.0.1:1"
    );
}

async fn files(server: &Server) -> (Files, RemotePath) {
    let (connection, path) = folder(server).await;
    (connection.files().await.unwrap(), path)
}

/// The same files, reached with shell commands as in a container.
async fn files_by_shell(server: &Server) -> (Files, RemotePath) {
    let (connection, path) = folder(server).await;
    (connection.files_in("env").await.unwrap(), path)
}

async fn folder(server: &Server) -> (Arc<Connection>, RemotePath) {
    let connection = server
        .open(vec![server.host("key")], &Person::default())
        .await
        .unwrap();
    fs::create_dir(server.at("remote")).unwrap();
    let path = RemotePath::absolute(server.at("remote").to_str().unwrap()).unwrap();
    (connection, path)
}

const QUIET: &(dyn Fn(Progress) + Send + Sync) = &|_| {};

#[tokio::test]
async fn folders_go_up_and_come_back_the_same() {
    let Some(server) = Server::start("") else {
        return;
    };
    folders_go_up_and_come_back_the_same_with(&server, files(&server).await).await;
}

#[tokio::test]
async fn folders_go_up_and_come_back_the_same_by_shell() {
    let Some(server) = Server::start("") else {
        return;
    };
    folders_go_up_and_come_back_the_same_with(&server, files_by_shell(&server).await).await;
}

async fn folders_go_up_and_come_back_the_same_with(
    server: &Server,
    (files, remote): (Files, RemotePath),
) {
    let source = server.at("site");
    fs::create_dir_all(source.join("css/deep")).unwrap();
    let big: Vec<u8> = (0..20_000_000u32)
        .map(|i| (i * 7 + i / 251) as u8)
        .collect();
    fs::write(source.join("big.bin"), &big).unwrap();
    fs::write(source.join("empty"), "").unwrap();
    fs::write(source.join("css/deep/ä b.css"), "x").unwrap();

    let last = Mutex::new(Progress::default());
    let report = |p: Progress| *last.lock().unwrap() = p;
    files
        .upload(
            std::slice::from_ref(&source),
            &remote,
            Replace::Never,
            &report,
        )
        .await
        .unwrap();
    let p = last.lock().unwrap().clone();
    assert_eq!((p.done, p.total), (20_000_001, 20_000_001));

    let listed = files.list(&remote).await.unwrap();
    assert_eq!(listed[0].name, "site");
    let back = server.at("back");
    fs::create_dir(&back).unwrap();
    files.download(&listed, &back, false, QUIET).await.unwrap();
    assert!(fs::read(back.join("site/big.bin")).unwrap() == big);
    assert_eq!(fs::read(back.join("site/empty")).unwrap(), b"");
    assert_eq!(fs::read(back.join("site/css/deep/ä b.css")).unwrap(), b"x");
}

/// More entries than one answer has, with links among them.
#[tokio::test]
async fn long_folders_are_read_whole() {
    let Some(server) = Server::start("") else {
        return;
    };
    let (connection, path) = folder(&server).await;
    let remote = server.at("remote");
    let folders = (0..700).filter(|n| n % 7 == 0);
    folders.for_each(|n| fs::create_dir(remote.join(format!("{n}"))).unwrap());
    for n in 0..700 {
        let name = remote.join(format!("{n} link"));
        std::os::unix::fs::symlink(format!("{n}"), name).unwrap();
        fs::write(remote.join(format!("{n} file")), vec![0; n]).unwrap();
    }
    for files in [
        connection.files().await.unwrap(),
        connection.files_in("env").await.unwrap(),
    ] {
        let list = files.list(&path).await.unwrap();
        assert_eq!(list.len(), 1500);
        let folders = list.iter().take_while(|e| e.kind == tty_ssh::Kind::Folder);
        assert_eq!(folders.count(), 200);
        for entry in list.iter().filter(|e| e.name.ends_with("file")) {
            assert_eq!(format!("{} file", entry.size), entry.name);
        }
        let missing = files.list(&path.join(b"missing")).await;
        assert!(missing.unwrap_err().to_string().contains("No such file"));
    }
}

/// Each start of a command in a container takes up to a second.
#[tokio::test]
async fn small_files_need_no_command_of_their_own() {
    let Some(server) = Server::start("") else {
        return;
    };
    let (counting, count) = (server.at("counting"), server.at("count"));
    let script = format!("#!/bin/sh\necho >> '{}'\nexec \"$@\"\n", count.display());
    fs::write(&counting, script).unwrap();
    let _ = Command::new("chmod").arg("+x").arg(&counting).status();
    let starts = || fs::read(&count).unwrap().len();
    let (connection, path) = folder(&server).await;
    let files = connection.files_in(counting.to_str().unwrap()).await;
    let files = files.unwrap();
    let source = server.at("source");
    fs::create_dir(&source).unwrap();
    let every: Vec<u8> = (0..100_000u32).map(|n| (n * 7 + n / 251) as u8).collect();
    for n in 0..20 {
        fs::write(source.join(format!("{n}")), &every[..n * 5000]).unwrap();
    }
    let up = [source.clone()];
    files
        .upload(&up, &path, Replace::Never, QUIET)
        .await
        .unwrap();
    files.upload(&up, &path, Replace::Yes, QUIET).await.unwrap();
    // Two at once take turns.
    let (one, two) = tokio::join!(files.list(&path), files.list(&path));
    assert_eq!(one.unwrap(), two.unwrap());
    let back = server.at("back");
    fs::create_dir(&back).unwrap();
    let list = files.list(&path).await.unwrap();
    files.download(&list, &back, false, QUIET).await.unwrap();
    for n in 0..20 {
        let came = fs::read(back.join(format!("source/{n}"))).unwrap();
        assert!(came == every[..n * 5000]);
    }
    let (from, to) = (path.join(b"source"), path.join(b"it's $moved"));
    files.rename(&from, &to).await.unwrap();
    assert_eq!(starts(), 1);
    let taken = files.create_folder(&to).await;
    assert!(matches!(taken, Err(Error::Exists(_))));

    // Larger than what goes through the open shell, and not there at all.
    let large = server.at("large");
    fs::write(&large, every.repeat(5)).unwrap();
    files
        .upload(&[large], &path, Replace::Never, QUIET)
        .await
        .unwrap();
    assert!(fs::read(server.at("remote/large")).unwrap() == every.repeat(5));
    let nowhere = path.join(b"nowhere").join(b"file");
    let failed = files.create(&nowhere, b"text").await.unwrap_err();
    assert!(!matches!(failed, Error::Exists(_)), "{failed}");
    files.remove(vec![to]).await.unwrap();
    assert!(!server.at("remote/it's $moved").exists());
}

#[tokio::test]
async fn nothing_is_replaced_without_saying_so() {
    let Some(server) = Server::start("") else {
        return;
    };
    nothing_is_replaced_without_saying_so_with(&server, files(&server).await).await;
}

#[tokio::test]
async fn nothing_is_replaced_without_saying_so_by_shell() {
    let Some(server) = Server::start("") else {
        return;
    };
    nothing_is_replaced_without_saying_so_with(&server, files_by_shell(&server).await).await;
}

async fn nothing_is_replaced_without_saying_so_with(
    server: &Server,
    (files, remote): (Files, RemotePath),
) {
    let theirs = server.at("remote/note");
    let mine = server.at("note");
    fs::write(&theirs, "theirs, and longer").unwrap();
    fs::write(&mine, "mine").unwrap();

    let exists = |r: Result<(), Error>| matches!(r, Err(Error::Exists(n)) if n == ["note"]);
    assert!(exists(
        files
            .upload(std::slice::from_ref(&mine), &remote, Replace::Never, QUIET)
            .await
    ));
    let listed = files.list(&remote).await.unwrap();
    assert!(exists(
        files
            .download(&listed, server.dir.path(), false, QUIET)
            .await
    ));
    fs::write(server.at("remote/other"), "").unwrap();
    assert!(exists(
        files
            .rename(&remote.join(b"other"), &remote.join(b"note"))
            .await
    ));
    assert_eq!(fs::read_to_string(&mine).unwrap(), "mine");
    assert_eq!(fs::read_to_string(&theirs).unwrap(), "theirs, and longer");

    files
        .upload(&[mine], &remote, Replace::Yes, QUIET)
        .await
        .unwrap();
    assert_eq!(fs::read_to_string(&theirs).unwrap(), "mine");
}

#[tokio::test]
async fn a_folder_goes_as_far_as_it_can_and_the_rest_is_named() {
    let Some(server) = Server::start("") else {
        return;
    };
    let (files, remote) = files(&server).await;
    let odd = server.at("remote/odd");
    fs::create_dir_all(odd.join("inner")).unwrap();
    fs::write(odd.join("inner/last"), "x").unwrap();
    fs::write(odd.join("a"), "a").unwrap();
    std::os::unix::fs::symlink(server.dir.path(), odd.join("up")).unwrap();
    let _socket = std::os::unix::net::UnixListener::bind(odd.join("socket")).unwrap();
    let named = |result: Result<(), Error>| match result {
        Err(Error::Partly {
            done,
            failed,
            stopped: false,
        }) => {
            let name = |path: &str| path.rsplit('/').next().unwrap().to_owned();
            let mut names: Vec<_> = failed.iter().map(|(path, _)| name(path)).collect();
            names.sort();
            (done, names)
        }
        other => panic!("{other:?}"),
    };

    let here = server.at("here");
    fs::create_dir(&here).unwrap();
    let listed = files.list(&remote).await.unwrap();
    let result = files.download(&listed, &here, false, QUIET).await;
    assert_eq!(named(result), (2, vec!["socket".into(), "up".into()]));
    assert_eq!(fs::read(here.join("odd/inner/last")).unwrap(), b"x");

    std::os::unix::fs::symlink("nothing", here.join("odd/broken")).unwrap();
    let up = [here.join("odd")];
    let to = remote.join(b"back");
    files.create_folder(&to).await.unwrap();
    let result = files.upload(&up, &to, Replace::Never, QUIET).await;
    assert_eq!(named(result), (2, vec!["broken".into()]));
    assert!(server.at("remote/back/odd/inner/last").exists());
}

#[tokio::test]
async fn a_delete_goes_on_past_what_it_may_not_delete() {
    // A server that takes away folders, but no files.
    let Some(server) = Server::start("Subsystem sftp internal-sftp -P remove") else {
        return;
    };
    let (files, remote) = files(&server).await;
    fs::create_dir_all(server.at("remote/a/empty")).unwrap();
    fs::create_dir_all(server.at("remote/a/full")).unwrap();
    fs::write(server.at("remote/a/full/file"), "").unwrap();
    match files.remove(vec![remote.join(b"a")]).await {
        // The folders around the file are not named, as they are not what is wrong.
        Err(Error::Partly { done, failed, .. }) => {
            assert_eq!((done, failed.len()), (1, 1));
            assert!(failed[0].0.ends_with("/a/full/file"));
        }
        other => panic!("{other:?}"),
    }
    assert!(!server.at("remote/a/empty").exists());
    assert!(server.at("remote/a/full/file").exists());
}

#[tokio::test]
async fn deleting_a_link_spares_what_it_leads_to() {
    let Some(server) = Server::start("") else {
        return;
    };
    deleting_a_link_spares_what_it_leads_to_with(&server, files(&server).await).await;
}

#[tokio::test]
async fn deleting_a_link_spares_what_it_leads_to_by_shell() {
    let Some(server) = Server::start("") else {
        return;
    };
    deleting_a_link_spares_what_it_leads_to_with(&server, files_by_shell(&server).await).await;
}

async fn deleting_a_link_spares_what_it_leads_to_with(
    server: &Server,
    (files, remote): (Files, RemotePath),
) {
    fs::create_dir(server.at("precious")).unwrap();
    fs::write(server.at("precious/file"), "").unwrap();
    files.create_folder(&remote.join(b"a")).await.unwrap();
    files
        .create_folder(&remote.join(b"a").join(b"b"))
        .await
        .unwrap();
    std::os::unix::fs::symlink(server.at("precious"), server.at("remote/a/link")).unwrap();
    let listed = files.list(&remote.join(b"a")).await.unwrap();
    assert!(listed.iter().any(|e| e.name == "link" && e.link));
    files.remove(vec![remote.join(b"a")]).await.unwrap();
    assert!(!server.at("remote/a").exists() && server.at("precious/file").exists());
}

#[tokio::test]
async fn a_cancelled_download_leaves_nothing() {
    let Some(server) = Server::start("") else {
        return;
    };
    a_cancelled_download_leaves_nothing_with(&server, files(&server).await).await;
}

#[tokio::test]
async fn a_cancelled_download_leaves_nothing_by_shell() {
    let Some(server) = Server::start("") else {
        return;
    };
    a_cancelled_download_leaves_nothing_with(&server, files_by_shell(&server).await).await;
}

async fn a_cancelled_download_leaves_nothing_with(
    server: &Server,
    (files, remote): (Files, RemotePath),
) {
    fs::File::create(server.at("remote/huge"))
        .unwrap()
        .set_len(4 << 30)
        .unwrap();
    let listed = files.list(&remote).await.unwrap();
    let to = server.at("to");
    fs::create_dir(&to).unwrap();
    let copy = files.download(&listed, &to, false, QUIET);
    assert!(
        tokio::time::timeout(Duration::from_millis(300), copy)
            .await
            .is_err()
    );
    assert_eq!(fs::read_dir(&to).unwrap().count(), 0);
}

#[tokio::test]
async fn permissions_can_be_set() {
    use std::os::unix::fs::PermissionsExt;
    let Some(server) = Server::start("") else {
        return;
    };
    let person = Person::default();
    let connection = server.open(vec![server.host("key")], &person);
    let files = connection.await.unwrap().files().await.unwrap();
    let path = |name: &str| RemotePath::absolute(server.at(name).to_str().unwrap()).unwrap();
    for name in ["one", "two"] {
        fs::write(server.at(name), "").unwrap();
    }
    let gone = [path("one"), path("gone"), path("two")];
    let error = files.set_mode(&gone, 0o1604).await.unwrap_err().to_string();
    assert!(error.starts_with("gone: "), "{error}");
    for name in ["one", "two"] {
        let mode = fs::metadata(server.at(name)).unwrap().permissions().mode();
        assert_eq!(mode & 0o7777, 0o1604);
    }
}

async fn a_replaced_file_keeps_its_rights_with(
    server: &Server,
    (files, remote): (Files, RemotePath),
) {
    use std::os::unix::fs::{MetadataExt, PermissionsExt, chown, symlink};
    let root = me() == "root";
    let odd = "it's $(a) \"cert\" -x\u{e9}.pem";
    let old = server.at("remote/archive").join(odd);
    fs::create_dir(server.at("remote/archive")).unwrap();
    fs::write(&old, "old").unwrap();
    fs::set_permissions(&old, fs::Permissions::from_mode(0o640)).unwrap();
    if root {
        chown(&old, Some(30033), Some(30033)).unwrap();
    }
    // Reached through a link, as certificates often are.
    symlink(&old, server.at("remote").join(odd)).unwrap();
    let inode = fs::metadata(&old).unwrap().ino();
    fs::write(server.at(odd), "new content").unwrap();
    for _ in 0..2 {
        files
            .upload(&[server.at(odd)], &remote, Replace::Keep, QUIET)
            .await
            .unwrap();
    }
    assert_eq!(fs::read_to_string(&old).unwrap(), "new content");
    let owner = if root {
        30033
    } else {
        fs::metadata(&old).unwrap().uid()
    };
    let same = |path: &Path| {
        let meta = fs::metadata(path).unwrap();
        assert_eq!(
            (meta.mode() & 0o777, meta.uid()),
            (0o640, owner),
            "{path:?}"
        );
        meta.ino()
    };
    assert_eq!(same(&old), inode);
    let backup = |end: &str| server.at("remote").join(format!("{odd}.{end}"));
    same(&backup("bak"));
    assert_eq!(fs::read_to_string(backup("bak")).unwrap(), "old");
    assert_eq!(fs::read_to_string(backup("bak2")).unwrap(), "new content");

    // The editor's way: read, save, and notice what someone else did.
    let path = remote.join(odd.as_bytes());
    let (content, stamp) = files.read(&path, 100).await.unwrap();
    assert_eq!(content, b"new content");
    assert!(files.read(&path, 5).await.is_err());
    let (stamp, kept) = files
        .save(&path, b"edited", Some(stamp), true)
        .await
        .unwrap();
    assert_eq!(kept.map(|k| k.name()), Some(format!("{odd}.bak3")));
    let count = || fs::read_dir(old.parent().unwrap()).unwrap().count();
    let before = count();
    let saved = files.save(&path, b"again", Some(stamp), false).await;
    let (stamp, kept) = saved.unwrap();
    assert_eq!((kept, count()), (None, before));
    assert_eq!(fs::read_to_string(&old).unwrap(), "again");
    fs::write(&old, "someone else").unwrap();
    let late = files.save(&path, b"mine", Some(stamp), false).await;
    assert!(matches!(late, Err(Error::Changed)));
    assert_eq!(fs::read_to_string(&old).unwrap(), "someone else");
    assert_eq!(same(&old), inode);
}

/// Waits for what goes on in the background.
async fn settles(done: impl Fn() -> bool) {
    let mut long = 0;
    for _ in 0..200 {
        // It may not have begun yet.
        long = if done() { long + 1 } else { 0 };
        if long == 10 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("it did not come to that");
}

#[tokio::test]
async fn a_stopped_replacement_puts_the_old_file_back() {
    let Some(server) = Server::start("") else {
        return;
    };
    a_stopped_replacement_puts_the_old_file_back_with(&server, files(&server).await).await;
}

#[tokio::test]
async fn a_stopped_replacement_puts_the_old_file_back_by_shell() {
    let Some(server) = Server::start("") else {
        return;
    };
    a_stopped_replacement_puts_the_old_file_back_with(&server, files_by_shell(&server).await).await;
}

async fn a_stopped_replacement_puts_the_old_file_back_with(
    server: &Server,
    (files, remote): (Files, RemotePath),
) {
    let (mine, there) = (server.at("file"), server.at("remote/file"));
    let old = vec![b'o'; 700_000];
    fs::write(&there, &old).unwrap();
    fs::File::create(&mine).unwrap().set_len(4 << 30).unwrap();
    let alone = || fs::read_dir(server.at("remote")).unwrap().count() == 1;
    for enough in [1, 20_000_000] {
        let (tell, mut started) = tokio::sync::watch::channel(0);
        let report = |p: Progress| {
            let _ = tell.send(p.done);
        };
        let items = [mine.clone()];
        let upload = files.upload(&items, &remote, Replace::Yes, &report);
        tokio::select! {
            ended = upload => panic!("it was too fast: {ended:?}"),
            _ = started.wait_for(|done| *done >= enough) => {}
        }
        settles(|| alone() && fs::read(&there).unwrap() == old).await;
    }
    fs::write(&mine, "new").unwrap();
    files
        .upload(&[mine], &remote, Replace::Yes, QUIET)
        .await
        .unwrap();
    assert_eq!(fs::read(&there).unwrap(), b"new");
    assert!(alone());
}

/// A disk with too little room for the new content.
#[tokio::test]
async fn a_failed_save_puts_the_old_file_back() {
    let Some(server) = Server::start("") else {
        return;
    };
    for (n, by_shell) in [false, true].into_iter().enumerate() {
        let disk = server.at(&format!("disk{n}"));
        fs::create_dir(&disk).unwrap();
        let mount = Command::new("mount")
            .args(["-t", "tmpfs", "-o", "size=1m", "none"])
            .arg(&disk)
            .status();
        if !mount.is_ok_and(|s| s.success()) {
            eprintln!("skipped: needs the right to mount");
            return;
        }
        let _mounted = Mounted(disk.clone());
        let user = Person::default();
        let connection = server.open(vec![server.host("key")], &user).await.unwrap();
        let files = match by_shell {
            false => connection.files().await.unwrap(),
            true => connection.files_in("env").await.unwrap(),
        };
        let old = vec![b'o'; 300_000];
        fs::write(disk.join("file"), &old).unwrap();
        let path = RemotePath::absolute(disk.join("file").to_str().unwrap()).unwrap();
        let (_, stamp) = files.read(&path, 1 << 20).await.unwrap();
        let new = vec![b'n'; 900_000];
        let save = files.save(&path, &new, Some(stamp), true);
        let Err(Error::Unsaved { why, now, left }) = save.await else {
            panic!("there is no room for it");
        };
        assert!(why.ends_with("File unchanged"), "{why}");
        assert_eq!(left, None);
        assert_eq!(fs::read(disk.join("file")).unwrap(), old);
        assert_eq!(fs::read_dir(&disk).unwrap().count(), 1);
        // What comes back fits the file, so the next save does not take it for someone else's.
        let (_, left) = files.save(&path, b"new", now, false).await.unwrap();
        assert_eq!(left, None);
        assert_eq!(fs::read(disk.join("file")).unwrap(), b"new");
        assert_eq!(fs::read_dir(&disk).unwrap().count(), 1);
        // Not even room for the copy.
        fs::write(disk.join("file"), vec![b'o'; 700_000]).unwrap();
        let failed = files.save(&path, b"new", None, false).await;
        assert!(failed.unwrap_err().to_string().contains("unchanged"));
        assert_eq!(fs::read(disk.join("file")).unwrap().len(), 700_000);
        assert_eq!(fs::read_dir(&disk).unwrap().count(), 1);
    }
}

struct Mounted(PathBuf);

impl Drop for Mounted {
    fn drop(&mut self) {
        let _ = Command::new("umount").arg("-l").arg(&self.0).status();
    }
}

#[tokio::test]
async fn a_replaced_file_keeps_its_rights() {
    let Some(server) = Server::start("") else {
        return;
    };
    a_replaced_file_keeps_its_rights_with(&server, files(&server).await).await;
}

#[tokio::test]
async fn a_replaced_file_keeps_its_rights_by_shell() {
    let Some(server) = Server::start("") else {
        return;
    };
    a_replaced_file_keeps_its_rights_with(&server, files_by_shell(&server).await).await;
}

/// The smallest system there is, as in an Alpine container.
#[tokio::test]
async fn files_in_a_busybox_system() {
    let busybox = Path::new("/bin/busybox");
    let Some(server) = Server::start("").filter(|_| busybox.exists() && me() == "root") else {
        eprintln!("skipped: needs busybox, and root for chroot");
        return;
    };
    let root = server.at("root");
    fs::create_dir_all(root.join("bin")).unwrap();
    fs::copy(busybox, root.join("bin/busybox")).unwrap();
    for tool in "sh stat cat mkdir mv rm rmdir chown chmod ls id".split(' ') {
        std::os::unix::fs::symlink("busybox", root.join("bin").join(tool)).unwrap();
    }
    for folder in ["remote", "dev"] {
        fs::create_dir(root.join(folder)).unwrap();
    }
    fs::write(root.join("dev/null"), "").unwrap();
    let person = Person::default();
    let connection = server
        .open(vec![server.host("key")], &person)
        .await
        .unwrap();
    let files = connection
        .files_in(&format!("chroot {}", root.display()))
        .await
        .unwrap();
    assert_eq!(files.home().to_string(), "/");
    let remote = RemotePath::absolute("/remote").unwrap();
    let mine = server.at("it's mine");
    fs::write(&mine, "one").unwrap();
    let there = root.join("remote/it's mine");
    files
        .upload(std::slice::from_ref(&mine), &remote, Replace::Never, QUIET)
        .await
        .unwrap();
    let mode = |path: &Path| {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    };
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&there, fs::Permissions::from_mode(0o604)).unwrap();
    fs::write(&mine, "two").unwrap();
    files
        .upload(&[mine], &remote, Replace::Keep, QUIET)
        .await
        .unwrap();
    assert_eq!(fs::read(&there).unwrap(), b"two");
    let kept = root.join("remote/it's mine.bak");
    assert_eq!(
        (fs::read(&kept).unwrap(), mode(&kept)),
        // There is no /proc in here to give it the rights through, so it stays private.
        (b"one".to_vec(), 0o600)
    );
    let paths = [remote.join(b"it's mine"), remote.join(b"it's mine.bak")];
    files.set_mode(&paths, 0o640).await.unwrap();
    assert_eq!((mode(&there), mode(&kept)), (0o640, 0o640));
    files.create_folder(&remote.join(b"-x")).await.unwrap();
    std::os::unix::fs::symlink("/nowhere", root.join("remote/-x/link")).unwrap();
    let names: Vec<_> = files
        .list(&remote)
        .await
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .collect();
    assert_eq!(names, ["-x", "it's mine", "it's mine.bak"]);
    files
        .rename(&remote.join(b"-x"), &remote.join(b"y"))
        .await
        .unwrap();
    files.remove(vec![remote.join(b"y")]).await.unwrap();
    assert!(!root.join("remote/y").exists());
}

#[tokio::test]
async fn complaints_from_a_shell_make_sense() {
    let Some(server) = Server::start("") else {
        return;
    };
    let (files, remote) = files_by_shell(&server).await;
    let missing = remote.join(b"missing");
    let said = files.list(&missing).await.unwrap_err().to_string();
    assert_eq!(said, "No such file or directory");
    let said = files.read(&missing, 9).await.unwrap_err().to_string();
    assert_eq!(said, "No such file or directory");
    let person = Person::default();
    let connection = server
        .open(vec![server.host("key")], &person)
        .await
        .unwrap();
    assert!(connection.files_in("/no/such/program").await.is_err());
}

/// Needs a user who may use sudo with their password.
#[tokio::test]
async fn sudo_opens_files_as_root() {
    let kind = std::env::var("TTY_TEST_SUDO").ok();
    let (Some((user, password)), Some(_)) = (account(), kind.filter(|k| k != "free")) else {
        eprintln!("skipped: no account that may use sudo");
        return;
    };
    let Some(server) = Server::start("PasswordAuthentication yes\nUsePAM yes") else {
        return;
    };
    let host = Host {
        user,
        key_file: String::new(),
        ..server.host("key")
    };
    let person = Person::who_types(&[password]);
    let connection = server.open(vec![host], &person).await.unwrap();
    let wrong = |r: Result<Files, Error>| matches!(r, Err(Error::Password));
    assert!(wrong(connection.files_as_root(None).await));
    let bad = Zeroizing::new("not it".to_owned());
    assert!(wrong(connection.files_as_root(Some(bad)).await));
    let good = Zeroizing::new(password.to_owned());
    let files = connection.files_as_root(Some(good)).await.unwrap();
    let shadow = RemotePath::absolute("/etc/shadow").unwrap();
    assert!(
        connection
            .files()
            .await
            .unwrap()
            .read(&shadow, 1 << 20)
            .await
            .is_err()
    );
    assert!(files.read(&shadow, 1 << 20).await.is_ok());

    // The same sudo looks for containers, again and again, and also while files are copied.
    for _ in 0..3 {
        let (said, read) = tokio::join!(files.look_as_root(), files.read(&shadow, 1 << 20));
        let said = said.unwrap().unwrap();
        assert!(tty_core::read_look(&said).is_some(), "{said}");
        assert!(read.is_ok());
    }
    // Some given up halfway are not mixed up with the next.
    for _ in 0..2 {
        let halfway = tokio::time::timeout(Duration::from_millis(1), files.look_as_root());
        assert!(halfway.await.is_err());
    }
    assert!(files.can_look_as_root());
    let said = files.look_as_root().await.unwrap().unwrap();
    assert!(tty_core::read_look(&said).is_some(), "{said}");
    // After some more in a row there is no other, and the files stay.
    for _ in 0..3 {
        let halfway = tokio::time::timeout(Duration::from_millis(1), files.look_as_root());
        assert!(halfway.await.is_err());
    }
    assert!(!files.can_look_as_root() && files.look_as_root().await.is_err());
    assert!(files.read(&shadow, 1 << 20).await.is_ok());
    let own = connection.files().await.unwrap();
    assert_eq!(own.look_as_root().await.unwrap(), None);
}

fn account() -> Option<(String, &'static str)> {
    let user = std::env::var("TTY_TEST_USER").ok()?;
    let password = std::env::var("TTY_TEST_PASSWORD").ok()?;
    Some((user, password.leak()))
}

#[tokio::test]
async fn passwords_are_asked_for_and_asked_again() {
    let Some((user, password)) = account() else {
        return;
    };
    for (extra, label) in [
        (
            "KbdInteractiveAuthentication no",
            format!("Password for {user}"),
        ),
        (
            "KbdInteractiveAuthentication yes",
            format!("Password for {user}"),
        ),
        (
            "UsePAM yes\nPasswordAuthentication no",
            "Password".to_owned(),
        ),
    ] {
        let server = Server::start(extra).unwrap();
        let mut host = server.host("key");
        host.user = user.clone();
        host.key_file.clear();
        let person = Person::who_types(&["wrong", password]);
        server.open(vec![host.clone()], &person).await.unwrap();
        assert_eq!(person.asked()[1..], [label.clone(), label]);
        let nobody = Person::who_types(&[]);
        assert!(matches!(
            server.open(vec![host], &nobody).await,
            Err(Error::Cancelled)
        ));
    }
}

/// Without PAM, as on Alpine, a server offers keyboard-interactive and then refuses it unasked.
#[tokio::test]
async fn a_server_without_questions_gets_the_password() {
    let Some(server) = Server::start("PasswordAuthentication yes") else {
        return;
    };
    let mut host = server.host("key");
    // An account that has none of the keys.
    host.user = "nobody".into();
    host.key_file.clear();
    let person = Person::who_types(&[]);
    let refused = server.open(vec![host], &person).await;
    assert!(matches!(refused, Err(Error::Cancelled)));
    assert_eq!(person.asked()[1..], ["Password for nobody"]);
}

/// A key file that is gone leaves the other ways to sign in, where the server has them.
#[tokio::test]
async fn a_missing_key_file_leaves_the_password() {
    let Some(server) = Server::start("PasswordAuthentication yes") else {
        return;
    };
    let mut host = server.host("gone");
    let nobody = Person::who_types(&[]);
    let left = server.open(vec![host.clone()], &nobody).await;
    assert!(matches!(left, Err(Error::Cancelled)));
    assert_eq!(nobody.asked()[1..], [format!("Password for {}", me())]);
    let path = server.at("gone").display().to_string();
    let why = format!("Key file not found: {path}");
    assert_eq!(*nobody.notes.lock().unwrap(), [why]);

    // A wrong password is not taken for the missing key.
    let wrong = Person::who_types(&["a", "b", "c"]);
    let refused = server.open(vec![host.clone()], &wrong).await;
    assert!(matches!(refused, Err(Error::Refused { .. })));

    // Nor is a stored one that is refused.
    let kept = Person {
        keeps: Some((me(), "not it")),
        ..Person::default()
    };
    let left = server.open(vec![host.clone()], &kept).await;
    assert!(matches!(left, Err(Error::Cancelled)));
    let why = format!("Stored password rejected. Key file not found: {path}");
    assert_eq!(*kept.notes.lock().unwrap(), [why]);

    // One that is there and is no key stays an error.
    fs::write(server.at("gone"), "no key").unwrap();
    let broken = server.open(vec![host.clone()], &nobody).await;
    assert!(matches!(broken, Err(Error::KeyFile { .. })));
    assert_eq!(nobody.asked(), [""; 0]);
    fs::remove_file(server.at("gone")).unwrap();

    if let Some((user, password)) = account() {
        host.user = user;
        let person = Person::who_types(&[password]);
        server.open(vec![host], &person).await.unwrap();
    }

    let server = Server::start("PasswordAuthentication no").unwrap();
    let host = server.host("gone");
    let error = server.open(vec![host], &nobody).await.err().unwrap();
    assert_eq!(nobody.asked().len(), 1, "only the server's key");
    let path = server.at("gone").display().to_string();
    assert_eq!(error.to_string(), format!("{path}: key file not found"));
}

/// Its agent has more keys than a server without PAM lets anyone try. The agent is found through the
/// environment, so the test runs itself again with one of its own.
#[tokio::test]
async fn many_refused_keys_leave_a_try_for_the_password() {
    const INSIDE: &str = "TTY_TEST_AGENT_INSIDE";
    if std::env::var_os(INSIDE).is_none() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("agent");
        let mut agent = Command::new("ssh-agent");
        agent.arg("-D").arg("-a").arg(&socket).stdout(Stdio::null());
        let Ok(mut agent) = agent.spawn() else {
            eprintln!("skipped: no ssh-agent");
            return;
        };
        let start = Instant::now();
        while !socket.exists() && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
        let run = |program: &mut Command| {
            let program = program.env("SSH_AUTH_SOCK", &socket);
            program.env("HOME", dir.path()).status().unwrap().success()
        };
        let mut added = true;
        for at in 0..7 {
            let key = dir.path().join(format!("key{at}"));
            keygen(&key, "ed25519", "");
            added &= run(Command::new("ssh-add").arg("-q").arg(key));
        }
        let name = "many_refused_keys_leave_a_try_for_the_password";
        let mut again = Command::new(std::env::current_exe().unwrap());
        let passed = run(again
            .args([name, "--exact", "--nocapture"])
            .env(INSIDE, "1"));
        let _ = agent.kill();
        let _ = agent.wait();
        assert!(added && passed);
        return;
    }
    let person = Person::who_types(&[]);
    let sign_in = async |settings: &str, user: &str| {
        let server = Server::start(settings)?;
        let mut host = server.host("key");
        host.user = user.into();
        host.key_file.clear();
        let refused = server.open(vec![host], &person).await.err();
        let log = fs::read_to_string(server.at("log")).unwrap();
        let connections = log.matches("Too many authentication failures").count();
        Some((refused, person.asked(), connections))
    };
    let Some((refused, asked, hung_up)) = sign_in("", "nobody").await else {
        return;
    };
    assert!(matches!(refused, Some(Error::Cancelled)), "{refused:?}");
    // About the server's key only once.
    assert_eq!(asked[1..], ["Password for nobody"]);
    assert_eq!(hung_up, 1);

    // A server that only takes keys is not asked again.
    let keys = "PasswordAuthentication no\nKbdInteractiveAuthentication no";
    let (refused, asked, _) = sign_in(keys, "nobody").await.unwrap();
    assert!(
        matches!(refused, Some(Error::Refused { untried: 2, .. })),
        "{refused:?}"
    );
    assert_eq!(asked.len(), 1);

    // The password that is typed on the second connection signs in.
    let Some((user, password)) = account() else {
        return;
    };
    for settings in [
        "",
        "KbdInteractiveAuthentication no",
        "KbdInteractiveAuthentication no\nMaxAuthTries 3",
        "UsePAM yes\nPasswordAuthentication no",
    ] {
        let server = Server::start(settings).unwrap();
        let mut host = server.host("key");
        host.user = user.clone();
        host.key_file.clear();
        let person = Person::who_types(&[password]);
        server.open(vec![host.clone()], &person).await.unwrap();
        assert_eq!(person.asked().len(), 2, "{settings}");
        // A wrong one can be the last failure of the first connection.
        let person = Person::who_types(&["wrong", password]);
        server.open(vec![host.clone()], &person).await.unwrap();
        assert_eq!(person.asked().len(), 2, "{settings}");
        // Also a kept one, unasked.
        let mut person = Person::who_types(&[]);
        person.keeps = Some((user.clone(), password));
        server.open(vec![host.clone()], &person).await.unwrap();
        assert_eq!(person.asked(), [""; 0], "{settings}");
        // One that is wrong is sent once, and not again on the second connection.
        let failures = || {
            let log = fs::read_to_string(server.at("log")).unwrap();
            log.matches("Failed password").count() + log.matches("Failed keyboard").count()
        };
        let before = failures();
        let mut person = Person::who_types(&[password]);
        person.keeps = Some((user.clone(), "wrong"));
        server.open(vec![host], &person).await.unwrap();
        assert_eq!(person.asked().len(), 1, "{settings}");
        assert!(failures() <= before + 1, "{settings}");
    }
}

#[tokio::test]
async fn a_kept_password_is_tried_once_and_then_asked_for() {
    let Some((user, password)) = account() else {
        return;
    };
    for extra in [
        "KbdInteractiveAuthentication no",
        "KbdInteractiveAuthentication yes",
        "UsePAM yes\nPasswordAuthentication no",
    ] {
        let server = Server::start(extra).unwrap();
        let mut host = server.host("key");
        // The account has the user name.
        host.user.clear();
        host.key_file.clear();
        let mut person = Person::who_types(&[password]);
        person.keeps = Some((user.clone(), password));
        server.open(vec![host.clone()], &person).await.unwrap();
        // Only about the server's key.
        assert_eq!(person.asked().len(), 1);

        person.keeps = Some((user.clone(), "wrong"));
        server.open(vec![host], &person).await.unwrap();
        assert_eq!(person.asked().len(), 1);
    }
}

#[tokio::test]
async fn the_folder_of_a_terminal_is_found() {
    let Some(server) = Server::start("") else {
        return;
    };
    let person = Person::default();
    let connection = server.open(vec![server.host("key")], &person).await;
    let connection = connection.unwrap();
    let mark = "TTY_TEST_MARK=6f1d";
    let marked = format!("env {mark} /bin/sh");
    let mut wires = Vec::new();
    for command in ["/bin/sh", "/bin/bash --norc", &marked] {
        wires.push(connection.terminal(Some(command), SIZE).await.unwrap());
    }
    for ((wire, _), folder) in wires.iter_mut().zip(["/usr/lib", "/tmp", "/etc/ssl"]) {
        say(wire, &format!("cd {folder}; echo at-$PWD\n"));
        until(wire, &format!("at-{folder}")).await;
    }
    let finders = [
        connection.finder(wires[0].1),
        connection.finder(wires[1].1),
        connection.finder_in("env", mark),
    ];
    let folder = async |at: usize| finders[at].find().await.unwrap().unwrap();
    assert_eq!(folder(0).await.folder, RemotePath::absolute("/usr/lib"));
    assert_eq!(folder(1).await.folder, RemotePath::absolute("/tmp"));
    assert_eq!(folder(1).await.program, "bash");
    assert_eq!(folder(2).await.folder, RemotePath::absolute("/etc/ssl"));

    // Another terminal inside, as `pct exec` and `sudo` make one, and a program in front there.
    let inside = "cd /var; script -qc 'cd /var/log; echo in-$PWD; exec sleep 60' /dev/null\n";
    say(&wires[1].0, inside);
    until(&mut wires[1].0, "in-/var/log").await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let front = folder(1).await;
    assert_eq!(front.folder, RemotePath::absolute("/var/log"));
    assert_eq!(front.program, "sleep");

    // With the first one gone, the others are still told apart.
    drop(wires.remove(0));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(folder(1).await.folder, RemotePath::absolute("/var/log"));
}

#[tokio::test]
async fn a_folder_in_a_container_is_not_one_of_its_host() {
    let begin = "unshare -rpf --mount-proc sh";
    let can = Command::new("sh")
        .args(["-c", &format!("{begin} -c true")])
        .output();
    if !can.is_ok_and(|o| o.status.success()) {
        eprintln!("skipped: no container can be made");
        return;
    }
    let Some(server) = Server::start("") else {
        return;
    };
    let person = Person::default();
    let connection = server.open(vec![server.host("key")], &person).await;
    let connection = connection.unwrap();
    let (mut wire, number) = connection.terminal(Some("/bin/sh"), SIZE).await.unwrap();
    let outside = connection.finder(number);
    let through = connection.finder_through(number);
    say(&wire, "cd /usr/lib; echo at-$PWD\n");
    until(&mut wire, "at-/usr/lib").await;
    let front = outside.find().await.unwrap().unwrap();
    assert_eq!(front.folder, RemotePath::absolute("/usr/lib"));

    say(&wire, &format!("{begin}\n"));
    say(&wire, "cd /etc; echo in-$PWD\n");
    until(&mut wire, "in-/etc").await;
    assert_eq!(outside.find().await.unwrap(), None);
    assert!(outside.find_shell().await.unwrap().is_none());
    let front = through.find().await.unwrap().unwrap();
    assert_eq!(front.folder, RemotePath::absolute("/etc"));

    // One more inside that has files of its own.
    say(&wire, &format!("{begin}\n"));
    say(&wire, "cd /usr; echo deep-$PWD\n");
    until(&mut wire, "deep-/usr").await;
    assert_eq!(through.find().await.unwrap(), None);
    say(&wire, "exit\n");
    say(&wire, "echo again-$PWD\n");
    until(&mut wire, "again-/etc").await;
    assert!(through.find().await.unwrap().is_some());

    say(&wire, "exit\n");
    say(&wire, "echo back-$PWD\n");
    until(&mut wire, "back-/usr/lib").await;
    assert!(outside.find().await.unwrap().is_some());
    assert_eq!(through.find().await.unwrap(), None);
}

/// Passes connections on to `port`, and holds back everything for `delay` each way.
async fn far_away(port: u16, delay: Duration) -> u16 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let door = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let here = door.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((near, _)) = door.accept().await {
            let far = tokio::net::TcpStream::connect(("127.0.0.1", port));
            let far = far.await.unwrap();
            let _ = (near.set_nodelay(true), far.set_nodelay(true));
            let (near, far) = (near.into_split(), far.into_split());
            for (mut from, mut to) in [(near.0, far.1), (far.0, near.1)] {
                let (late, mut due) = tokio::sync::mpsc::unbounded_channel();
                tokio::spawn(async move {
                    let mut part = vec![0; 1 << 16];
                    while let Ok(n @ 1..) = from.read(&mut part).await {
                        let _ =
                            late.send((tokio::time::Instant::now() + delay, part[..n].to_vec()));
                    }
                });
                tokio::spawn(async move {
                    while let Some((at, bytes)) = due.recv().await {
                        tokio::time::sleep_until(at).await;
                        if to.write_all(&bytes).await.is_err() {
                            break;
                        }
                    }
                });
            }
        }
    });
    here
}

/// Prints how long files take over a slow line, to compare before and after a change:
/// `cargo test -p tty-ssh -- --ignored how_long --nocapture`. `TTY_TEST_LINE` has the
/// milliseconds there and back, 30 without it.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement"]
async fn how_long_files_take() {
    let Some(server) = Server::start("") else {
        return;
    };
    let line = std::env::var("TTY_TEST_LINE").ok();
    let line = line.and_then(|l| l.parse().ok()).unwrap_or(30);
    // Stands in for `pct exec`, which needs its time to start.
    let slow = server.at("slow");
    fs::write(&slow, "#!/bin/sh\nsleep 0.6\nexec \"$@\"\n").unwrap();
    let _ = Command::new("chmod").arg("+x").arg(&slow).status();
    let mut host = server.host("key");
    host.port = far_away(server.port, Duration::from_micros(line * 500)).await;
    let connection = server.open(vec![host], &Person::default()).await.unwrap();

    let many = server.at("many");
    fs::create_dir(&many).unwrap();
    (0..5000).for_each(|n| fs::write(many.join(format!("file {n}")), "").unwrap());
    let small = server.at("small");
    fs::create_dir(&small).unwrap();
    (0..60).for_each(|n| fs::write(small.join(format!("file {n}")), vec![7; 4000]).unwrap());
    let big = server.at("big");
    fs::write(&big, vec![7; 64 << 20]).unwrap();
    let path = |p: &Path| RemotePath::absolute(p.to_str().unwrap()).unwrap();

    for (what, way) in [("host", None), ("container", slow.to_str())] {
        let say = |did: &str, begin: Instant| {
            println!("{what}: {did}: {} ms", begin.elapsed().as_millis());
        };
        let begin = Instant::now();
        let files = match way {
            None => connection.files().await.unwrap(),
            Some(way) => connection.files_in(way).await.unwrap(),
        };
        say("opened", begin);
        for folder in [Path::new("/"), Path::new("/usr/bin"), &many] {
            let begin = Instant::now();
            let list = files.list(&path(folder)).await.unwrap();
            let links = list.iter().filter(|e| e.link).count();
            say(&format!("{} entries, {links} links", list.len()), begin);
        }
        // Another folder while the one before it is still being read.
        let (etc, usr) = (path(Path::new("/etc")), path(Path::new("/usr")));
        let first = files.list(&etc);
        let second = async {
            tokio::time::sleep(Duration::from_millis(5)).await;
            let begin = Instant::now();
            files.list(&usr).await.unwrap();
            say("another folder meanwhile", begin);
        };
        assert!(tokio::join!(first, second).0.is_ok());

        let parent = files.list(&path(server.dir.path())).await.unwrap();
        let entry = |name: &str| parent.iter().find(|e| e.name == name).unwrap().clone();
        let to = tempfile::tempdir().unwrap();
        for (did, name) in [("60 small files", "small"), ("64 MB", "big")] {
            let begin = Instant::now();
            let items = [entry(name)];
            files
                .download(&items, to.path(), false, QUIET)
                .await
                .unwrap();
            say(&format!("{did} down"), begin);
            let up = server.at(&format!("up {what} {name}"));
            fs::create_dir(&up).unwrap();
            let begin = Instant::now();
            let items = [to.path().join(name)];
            files
                .upload(&items, &path(&up), Replace::Never, QUIET)
                .await
                .unwrap();
            say(&format!("{did} up"), begin);
            let begin = Instant::now();
            files.remove(vec![path(&up)]).await.unwrap();
            say(&format!("{did} deleted"), begin);
            assert!(!up.exists());
        }
    }
    let (wire, number) = connection.terminal(Some("/bin/sh"), SIZE).await.unwrap();
    let finder = connection.finder(number);
    for did in ["first", "second"] {
        let begin = Instant::now();
        finder.find().await.unwrap().unwrap();
        println!(
            "the terminal's folder, {did} time: {} ms",
            begin.elapsed().as_millis()
        );
    }
    drop(wire);
}

#[tokio::test]
async fn a_flood_of_complaints_is_survived() {
    let Some(server) = Server::start("") else {
        return;
    };
    // Stands in for a container that complains without end, and then answers after all.
    let noisy = server.at("noisy");
    let flood = "head -c 50000000 /dev/zero | tr '\\0' x >&2";
    fs::write(&noisy, format!("#!/bin/sh\n{flood}\nexec \"$@\"\n")).unwrap();
    let _ = Command::new("chmod").arg("+x").arg(&noisy).status();
    let (connection, path) = folder(&server).await;
    let files = connection.files_in(noisy.to_str().unwrap()).await.unwrap();
    assert!(files.list(&path).await.unwrap().is_empty());
}

fn is_program(name: &str) -> bool {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).any(|folder| folder.join(name).exists())
}

/// An X server without a screen, which only takes `COOKIE`. Skipped without Xvfb.
struct Screen {
    child: Child,
    socket: PathBuf,
}

const COOKIE: Cookie = *b"the-real-secret!";

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Screen {
    fn start(dir: &Path) -> Option<Screen> {
        if ["xeyes", "xset", "xwininfo"]
            .map(is_program)
            .contains(&false)
        {
            eprintln!("skipped: no graphical programs to try");
            return None;
        }
        let auth = dir.join("display-auth");
        let hex = data_encoding::HEXLOWER.encode(&COOKIE);
        let made = Command::new("xauth")
            .arg("-f")
            .arg(&auth)
            .args(["add", "localhost/unix:0", "MIT-MAGIC-COOKIE-1", &hex])
            .status();
        let child = Command::new("Xvfb")
            .args(["-displayfd", "1", "-nolisten", "tcp", "-noreset", "-auth"])
            .arg(&auth)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let (Ok(_), Ok(mut child)) = (made, child) else {
            eprintln!("skipped: no Xvfb or no xauth");
            return None;
        };
        // It says its number once it is ready.
        let mut line = String::new();
        std::io::BufRead::read_line(
            &mut std::io::BufReader::new(child.stdout.take().unwrap()),
            &mut line,
        )
        .unwrap();
        let socket = PathBuf::from(format!("/tmp/.X11-unix/X{}", line.trim()));
        Some(Screen { child, socket })
    }

    fn display(&self, opened: Arc<Mutex<usize>>) -> Display {
        let socket = self.socket.clone();
        Display::new(move || {
            let (socket, opened) = (socket.clone(), opened.clone());
            async move {
                *opened.lock().unwrap() += 1;
                let stream = tokio::net::UnixStream::connect(socket).await?;
                Ok((Box::new(stream) as Box<dyn Pipe>, COOKIE))
            }
        })
    }
}

#[tokio::test]
async fn graphical_programs_reach_the_display_with_the_right_password_only() {
    let Some(server) = Server::start("X11Forwarding yes\nX11DisplayOffset 40\nX11UseLocalhost yes")
    else {
        return;
    };
    let Some(screen) = Screen::start(server.dir.path()) else {
        return;
    };
    let opened = Arc::new(Mutex::new(0));
    let open = async |display: Option<Display>| {
        let route = vec![server.host("key")];
        let ask = Person::default().ask();
        let connection = Connection::open(route, server.at("known_hosts"), display, ask);
        Arc::new(connection.await.unwrap())
    };

    let connection = open(Some(screen.display(opened.clone()))).await;
    let mut wire = connection.shell(SIZE).await.unwrap();
    say(
        &wire,
        "echo at=$DISPLAY=; xset q | grep -c 'auto repeat: '\r",
    );
    let seen = until(&mut wire, "at=localhost:4").await;
    let seen = seen + &until(&mut wire, "1\r\n").await;
    assert!(!seen.contains("doesn't show"), "{seen}");
    assert_eq!(*opened.lock().unwrap(), 1);
    // The server knows a password, but not the real one.
    let hex = data_encoding::HEXLOWER.encode(&COOKIE);
    say(&wire, &format!("xauth list | grep -c {hex}; echo listed\r"));
    until(&mut wire, "0\r\nlisted").await;
    // Another program of the server, without the password.
    say(&wire, "XAUTHORITY=/dev/null xset q; echo tried=$?\r");
    until(&mut wire, "tried=1").await;
    assert_eq!(*opened.lock().unwrap(), 1);
    // A window that is really there, and gone with the connection.
    say(
        &wire,
        "xeyes & sleep 1; xwininfo -root -tree | grep -c '\"xeyes\"'\r",
    );
    until(&mut wire, "1\r\n").await;
    drop((wire, connection));

    // Without a display, the server is not told of one, and nothing gets through.
    let connection = open(None).await;
    let mut wire = connection.shell(SIZE).await.unwrap();
    say(&wire, "echo at=$DISPLAY=\r");
    until(&mut wire, "at==").await;
}

/// On a desktop's own display, which its other programs share.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn graphical_programs_stay_apart_on_a_shared_display() {
    let Some(server) = Server::start("X11Forwarding yes\nX11DisplayOffset 60\nX11UseLocalhost yes")
    else {
        return;
    };
    let Some(screen) = Screen::start(server.dir.path()) else {
        return;
    };
    let number = screen.socket.to_str().unwrap().rsplit('X').next().unwrap();
    let number = format!(":{number}");
    // For every address and every number.
    let auth = server.at("desktop-auth");
    let mut entry = b"\xff\xff\0\0\0\0\0\x12MIT-MAGIC-COOKIE-1\0\x10".to_vec();
    entry.extend_from_slice(&COOKIE);
    std::fs::write(&auth, entry).unwrap();
    let desktop = |program: &str, args: &[&str]| {
        let mut command = Command::new(program);
        command.args(args).stderr(Stdio::null());
        command.env("DISPLAY", &number).env("XAUTHORITY", &auth);
        command
    };
    let mut own = desktop("xeyes", &["-title", "own-secret"]).spawn().unwrap();
    let list = || {
        let out = desktop("xwininfo", &["-root", "-tree"]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let wait = async |title: &str, there: bool| {
        for _ in 0..100 {
            if list().contains(title) == there {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("{title}: {}", list());
    };
    wait("own-secret", true).await;

    let open = async || {
        let shown = tty_x11::Server::at(&number, auth.clone(), server.at("x11"));
        let display = Display::new(move || {
            let shown = shown.clone();
            async move {
                let (stream, cookie) = shown.open().await?;
                Ok((Box::new(stream) as Box<dyn Pipe>, cookie))
            }
        });
        let route = vec![server.host("key")];
        let ask = Person::default().ask();
        let connection = Connection::open(route, server.at("known_hosts"), Some(display), ask);
        let connection = Arc::new(connection.await.unwrap());
        let wire = connection.shell(SIZE).await.unwrap();
        (connection, wire)
    };
    let (one, mut first) = open().await;
    let (_two, mut second) = open().await;

    say(&first, "xeyes -title of-one & sleep 1; echo up=$?\r");
    until(&mut first, "up=0").await;
    wait("of-one", true).await;
    // Its own window has a title there, and that of the desktop has none.
    say(
        &first,
        "xwininfo -root -tree | grep -c of-one; echo own=$?\r",
    );
    until(&mut first, "1\r\nown=0").await;
    say(
        &first,
        "xwininfo -root -tree | grep -c own-secret; echo other=$?\r",
    );
    until(&mut first, "0\r\nother=1").await;

    // Another connection has to wait for the last program of this one.
    say(&second, "xset q > /dev/null; echo tried=$?\r");
    until(&mut second, "tried=1").await;
    say(&first, "kill %1; wait; echo down=$?\r");
    until(&mut first, "down=0").await;
    say(
        &second,
        "xeyes -title of-two & sleep 1; xset q > /dev/null; echo tried=$?\r",
    );
    until(&mut second, "tried=0").await;
    wait("of-two", true).await;
    wait("of-one", false).await;
    say(&first, "xset q > /dev/null; echo again=$?\r");
    until(&mut first, "again=1").await;
    drop((first, one));
    assert!(list().contains("own-secret"));
    let _ = own.kill();
    let _ = own.wait();
}

#[tokio::test]
async fn a_server_without_windows_says_so_and_still_works() {
    let Some(server) = Server::start("X11Forwarding no") else {
        return;
    };
    let display = Display::new(|| async { Err(std::io::Error::other("never asked")) });
    let route = vec![server.host("key")];
    let ask = Person::default().ask();
    let connection = Connection::open(route, server.at("known_hosts"), Some(display), ask);
    let connection = Arc::new(connection.await.unwrap());
    let mut wire = connection.shell(SIZE).await.unwrap();
    until(&mut wire, "X11Forwarding yes").await;
    say(&wire, "echo $((6*7))\r");
    until(&mut wire, "42").await;
}

/// Waits for text in a stream.
async fn read_line(stream: &mut tokio::net::TcpStream) -> String {
    use tokio::io::AsyncReadExt;
    let mut got = vec![0; 64];
    let read = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut got));
    let count = read.await.expect("an answer").unwrap_or(0);
    String::from_utf8_lossy(&got[..count]).into_owned()
}

fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

fn forward(port: u16) -> Forward {
    Forward {
        here: free_port(),
        remote: false,
        host: "localhost".into(),
        port,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_port_of_the_server_leads_here() {
    use tokio::io::AsyncWriteExt;
    let Some(server) = Server::start("") else {
        return;
    };
    let person = Person::default();
    let connection = server.open(vec![server.host("key")], &person).await;
    let connection = connection.unwrap();
    let place = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let forward = Forward {
        remote: true,
        ..forward(place.local_addr().unwrap().port())
    };
    let there = ("127.0.0.1", forward.here);
    // Closing the port ends what goes through it, and it can be opened again.
    for _ in 0..3 {
        let tunnel = Tunnel::open(&connection, &forward, |e| panic!("{e}")).await;
        let tunnel = tunnel.unwrap();
        let again = Tunnel::open(&connection, &forward, |_| ()).await;
        let again = again.err().map(|e| e.kind());
        assert_eq!(again, Some(std::io::ErrorKind::AddrInUse));
        let mut one = tokio::net::TcpStream::connect(there).await.unwrap();
        let mut other = place.accept().await.unwrap().0;
        one.write_all(b"hello").await.unwrap();
        assert_eq!(read_line(&mut other).await, "hello");
        other.write_all(b"goodbye").await.unwrap();
        assert_eq!(read_line(&mut one).await, "goodbye");
        drop(tunnel);
        assert_eq!(read_line(&mut one).await, "");
        assert_eq!(read_line(&mut other).await, "");
        let closed = async {
            while tokio::net::TcpStream::connect(there).await.is_ok() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        let closed = tokio::time::timeout(Duration::from_secs(10), closed).await;
        closed.expect("the server stops listening");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_port_of_the_server_that_does_not_work_says_so() {
    let Some(server) = Server::start("") else {
        return;
    };
    let person = Person::default();
    let connection = server.open(vec![server.host("key")], &person).await;
    let connection = connection.unwrap();
    let (say, mut said) = tokio::sync::mpsc::unbounded_channel();
    let nowhere = Forward {
        remote: true,
        ..forward(free_port())
    };
    let refused = move |e: Error| say.send(e.to_string()).unwrap();
    let _tunnel = Tunnel::open(&connection, &nowhere, refused).await.unwrap();
    let there = ("127.0.0.1", nowhere.here);
    let mut program = tokio::net::TcpStream::connect(there).await.unwrap();
    assert_eq!(read_line(&mut program).await, "");
    println!("{}", said.recv().await.unwrap());
    // The server can't fill the window with reports.
    let mut program = tokio::net::TcpStream::connect(there).await.unwrap();
    assert_eq!(read_line(&mut program).await, "");
    assert!(said.try_recv().is_err());

    // With IPv6, the server listens on both addresses, and one that is free is enough for it.
    let used = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = used.local_addr().unwrap().port();
    let _used_too = TcpListener::bind(("::1", port));
    let taken = Forward {
        here: port,
        ..nowhere.clone()
    };
    let taken = Tunnel::open(&connection, &taken, |_| ()).await;
    println!("{}", taken.err().expect("the port is in use"));

    let weak = Arc::downgrade(&connection);
    drop(connection);
    let ended = async {
        while weak.upgrade().is_some() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let ended = tokio::time::timeout(Duration::from_secs(10), ended).await;
    ended.expect("a port does not keep the connection");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_port_here_leads_through_the_server() {
    use tokio::io::AsyncWriteExt;
    let Some(server) = Server::start("") else {
        return;
    };
    let person = Person::default();
    let connection = server.open(vec![server.host("key")], &person).await;
    let connection = connection.unwrap();
    let place = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let forward = forward(place.local_addr().unwrap().port());
    let tunnel = Tunnel::open(&connection, &forward, |e| panic!("{e}")).await;
    let tunnel = tunnel.unwrap();
    let here = ("127.0.0.1", forward.here);
    let mut one = tokio::net::TcpStream::connect(here).await.unwrap();
    let mut other = place.accept().await.unwrap().0;
    one.write_all(b"hello").await.unwrap();
    assert_eq!(read_line(&mut other).await, "hello");
    // Saying no more in one direction leaves the other one open.
    one.shutdown().await.unwrap();
    assert_eq!(read_line(&mut other).await, "");
    other.write_all(b"goodbye").await.unwrap();
    assert_eq!(read_line(&mut one).await, "goodbye");

    let taken = Tunnel::open(&connection, &forward, |_| ()).await;
    let taken = taken.err().map(|e| e.kind());
    assert_eq!(taken, Some(std::io::ErrorKind::AddrInUse));

    drop(tunnel);
    // Also a program that the server is only just answering ends with its port.
    for _ in 0..20 {
        let forward = Forward {
            here: free_port(),
            ..forward.clone()
        };
        let here = ("127.0.0.1", forward.here);
        let tunnel = Tunnel::open(&connection, &forward, |e| panic!("{e}")).await;
        let mut two = tokio::net::TcpStream::connect(here).await.unwrap();
        let mut far = place.accept().await.unwrap().0;
        drop(tunnel);
        assert_eq!(read_line(&mut two).await, "", "closing the port ends it");
        assert_eq!(read_line(&mut far).await, "");
        assert!(tokio::net::TcpStream::connect(here).await.is_err());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_port_that_leads_nowhere_says_so_and_does_not_keep_the_connection() {
    let Some(server) = Server::start("") else {
        return;
    };
    let person = Person::default();
    let connection = server.open(vec![server.host("key")], &person).await;
    let connection = connection.unwrap();
    let (say, mut said) = tokio::sync::mpsc::unbounded_channel();
    let nowhere = forward(free_port());
    let refused = move |e: Error| say.send(e.to_string()).unwrap();
    let _tunnel = Tunnel::open(&connection, &nowhere, refused).await.unwrap();
    let here = ("127.0.0.1", nowhere.here);
    let mut program = tokio::net::TcpStream::connect(here).await.unwrap();
    assert_eq!(read_line(&mut program).await, "");
    println!("{}", said.recv().await.unwrap());
    let weak = Arc::downgrade(&connection);
    drop(connection);
    assert!(weak.upgrade().is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_that_stops_reading_does_not_hold_up_the_terminal() {
    use tokio::io::AsyncWriteExt;
    let Some(server) = Server::start("") else {
        return;
    };
    let person = Person::default();
    let connection = server.open(vec![server.host("key")], &person).await;
    let connection = connection.unwrap();
    let place = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let forward = forward(place.local_addr().unwrap().port());
    let tunnel = Tunnel::open(&connection, &forward, |_| ()).await;
    let _tunnel = tunnel.unwrap();
    let here = ("127.0.0.1", forward.here);
    let _stuck = tokio::net::TcpStream::connect(here).await.unwrap();
    let mut far = place.accept().await.unwrap().0;
    let flood = tokio::spawn(async move { while far.write_all(&[7; 65536]).await.is_ok() {} });
    tokio::time::sleep(Duration::from_secs(2)).await;
    let mut wire = connection.shell(SIZE).await.unwrap();
    say(&wire, "echo $((6*7))\r");
    until(&mut wire, "42").await;
    flood.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_browser_goes_anywhere_through_the_server() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let Some(server) = Server::start("") else {
        return;
    };
    let person = Person::default();
    let connection = server.open(vec![server.host("key")], &person).await;
    let connection = connection.unwrap();
    let forward = Forward::parse(&free_port().to_string(), "socks").unwrap();
    let tunnel = Tunnel::open(&connection, &forward, |e| panic!("{e}")).await;
    let _tunnel = tunnel.unwrap();
    let place = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ask = |command: u8, port: u16| {
        let mut words = vec![5, 1, 0, 5, command, 0, 3, 9];
        words.extend(b"localhost");
        words.extend(port.to_be_bytes());
        words
    };
    let visit = |words: Vec<u8>| async move {
        let here = ("127.0.0.1", forward.here);
        let mut one = tokio::net::TcpStream::connect(here).await.unwrap();
        one.write_all(&words).await.unwrap();
        let mut said = [0; 12];
        one.read_exact(&mut said).await.map(|_| (said[3], one))
    };
    let port = place.local_addr().unwrap().port();
    let (code, mut one) = visit(ask(1, port)).await.unwrap();
    assert_eq!(code, 0);
    let mut far = place.accept().await.unwrap().0;
    one.write_all(b"hello").await.unwrap();
    assert_eq!(read_line(&mut far).await, "hello");
    assert_eq!(
        visit(ask(1, free_port())).await.unwrap().0,
        4,
        "nobody there"
    );
    assert_eq!(
        visit(ask(2, port)).await.unwrap().0,
        7,
        "listening is refused"
    );
    assert!(visit(b"GET / HTTP/1.1\r\n\r\n".to_vec()).await.is_err());
}

#[tokio::test]
async fn a_certificate_beside_the_key_signs_in() {
    let dir = tempfile::tempdir().unwrap();
    let ca = dir.path().join("ca");
    keygen(&ca, "ed25519", "");
    let trust = format!("TrustedUserCAKeys {}.pub", ca.display());
    let Some(server) = Server::start(&trust) else {
        return;
    };
    for kind in ["ed25519", "rsa"] {
        let name = format!("signed_{kind}");
        keygen(&server.at(&name), kind, "");
        let sign = |valid: &str| {
            let status = Command::new("ssh-keygen")
                .args(["-q", "-I", "me", "-n", &me(), "-V", valid, "-s"])
                .arg(&ca)
                .arg(server.at(&format!("{name}.pub")))
                .status();
            assert!(status.unwrap().success());
        };
        let open = async || {
            let person = Person::default();
            server.open(vec![server.host(&name)], &person).await
        };
        assert!(open().await.is_err(), "the key alone is not known");
        sign("-2d:-1d");
        assert!(open().await.is_err(), "it has run out");
        sign("-1h:+1h");
        open().await.unwrap();
    }
}

#[tokio::test]
async fn outdated_encryption_needs_to_be_allowed() {
    for old in [
        "KexAlgorithms diffie-hellman-group14-sha1",
        "HostKeyAlgorithms ssh-rsa\nPubkeyAcceptedAlgorithms ssh-rsa",
        "Ciphers aes128-cbc\nMACs hmac-sha1",
    ] {
        let Some(server) = Server::start(old) else {
            return;
        };
        let person = Person::default();
        let mut host = server.host("rsa");
        assert!(server.open(vec![host.clone()], &person).await.is_err());
        host.outdated = true;
        let connection = server.open(vec![host], &person).await;
        let connection = connection.unwrap_or_else(|e| panic!("{old}: {e}"));
        assert_eq!(connection.script("echo hi").await.unwrap(), "hi\n");
    }
}

/// What one tab of a server has open: its terminal, its files, and a look at its folder.
struct Tab {
    wire: Wire,
    number: u64,
    files: Files,
    finder: Finder,
}

impl Tab {
    /// `inside` stands in for what runs a command in a container.
    async fn open(connection: &Arc<Connection>, inside: Option<&str>) -> Result<Tab, Error> {
        let (wire, number) = connection.terminal(Some("/bin/sh"), SIZE).await?;
        let files = match inside {
            Some(inside) => connection.files_in(inside).await?,
            None => connection.files().await?,
        };
        let finder = connection.finder(number);
        finder.find().await?;
        Ok(Tab {
            wire,
            number,
            files,
            finder,
        })
    }

    /// Goes to a folder, and returns where its terminal is found.
    async fn goes_to(&self, folder: &str) -> Result<Option<RemotePath>, Error> {
        say(&self.wire, &format!("cd {folder}\r"));
        tokio::time::sleep(Duration::from_millis(300)).await;
        Ok(self.finder.find().await?.and_then(|front| front.folder))
    }
}

#[tokio::test]
async fn many_tabs_share_one_connection() {
    use tty_core::usage::{ANSWERED, ASK_USAGE, WATCH};
    // As many as OpenSSH allows by itself.
    let Some(server) = Server::start("MaxSessions 10") else {
        return;
    };
    let person = Person::who_types(&[]);
    let connection = server.open(vec![server.host("key")], &person).await;
    let connection = connection.unwrap();
    let mut tabs = Vec::new();
    for (at, inside) in [None, Some("env"), None, Some("env"), None, Some("env A=b")]
        .into_iter()
        .enumerate()
    {
        let tab = Tab::open(&connection, inside).await;
        tabs.push(tab.unwrap_or_else(|e| panic!("tab {}: {e}", at + 1)));
        // The tab in front is the one that is watched.
        let mut watch = connection.watch(None, WATCH).await.unwrap();
        watch.ask(ASK_USAGE, ANSWERED).await.unwrap();
    }
    let root = RemotePath::absolute("/").unwrap();
    for folder in ["/usr", "/etc"] {
        for tab in &tabs {
            let found = tab.goes_to(folder).await.unwrap();
            assert_eq!(found, RemotePath::absolute(folder), "tab {}", tab.number);
            assert!(!tab.files.list(&root).await.unwrap().is_empty());
        }
    }
    assert_eq!(connection.script("echo hi").await.unwrap(), "hi\n");
}

#[tokio::test]
async fn what_only_helps_gives_way_and_comes_back() {
    use tty_core::usage::{ANSWERED, ASK_USAGE, WATCH};
    let Some(server) = Server::start("MaxSessions 4") else {
        return;
    };
    let person = Person::who_types(&[]);
    let connection = server.open(vec![server.host("key")], &person).await;
    let connection = connection.unwrap();
    let first = Tab::open(&connection, None).await.unwrap();
    let mut watch = connection.watch(None, WATCH).await.unwrap();
    watch.ask(ASK_USAGE, ANSWERED).await.unwrap();

    // Terminal, files, shell and watch are all there may be. A second terminal ends the shell,
    // and looking for a folder then ends the watch.
    let (second, number) = connection.terminal(Some("/bin/sh"), SIZE).await.unwrap();
    watch.ask(ASK_USAGE, ANSWERED).await.unwrap();
    let found = first.goes_to("/usr").await.unwrap();
    assert_eq!(found, RemotePath::absolute("/usr"));
    let asked = watch.ask(ASK_USAGE, ANSWERED).await;
    assert!(asked.is_err_and(|e| e.is_no_room()));

    // With a third one, files still open, but there is no room for the rest.
    let third = connection.terminal(Some("/bin/sh"), SIZE).await.unwrap().0;
    connection.files().await.unwrap();
    assert!(first.finder.find().await.is_err_and(|e| e.is_no_room()));
    let watch = connection.watch(None, WATCH).await;
    assert!(watch.is_err_and(|e| e.is_no_room()));

    // Once terminals have closed, all of it works again.
    drop((second, third));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(connection.finder(number).find().await.unwrap().is_none());
    let found = first.goes_to("/etc").await.unwrap();
    assert_eq!(found, RemotePath::absolute("/etc"));
    let mut watch = connection.watch(None, WATCH).await.unwrap();
    watch.ask(ASK_USAGE, ANSWERED).await.unwrap();
}

#[tokio::test]
async fn what_nobody_waits_for_is_not_left_open() {
    let Some(server) = Server::start("MaxSessions 2") else {
        return;
    };
    let person = Person::who_types(&[]);
    let connection = server.open(vec![server.host("key")], &person).await;
    let connection = connection.unwrap();
    for _ in 0..4 {
        // Given up while it is on its way.
        let mut opening = Box::pin(connection.watch(None, "read -r x"));
        let waker = &mut std::task::Context::from_waker(std::task::Waker::noop());
        assert!(opening.as_mut().poll(waker).is_pending());
        drop(opening);
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(connection.script("echo hi").await.unwrap(), "hi\n");
}
