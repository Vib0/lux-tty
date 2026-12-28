//! What keeps sessions going: connecting again, opening the last ones, and writing logs.

use std::path::PathBuf;
use std::time::{Duration, SystemTime};
use tty_lang::{t, tf};

use rune::Tx;
use tokio::net::TcpStream;
use tokio::time::{sleep, timeout};
use tty_core::{HostId, NAME, OpenTabs, Protocol};
use tty_session::Log;

use crate::layout::{Layout, PaneId};
use crate::state::{Run, Source, Window};

/// How long a server that went away is waited for.
const PATIENCE: Duration = Duration::from_secs(30 * 60);
const TRY: Duration = Duration::from_secs(5);
/// More than this at start are a mistake.
const MOST_TABS: usize = 50;

impl Window {
    /// Connects a lost session again once its server answers. Until then the last output stays.
    pub fn wait_for(&mut self, id: PaneId) {
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        let Source::Remote(host) = &pane.source else {
            return;
        };
        // The way there starts at the first jump host.
        let Some(first) = self
            .library
            .route(host)
            .ok()
            .and_then(|r| r.into_iter().next())
        else {
            return;
        };
        if let Run::Ended(reason) = &mut pane.run {
            reason.push_str(t(". Waiting for the server"));
        }
        let start = pane.start_count();
        let answers = async move {
            let place = (first.address.as_str(), first.port());
            let begin = tokio::time::Instant::now();
            let mut pause = Duration::from_secs(2);
            while begin.elapsed() < PATIENCE {
                sleep(pause).await;
                if let Ok(Ok(_)) = timeout(TRY, TcpStream::connect(place)).await {
                    return true;
                }
                pause = (pause * 2).min(Duration::from_secs(30));
            }
            false
        };
        // Held by the pane, so closing it ends the waiting.
        let waiting = self.link.run(answers, move |s, back, tx| {
            let Some(pane) = s.panes.get_mut(&id) else {
                return;
            };
            if pane.start_count() != start || !matches!(pane.run, Run::Ended(_)) {
                return;
            }
            if back {
                s.start(id, tx);
                if let Some(pane) = s.panes.get_mut(&id) {
                    pane.unattended = true;
                }
            } else {
                pane.run = Run::Ended(t("Server unreachable").into());
            }
        });
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.wait_on(waiting);
        }
    }

    /// Something was printed in a tab that is not in view. True when that is news.
    pub fn mark_news(&mut self, id: PaneId) -> bool {
        let mut tabs = self.tabs.iter_mut();
        let tab = tabs.find(|t| t.layout.panes().contains(&id));
        tab.is_some_and(|tab| !std::mem::replace(&mut tab.news, true))
    }

    /// The tab a host is open in.
    pub fn open_at(&self, host: HostId) -> Option<PaneId> {
        let mut panes = self.panes.iter();
        let here = |s: &Source| matches!(s, Source::Remote(h) | Source::Desktop(h) if h.id == host);
        panes.find(|(_, p)| here(&p.source)).map(|(id, _)| *id)
    }

    /// Writes down which hosts are open.
    pub fn remember_tabs(&mut self) {
        let Some(paths) = self.paths.as_ref().filter(|_| self.settings.reopen) else {
            return;
        };
        let hosts = |id: &PaneId| match &self.panes.get(id)?.source {
            Source::Remote(host) | Source::Desktop(host) => {
                Some(host.id).filter(|id| self.library.host(*id).is_some())
            }
            _ => None,
        };
        let tabs = self.tabs.iter();
        let tabs = tabs.map(|t| t.layout.panes().iter().filter_map(hosts).collect());
        let tabs = OpenTabs {
            tabs: tabs.filter(|t: &Vec<HostId>| !t.is_empty()).collect(),
        };
        if let Err(e) = tty_core::save(&paths.open, &tabs) {
            self.say(tf!("Saving open tabs failed. {e}", e));
        }
    }

    /// Opens the hosts of last time. Each connects when its tab is looked at.
    pub fn reopen_tabs(&mut self) {
        let Some(paths) = self.paths.as_ref().filter(|_| self.settings.reopen) else {
            return;
        };
        let last: OpenTabs = tty_core::load(&paths.open).unwrap_or_default();
        for hosts in last.tabs.into_iter().take(MOST_TABS) {
            let hosts = hosts.iter().filter_map(|id| self.library.host(*id));
            let sources: Vec<_> = hosts
                .filter_map(|h| match h.protocol {
                    Protocol::Ssh => Some(Source::Remote(Box::new(h.clone()))),
                    Protocol::Vnc => Some(Source::Desktop(Box::new(h.clone()))),
                    Protocol::Rdp if h.own_window || !tty_rdp::is_here() => None,
                    Protocol::Rdp => Some(Source::Desktop(Box::new(h.clone()))),
                })
                .collect();
            let panes: Vec<PaneId> = sources.into_iter().map(|s| self.add_pane(s)).collect();
            if let Some(first) = panes.first() {
                let tab = self.new_tab(Layout::grid(&panes), *first);
                self.tabs.push(tab);
            }
        }
    }

    pub fn toggle_log(&mut self, id: PaneId) {
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        match pane.log.take() {
            Some(path) => {
                if let Some(session) = &pane.session {
                    session.log(None);
                }
                self.say(tf!("The log is in {path}", path = path.display()));
            }
            None => {
                if let Some(path) = self.start_log(id) {
                    self.say(tf!("Logging to {path}", path = path.display()));
                }
            }
        }
    }

    /// Writes what a session prints from now on to a file of its own.
    pub fn start_log(&mut self, id: PaneId) -> Option<PathBuf> {
        let folder = logs()?;
        let pane = self.panes.get_mut(&id)?;
        let session = pane.session.as_ref()?;
        let name = format!("{} {}", pane.name(), today());
        match Log::create(&folder, &name) {
            Ok(log) => {
                let path = log.path().to_owned();
                session.log(Some(log));
                pane.log = Some(path.clone());
                Some(path)
            }
            Err(e) => {
                self.say(format!("{}: {e}", folder.display()));
                None
            }
        }
    }

    /// Takes the old key of a server off the record, and connects again to be asked about the new.
    pub fn forget_key(&mut self, id: PaneId, tx: &mut Tx) {
        let Some(stranger) = self.panes.get_mut(&id).and_then(|p| p.stranger.take()) else {
            return;
        };
        match tty_ssh::forget(&stranger.file, &stranger.host, stranger.port) {
            Ok(()) => self.start(id, tx),
            Err(e) => {
                self.say(format!("{}: {e}", stranger.file.display()));
                if let Some(pane) = self.panes.get_mut(&id) {
                    pane.stranger = Some(stranger);
                }
            }
        }
    }
}

/// Where logs go.
pub fn logs() -> Option<PathBuf> {
    let home = std::env::home_dir()?;
    let documents = home.join("Documents");
    let folder = if documents.is_dir() { documents } else { home };
    Some(folder.join(format!("{NAME} logs")))
}

/// Such as 2026-12-24.
pub fn today() -> String {
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    let days = now.map_or(0, |now| now.as_secs() / 86_400);
    let (year, month, day) = date(days as i64);
    format!("{year}-{month:02}-{day:02}")
}

/// The date so many days after 1 January 1970.
fn date(days: i64) -> (i64, i64, i64) {
    // Years that begin in March have their extra day at the end.
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day = days.rem_euclid(146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    (year + era * 400 + i64::from(month <= 2), month, day)
}

#[cfg(test)]
mod tests {
    use super::date;

    #[test]
    fn days_become_dates() {
        assert_eq!(date(0), (1970, 1, 1));
        assert_eq!(date(11_016), (2000, 2, 29));
        assert_eq!(date(20_811), (2026, 12, 24));
    }
}
