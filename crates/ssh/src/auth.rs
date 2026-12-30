//! Signing in: the agent, key files, then whatever the server asks.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tty_lang::{later, t, tf};

use russh::client::{AuthResult, Handle, KeyboardInteractiveAuthResponse as Reply};
use russh::keys::agent::AgentIdentity;
use russh::keys::agent::client::{AgentClient, AgentStream};
use russh::keys::{
    Certificate, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey, load_secret_key,
};
use russh::{MethodKind, MethodSet};
use tokio::sync::oneshot;
use tokio::time::{Instant, sleep, sleep_until};
use tty_core::setup::key_path;
use tty_core::{Host, hides_at_sign_in};
use zeroize::Zeroizing;

use crate::connection::Client;
use crate::{Ask, Error, Field, Said, Whose};

/// How often a password or passphrase may be wrong.
const TRIES: usize = 3;
pub const SAVED_WRONG: &str = later("Stored password rejected.");
pub const TYPED_WRONG: &str = later("Wrong password.");
/// A server that goes on asking never lets anyone in.
const MOST_QUESTIONS: usize = 50;
/// Text without a question can come for as long as someone signs in elsewhere, so it has no such
/// end. After this many messages, each answer waits for [`PAUSE`].
const MOST_AT_ONCE: usize = 50;
const PAUSE: Duration = Duration::from_secs(1);
/// Text without a question shows after this. A mere greeting is over by then.
const SHOW_AFTER: Duration = Duration::from_secs(1);
const ENDED: &str = later("The server ended the sign-in, or the connection was lost");
/// For a server that sends message after message with nothing in it.
const LONGEST_SILENCE: Duration = Duration::from_secs(15 * 60);
const SILENT: &str = later("The server asked and said nothing for 15 minutes");
/// How many different texts are kept, in how many bytes, and how many characters of each.
const MOST_TEXTS: usize = 6;
const MOST_TEXT: usize = 8 << 10;
const LONGEST_TEXT: usize = 4096;
/// Servers hang up after about six failures. The last one is left for a password.
const MOST_KEYS: usize = 5;

pub struct Login<'a> {
    pub handle: &'a mut Handle<Client>,
    pub user: String,
    /// Tried once. A wrong one sent again and again would lock the account.
    pub saved: Option<Zeroizing<String>>,
    /// The saved one was typed just now.
    pub typed: bool,
    /// Set once the saved one was sent.
    pub sent: Arc<AtomicBool>,
    pub host: &'a Host,
    pub ask: &'a (dyn Fn(Ask) + Send + Sync),
    /// Whether keys are tried. Not after a connection they used up.
    pub keys: bool,
    /// Keys that were left out after [`MOST_KEYS`].
    pub untried: usize,
    /// How many were refused on this connection.
    pub refused: usize,
    /// What to say with the first question, after a connection that ended with a wrong password.
    pub note: &'static str,
    /// A text of the server was shown on this connection while waiting.
    pub told: bool,
    /// The host's key file, if the server takes keys and it is not there. The other ways to sign in
    /// are left.
    pub missing: Option<PathBuf>,
    /// A password was sent or asked for.
    pub answered: bool,
}

pub enum Outcome {
    SignedIn,
    /// The server hung up, and refused keys had used up tries. It has other ways to sign in, for a
    /// new connection without the keys.
    UsedUp {
        untried: usize,
        note: &'static str,
    },
}

/// What is left to do after one attempt.
enum Step {
    Done,
    /// Accepted, and the server wants something more.
    More(MethodSet),
    No,
    /// The server hung up. With what to say about a password it got.
    HungUp(&'static str),
}

impl From<AuthResult> for Step {
    fn from(result: AuthResult) -> Step {
        match result {
            AuthResult::Success => Step::Done,
            AuthResult::Failure {
                remaining_methods,
                partial_success: true,
            } => Step::More(remaining_methods),
            // What russh makes of a connection that ended.
            AuthResult::Failure {
                remaining_methods, ..
            } if remaining_methods.is_empty() => Step::HungUp(""),
            AuthResult::Failure { .. } => Step::No,
        }
    }
}

/// Asks for text. Closing the question cancels.
pub async fn secrets(
    ask: &(dyn Fn(Ask) + Send + Sync),
    title: String,
    note: String,
    said: Option<Said>,
    fields: Vec<Field>,
    account: Option<Box<Whose>>,
) -> Result<Vec<Zeroizing<String>>, Error> {
    let (answer, answered) = oneshot::channel();
    let count = fields.len();
    ask(Ask::Secrets {
        title,
        note,
        said,
        fields,
        account,
        answer,
    });
    let answers = answered.await.map_err(|_| Error::Cancelled)?;
    if answers.len() == count {
        Ok(answers)
    } else {
        Err(Error::Cancelled)
    }
}

/// What a server wrote without a question to it.
#[derive(Default)]
struct Heard {
    texts: Vec<String>,
    /// How many messages there were.
    count: usize,
    /// Since when there was nothing else.
    since: Option<Instant>,
    /// Ends when the user closes the window that shows it.
    window: Option<oneshot::Receiver<()>>,
    /// When that last got something to show, and whether there is more by now.
    shown_at: Option<Instant>,
    stale: bool,
}

impl Heard {
    /// Keeps a text. False if there is nothing new in it.
    fn keep(&mut self, text: String) -> bool {
        if text.is_empty() || self.texts.contains(&text) {
            return false;
        }
        let size = |texts: &[String]| texts.iter().map(String::len).sum::<usize>();
        while self.texts.len() == MOST_TEXTS
            || !self.texts.is_empty() && size(&self.texts) + text.len() > MOST_TEXT
        {
            // An address is still needed after many reports of progress.
            let plain = self.texts.iter().position(|t| !t.contains("://"));
            self.texts.remove(plain.unwrap_or(0));
        }
        self.texts.push(text);
        true
    }

    /// Whether there was nothing to show for so long that nothing will come.
    fn is_silent(&self, now: Instant) -> bool {
        let since = self.since.filter(|_| self.window.is_none());
        since.is_some_and(|since| now - since > LONGEST_SILENCE)
    }
}

impl Login<'_> {
    pub async fn run(mut self) -> Result<Outcome, Error> {
        let mut methods = match self.handle.authenticate_none(&self.user).await? {
            AuthResult::Success => return Ok(Outcome::SignedIn),
            AuthResult::Failure {
                remaining_methods, ..
            } => remaining_methods,
        };
        let mut keys_tried = !self.keys;
        if keys_tried {
            self.missing = missing_key(self.host);
        }
        // Each round is one factor. A server that wants more than a few is not a real one.
        for round in 0..4 {
            let mut step = Step::No;
            // Whether only keys were tried on this connection, and all of them refused.
            let mut only_keys = false;
            if methods.contains(&MethodKind::PublicKey) && !keys_tried {
                keys_tried = true;
                step = self.keys().await?;
                let others = [MethodKind::KeyboardInteractive, MethodKind::Password];
                let others = others.iter().any(|m| methods.contains(m));
                only_keys = round == 0 && others && self.refused > 0;
            }
            if matches!(step, Step::No) && methods.contains(&MethodKind::KeyboardInteractive) {
                step = self.questions(only_keys).await?;
            }
            if matches!(step, Step::No) && methods.contains(&MethodKind::Password) {
                step = self.password(only_keys).await?;
            }
            match step {
                Step::Done => return Ok(Outcome::SignedIn),
                Step::More(next) => methods = next,
                Step::No => break,
                // Another connection would come with another address to sign in at.
                Step::HungUp(note) if only_keys && !self.told => {
                    return Ok(Outcome::UsedUp {
                        untried: self.untried,
                        note,
                    });
                }
                // A server that only takes keys.
                Step::HungUp(_) if round == 0 && self.refused > 0 => break,
                Step::HungUp(_) => return Err(Error::Ssh(russh::Error::Disconnect)),
            }
        }
        // Without this, nobody would know what the server wanted.
        let others = [MethodKind::KeyboardInteractive, MethodKind::Password];
        let only_key = !others.iter().any(|m| methods.contains(m));
        match self.missing.take() {
            Some(path) if only_key || !self.answered => Err(Error::KeyFile {
                path,
                reason: t("key file not found").into(),
            }),
            _ => Err(self.refused()),
        }
    }

    fn refused(&self) -> Error {
        Error::Refused {
            user: self.user.clone(),
            host: self.host.title().into(),
            untried: self.untried,
        }
    }

    fn title(&self) -> String {
        tf!("Sign in to {host}", host = self.host.title())
    }

    fn whose(&self) -> Option<Box<Whose>> {
        Some(Box::new(Whose {
            host: self.host.clone(),
            user: self.user.clone(),
        }))
    }

    /// Always SHA-2. A server that only takes SHA-1 refuses the key, as with OpenSSH, unless the
    /// host is marked for outdated encryption.
    async fn rsa_hash(&self) -> Result<Option<HashAlg>, Error> {
        let best = self.handle.best_supported_rsa_hash().await?.flatten();
        if best.is_none() && self.host.outdated {
            return Ok(None);
        }
        Ok(Some(best.unwrap_or(HashAlg::Sha256)))
    }

    async fn keys(&mut self) -> Result<Step, Error> {
        let chosen = (!self.host.key_file.is_empty()).then(|| key_path(&self.host.key_file));
        let only = chosen.as_deref().and_then(public_key_of);

        // One key can be in both agents and in a file, and is not worth two tries.
        let (mut tried, mut refused) = (Vec::new(), Vec::new());
        for mut agent in agents().await {
            let mut keys = agent.request_identities().await.unwrap_or_default();
            keys.retain(|k| match k {
                AgentIdentity::Certificate { certificate, .. } => is_usable(certificate),
                AgentIdentity::PublicKey { .. } => true,
            });
            if chosen.is_some() {
                keys.retain(|k| {
                    only.as_ref()
                        .is_some_and(|only| k.public_key().key_data() == only.key_data())
                });
            }
            // A server that wants certificates counts the bare keys as failed tries.
            keys.sort_by_key(|k| matches!(k, AgentIdentity::PublicKey { .. }));
            for key in keys {
                let bare = matches!(key, AgentIdentity::PublicKey { .. });
                let this = (bare, key.public_key().key_data().clone());
                if tried.contains(&this) {
                    continue;
                }
                tried.push(this.clone());
                if refused.len() >= MOST_KEYS {
                    self.untried += 1;
                    continue;
                }
                let rsa = match &key {
                    AgentIdentity::PublicKey { key, .. } => key.algorithm().is_rsa(),
                    AgentIdentity::Certificate { certificate, .. } => {
                        certificate.algorithm().is_rsa()
                    }
                };
                let hash = if rsa { self.rsa_hash().await? } else { None };
                let user = self.user.clone();
                let handle = &mut self.handle;
                let answer = match key {
                    AgentIdentity::PublicKey { key, .. } => {
                        let tried = handle.authenticate_publickey_with(user, key, hash, &mut agent);
                        tried.await
                    }
                    AgentIdentity::Certificate { certificate, .. } => {
                        let tried = handle.authenticate_certificate_with(
                            user,
                            certificate,
                            hash,
                            &mut agent,
                        );
                        tried.await
                    }
                };
                match answer.map(Step::from) {
                    Ok(Step::No) => {
                        self.refused += 1;
                        refused.push(this);
                    }
                    Ok(Step::HungUp(_)) => {
                        self.refused += 1;
                        return Ok(Step::HungUp(""));
                    }
                    Ok(step) => return Ok(step),
                    // It won't sign, such as for a locked key. The file may still do.
                    Err(_) => {}
                }
            }
        }

        self.missing = missing_key(self.host);
        if self.missing.is_some() {
            return Ok(Step::No);
        }
        if let Some(path) = chosen {
            return self.key_file(&path, true).await;
        }
        let Some(dir) = std::env::home_dir().map(|home| home.join(".ssh")) else {
            return Ok(Step::No);
        };
        let mut failed = refused.len();
        for name in ["id_ed25519", "id_ecdsa", "id_rsa"] {
            let path = dir.join(name);
            if path.exists() {
                let public = public_key_of(&path).map(|key| (true, key.key_data().clone()));
                if public.as_ref().is_some_and(|key| refused.contains(key)) {
                    continue;
                }
                // A certificate is tried first, and then its bare key.
                let tries = 1 + usize::from(certificate_of(&path).is_some());
                if failed + tries > MOST_KEYS {
                    self.untried += 1;
                    continue;
                }
                failed += tries;
                match self.key_file(&path, false).await? {
                    Step::No => self.refused += 1,
                    Step::HungUp(_) => {
                        self.refused += 1;
                        return Ok(Step::HungUp(""));
                    }
                    step => return Ok(step),
                }
            }
        }
        Ok(Step::No)
    }

    /// Tries a key file. One the user did not choose is skipped when it can't be read.
    async fn key_file(&mut self, path: &Path, chosen: bool) -> Result<Step, Error> {
        let certificate = certificate_of(path);
        let key = match load_secret_key(path, None) {
            Ok(key) if !key.is_encrypted() => key,
            Ok(_) | Err(russh::keys::Error::KeyIsEncrypted) => {
                // Ask for the passphrase only if the server would take the key.
                if certificate.is_none()
                    && let Some(public) = public_key_of(path)
                    && !self.wants(public).await?
                {
                    return Ok(Step::No);
                }
                self.unlock(path).await?
            }
            Err(_) if !chosen => return Ok(Step::No),
            Err(_) if is_locked_putty_key(path) => self.unlock(path).await?,
            Err(e) => {
                return Err(Error::KeyFile {
                    path: path.into(),
                    reason: e.to_string(),
                });
            }
        };
        let hash = if key.algorithm().is_rsa() {
            self.rsa_hash().await?
        } else {
            None
        };
        let key = Arc::new(key);
        if let Some(certificate) = certificate
            && certificate.public_key() == key.public_key().key_data()
        {
            let key = PrivateKeyWithHashAlg::new(key.clone(), hash);
            let tried = self
                .handle
                .authenticate_openssh_cert(&self.user, key, certificate);
            match tried.await?.into() {
                Step::No => {}
                step => return Ok(step),
            }
        }
        let key = PrivateKeyWithHashAlg::new(key, hash);
        Ok(self
            .handle
            .authenticate_publickey(&self.user, key)
            .await?
            .into())
    }

    async fn wants(&mut self, key: PublicKey) -> Result<bool, Error> {
        let hash = if key.algorithm().is_rsa() {
            self.rsa_hash().await?
        } else {
            None
        };
        let user = self.user.clone();
        match self
            .handle
            .authenticate_publickey_with(user, key, hash, &mut Probe)
            .await
        {
            Err(ProbeEnd::Wanted) => Ok(true),
            Err(ProbeEnd::Closed) => Err(Error::Ssh(russh::Error::Disconnect)),
            Ok(_) => Ok(false),
        }
    }

    async fn unlock(&self, path: &Path) -> Result<PrivateKey, Error> {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let mut note = String::new();
        for _ in 0..TRIES {
            let field = Field {
                label: tf!("Passphrase for {name}", name),
                visible: false,
            };
            let answer = secrets(self.ask, self.title(), note, None, vec![field], None).await?;
            if let Ok(key) = load_secret_key(path, Some(answer[0].as_str())) {
                return Ok(key);
            }
            note = t("Wrong passphrase.").into();
        }
        Err(Error::KeyFile {
            path: path.into(),
            reason: t("wrong passphrase").into(),
        })
    }

    /// Keyboard-interactive: the server asks what it likes, such as a one-time code.
    ///
    /// Without PAM, a server refuses this unasked, and counts it. After five keys that is one failure
    /// too many, and it hangs up. `only_keys`: that is told apart from other errors.
    async fn questions(&mut self, mut only_keys: bool) -> Result<Step, Error> {
        let (mut wrong, mut used) = (false, false);
        let mut asked = 0;
        let mut heard = Heard::default();
        for _ in 0..TRIES {
            let before = asked;
            let start = self
                .handle
                .authenticate_keyboard_interactive_start(&self.user, None)
                .await;
            let mut reply = match start {
                Err(_) if only_keys && asked == 0 => return Ok(Step::HungUp("")),
                reply => reply?,
            };
            loop {
                if let Reply::InfoRequest {
                    name,
                    instructions,
                    prompts,
                } = &reply
                    && prompts.is_empty()
                {
                    heard.stale |= heard.keep(readable(name, instructions));
                    reply = self.wait(&mut heard).await?;
                    // Someone may be signing in elsewhere, for this connection and no other.
                    only_keys &= !self.told;
                    continue;
                }
                let waited = heard.since.take().is_some();
                let shown = heard.window.take().is_some();
                if shown {
                    (self.ask)(Ask::NoticeNow(None));
                }
                asked += 1;
                self.answered |= matches!(&reply, Reply::InfoRequest { .. });
                if asked > MOST_QUESTIONS {
                    return Ok(Step::No);
                }
                match reply {
                    Reply::Success => return Ok(Step::Done),
                    Reply::Failure {
                        remaining_methods,
                        partial_success: true,
                    } => {
                        return Ok(Step::More(remaining_methods));
                    }
                    Reply::Failure {
                        remaining_methods, ..
                    } => {
                        // Without a question, there is nothing behind it, such as in a server
                        // without PAM. The password may still do.
                        let nothing = asked == 1 && heard.count == 0;
                        if nothing || !remaining_methods.contains(&MethodKind::KeyboardInteractive)
                        {
                            return Ok(Step::No);
                        }
                        // The next try would come with another address to sign in at. That is
                        // for the user to begin. A stored password that was wrong is asked for.
                        let unasked = asked == before + 1 && !heard.texts.is_empty();
                        if waited && (unasked || shown && !used) {
                            return Err(self.refused());
                        }
                        wrong = true;
                        break;
                    }
                    Reply::InfoRequest {
                        name,
                        instructions,
                        prompts,
                    } => {
                        let account = match prompts.as_slice() {
                            [one] if !one.echo && is_password(&one.prompt) => self.whose(),
                            _ => None,
                        };
                        if account.is_some()
                            && let Some(saved) = self.saved.take()
                        {
                            used = true;
                            self.sent.store(true, Ordering::Relaxed);
                            let tried = self
                                .handle
                                .authenticate_keyboard_interactive_respond(vec![saved.to_string()]);
                            reply = match tried.await {
                                Err(_) if only_keys => {
                                    return Ok(Step::HungUp(saved_wrong(self.typed)));
                                }
                                reply => reply?,
                            };
                            continue;
                        }
                        heard.keep(readable(&name, &instructions));
                        let said = self.said(&std::mem::take(&mut heard.texts));
                        let note = match std::mem::take(&mut wrong) {
                            true if std::mem::take(&mut used) => self.rejected(),
                            true => t("Failed. Try again.").into(),
                            false if asked == 1 => self.opening(),
                            false => String::new(),
                        };
                        let fields = prompts.iter().map(|p| Field {
                            label: printable(&p.prompt).trim().trim_end_matches(':').to_owned(),
                            visible: p.echo,
                        });
                        let (title, fields) = (self.title(), fields.collect());
                        let answers = secrets(self.ask, title, note, said, fields, account).await?;
                        let answers = answers.iter().map(|a| a.to_string()).collect();
                        if only_keys && self.handle.is_closed() {
                            return Ok(Step::HungUp(""));
                        }
                        let tried = self
                            .handle
                            .authenticate_keyboard_interactive_respond(answers);
                        reply = match tried.await {
                            Err(_) if only_keys => {
                                return Ok(Step::HungUp(t("Failed. Try again.")));
                            }
                            reply => reply?,
                        };
                    }
                }
            }
        }
        Err(self.refused())
    }

    /// Answers a message without a question, and waits for what comes next. Only when that takes
    /// long is the text shown. Closing its window ends the wait at once.
    async fn wait(&mut self, heard: &mut Heard) -> Result<Reply, Error> {
        heard.count += 1;
        let slow = heard.count > MOST_AT_ONCE;
        let since = *heard.since.get_or_insert_with(Instant::now);
        if heard.is_silent(Instant::now()) {
            return Err(Error::Files(t(SILENT).into()));
        }
        let said = self.said(&heard.texts);
        let (ask, title) = (self.ask, self.title());
        let handle = &mut *self.handle;
        let answer = async {
            if slow {
                sleep(PAUSE).await;
            }
            let answer = handle.authenticate_keyboard_interactive_respond(Vec::new());
            answer.await
        };
        let mut answer = std::pin::pin!(answer);
        loop {
            // A server that goes on writing gets the window drawn once in that time.
            let (show, show_at) = match heard.window {
                None => (said.is_some(), since + SHOW_AFTER),
                Some(_) => (heard.stale, heard.shown_at.unwrap_or(since) + SHOW_AFTER),
            };
            let closed = async {
                match &mut heard.window {
                    Some(window) => _ = window.await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                biased;
                () = closed => return Err(Error::Cancelled),
                reply = &mut answer => return match reply {
                    // Some servers hang up when it was refused elsewhere, or took too long.
                    Err(_) if self.told => Err(Error::Files(t(ENDED).into())),
                    reply => Ok(reply?),
                },
                () = sleep_until(show_at), if show => {
                    (heard.shown_at, heard.stale) = (Some(Instant::now()), false);
                    match said.clone() {
                        Some(said) if heard.window.is_none() => {
                            let (answer, window) = oneshot::channel();
                            heard.window = Some(window);
                            self.told = true;
                            let title = title.clone();
                            ask(Ask::Notice { title, said, answer });
                        }
                        said => ask(Ask::NoticeNow(said)),
                    }
                }
            }
        }
    }

    fn said(&self, texts: &[String]) -> Option<Said> {
        (!texts.is_empty()).then(|| Said {
            host: self.host.address.clone(),
            text: texts.join("\n"),
        })
    }

    /// What the question after a stored password says.
    fn rejected(&self) -> String {
        let wrong = saved_wrong(self.typed);
        match &self.missing {
            Some(path) => format!("{wrong} {}", no_key(path)),
            None => wrong.into(),
        }
    }

    /// What the first question says.
    fn opening(&self) -> String {
        match (self.note, &self.missing) {
            ("", Some(path)) => no_key(path),
            ("", None) => untried(self.untried),
            (note, _) => note.into(),
        }
    }

    /// After refused keys, a wrong password can be one failure too many. `only_keys`: a server that
    /// hangs up then is told apart from other errors.
    async fn password(&mut self, only_keys: bool) -> Result<Step, Error> {
        if only_keys && self.handle.is_closed() {
            return Ok(Step::HungUp(""));
        }
        let mut note = self.opening();
        self.answered = true;
        if let Some(saved) = self.saved.take() {
            self.sent.store(true, Ordering::Relaxed);
            let tried = self
                .handle
                .authenticate_password(&self.user, saved.as_str());
            let wrong = saved_wrong(self.typed);
            let result = match tried.await {
                Err(_) if only_keys => return Ok(Step::HungUp(wrong)),
                result => result?,
            };
            match Step::from(result) {
                Step::No => note = self.rejected(),
                Step::HungUp(_) => return Ok(Step::HungUp(wrong)),
                step => return Ok(step),
            }
        }
        for _ in 0..TRIES {
            let field = Field {
                label: tf!("Password for {user}", user = self.user),
                visible: false,
            };
            let whose = self.whose();
            let answer = secrets(self.ask, self.title(), note, None, vec![field], whose).await?;
            // It may have waited too long, which says nothing about the password.
            if only_keys && self.handle.is_closed() {
                return Ok(Step::HungUp(""));
            }
            let tried = self
                .handle
                .authenticate_password(&self.user, answer[0].as_str());
            let result = match tried.await {
                Err(_) if only_keys => return Ok(Step::HungUp(t(TYPED_WRONG))),
                result => result?,
            };
            match Step::from(result) {
                Step::No => note = t(TYPED_WRONG).into(),
                Step::HungUp(_) => return Ok(Step::HungUp(t(TYPED_WRONG))),
                step => return Ok(step),
            }
        }
        Err(self.refused())
    }
}

pub fn saved_wrong(typed: bool) -> &'static str {
    match typed {
        true => t(TYPED_WRONG),
        false => t(SAVED_WRONG),
    }
}

/// Says that some keys were left out, and what helps.
pub fn untried(keys: usize) -> String {
    match keys {
        0 => String::new(),
        _ => tf!(
            "{keys} keys not tried (server attempt limit). Set the key file on the host.",
            keys
        ),
    }
}

/// The server asks for the password itself, and not for a one-time code or a new password.
fn is_password(prompt: &str) -> bool {
    let prompt = prompt.to_lowercase();
    let other = [
        "new", "again", "retype", "one-time", "one time", "otp", "token", "code",
    ];
    prompt.contains("password") && !other.iter().any(|w| prompt.contains(w))
}

/// A signer that never signs. Being asked shows that the server takes the key.
struct Probe;

enum ProbeEnd {
    Wanted,
    Closed,
}

impl From<russh::SendError> for ProbeEnd {
    fn from(_: russh::SendError) -> ProbeEnd {
        ProbeEnd::Closed
    }
}

impl russh::Signer for Probe {
    type Error = ProbeEnd;

    async fn auth_sign(
        &mut self,
        _: &AgentIdentity,
        _: Option<HashAlg>,
        _: Vec<u8>,
    ) -> Result<Vec<u8>, ProbeEnd> {
        Err(ProbeEnd::Wanted)
    }
}

type Agent = AgentClient<Box<dyn AgentStream + Send + Unpin>>;

#[cfg(unix)]
async fn agents() -> Vec<Agent> {
    let agent = AgentClient::connect_env().await;
    agent.map(AgentClient::dynamic).into_iter().collect()
}

/// Windows' own agent and Pageant. Windows' may run without a key in it.
#[cfg(windows)]
async fn agents() -> Vec<Agent> {
    const PIPE: &str = r"\\.\pipe\openssh-ssh-agent";
    let windows = AgentClient::connect_named_pipe(PIPE).await;
    let pageant = AgentClient::connect_pageant().await;
    let windows = windows.map(AgentClient::dynamic).into_iter();
    windows.chain(pageant.map(AgentClient::dynamic)).collect()
}

/// The error for a PuTTY key (`.ppk`) with a passphrase has no name outside its library, so the file is asked.
fn is_locked_putty_key(path: &Path) -> bool {
    let text = Zeroizing::new(std::fs::read_to_string(path).unwrap_or_default());
    text.starts_with("PuTTY-User-Key-File-")
        && text
            .lines()
            .filter_map(|line| line.strip_prefix("Encryption:"))
            .any(|how| how.trim() != "none")
}

/// The public half of a key file, which can be read without the passphrase: from the `.pub` next
/// to it, or from the file itself when it is in OpenSSH's format.
fn public_key_of(path: &Path) -> Option<PublicKey> {
    let mut beside = path.as_os_str().to_owned();
    beside.push(".pub");
    if let Ok(text) = std::fs::read_to_string(beside)
        && let Ok(key) = PublicKey::from_openssh(&text)
    {
        return Some(key);
    }
    let text = Zeroizing::new(std::fs::read_to_string(path).ok()?);
    Some(
        PrivateKey::from_openssh(text.as_bytes())
            .ok()?
            .public_key()
            .clone(),
    )
}

/// The certificate for a key file, `id_ed25519-cert.pub` beside `id_ed25519`, as OpenSSH and tools
/// such as Vault keep it. One that has run out is left out: each try counts.
fn certificate_of(path: &Path) -> Option<Certificate> {
    let mut beside = path.as_os_str().to_owned();
    beside.push("-cert.pub");
    let text = std::fs::read_to_string(beside).ok()?;
    let certificate = Certificate::from_openssh(text.trim()).ok()?;
    is_usable(&certificate).then_some(certificate)
}

fn is_usable(certificate: &Certificate) -> bool {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.map_or(0, |now| now.as_secs());
    (certificate.valid_after()..certificate.valid_before()).contains(&now)
}

fn no_key(path: &Path) -> String {
    tf!("Key file not found: {path}", path = path.display())
}

/// The host's own key file, if it is not there. One that is there and can't be read is an error.
fn missing_key(host: &Host) -> Option<PathBuf> {
    let path = (!host.key_file.is_empty()).then(|| key_path(&host.key_file))?;
    let gone = |e: std::io::Error| {
        use std::io::ErrorKind::{InvalidFilename, NotADirectory, NotFound};
        matches!(e.kind(), NotFound | NotADirectory | InvalidFilename)
    };
    std::fs::metadata(&path).is_err_and(gone).then_some(path)
}

/// What a server wrote in a message, to be read by a person. What stood apart stays apart, so that
/// nothing sticks to an address, and one that is cut off ends with a sign that shows it.
fn readable(name: &str, instructions: &str) -> String {
    let both = [name.trim(), instructions.trim()].join("\n");
    let mut chars = both.trim().chars().filter_map(|c| match c {
        '\n' | '\u{2028}' | '\u{2029}' => Some('\n'),
        '\r' => None,
        _ if c.is_control() => Some(' '),
        _ => (!hides_at_sign_in(c)).then_some(c),
    });
    let mut text: String = chars.by_ref().take(LONGEST_TEXT).collect();
    if chars.next().is_some() {
        text.push('…');
    }
    text.trim().to_owned()
}

/// Text from a server that has not proven anything yet, without what could hide or turn it around.
pub fn printable(text: &str) -> String {
    text.chars()
        .filter(|&c| c == '\n' || !hides_at_sign_in(c))
        .take(4096)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn little_is_kept_and_an_address_longest() {
        let mut heard = Heard::default();
        assert!(heard.keep("https://a.example/".into()));
        for at in 0..50 {
            assert!(heard.keep(format!("{at} {}", "x".repeat(3000))));
            assert!(heard.texts.iter().map(String::len).sum::<usize>() <= MOST_TEXT);
        }
        assert_eq!(heard.texts[0], "https://a.example/");
        assert_eq!(heard.texts.len(), 3);
    }

    #[test]
    fn a_server_with_nothing_to_say_is_not_waited_for_without_end() {
        let start = Instant::now();
        let mut heard = Heard {
            since: Some(start),
            ..Heard::default()
        };
        assert!(!heard.is_silent(start + LONGEST_SILENCE));
        let late = start + LONGEST_SILENCE + PAUSE;
        assert!(heard.is_silent(late));
        // With a window, the user sees what it waits for and can end it.
        heard.window = Some(oneshot::channel().1);
        assert!(!heard.is_silent(late));
    }
}
