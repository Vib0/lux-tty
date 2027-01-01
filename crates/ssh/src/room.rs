//! What tabs share on one connection, as a server lets only a few sessions run over it. OpenSSH
//! allows 10 (`MaxSessions`), and each terminal is one of them.
//!
//! When the server refuses one more, helpers that nobody waits for end to make room. They start
//! again when they are needed.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use russh::client::Msg;
use russh::{Channel, ChannelOpenFailure, ChannelWriteHalf};
use tokio::sync::oneshot;
use tokio::time::{sleep, timeout};

use crate::files::{Files, RemotePath};
use crate::talk::Talk;
use crate::way::Way;
use crate::{Connection, Error};

/// SFTP sessions of a connection. Tabs beyond that share them.
const SFTPS: usize = 2;
/// How long one that is shared may take to show that it still works.
const ANSWERS: Duration = Duration::from_secs(3);
/// The server counts a session until its program has ended.
const ENDS: [Duration; 4] = [
    Duration::from_millis(30),
    Duration::from_millis(70),
    Duration::from_millis(150),
    Duration::from_millis(300),
];
/// Once more for one that is slow to end, as in a container, when nothing else can.
const LAST: Duration = Duration::from_millis(1500);

/// A shell that stays open for questions, for all who ask in the same place.
#[derive(Default)]
pub(crate) struct Desk {
    /// Open for the next question, once there was one.
    pub talk: tokio::sync::Mutex<Option<Talk>>,
    used: Mutex<Option<Instant>>,
}

impl Desk {
    pub fn is_used(&self) {
        *lock(&self.used) = Some(Instant::now());
    }
}

/// The side of a watch that ends it.
pub(crate) struct Leash {
    pub to: ChannelWriteHalf<Msg>,
    /// It was ended to make room.
    pub ended: AtomicBool,
}

#[derive(Default)]
pub(crate) struct Room {
    /// By the command that leads to the place.
    desks: Mutex<HashMap<String, Weak<Desk>>>,
    watches: Mutex<Vec<Weak<Leash>>>,
    /// A watch had to end. Until there is room again, none ends a shell, or the two would take
    /// turns at it.
    crowded: AtomicBool,
    /// Each with the folder it starts in.
    sftps: Mutex<Vec<(Weak<Way>, RemotePath)>>,
    /// One at a time, so that tabs that open together don't each get one of their own.
    opening: tokio::sync::Mutex<()>,
}

/// What may end for a new session.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Yields {
    Shells,
    /// Also what only watches.
    All,
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

/// As the server says it.
pub(crate) fn no_room() -> Error {
    russh::Error::ChannelOpenFailure(ChannelOpenFailure::ResourceShortage).into()
}

impl Room {
    pub fn desk(&self, before: &str) -> Arc<Desk> {
        let mut desks = lock(&self.desks);
        if let Some(desk) = desks.get(before).and_then(Weak::upgrade) {
            return desk;
        }
        desks.retain(|_, desk| desk.strong_count() > 0);
        let desk = Arc::default();
        desks.insert(before.to_owned(), Arc::downgrade(&desk));
        desk
    }

    pub fn watched(&self, leash: &Arc<Leash>) {
        let mut watches = lock(&self.watches);
        watches.retain(|w| w.strong_count() > 0);
        watches.push(Arc::downgrade(leash));
    }

    /// Ends the shell that was idle for longest. False when none is.
    fn end_shell(&self) -> bool {
        let desks: Vec<_> = lock(&self.desks)
            .values()
            .filter_map(Weak::upgrade)
            .collect();
        let idle = desks.iter().filter_map(|desk| {
            // One that is asked something is locked.
            let talk = desk.talk.try_lock().ok().filter(|talk| talk.is_some())?;
            Some((*lock(&desk.used), talk))
        });
        let oldest = idle.min_by_key(|(used, _)| *used);
        oldest.is_some_and(|(_, mut talk)| talk.take().is_some())
    }

    async fn end_watches(&self) -> bool {
        let watches = std::mem::take(&mut *lock(&self.watches));
        let mut any = false;
        for leash in watches.iter().filter_map(Weak::upgrade) {
            self.crowded.store(true, Ordering::Relaxed);
            leash.ended.store(true, Ordering::Relaxed);
            let _ = leash.to.eof().await;
            any |= leash.to.close().await.is_ok();
        }
        any
    }

    /// The SFTP sessions in use, the one with the fewest users first.
    fn sftps(&self) -> Vec<(Arc<Way>, RemotePath)> {
        let mut sftps = lock(&self.sftps);
        sftps.retain(|(way, _)| way.strong_count() > 0);
        let open = sftps.iter();
        let mut open: Vec<_> = open
            .filter_map(|(way, home)| Some((way.upgrade()?, home.clone())))
            .collect();
        open.sort_by_key(|(way, _)| Arc::strong_count(way));
        open
    }
}

impl Connection {
    /// A new session, for something a person waits for. What `yields` names ends for it if the
    /// server has no room.
    pub(crate) async fn channel(&self, yields: Yields) -> Result<Channel<Msg>, Error> {
        let mut refused = match self.spare_channel().await {
            Err(e) if e.is_no_room() => e,
            other => return other,
        };
        let mut any = false;
        loop {
            let ended =
                self.room.end_shell() || yields == Yields::All && self.room.end_watches().await;
            if !ended {
                if !any {
                    return Err(refused);
                }
                sleep(LAST).await;
                return self.spare_channel().await;
            }
            any = true;
            for wait in ENDS {
                sleep(wait).await;
                refused = match self.spare_channel().await {
                    Err(e) if e.is_no_room() => e,
                    other => return other,
                };
            }
        }
    }

    /// A new session for a watch.
    pub(crate) async fn watch_channel(&self) -> Result<Channel<Msg>, Error> {
        if !self.room.crowded.load(Ordering::Relaxed) {
            return self.channel(Yields::Shells).await;
        }
        let channel = self.spare_channel().await?;
        self.room.crowded.store(false, Ordering::Relaxed);
        Ok(channel)
    }

    /// A new session, if there is room.
    pub(crate) async fn spare_channel(&self) -> Result<Channel<Msg>, Error> {
        let server = self.server().clone();
        let (to, opened) = oneshot::channel();
        // On its own, so that one that nobody waits for any more is closed when it comes. The
        // server would count it for as long as the connection lasts.
        tokio::spawn(async move {
            if let Err(Ok(late)) = to.send(server.channel_open_session().await) {
                let _ = late.close().await;
            }
        });
        Ok(opened.await.map_err(|_| russh::Error::Disconnect)??)
    }

    /// Opens the server's files. Tabs share what they go through when there are several.
    pub async fn files(self: &Arc<Self>) -> Result<Files, Error> {
        // Not for long, if the one before gets no answer.
        let _turn = timeout(ANSWERS, self.room.opening.lock()).await;
        let open = self.room.sftps();
        if open.len() >= SFTPS
            && let Some(files) = self.shared_files(&open, false).await
        {
            return Ok(files);
        }
        let channel = match self.channel(Yields::All).await {
            Err(e) if e.is_no_room() => return self.shared_files(&open, true).await.ok_or(e),
            other => other?,
        };
        channel.request_subsystem(true, "sftp").await?;
        let files = self.sftp(channel).await?;
        let new = (Arc::downgrade(files.way()), files.home().clone());
        lock(&self.room.sftps).push(new);
        Ok(files)
    }

    /// The first of these that still answers. With `slow` also one that takes its time, as during
    /// a large copy.
    async fn shared_files(
        self: &Arc<Self>,
        open: &[(Arc<Way>, RemotePath)],
        slow: bool,
    ) -> Option<Files> {
        for (way, home) in open {
            let works = match timeout(ANSWERS, way.resolve(home)).await {
                Ok(answer) => answer.is_ok(),
                Err(_) => slow,
            };
            if works {
                return Some(Files::new(self.clone(), way.clone(), home.clone()));
            }
        }
        None
    }
}
