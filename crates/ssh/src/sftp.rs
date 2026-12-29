//! SFTP with many questions on their way at the same time.
//!
//! Every question takes a trip to the server, and most of the time files take is spent on those.
//! So none of them waits for the one before it, unless it needs its answer.

use std::pin::Pin;
use std::sync::Arc;
use tty_lang::t;

use futures_util::stream::{FuturesOrdered, FuturesUnordered};
use futures_util::{FutureExt, StreamExt};
use russh_sftp::client::RawSftpSession;
use russh_sftp::client::error::Error as Failure;
use russh_sftp::client::rawsession::{Limits, SftpResult};
use russh_sftp::extensions::{FSYNC, LIMITS};
use russh_sftp::protocol::{Data, FileAttributes, OpenFlags, SftpHandle, Status, StatusCode};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::runtime::Handle as Runtime;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::root::Looks;
use crate::way::Meta;
use crate::{Error, RemotePath};

/// What every server takes at once.
const PIECE: usize = 32 << 10;
/// The most that is asked for at once, where a server says that it can.
const LARGEST: u64 = 255 << 10;
/// Pieces on their way at the same time, for all files together. More would make everything else
/// wait behind them, and run out of time on a slow line.
const READS: usize = 128;
const WRITES: usize = 64;
/// Questions for more of one folder. A small one is read with the first two.
const FIRST_ASKED: usize = 2;
const MOST_ASKED: usize = 32;
/// A folder with more than this has no end. That is some 250,000 names of usual length.
const MOST: usize = 32 << 20;
/// What an answer and an entry count for, besides their text.
const ANSWER: usize = 256;
const ENTRY: usize = 40;
/// Links followed at the same time.
const LINKS: usize = 256;
/// Seconds the server has for an answer.
const PATIENCE: u64 = 60;

pub struct Sftp {
    raw: Arc<RawSftpSession>,
    /// The length of one read.
    piece: u32,
    /// The length of one write.
    written: usize,
    can_sync: bool,
    reads: Arc<Semaphore>,
    writes: Arc<Semaphore>,
    /// Only beside root's files.
    looks: Option<Looks>,
}

impl Sftp {
    pub fn with(self, looks: Looks) -> Sftp {
        let looks = Some(looks);
        Sftp { looks, ..self }
    }

    pub fn can_look_as_root(&self) -> bool {
        self.looks.as_ref().is_some_and(Looks::can_look)
    }

    /// What [`tty_core::LOOK_AS_ROOT`] prints now, if these are root's files.
    pub async fn look_as_root(&self) -> Result<Option<String>, Error> {
        match &self.looks {
            Some(looks) => looks.look(self).await,
            None => Ok(None),
        }
    }

    /// Writes a short text, in one piece, to something that is there and takes them one after another.
    pub async fn append(&self, path: &RemotePath, bytes: &[u8]) -> Result<(), Error> {
        let how = OpenFlags::WRITE | OpenFlags::APPEND;
        let opened = self.raw.open(&path.0, how, FileAttributes::empty()).await?;
        let open = Open::new(self, opened.handle);
        self.raw
            .write(open.handle.clone(), 0, bytes.to_vec())
            .await?;
        Ok(())
    }

    /// Also returns the folder it starts in.
    pub async fn new<S>(stream: S) -> Result<(Sftp, RemotePath), Error>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let mut raw = RawSftpSession::new(stream);
        raw.set_timeout(PATIENCE);
        let version = raw.init().await?;
        let can = |what| version.extensions.get(what).is_some_and(|v| v == "1");
        let limits = async {
            match can(LIMITS) {
                true => raw.limits().await.map(Limits::from),
                false => Ok(Limits::default()),
            }
        };
        let (limits, home) = tokio::join!(limits, raw.realpath("."));
        let (limits, home) = (limits?, first(home?.files)?);
        raw.set_limits(limits);
        let piece = limits.read_len.unwrap_or(PIECE as u64).clamp(1, LARGEST);
        let sftp = Sftp {
            raw: Arc::new(raw),
            piece: piece as u32,
            written: limits
                .write_len
                .map_or(PIECE, |l| l.clamp(1, PIECE as u64) as usize),
            can_sync: can(FSYNC),
            reads: Arc::new(Semaphore::new(READS)),
            writes: Arc::new(Semaphore::new(WRITES)),
            looks: None,
        };
        Ok((sftp, home))
    }

    /// The entries of a folder. Links are followed where they lead somewhere.
    pub async fn list(&self, folder: &RemotePath) -> Result<Vec<(Vec<u8>, Meta)>, Error> {
        let handle = self.raw.opendir(&folder.0).await?.handle;
        let open = Open::new(self, handle);
        let mut entries: Vec<(Vec<u8>, Meta)> = Vec::new();
        let (mut asked, mut wanted, mut ended) = (FuturesUnordered::new(), FIRST_ASKED, false);
        let mut came = 0;
        let (mut links, mut waiting) = (FuturesUnordered::new(), Vec::new());
        let follow = async |at: usize, path: RemotePath| (at, self.raw.stat(&path.0).await);
        loop {
            while !ended && asked.len() < wanted {
                asked.push(self.raw.readdir(open.handle.clone()));
            }
            while links.len() < LINKS
                && let Some((at, path)) = waiting.pop()
            {
                links.push(follow(at, path));
            }
            tokio::select! {
                Some(part) = asked.next() => match part {
                    Ok(part) => {
                        // Each answer counts, or one without names could be repeated for ever.
                        came += ANSWER;
                        wanted = (wanted * 2).min(MOST_ASKED);
                        for file in part.files {
                            came += ENTRY + file.filename.as_bytes().len() + file.longname.len();
                            let (name, meta) = (file.filename.into_bytes(), Meta::from(&file.attrs));
                            if meta.link {
                                waiting.push((entries.len(), folder.join(&name)));
                            }
                            entries.push((name, meta));
                        }
                        if came > MOST {
                            return Err(Error::Endless);
                        }
                    }
                    Err(e) if is_end(&e) => ended = true,
                    Err(e) => return Err(e.into()),
                },
                Some((at, target)) = links.next() => {
                    if let Ok(target) = target {
                        entries[at].1 = Meta {
                            link: true,
                            ..Meta::from(&target.attrs)
                        };
                    }
                }
                else => return Ok(entries),
            }
        }
    }

    pub async fn look(&self, path: &RemotePath, follow: bool) -> Result<Meta, Error> {
        let found = match follow {
            true => self.raw.stat(&path.0).await?,
            false => self.raw.lstat(&path.0).await?,
        };
        Ok(Meta::from(&found.attrs))
    }

    pub async fn resolve(&self, path: &RemotePath) -> Result<RemotePath, Error> {
        Ok(first(self.raw.realpath(&path.0).await?.files)?)
    }

    pub async fn create_folder(&self, path: &RemotePath) -> Result<(), Error> {
        let rights = FileAttributes::empty();
        self.raw.mkdir(&path.0, rights).await?;
        Ok(())
    }

    pub async fn rename(&self, from: &RemotePath, to: &RemotePath) -> Result<(), Error> {
        self.raw.rename(&from.0, &to.0).await?;
        Ok(())
    }

    /// Sets the permission bits of what the path leads to.
    pub async fn set_mode(&self, path: &RemotePath, mode: u32) -> Result<(), Error> {
        let mut wanted = FileAttributes::empty();
        wanted.permissions = Some(mode);
        self.raw.setstat(&path.0, wanted).await?;
        Ok(())
    }

    pub async fn remove_file(&self, path: &RemotePath) -> Result<(), Error> {
        self.raw.remove(&path.0).await?;
        Ok(())
    }

    pub async fn remove_folder(&self, path: &RemotePath) -> Result<(), Error> {
        self.raw.rmdir(&path.0).await?;
        Ok(())
    }

    pub async fn read(&self, path: &RemotePath) -> Result<Reader, Error> {
        let attributes = FileAttributes::empty();
        let opened = self.raw.open(&path.0, OpenFlags::READ, attributes).await?;
        Ok(Reader {
            open: Open::new(self, opened.handle),
            room: self.reads.clone(),
            piece: self.piece,
            at: 0,
            wanted: FIRST_ASKED,
            coming: FuturesOrdered::new(),
        })
    }

    /// Opens a file to fill it from its start. With `sync` it is on the server's disk in the end.
    pub async fn write(
        &self,
        path: &RemotePath,
        how: OpenFlags,
        attributes: FileAttributes,
        sync: bool,
    ) -> Result<Writer, Error> {
        let how = how | OpenFlags::WRITE;
        let opened = self.raw.open(&path.0, how, attributes).await?;
        Ok(Writer {
            open: Open::new(self, opened.handle),
            room: self.writes.clone(),
            piece: self.written,
            sync: sync && self.can_sync,
            at: 0,
            coming: FuturesUnordered::new(),
        })
    }
}

/// The path in an answer that has one.
fn first(files: Vec<russh_sftp::protocol::File>) -> SftpResult<RemotePath> {
    let first = files.into_iter().next();
    let first =
        first.ok_or_else(|| Failure::UnexpectedBehavior(t("The server named no path").into()));
    Ok(RemotePath(first?.filename.into_bytes()))
}

fn is_end(e: &Failure) -> bool {
    matches!(e, Failure::Status(s) if s.status_code == StatusCode::Eof)
}

/// Something open on the server. It is closed when this is dropped.
struct Open {
    raw: Arc<RawSftpSession>,
    handle: SftpHandle,
    closed: bool,
    /// To close it on, wherever this is dropped.
    runtime: Runtime,
}

impl Open {
    fn new(sftp: &Sftp, handle: SftpHandle) -> Open {
        Open {
            raw: sftp.raw.clone(),
            handle,
            closed: false,
            runtime: Runtime::current(),
        }
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        if !self.closed {
            let (raw, handle) = (self.raw.clone(), self.handle.clone());
            self.runtime.spawn(async move { raw.close(handle).await });
        }
    }
}

type Coming<T> = Pin<Box<dyn Future<Output = T> + Send>>;

/// A piece of a file: where it starts, how long it should be, and what came.
type Piece = (u64, u32, SftpResult<Data>);

pub struct Reader {
    open: Open,
    room: Arc<Semaphore>,
    piece: u32,
    /// Where the next question starts.
    at: u64,
    /// Questions at the same time. It grows, so that a small file is not asked for in vain.
    wanted: usize,
    coming: FuturesOrdered<Coming<Piece>>,
}

impl Reader {
    /// Whether what is open has the owner and rights of `like`. Otherwise its name was given to
    /// another file since, maybe one that not everybody may read.
    pub async fn is_like(&mut self, like: &Meta) -> bool {
        let now = self.open.raw.fstat(self.open.handle.clone()).await;
        let now = now.map(|now| Meta::from(&now.attrs));
        now.is_ok_and(|now| (now.owner, now.mode) == (like.owner, like.mode))
    }

    /// The next piece, or `None` at the end.
    pub async fn next(&mut self) -> Result<Option<Vec<u8>>, Error> {
        while self.coming.len() < self.wanted {
            self.ask();
        }
        let Some((at, length, came)) = self.coming.next().await else {
            return Ok(None);
        };
        let data = match came {
            Ok(came) => came.data,
            Err(e) if is_end(&e) => Vec::new(),
            Err(e) => return Err(e.into()),
        };
        if data.is_empty() {
            (self.wanted, self.coming) = (0, FuturesOrdered::new());
            return Ok(None);
        }
        if data.len() < length as usize {
            // The end, or as much as this server gives at once. What was asked for behind it
            // leaves a gap, so it goes on from here.
            self.coming = FuturesOrdered::new();
            self.at = at + data.len() as u64;
            self.piece = self.piece.min(data.len().max(4096) as u32);
            self.wanted = 1;
        } else {
            let most = READS / pieces(self.piece) as usize;
            self.wanted = (self.wanted * 2).min(most);
        }
        Ok(Some(data))
    }

    fn ask(&mut self) {
        let (at, length) = (self.at, self.piece);
        let (raw, handle) = (self.open.raw.clone(), self.open.handle.clone());
        let room = self.room.clone();
        self.coming.push_back(Box::pin(async move {
            let _room = room.acquire_many_owned(pieces(length)).await;
            (at, length, raw.read(handle, at, length).await)
        }));
        self.at += u64::from(length);
    }
}

fn pieces(length: u32) -> u32 {
    length.div_ceil(PIECE as u32)
}

pub struct Writer {
    open: Open,
    room: Arc<Semaphore>,
    piece: usize,
    sync: bool,
    at: u64,
    coming: FuturesUnordered<Coming<SftpResult<Status>>>,
}

impl Writer {
    pub async fn push(&mut self, bytes: &[u8]) -> Result<(), Error> {
        for piece in bytes.chunks(self.piece) {
            let room = self.find_room().await?;
            let handle = &self.open.handle;
            let written = self.open.raw.write_nowait(handle, self.at, piece)?;
            self.at += piece.len() as u64;
            self.coming.push(Box::pin(async move {
                let _room = room;
                written.await
            }));
        }
        // An error is told as soon as it is known.
        while let Some(Some(written)) = self.coming.next().now_or_never() {
            written?;
        }
        Ok(())
    }

    /// Waits until another piece may go. Those that have arrived make room for it.
    async fn find_room(&mut self) -> Result<Option<OwnedSemaphorePermit>, Error> {
        let room = self.room.clone().acquire_owned();
        tokio::pin!(room);
        loop {
            tokio::select! {
                room = &mut room => return Ok(room.ok()),
                Some(written) = self.coming.next() => written?,
            };
        }
    }

    async fn arrive(&mut self) -> Result<(), Error> {
        while let Some(written) = self.coming.next().await {
            written?;
        }
        Ok(())
    }

    /// Gives the new file the owner and rights of another. The rights only follow once the owner is
    /// right, so nobody gets to read what they could not before.
    ///
    /// It goes through the open file, never its name: as root, a name that someone else swapped
    /// for a link in the meantime would give them the file it leads to.
    pub async fn dress(&mut self, like: &Meta) -> Result<(), Error> {
        self.arrive().await?;
        let (raw, handle) = (&self.open.raw, &self.open.handle);
        let now = Meta::from(&raw.fstat(handle.clone()).await?.attrs);
        if now.owner != like.owner
            && let Some((user, group)) = like.owner
        {
            let mut wanted = FileAttributes::empty();
            (wanted.uid, wanted.gid) = (Some(user), Some(group));
            raw.fsetstat(handle.clone(), wanted).await?;
        }
        if let Some(mode) = like.mode {
            let mut wanted = FileAttributes::empty();
            wanted.permissions = Some(mode);
            raw.fsetstat(handle.clone(), wanted).await?;
        }
        Ok(())
    }

    /// Returns once everything has arrived.
    pub async fn finish(mut self) -> Result<(), Error> {
        self.arrive().await?;
        if self.sync {
            self.open.raw.fsync(self.open.handle.clone()).await?;
        }
        self.open.closed = true;
        self.open.raw.close(self.open.handle.clone()).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use russh_sftp::protocol::{Handle, Name, SftpString, Version};
    use russh_sftp::server::Handler;

    use super::*;

    /// Gives less at once than it is asked for, and does not say so before.
    struct Sparing(Vec<u8>);

    /// Has folders without end. In `/empty` no answer has a name in it.
    struct Endless;

    impl Handler for Endless {
        type Error = StatusCode;

        fn unimplemented(&self) -> StatusCode {
            StatusCode::OpUnsupported
        }

        async fn realpath(&mut self, id: u32, path: SftpString) -> Result<Name, StatusCode> {
            let files = vec![russh_sftp::protocol::File::dummy(path)];
            Ok(Name { id, files })
        }

        async fn opendir(&mut self, id: u32, path: SftpString) -> Result<Handle, StatusCode> {
            let handle = path.as_bytes().into();
            Ok(Handle { id, handle })
        }

        async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, StatusCode> {
            let count = if handle.as_bytes() == b"/empty" {
                0
            } else {
                1000
            };
            let name = russh_sftp::protocol::File::dummy("name".repeat(50));
            let files = vec![name; count];
            Ok(Name { id, files })
        }
    }

    #[tokio::test]
    async fn a_folder_without_end_is_given_up_and_the_rest_goes_on() {
        let (here, there) = tokio::io::duplex(1 << 20);
        russh_sftp::server::run(there, Endless).await;
        let (sftp, home) = Sftp::new(here).await.unwrap();
        for path in ["/full", "/empty"] {
            let path = RemotePath::absolute(path).unwrap();
            assert!(matches!(sftp.list(&path).await, Err(Error::Endless)));
        }
        assert_eq!(sftp.resolve(&home).await.unwrap(), home);
    }

    impl Handler for Sparing {
        type Error = StatusCode;

        fn unimplemented(&self) -> StatusCode {
            StatusCode::OpUnsupported
        }

        async fn init(
            &mut self,
            _: u32,
            _: std::collections::HashMap<String, String>,
        ) -> Result<Version, StatusCode> {
            Ok(Version::new())
        }

        async fn realpath(&mut self, id: u32, _: SftpString) -> Result<Name, StatusCode> {
            let files = vec![russh_sftp::protocol::File::dummy("/home")];
            Ok(Name { id, files })
        }

        async fn open(
            &mut self,
            id: u32,
            _: SftpString,
            _: OpenFlags,
            _: FileAttributes,
        ) -> Result<Handle, StatusCode> {
            let handle = "file".into();
            Ok(Handle { id, handle })
        }

        async fn read(
            &mut self,
            id: u32,
            _: SftpHandle,
            offset: u64,
            length: u32,
        ) -> Result<Data, StatusCode> {
            let rest = self.0.get(offset as usize..).filter(|r| !r.is_empty());
            let rest = rest.ok_or(StatusCode::Eof)?;
            let data = rest[..rest.len().min(length as usize).min(10_000)].to_vec();
            Ok(Data { id, data })
        }

        async fn close(&mut self, id: u32, _: SftpHandle) -> Result<Status, StatusCode> {
            let (status_code, error_message) = (StatusCode::Ok, String::new());
            let language_tag = String::new();
            Ok(Status {
                id,
                status_code,
                error_message,
                language_tag,
            })
        }
    }

    #[tokio::test]
    async fn a_server_that_gives_little_at_once_gives_all() {
        let content: Vec<u8> = (0..345_678u32).map(|n| (n * 7 + n / 251) as u8).collect();
        let (here, there) = tokio::io::duplex(1 << 16);
        russh_sftp::server::run(there, Sparing(content.clone())).await;
        let (sftp, home) = Sftp::new(here).await.unwrap();
        assert_eq!(home.to_string(), "/home");
        let mut file = sftp.read(&home).await.unwrap();
        let mut came = Vec::new();
        while let Some(part) = file.next().await.unwrap() {
            came.extend(part);
        }
        assert!(came == content);
        assert!(file.next().await.unwrap().is_none());
    }
}
