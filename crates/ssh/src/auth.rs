//! Signing in: the agent, key files, then whatever the server asks.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use russh::client::{AuthResult, Handle, KeyboardInteractiveAuthResponse as Reply};
use russh::keys::agent::AgentIdentity;
use russh::keys::agent::client::{AgentClient, AgentStream};
use russh::keys::{
    Certificate, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey, load_secret_key,
};
use russh::{MethodKind, MethodSet};
use tokio::sync::oneshot;
use tty_core::{Host, hides};
use zeroize::Zeroizing;

use crate::connection::Client;
use crate::{Ask, Error, Field, Whose};

/// How often a password or passphrase may be wrong.
const TRIES: usize = 3;
pub const SAVED_WRONG: &str = "Stored password rejected.";
pub const TYPED_WRONG: &str = "Wrong password.";
/// A server that goes on asking never lets anyone in.
const MOST_QUESTIONS: usize = 50;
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
    fields: Vec<Field>,
    account: Option<Box<Whose>>,
) -> Result<Vec<Zeroizing<String>>, Error> {
    let (answer, answered) = oneshot::channel();
    let count = fields.len();
    ask(Ask::Secrets {
        title,
        note,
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

impl Login<'_> {
    pub async fn run(mut self) -> Result<Outcome, Error> {
        let mut methods = match self.handle.authenticate_none(&self.user).await? {
            AuthResult::Success => return Ok(Outcome::SignedIn),
            AuthResult::Failure {
                remaining_methods, ..
            } => remaining_methods,
        };
        let mut keys_tried = !self.keys;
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
                Step::HungUp(note) if only_keys => {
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
        Err(self.refused())
    }

    fn refused(&self) -> Error {
        Error::Refused {
            user: self.user.clone(),
            host: self.host.title().into(),
            untried: self.untried,
        }
    }

    fn title(&self) -> String {
        format!("Sign in to {}", self.host.title())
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
        let chosen = (!self.host.key_file.is_empty()).then(|| expand_home(&self.host.key_file));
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
                label: format!("Passphrase for {name}"),
                visible: false,
            };
            let answer = secrets(self.ask, self.title(), note, vec![field], None).await?;
            if let Ok(key) = load_secret_key(path, Some(answer[0].as_str())) {
                return Ok(key);
            }
            note = "Wrong passphrase.".into();
        }
        Err(Error::KeyFile {
            path: path.into(),
            reason: "wrong passphrase".into(),
        })
    }

    /// Keyboard-interactive: the server asks what it likes, such as a one-time code.
    ///
    /// Without PAM, a server refuses this unasked, and counts it. After five keys that is one failure
    /// too many, and it hangs up. `only_keys`: that is told apart from other errors.
    async fn questions(&mut self, only_keys: bool) -> Result<Step, Error> {
        let (mut wrong, mut used) = (false, false);
        let mut asked = 0;
        for _ in 0..TRIES {
            let start = self
                .handle
                .authenticate_keyboard_interactive_start(&self.user, None)
                .await;
            let mut reply = match start {
                Err(_) if only_keys && asked == 0 => return Ok(Step::HungUp("")),
                reply => reply?,
            };
            loop {
                asked += 1;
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
                        let nothing = asked == 1;
                        if nothing || !remaining_methods.contains(&MethodKind::KeyboardInteractive)
                        {
                            return Ok(Step::No);
                        }
                        wrong = true;
                        break;
                    }
                    Reply::InfoRequest { prompts, .. } if prompts.is_empty() => {
                        reply = self
                            .handle
                            .authenticate_keyboard_interactive_respond(Vec::new())
                            .await?;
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
                        let mut note = printable(&format!("{name}\n{instructions}"));
                        if asked == 1 {
                            note = format!("{}\n{note}", self.opening());
                        }
                        if std::mem::take(&mut wrong) {
                            note = match std::mem::take(&mut used) {
                                true => format!("{}\n{note}", saved_wrong(self.typed)),
                                false => format!("Failed. Try again.\n{note}"),
                            };
                        }
                        let fields = prompts.iter().map(|p| Field {
                            label: printable(&p.prompt).trim().trim_end_matches(':').to_owned(),
                            visible: p.echo,
                        });
                        let note = note.trim().to_owned();
                        let answers =
                            secrets(self.ask, self.title(), note, fields.collect(), account)
                                .await?;
                        let answers = answers.iter().map(|a| a.to_string()).collect();
                        if only_keys && self.handle.is_closed() {
                            return Ok(Step::HungUp(""));
                        }
                        let tried = self
                            .handle
                            .authenticate_keyboard_interactive_respond(answers);
                        reply = match tried.await {
                            Err(_) if only_keys => return Ok(Step::HungUp("Failed. Try again.")),
                            reply => reply?,
                        };
                    }
                }
            }
        }
        Err(self.refused())
    }

    /// What the first question says.
    fn opening(&self) -> String {
        match self.note {
            "" => untried(self.untried),
            note => note.into(),
        }
    }

    /// After refused keys, a wrong password can be one failure too many. `only_keys`: a server that
    /// hangs up then is told apart from other errors.
    async fn password(&mut self, only_keys: bool) -> Result<Step, Error> {
        if only_keys && self.handle.is_closed() {
            return Ok(Step::HungUp(""));
        }
        let mut note = self.opening();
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
                Step::No => note = wrong.into(),
                Step::HungUp(_) => return Ok(Step::HungUp(wrong)),
                step => return Ok(step),
            }
        }
        for _ in 0..TRIES {
            let field = Field {
                label: format!("Password for {}", self.user),
                visible: false,
            };
            let answer = secrets(self.ask, self.title(), note, vec![field], self.whose()).await?;
            // It may have waited too long, which says nothing about the password.
            if only_keys && self.handle.is_closed() {
                return Ok(Step::HungUp(""));
            }
            let tried = self
                .handle
                .authenticate_password(&self.user, answer[0].as_str());
            let result = match tried.await {
                Err(_) if only_keys => return Ok(Step::HungUp(TYPED_WRONG)),
                result => result?,
            };
            match Step::from(result) {
                Step::No => note = TYPED_WRONG.into(),
                Step::HungUp(_) => return Ok(Step::HungUp(TYPED_WRONG)),
                step => return Ok(step),
            }
        }
        Err(self.refused())
    }
}

pub fn saved_wrong(typed: bool) -> &'static str {
    match typed {
        true => TYPED_WRONG,
        false => SAVED_WRONG,
    }
}

/// Says that some keys were left out, and what helps.
pub fn untried(keys: usize) -> String {
    match keys {
        0 => String::new(),
        _ => format!("{keys} keys not tried (server attempt limit). Set the key file on the host."),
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

fn expand_home(path: &str) -> PathBuf {
    match (
        path.strip_prefix("~/").or(path.strip_prefix(r"~\")),
        std::env::home_dir(),
    ) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => path.into(),
    }
}

/// Text from a server that has not proven anything yet, without what could hide or turn it around.
pub fn printable(text: &str) -> String {
    text.chars()
        .filter(|&c| c == '\n' || !hides(c))
        .take(4096)
        .collect()
}
