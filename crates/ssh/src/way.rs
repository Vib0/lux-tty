//! How files are reached: over SFTP, with small shell commands where nothing speaks SFTP, as in
//! most containers, or on the disk of this computer.

use std::sync::Arc;
use std::time::Duration;
use tty_lang::{later, t, tf};

use russh::ChannelMsg;
use russh::{ChannelReadHalf, ChannelWriteHalf, client::Msg};
use russh_sftp::protocol::{FileAttributes, FileType, OpenFlags};
use tokio::time::timeout;

use crate::auth::printable;
use crate::disk::{self, Disk};
use crate::room::{Desk, Yields};
use crate::sftp::{Reader, Sftp, Writer};
use crate::talk::{Answer, Talk, quote};
use crate::{Connection, Error, Kind, RemotePath};

/// Files of up to this many bytes go through the shell that is open, instead of one of their own.
const SMALL: usize = 256 << 10;
/// A copy of this many bytes on the server does not hold up the open shell for long.
const QUICK: u64 = 16 << 20;
/// How long a script waits for the one before it. Longer than most need, and shorter than it
/// takes to start a command in a container twice.
const TURN: Duration = Duration::from_secs(1);
/// How long a command that copies nothing may take, and how much it may say.
const PATIENCE: Duration = Duration::from_secs(30);
const MOST: usize = 32 << 20;

/// What is known about one file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Meta {
    pub kind: Kind,
    pub link: bool,
    pub size: u64,
    pub modified: Option<u32>,
    /// The rest of that second, on this computer.
    pub nanos: u32,
    pub mode: Option<u32>,
    pub owner: Option<(u32, u32)>,
}

impl From<&FileAttributes> for Meta {
    fn from(meta: &FileAttributes) -> Meta {
        let kind = match meta.file_type() {
            FileType::Dir => Kind::Folder,
            FileType::File => Kind::File,
            _ => Kind::Other,
        };
        Meta {
            kind,
            link: meta.file_type() == FileType::Symlink,
            size: meta.size.unwrap_or(0),
            modified: meta.mtime,
            nanos: 0,
            mode: meta.permissions.map(|p| p & 0o7777),
            owner: meta.uid.zip(meta.gid),
        }
    }
}

impl Meta {
    /// Reads `mode size modified user group`, the first in hex, as [`STAT`] prints them.
    fn parse(line: &str) -> Option<Meta> {
        let mut parts = line.split(' ');
        let mode = u32::from_str_radix(parts.next()?, 16).ok()?;
        let mut number = || parts.next()?.parse::<u64>().ok();
        let (size, modified, user, group) = (number()?, number()?, number()?, number()?);
        Some(Meta {
            kind: match mode & 0o170_000 {
                0o040_000 => Kind::Folder,
                0o100_000 => Kind::File,
                _ => Kind::Other,
            },
            link: mode & 0o170_000 == 0o120_000,
            size,
            modified: u32::try_from(modified).ok(),
            nanos: 0,
            mode: Some(mode & 0o7777),
            owner: u32::try_from(user).ok().zip(u32::try_from(group).ok()),
        })
    }
}

/// What to do about a file that has the name already.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Open {
    /// There must be none.
    New,
    /// The same, with no more than these rights. Only on this computer.
    Like(u32),
    /// The same, for a copy that only its owner may read until [`crate::sftp::Writer::dress`]. See [`Way::copy`].
    Copy,
    /// Its content goes. The file itself stays, with its owner, rights and labels.
    Refill,
}

pub enum Way {
    Sftp(Sftp),
    Shell(ShellWay),
    Local(Disk),
}

/// Runs its commands as `before /bin/sh -c …`.
pub struct ShellWay {
    connection: Arc<Connection>,
    before: String,
    desk: Arc<Desk>,
}

pub enum Source {
    Sftp(Reader),
    Shell(Output),
    Local(disk::Reader),
    /// A small file, until it is handed out.
    Whole(Option<Vec<u8>>),
}

pub enum Sink<'a> {
    Sftp(Writer),
    Shell(ChannelWriteHalf<Msg>, Output),
    Local(disk::Writer),
    /// What came so far of a file that may be small.
    Held(Held<'a>),
}

pub struct Held<'a> {
    shell: &'a ShellWay,
    path: RemotePath,
    script: &'static str,
    bytes: Vec<u8>,
}

/// What a command prints, and how it ends.
pub struct Output {
    from: ChannelReadHalf,
    complaint: Vec<u8>,
    status: Option<u32>,
}

// The commands. Paths come in as arguments, so no shell ever reads one as code.

/// Goes before each of them.
const FIRST: &str = "LC_ALL=C; PATH=\"$PATH:/usr/bin:/bin:/usr/sbin:/sbin\"; export LC_ALL PATH";
/// How a script says that it can't take content this way, before it has done anything.
const NO_BASE64: u32 = 99;
const STAT: &str = "stat -c '%f %s %Y %u %g'";
/// Every entry as it is, a line of its own, then again every entry with links followed.
const LIST: &str = r#"cd -- "$1" 2>/dev/null || { ls -- "$1/." >/dev/null; exit 1; }
stat -c '%f %s %Y %u %g %n' -- * .[!.]* ..?* 2>/dev/null
echo //
stat -L -c '%f %s %Y %u %g %n' -- * .[!.]* ..?* 2>/dev/null
exit 0"#;

impl ShellWay {
    pub fn new(connection: Arc<Connection>, before: &str) -> ShellWay {
        ShellWay {
            desk: connection.room.desk(before),
            connection,
            before: before.to_owned(),
        }
    }

    async fn start(
        &self,
        script: &str,
        paths: &[&RemotePath],
    ) -> Result<(ChannelWriteHalf<Msg>, Output), Error> {
        let mut command = format!("{} /bin/sh -c ", self.before).into_bytes();
        let script = format!("{FIRST}\n{script}");
        quote(script.as_bytes(), &mut command);
        command.extend_from_slice(b" sh");
        for path in paths {
            command.push(b' ');
            quote(&path.0, &mut command);
        }
        let channel = self.connection.channel(Yields::All).await?;
        channel.exec(true, command).await?;
        let (from, to) = channel.split();
        let output = Output {
            from,
            complaint: Vec::new(),
            status: None,
        };
        Ok((to, output))
    }

    async fn run(&self, script: &str, paths: &[&RemotePath]) -> Result<Vec<u8>, Error> {
        let work = async {
            let (to, mut output) = self.start(script, paths).await?;
            to.eof().await?;
            let mut out = Vec::new();
            while let Some(bytes) = output.next().await? {
                out.extend_from_slice(&bytes);
                if out.len() > MOST {
                    return Err(Error::Files(t("That is too much to show").into()));
                }
            }
            Ok(out)
        };
        timeout(PATIENCE, work)
            .await
            .map_err(|_| Error::Files(t("The server did not answer in time").into()))?
    }

    /// Like [`ShellWay::run`], for scripts that only look, in the shell that stays open. If that
    /// has gone, or is busy for long, the script runs on its own.
    pub async fn ask(&self, script: &str, paths: &[&RemotePath]) -> Result<Vec<u8>, Error> {
        if let Ok(mut open) = timeout(TURN, self.desk.talk.lock()).await {
            match timeout(PATIENCE, self.talk(&mut open, script, paths)).await {
                Ok(Ok(answer)) if !answer.late => return answer.good(),
                Ok(_) => {}
                Err(_) => return Err(Error::Files(t("The server did not answer in time").into())),
            }
        }
        self.run(script, paths).await
    }

    /// The same for scripts that change something: one that may have run is not run again. `None`
    /// when the shell is busy, and nothing has happened.
    async fn tell(&self, script: &str, paths: &[&RemotePath]) -> Result<Option<Answer>, Error> {
        let Ok(mut open) = timeout(TURN, self.desk.talk.lock()).await else {
            return Ok(None);
        };
        timeout(PATIENCE, self.talk(&mut open, script, paths))
            .await
            .map_err(|_| Error::Files(t("The server did not answer in time").into()))?
            .map(Some)
    }

    /// Tells one small change to make.
    async fn change(&self, script: &str, paths: &[&RemotePath]) -> Result<(), Error> {
        match self.tell(script, paths).await? {
            Some(answer) => answer.good().map(drop),
            None => self.run(script, paths).await.map(drop),
        }
    }

    async fn talk(
        &self,
        open: &mut Option<Talk>,
        script: &str,
        paths: &[&RemotePath],
    ) -> Result<Answer, Error> {
        // Out of its place until it has answered, so a talk left halfway is not used again.
        let before = open.take().and_then(Talk::still_open);
        let mut talk = match before {
            Some(talk) => talk,
            None => Talk::start(&self.connection, &self.before, FIRST).await?,
        };
        let answer = talk.ask(script, paths, MOST).await?;
        if !answer.late {
            *open = Some(talk);
            self.desk.is_used();
        }
        Ok(answer)
    }

    /// A file, or `None` if it has more than `most` bytes.
    async fn whole(&self, path: &RemotePath, most: u64) -> Result<Option<Vec<u8>>, Error> {
        let script = format!("head -c {} -- \"$1\"", most + 1);
        let out = self.ask(&script, &[path]).await?;
        Ok((out.len() as u64 <= most).then_some(out))
    }

    pub async fn home(&self) -> Result<RemotePath, Error> {
        let script = r#"[ "$(id -u)" = 0 ] && [ -d /root ] && { echo /root; exit; }
cd "${HOME:-/}" 2>/dev/null || cd /; pwd"#;
        let mut out = self.ask(script, &[]).await?;
        while out.last() == Some(&b'\n') {
            out.pop();
        }
        if out.first() != Some(&b'/') {
            return Err(Error::Files(
                t("The container did not show its files").into(),
            ));
        }
        Ok(RemotePath(out))
    }
}

impl Answer {
    /// What was printed, if all went well.
    fn good(self) -> Result<Vec<u8>, Error> {
        match self.status {
            0 => Ok(self.out),
            status => Err(Error::Files(reason(status, &self.complaint))),
        }
    }
}

impl Output {
    /// The next piece, or `None` once the command has ended well.
    async fn next(&mut self) -> Result<Option<Vec<u8>>, Error> {
        while let Some(message) = self.from.wait().await {
            match message {
                ChannelMsg::Data { data } => return Ok(Some(data.to_vec())),
                ChannelMsg::ExtendedData { data, .. } if self.complaint.len() < 4096 => {
                    self.complaint.extend_from_slice(&data);
                }
                ChannelMsg::ExitStatus { exit_status } => self.status = Some(exit_status),
                ChannelMsg::Failure => return Err(Error::Files(t("The server refused").into())),
                ChannelMsg::Close => break,
                _ => {}
            }
        }
        match self.status {
            Some(0) => Ok(None),
            Some(status) => Err(Error::Files(reason(status, &self.complaint))),
            None => Err(Error::Files(t("The connection was lost").into())),
        }
    }
}

/// The end of what a command complained about, in the words used elsewhere.
fn reason(status: u32, complaint: &[u8]) -> String {
    let said = printable(&String::from_utf8_lossy(complaint));
    let last = said.lines().map(str::trim).rfind(|l| !l.is_empty());
    let last = last.unwrap_or_default();
    let known = [
        later("Permission denied"),
        later("No such file or directory"),
        later("No space left on device"),
        later("Read-only file system"),
        later("Directory not empty"),
        later("Is a directory"),
    ];
    if let Some(known) = known.iter().find(|k| last.contains(*k)) {
        return (*known).into();
    }
    match (status, last) {
        (126 | 127 | 255, l) if l.contains("/bin/sh") || l.contains("not found") => {
            t("There is no shell in there, so its files can't be shown").into()
        }
        (_, "") => tf!("The server could not do that (code {status})", status),
        (_, last) => last.chars().take(300).collect(),
    }
}

impl Source {
    pub async fn next(&mut self) -> Result<Option<Vec<u8>>, Error> {
        match self {
            Source::Sftp(file) => file.next().await,
            Source::Shell(output) => output.next().await,
            Source::Local(file) => file.next().await,
            Source::Whole(bytes) => Ok(bytes.take().filter(|b| !b.is_empty())),
        }
    }
}

impl Sink<'_> {
    pub async fn push(&mut self, bytes: &[u8]) -> Result<(), Error> {
        if let Sink::Held(held) = self {
            held.bytes.extend_from_slice(bytes);
            if held.bytes.len() <= SMALL {
                return Ok(());
            }
            let script = format!("{}cat > \"$1\"", held.script);
            let (to, output) = held.shell.start(&script, &[&held.path]).await?;
            let bytes = std::mem::take(&mut held.bytes);
            *self = Sink::Shell(to, output);
            return Box::pin(self.push(&bytes)).await;
        }
        match self {
            Sink::Sftp(file) => file.push(bytes).await,
            Sink::Local(file) => file.push(bytes).await,
            Sink::Shell(to, output) => {
                if to.data_bytes(bytes.to_vec()).await.is_err() {
                    // The command has ended, and says why.
                    output.next().await?;
                    return Err(Error::Files(t("The connection was lost").into()));
                }
                Ok(())
            }
            Sink::Held(_) => Ok(()),
        }
    }

    /// Returns once everything has arrived.
    pub async fn finish(self) -> Result<(), Error> {
        match self {
            Sink::Sftp(file) => file.finish().await,
            Sink::Local(file) => file.finish().await,
            Sink::Shell(to, output) => finish(to, output).await,
            Sink::Held(held) => held.finish().await,
        }
    }
}

/// Waits for a command to end, now that it has all there is for it.
async fn finish(to: ChannelWriteHalf<Msg>, mut output: Output) -> Result<(), Error> {
    // Refused when the command is gone already. Its status tells.
    let _ = to.eof().await;
    while output.next().await?.is_some() {}
    Ok(())
}

impl Held<'_> {
    async fn finish(self) -> Result<(), Error> {
        let paths = [&self.path];
        let told = self.shell.tell(&self.script_of_all(), &paths).await?;
        if let Some(answer) = told.filter(|a| a.status != NO_BASE64) {
            return answer.good().map(drop);
        }
        let script = format!("{}cat > \"$1\"", self.script);
        let (to, output) = self.shell.start(&script, &paths).await?;
        let mut sink = Sink::Shell(to, output);
        if !self.bytes.is_empty() {
            sink.push(&self.bytes).await?;
        }
        Box::pin(sink.finish()).await
    }

    /// A script with the content in it. That is in letters and digits only, and ends at a line
    /// that these can't make.
    ///
    /// Some shells put it in a temporary file first. Where they can't, nothing in the braces runs,
    /// so the file on the server is still as it was.
    fn script_of_all(&self) -> String {
        let mut script = format!(
            "[ \"$(echo eA== | base64 -d 2>/dev/null)\" = x ] || exit {NO_BASE64}\n\
             s={NO_BASE64}\n{{ {}base64 -d > \"$1\"; s=$?; }} <<'--'\n",
            self.script
        );
        for line in self.bytes.chunks(57) {
            data_encoding::BASE64.encode_append(line, &mut script);
            script.push('\n');
        }
        script + "--\nexit $s"
    }
}

impl Way {
    /// Files that can be copied at the same time. With more than one, commands in a container
    /// would not find the shell that is open free, and take as long to start as they save.
    pub fn at_once(&self) -> usize {
        match self {
            Way::Sftp(_) => 16,
            Way::Local(_) => 8,
            Way::Shell(_) => 1,
        }
    }

    /// The entries of a folder. Links are followed where they lead somewhere.
    pub async fn list(&self, folder: &RemotePath) -> Result<Vec<(Vec<u8>, Meta)>, Error> {
        match self {
            Way::Sftp(sftp) => sftp.list(folder).await,
            Way::Local(disk) => disk.list(folder).await,
            Way::Shell(shell) => Ok(read_list(&shell.ask(LIST, &[folder]).await?)),
        }
    }

    /// What has this name. A link is not followed, unless `follow` is set.
    pub async fn look(&self, path: &RemotePath, follow: bool) -> Result<Meta, Error> {
        match self {
            Way::Sftp(sftp) => sftp.look(path, follow).await,
            Way::Local(disk) => disk.look(path, follow).await,
            Way::Shell(shell) => {
                let follow = if follow { "-L" } else { "" };
                let out = shell
                    .ask(&format!("{STAT} {follow} -- \"$1\""), &[path])
                    .await?;
                Meta::parse(String::from_utf8_lossy(&out).trim())
                    .ok_or_else(|| Error::Files(t("The server's answer makes no sense").into()))
            }
        }
    }

    /// `mode` is the most rights that it gets, on this computer.
    pub async fn create_folder(&self, path: &RemotePath, mode: Option<u32>) -> Result<(), Error> {
        match self {
            Way::Sftp(sftp) => sftp.create_folder(path).await,
            Way::Local(disk) => disk.create_folder(path, mode).await,
            Way::Shell(shell) => shell.change("mkdir -- \"$1\"", &[path]).await,
        }
    }

    pub async fn rename(&self, from: &RemotePath, to: &RemotePath) -> Result<(), Error> {
        match self {
            Way::Sftp(sftp) => sftp.rename(from, to).await,
            Way::Local(disk) => disk.rename(from, to).await,
            Way::Shell(shell) => shell.change("mv -n -- \"$1\" \"$2\"", &[from, to]).await,
        }
    }

    pub async fn set_mode(&self, path: &RemotePath, mode: u32) -> Result<(), Error> {
        match self {
            Way::Sftp(sftp) => sftp.set_mode(path, mode).await,
            Way::Local(disk) => disk.set_mode(path, mode).await,
            Way::Shell(shell) => {
                let script = format!("chmod -- {mode:04o} \"$1\"");
                shell.change(&script, &[path]).await
            }
        }
    }

    pub async fn remove_file(&self, path: &RemotePath) -> Result<(), Error> {
        match self {
            Way::Sftp(sftp) => sftp.remove_file(path).await,
            Way::Local(disk) => disk.remove_file(path).await,
            Way::Shell(shell) => shell.change("rm -f -- \"$1\"", &[path]).await,
        }
    }

    /// Deletes an empty folder.
    pub async fn remove_folder(&self, path: &RemotePath) -> Result<(), Error> {
        match self {
            Way::Sftp(sftp) => sftp.remove_folder(path).await,
            Way::Local(disk) => disk.remove_folder(path).await,
            Way::Shell(shell) => shell.change("rmdir -- \"$1\"", &[path]).await,
        }
    }

    /// Deletes a folder with all that is in it, if one command can. A link in it goes, not what it
    /// leads to. It may take as long as it needs.
    pub async fn remove_all(&self, path: &RemotePath) -> Option<Result<(), Error>> {
        let Way::Shell(shell) = self else { return None };
        let remove = async {
            let (to, output) = shell.start("exec rm -rf -- \"$1\"", &[path]).await?;
            finish(to, output).await
        };
        Some(remove.await)
    }

    /// The path without links and `..` in it.
    pub async fn resolve(&self, path: &RemotePath) -> Result<RemotePath, Error> {
        match self {
            Way::Sftp(sftp) => sftp.resolve(path).await,
            // Only asked for root and for `lux name`, which are not for this computer.
            Way::Local(_) => Ok(path.clone()),
            Way::Shell(shell) => {
                let mut out = shell.ask("readlink -f -- \"$1\"", &[path]).await?;
                if out.pop() != Some(b'\n') || out.first() != Some(&b'/') {
                    return Err(Error::Files(t("The server's answer makes no sense").into()));
                }
                Ok(RemotePath(out))
            }
        }
    }

    /// A small file, or `None` if it has more than `most` bytes.
    pub async fn read_whole(&self, path: &RemotePath, most: u64) -> Result<Option<Vec<u8>>, Error> {
        if let Way::Shell(shell) = self {
            return shell.whole(path, most).await;
        }
        let mut from = self.read(path, most).await?;
        let mut out = Vec::new();
        while let Some(bytes) = from.next().await? {
            out.extend_from_slice(&bytes);
            if out.len() as u64 > most {
                return Ok(None);
            }
        }
        Ok(Some(out))
    }

    /// Opens a file to read it. Its `size` is what is known of it, and may be wrong.
    pub async fn read(&self, path: &RemotePath, size: u64) -> Result<Source, Error> {
        match self {
            Way::Sftp(sftp) => Ok(Source::Sftp(sftp.read(path).await?)),
            Way::Local(disk) => Ok(Source::Local(disk.read(path).await?)),
            Way::Shell(shell) => {
                if size <= SMALL as u64
                    // If this fails, `cat` says why, or does it after all.
                    && let Ok(Some(whole)) = shell.whole(path, SMALL as u64).await
                {
                    return Ok(Source::Whole(Some(whole)));
                }
                let (to, output) = shell.start("exec cat -- \"$1\"", &[path]).await?;
                to.eof().await?;
                Ok(Source::Shell(output))
            }
        }
    }

    /// Copies a file like `like` to a free name, with the same owner and rights. Asks `stopped` now
    /// and then. After an error it also says what is left of the copy.
    pub async fn copy(
        &self,
        from: &RemotePath,
        to: &RemotePath,
        like: &Meta,
        stopped: impl Fn() -> bool,
    ) -> Result<(), (Error, Rest)> {
        let made = match self {
            Way::Sftp(sftp) => {
                let made =
                    async { Ok((sftp.read(from).await?, self.write(to, Open::Copy).await?)) };
                let (mut old, new) = made.await.map_err(|e| (e, Rest::Nothing))?;
                let Sink::Sftp(mut new) = new else {
                    return Ok(());
                };
                async {
                    while let Some(bytes) = old.next().await? {
                        if stopped() {
                            return Err(Error::Cancelled);
                        }
                        new.push(&bytes).await?;
                    }
                    // Someone who can't give files away keeps a copy only they can read, which
                    // is safe.
                    if old.is_like(like).await {
                        let _ = new.dress(like).await;
                    }
                    new.finish().await
                }
                .await
            }
            Way::Local(disk) => {
                let made =
                    async { Ok((disk.read(from).await?, disk.write(to, Open::Copy).await?)) };
                let (mut old, mut new) = made.await.map_err(|e| (e, Rest::Nothing))?;
                async {
                    while let Some(bytes) = old.next().await? {
                        if stopped() {
                            return Err(Error::Cancelled);
                        }
                        new.push(&bytes).await?;
                    }
                    new.dress(&old, like).await;
                    new.finish().await
                }
                .await
            }
            // On the server, so nothing has to come here and go back.
            Way::Shell(shell) => {
                let (script, paths) = (copy_script(like), [from, to]);
                let copied = match like.size <= QUICK {
                    true => shell.change(&script, &paths).await,
                    false => match shell.start(&script, &paths).await {
                        Ok((to, output)) => finish(to, output).await,
                        Err(e) => Err(e),
                    },
                };
                if let Err(e) = copied {
                    // The script deletes what it made, unless it was cut off or still runs. A file
                    // there can also be someone else's, made just before.
                    let there = self.look(to, false).await.is_ok();
                    let rest = match there || shell.connection.is_closed() {
                        true => Rest::Unsure,
                        false => Rest::Nothing,
                    };
                    return Err((e, rest));
                }
                Ok(())
            }
        };
        let whole = match made {
            Ok(()) => self.look(to, false).await.and_then(|copy| {
                let whole = copy.size == like.size;
                let error = || Error::Files(t("the copy is not complete").into());
                whole.then_some(()).ok_or_else(error)
            }),
            Err(e) => Err(e),
        };
        match whole {
            Ok(()) => Ok(()),
            Err(e) => match self.remove_file(to).await {
                Ok(()) => Err((e, Rest::Nothing)),
                Err(_) => Err((e, Rest::Ours)),
            },
        }
    }

    pub async fn write(&self, path: &RemotePath, open: Open) -> Result<Sink<'_>, Error> {
        match self {
            Way::Sftp(sftp) => {
                let how = match open {
                    Open::New | Open::Like(_) | Open::Copy => {
                        OpenFlags::CREATE | OpenFlags::EXCLUDE
                    }
                    Open::Refill => OpenFlags::TRUNCATE,
                };
                let mut attributes = FileAttributes::empty();
                if open == Open::Copy {
                    attributes.permissions = Some(0o600);
                }
                // The old content is gone, or will be: the new one has to be safe on the disk.
                let sync = open != Open::New;
                Ok(Sink::Sftp(sftp.write(path, how, attributes, sync).await?))
            }
            Way::Local(disk) => Ok(Sink::Local(disk.write(path, open).await?)),
            Way::Shell(shell) => {
                let script = match open {
                    Open::New | Open::Like(_) | Open::Copy => "set -C; ",
                    Open::Refill => "",
                };
                Ok(Sink::Held(Held {
                    shell,
                    path: path.clone(),
                    script,
                    bytes: Vec::new(),
                }))
            }
        }
    }
}

/// What a copy that failed leaves behind.
#[derive(Clone, Copy, PartialEq)]
pub enum Rest {
    Nothing,
    /// There may be something, but not surely ours, so it must not be deleted.
    Unsure,
    Ours,
}

/// Copies `$1` to `$2` for a file like `like`. Its owner and rights are set as [`crate::sftp::Writer::dress`]
/// does, through the open file. A system without `/proc` keeps the copy private.
///
/// What is read must still have the owner and rights of `like`. Otherwise someone swapped it for
/// a link to a file that they may not read, and they would get to read the copy.
fn copy_script(like: &Meta) -> String {
    let mut script = "set -C; umask 077; exec 4< \"$1\" || exit 1; exec 3> \"$2\" || exit 1\n\
                      cat <&4 >&3 || { rm -f -- \"$2\"; exit 1; }"
        .to_owned();
    if let (Some((user, group)), Some(mode)) = (like.owner, like.mode) {
        let (from, to) = ("/proc/self/fd/4", "/proc/self/fd/3");
        let kind = 0o100_000;
        script += &format!(
            "\n{{ [ \"$(stat -L -c '%u %g %f' {from})\" = '{user} {group} {:x}' ] && \
             chown {user}:{group} {to} && chmod {mode:o} {to}; }} 2>/dev/null",
            kind | mode
        );
    }
    script + "\nexit 0"
}

/// Reads what [`LIST`] prints. A name with a line break in it can only garble itself: whatever
/// comes out is a name in the same folder.
fn read_list(out: &[u8]) -> Vec<(Vec<u8>, Meta)> {
    let mut entries: Vec<(Vec<u8>, Meta)> = Vec::new();
    let mut followed = false;
    let mut at = std::collections::HashMap::new();
    for line in out.split(|&b| b == b'\n') {
        if line == b"//" {
            followed = true;
            at = entries
                .iter()
                .enumerate()
                .map(|(i, (name, _))| (name.clone(), i))
                .collect();
            continue;
        }
        let Some((name, meta)) = read_line(line) else {
            continue;
        };
        if !followed {
            entries.push((name, meta));
        } else if let Some(&i) = at.get(&name)
            && entries[i].1.link
        {
            entries[i].1 = Meta { link: true, ..meta };
        }
    }
    entries
}

fn read_line(line: &[u8]) -> Option<(Vec<u8>, Meta)> {
    let mut parts = line.splitn(6, |&b| b == b' ');
    let numbers: Vec<_> = parts.by_ref().take(5).collect();
    let name = parts.next().filter(|n| !n.is_empty())?;
    let meta = Meta::parse(std::str::from_utf8(&numbers.join(&b' ')).ok()?)?;
    Some((name.to_vec(), meta))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is copied was swapped for another file after it was looked at.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_copy_of_another_file_stays_private() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("from");
        std::fs::write(&from, "secret").unwrap();
        let now = std::fs::metadata(&from).unwrap();
        let like = Meta {
            kind: Kind::File,
            link: false,
            size: 6,
            modified: None,
            nanos: 0,
            mode: Some(0o644),
            owner: Some((now.uid(), now.gid())),
        };
        for (mode, copied) in [(0o600, 0o600), (0o644, 0o644)] {
            std::fs::set_permissions(&from, PermissionsExt::from_mode(mode)).unwrap();
            let to = dir.path().join(format!("to{mode}"));
            let run = std::process::Command::new("/bin/sh")
                .args(["-c", &copy_script(&like), "sh"])
                .args([&from, &to])
                .status();
            assert!(run.unwrap().success());
            assert_eq!(std::fs::read(&to).unwrap(), b"secret");
            assert_eq!(std::fs::metadata(&to).unwrap().mode() & 0o777, copied);
        }
    }

    #[test]
    fn a_list_is_read_with_its_links_followed() {
        let out = b"41ed 4096 1700000000 0 0 conf d\na1ff 7 1700000001 0 0 live\n\
                    a1ff 7 1700000001 0 0 broken\nnonsense\n//\n\
                    41ed 4096 1700000000 0 0 conf d\n81a0 512 1700000002 0 101 live\n";
        let list = read_list(out);
        let names: Vec<_> = list.iter().map(|(n, _)| &n[..]).collect();
        assert_eq!(names, [&b"conf d"[..], b"live", b"broken"]);
        assert_eq!(list[0].1.kind, Kind::Folder);
        let live = list[1].1;
        assert!(live.link && live.kind == Kind::File && live.mode == Some(0o640));
        assert_eq!((live.size, live.owner), (512, Some((0, 101))));
        assert!(list[2].1.link && list[2].1.kind == Kind::Other);
    }

    #[test]
    fn a_complaint_is_kept_short() {
        let said = reason(1, b"sh: 1: cannot create /etc/x: Permission denied\n");
        assert_eq!(said, "Permission denied");
        assert!(reason(127, b"exec: \"/bin/sh\": not found").contains("no shell"));
    }
}
