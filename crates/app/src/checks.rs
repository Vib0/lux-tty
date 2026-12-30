//! Which hosts answer, and what runs on those the user chose, without anyone connecting first.
//!
//! It goes easy on the network and never asks the user anything: what it can't find out stays open.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};
use tty_lang::{later, t, tf};

use tokio::task::AbortHandle;
use tokio::time::{sleep, timeout};
use tty_core::setup::lacks_key;
use tty_core::{Host, HostId, LOOK, Protocol, TreeRow, read_look};
use tty_safe::AccountId;
use tty_ssh::{Ask, Connection, Error, Knock, knock};

use crate::guests::summary;
use crate::state::Window;

/// How many hosts are asked at once, and the least time each of them takes up a place. Faster could
/// pass for a port scan.
const AT_ONCE: usize = 4;
const PACE: Duration = Duration::from_millis(500);
/// An answer that is older is asked for again when the window comes to the front.
const GOOD_FOR: Duration = Duration::from_secs(15 * 60);
/// For signing in and looking.
const LONGEST: Duration = Duration::from_secs(90);

const NEW_KEY: &str = later("Unknown host key. Connect once first");
const WANTS_MORE: &str = later("Prompted for input. Assign an identity");
const WANTS_ELSE: &str = later("Needs more than the stored password");
const ELSEWHERE: &str = later("Needs an interactive sign-in");
const NO_KEY: &str = later("Key file not found");
const WRONG: &str = later("Stored password rejected");

/// What came up while a connection had nobody to ask.
#[derive(Default)]
struct Quiet {
    question: OnceLock<&'static str>,
    /// Whose password the last server on the way was given.
    given: Mutex<Option<AccountId>>,
    /// The key file of the last server on the way is not there.
    no_key: AtomicBool,
}

impl Quiet {
    /// The question it ended at, as a reason.
    fn question(&self) -> Option<&'static str> {
        let question = self.question.get().copied()?;
        Some(match self.given() {
            Some(_) if question == WANTS_MORE => WANTS_ELSE,
            _ => question,
        })
    }

    fn given(&self) -> Option<AccountId> {
        *self.given.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The account whose password may be what `error` is about. It was given to the server that did
    /// not let anyone in.
    fn doubted(&self, error: &Error) -> Option<AccountId> {
        // These come before a password is sent, or without one.
        let before = matches!(
            error,
            Error::Unreachable { .. }
                | Error::Tunnel { .. }
                | Error::HostKeyChanged { .. }
                | Error::HostKeyRevoked { .. }
                | Error::KeyFile { .. }
        );
        self.given()
            .filter(|_| !before && self.question() != Some(NEW_KEY))
    }
}

#[derive(Default)]
pub struct Checks {
    seen: BTreeMap<HostId, Seen>,
    waiting: VecDeque<HostId>,
    busy: BTreeSet<HostId>,
    /// Hosts that were signed in to since the start, or tried. Once is enough.
    looked: BTreeSet<HostId>,
    /// The accounts whose passwords are being sent, by host.
    trying: BTreeMap<HostId, Vec<AccountId>>,
    /// The looks under way.
    looks: BTreeMap<HostId, AbortHandle>,
    /// Accounts whose password a server did not take. No other one gets it before it is changed:
    /// a few wrong tries can lock an account everywhere.
    doubted: Vec<AccountId>,
    /// Why there was nothing to see on some of them.
    trouble: BTreeMap<HostId, String>,
    /// The host whose next look was just switched on, so its result is said.
    loud: Option<HostId>,
}

impl Checks {
    /// Signing in to this host is up to someone else until the next start.
    pub fn leave_out(&mut self, id: HostId) {
        self.looked.insert(id);
    }
}

struct Seen {
    door: (String, u16),
    at: Instant,
    news: Knock,
}

impl Window {
    /// Asks the hosts that show in the list whether they are there, unless that is known, and looks
    /// at the chosen ones once.
    pub fn check_hosts(&mut self) {
        // Example pictures have no hosts to ask.
        if self.paths.is_none() {
            return;
        }
        let chosen = self.library.hosts().iter().filter(|h| self.may_look(h));
        let mut wanted: Vec<HostId> = chosen.map(|h| h.id).collect();
        if self.settings.check_hosts {
            let rows = self.library.tree("").into_iter();
            wanted.extend(rows.filter_map(|row| match row {
                TreeRow::Host { id, .. } => Some(id),
                TreeRow::Folder { .. } => None,
            }));
        }
        for id in wanted {
            if !self.checks.waiting.contains(&id) && !self.checks.busy.contains(&id) {
                self.checks.waiting.push_back(id);
            }
        }
        self.check_next();
    }

    fn check_next(&mut self) {
        let mut held = Vec::new();
        while self.checks.busy.len() < AT_ONCE {
            let Some(id) = self.checks.waiting.pop_front() else {
                break;
            };
            let Some(host) = self.library.host(id).cloned() else {
                continue;
            };
            let accounts = self.accounts_to(&host);
            if self.may_look(&host) {
                // One after the other, so that a wrong password is sent once and not four times.
                let trying = self.checks.trying.values().flatten();
                if trying.into_iter().any(|a| accounts.contains(a)) {
                    held.push(id);
                } else {
                    self.look_by_itself(host, accounts);
                }
            } else if self.settings.check_hosts
                && self.seen(&host).is_none_or(|s| s.at.elapsed() > GOOD_FOR)
                && let Some(door) = self.library.door(&host)
            {
                self.knock_at(id, door);
            }
        }
        // What they wait for comes back here when it is done.
        for id in held.into_iter().rev() {
            self.checks.waiting.push_front(id);
        }
    }

    fn knock_at(&mut self, id: HostId, door: (String, u16)) {
        self.checks.busy.insert(id);
        let at = door.clone();
        let work = async move { tokio::join!(knock(&at.0, at.1), sleep(PACE)).0 };
        self.link.run(work, move |s, news, _| {
            s.checks.busy.remove(&id);
            s.note(id, door, news);
            s.check_next();
        });
    }

    fn note(&mut self, id: HostId, door: (String, u16), news: Knock) {
        let at = Instant::now();
        self.checks.seen.insert(id, Seen { door, at, news });
    }

    /// Learns from a connection the user made.
    pub fn heard_from(&mut self, host: &Host, result: Result<(), &Error>) {
        let news = match result {
            Ok(())
            | Err(
                Error::Refused { .. } | Error::HostKeyChanged { .. } | Error::HostKeyRevoked { .. },
            ) => Knock::Open,
            Err(Error::Unreachable { reason, .. }) => Knock::Closed(reason.clone()),
            Err(_) => return,
        };
        if let Some(door) = self.library.door(host) {
            self.note(host.id, door, news);
        }
    }

    /// What is known, unless the host is somewhere else now.
    fn seen(&self, host: &Host) -> Option<&Seen> {
        let seen = self.checks.seen.get(&host.id)?;
        (self.library.door(host).as_ref() == Some(&seen.door)).then_some(seen)
    }

    /// Whether a host answers, as far as that is known and wanted.
    pub fn answers(&self, host: &Host) -> Option<bool> {
        match self.seen(host).filter(|_| self.settings.check_hosts)?.news {
            Knock::Open => Some(true),
            Knock::Closed(_) => Some(false),
            Knock::Unclear(_) => None,
        }
    }

    /// The same in words, and why there was nothing to see on it.
    pub fn about_check(&self, host: &Host) -> Option<String> {
        let trouble = self.checks.trouble.get(&host.id);
        let trouble = trouble.filter(|_| !host.undetected);
        let trouble = trouble.map(|why| tf!("Auto check skipped. {why}", why));
        let waits = host.look_at_start && !host.undetected;
        let waits = waits && !self.checks.looked.contains(&host.id);
        let trouble = trouble.or_else(|| match () {
            () if !waits => None,
            () if self.waits_for_safe(host) => Some(t("Checked after safe unlock").into()),
            () if self.has_doubted(host) => {
                Some(t("Auto check skipped: identity failed on another host").into())
            }
            () => None,
        });
        let seen = self.seen(host).filter(|_| self.settings.check_hosts);
        let seen = seen.map(|seen| {
            let when = ago(seen.at.elapsed());
            match &seen.news {
                Knock::Open => tf!("Online {when}", when),
                Knock::Closed(why) => tf!("Unreachable {when}: {why}", when, why),
                Knock::Unclear(why) => tf!("Check failed {when}: {why}", when, why),
            }
        });
        let lines: Vec<String> = seen.into_iter().chain(trouble).collect();
        (!lines.is_empty()).then(|| lines.join("\n"))
    }

    // Looking at the chosen ones

    /// Whether to sign in to a host by itself now: it was chosen, and no password is missing.
    fn may_look(&self, host: &Host) -> bool {
        host.look_at_start
            && !host.undetected
            && host.protocol == Protocol::Ssh
            && !self.checks.looked.contains(&host.id)
            && !self.waits_for_safe(host)
            && !self.has_doubted(host)
    }

    fn has_doubted(&self, host: &Host) -> bool {
        let accounts = self.accounts_to(host);
        accounts.iter().any(|a| self.checks.doubted.contains(a))
    }

    /// Whether the locked safe has a password for a host or one on the way to it, or may have:
    /// of a jump host that is not in the list, only the open safe knows.
    fn waits_for_safe(&self, host: &Host) -> bool {
        if !self.safe.exists() || self.safe.is_open() {
            return false;
        }
        let route = self.library.route(host).unwrap_or_default();
        route.iter().any(|h| h.safe || self.may_have_account(h.id))
    }

    /// For connections nobody waits at. They get what the open safe has, and end at a question.
    fn quiet_asker(&self) -> (impl Fn(Ask) + Send + Sync + 'static + use<>, Arc<Quiet>) {
        let app = self.link.app.clone();
        let quiet = Arc::new(Quiet::default());
        let noted = quiet.clone();
        let ask = move |ask: Ask| {
            // Without its key, the stored password is for the user to try: a server that wants the key
            // would refuse it. An agent may still have the key.
            let ask = match ask {
                Ask::Account { host, answer } => {
                    let no_key = lacks_key(&host);
                    noted.no_key.store(no_key, Ordering::Relaxed);
                    if no_key {
                        *noted.given.lock().unwrap_or_else(PoisonError::into_inner) = None;
                        let _ = answer.send(None);
                        return;
                    }
                    Ask::Account { host, answer }
                }
                ask => ask,
            };
            // Letting go of the question ends the connection.
            let _ = match &ask {
                Ask::NewHost { .. } => noted.question.set(NEW_KEY),
                Ask::Secrets { .. } if ask.is_after_saved() => noted.question.set(WRONG),
                Ask::Secrets { .. } if noted.no_key.load(Ordering::Relaxed) => {
                    noted.question.set(NO_KEY)
                }
                Ask::Secrets { .. } => noted.question.set(WANTS_MORE),
                Ask::Notice { .. } => noted.question.set(ELSEWHERE),
                Ask::NoticeNow(_) => Ok(()),
                Ask::Account { .. } => {
                    let noted = noted.clone();
                    app.update(move |s, _| {
                        let given = s.give_account(ask);
                        *noted.given.lock().unwrap_or_else(PoisonError::into_inner) = given;
                    });
                    return;
                }
            };
        };
        (ask, quiet)
    }

    pub fn toggle_look(&mut self, id: HostId) {
        let Some(host) = self.library.host_mut(id) else {
            return;
        };
        host.look_at_start = !host.look_at_start;
        let (on, host) = (host.look_at_start, host.clone());
        self.checks.looked.remove(&id);
        self.checks.trouble.remove(&id);
        self.checks.loud = on.then_some(id);
        if on {
            // Asked for by the user, so its password gets one more try.
            let accounts = self.accounts_to(&host);
            self.checks.doubted.retain(|a| !accounts.contains(a));
        }
        if on && self.waits_for_safe(&host) {
            let title = host.title();
            self.say(tf!("{title} is checked after safe unlock", title));
        }
        self.save_library();
    }

    /// The accounts whose passwords are sent on the way to a host.
    fn accounts_to(&self, host: &Host) -> Vec<AccountId> {
        let route = self.library.route(host).unwrap_or_default();
        route.iter().filter_map(|h| self.account_of(h)).collect()
    }

    /// An account has another password now, which may be the right one.
    pub fn trust_password(&mut self, id: AccountId) {
        self.checks.doubted.retain(|doubted| *doubted != id);
        self.check_hosts();
    }

    /// Signs in with what is at hand, looks, and leaves again.
    fn look_by_itself(&mut self, host: Host, accounts: Vec<AccountId>) {
        let id = host.id;
        self.checks.busy.insert(id);
        self.checks.trying.insert(id, accounts);
        self.checks.looked.insert(id);
        self.checks.trouble.remove(&id);
        let shared = self.shared_connection(&host);
        let route = self.library.route(&host);
        let known_hosts = self.known_hosts_file.clone();
        let (ask, quiet) = self.quiet_asker();
        let inside = Arc::new(AtomicBool::new(false));
        let came_in = inside.clone();
        let work = async move {
            let look = async {
                let connection = match shared {
                    Some(connection) => connection,
                    None => {
                        let route = route.map_err(Error::Files)?;
                        let known_hosts = known_hosts.ok_or(Error::Cancelled)?;
                        Arc::new(Connection::open(route, known_hosts, None, ask).await?)
                    }
                };
                came_in.store(true, Ordering::Relaxed);
                connection.script(LOOK).await
            };
            let late = |_| Err(Error::Files(t("Timed out").into()));
            timeout(LONGEST, look).await.unwrap_or_else(late)
        };
        let task = self.link.run(work, move |s, result, _| {
            s.checks.busy.remove(&id);
            s.checks.trying.remove(&id);
            s.checks.looks.remove(&id);
            let title = host.title();
            let inside = inside.load(Ordering::Relaxed);
            let heard = match quiet.question() {
                // It got as far as that.
                Some(_) => Ok(()),
                None if inside => Ok(()),
                None => result.as_ref().map(|_| ()),
            };
            s.heard_from(&host, heard);
            let error = result.as_ref().err().filter(|_| !inside);
            let doubted = error.and_then(|e| quiet.doubted(e));
            s.checks.doubted.extend(doubted);
            let news = match result.map(|text| read_look(&text)) {
                Ok(Some(found)) => {
                    let news = summary(title, &found);
                    s.keep_found(&host, found, &[]);
                    Ok(news)
                }
                Ok(None) => Err(t("No container or VM list").to_owned()),
                Err(e) => Err(quiet
                    .question()
                    .map_or_else(|| e.to_string(), |q| t(q).to_owned())),
            };
            let loud = s.checks.loud.take_if(|loud| *loud == id).is_some();
            match news {
                Ok(news) if loud => s.say(news),
                Ok(_) => {}
                // The same wrong password at every start could lock the account.
                Err(why) if doubted.is_some() => s.stop_looking(&host, &why),
                Err(why) => {
                    if loud {
                        s.say(tf!("Check of {title} failed. {why}", title, why));
                    }
                    s.checks.trouble.insert(id, why);
                }
            }
            s.check_next();
        });
        self.checks.looks.insert(id, task);
    }

    /// Ends what is under way at these hosts, before it asks them anything.
    pub fn stop_own_looks(&mut self, hosts: &BTreeSet<HostId>) {
        let mut stopped = false;
        for id in hosts {
            if let Some(task) = self.checks.looks.remove(id) {
                task.abort();
                self.checks.busy.remove(id);
                self.checks.trying.remove(id);
                stopped = true;
            }
        }
        if stopped {
            // Others may have waited for them.
            self.check_next();
        }
    }

    fn stop_looking(&mut self, host: &Host, why: &str) {
        let title = host.title();
        let news = tf!("Auto check of {title} disabled. {why}", title, why);
        let why = tf!("{why}. Auto check disabled", why);
        self.checks.trouble.insert(host.id, why);
        // When another window changed the list just now, it is read again and the change is lost.
        for _ in 0..3 {
            match self.library.host_mut(host.id) {
                Some(listed) if listed.address == host.address => listed.look_at_start = false,
                _ => return,
            }
            if self.save_library() {
                return self.say(news);
            }
        }
    }
}

fn ago(time: Duration) -> String {
    match time.as_secs() / 60 {
        0 => t("just now").into(),
        1 => t("a minute ago").into(),
        n @ 2..60 => tf!("{n} minutes ago", n),
        n if n < 120 => t("an hour ago").into(),
        n => tf!("{n} hours ago", n = n / 60),
    }
}

#[cfg(test)]
mod tests {
    use rune::{App, AppSpec};
    use tokio::sync::oneshot::{self, error::TryRecvError};
    use tty_core::NAME;
    use tty_ssh::Said;

    use super::*;
    use crate::state::Link;

    #[test]
    fn a_host_that_is_not_to_be_looked_at_is_left_alone_at_the_start() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let spec = AppSpec::without_init(NAME, (400.0, 300.0), crate::view::view);
        let app = App::new(spec);
        let link = Link {
            app: app.handle(),
            runtime: threads.handle().clone(),
        };
        let mut window = Window::new(link, None);
        let id = window.library.put(Host {
            address: "one.invalid".into(),
            look_at_start: true,
            undetected: true,
            ..Host::default()
        });
        let begins = |window: &mut Window| {
            window.checks.waiting.push_back(id);
            window.check_next();
            window.checks.looks.contains_key(&id)
        };
        assert!(!begins(&mut window));
        window.library.host_mut(id).unwrap().undetected = false;
        assert!(begins(&mut window));
        // One under way ends, and no result comes of it.
        window.library.host_mut(id).unwrap().undetected = true;
        window.settle_undetected();
        let checks = &window.checks;
        assert!(checks.looks.is_empty() && checks.busy.is_empty() && checks.trying.is_empty());
    }

    #[test]
    fn a_check_keeps_the_password_when_the_key_file_is_gone() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let spec = AppSpec::without_init(NAME, (400.0, 300.0), crate::view::view);
        let app = App::new(spec);
        let link = Link {
            app: app.handle(),
            runtime: threads.handle().clone(),
        };
        let window = Window::new(link, None);
        let (ask, quiet) = window.quiet_asker();
        let (answer, mut answered) = oneshot::channel();
        let host = Box::new(Host {
            address: "one.invalid".into(),
            key_file: "/no/such/key".into(),
            ..Host::default()
        });
        // Answered at once, without the safe.
        ask(Ask::Account { host, answer });
        assert!(matches!(answered.try_recv(), Ok(None)));
        let (answer, _answered) = oneshot::channel();
        ask(Ask::Secrets {
            title: String::new(),
            note: String::new(),
            said: None,
            fields: Vec::new(),
            account: None,
            answer,
        });
        assert_eq!(quiet.question(), Some(NO_KEY));
        assert_eq!(quiet.given(), None);
    }

    #[test]
    fn a_check_ends_where_a_server_wants_a_sign_in_elsewhere() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let spec = AppSpec::without_init(NAME, (400.0, 300.0), crate::view::view);
        let app = App::new(spec);
        let link = Link {
            app: app.handle(),
            runtime: threads.handle().clone(),
        };
        let window = Window::new(link, None);
        let (ask, quiet) = window.quiet_asker();
        let (answer, mut cancelled) = oneshot::channel();
        ask(Ask::Notice {
            title: "Sign in to one".into(),
            said: Said {
                host: "one.example".into(),
                text: "https://login.example.com/".into(),
            },
            answer,
        });
        assert_eq!(cancelled.try_recv(), Err(TryRecvError::Closed));
        assert_eq!(quiet.question(), Some(ELSEWHERE));
        assert!(window.questions.is_empty());
    }
}
