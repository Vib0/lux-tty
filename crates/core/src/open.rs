//! Which tabs were open. Only what names a thing is kept, and it is looked up again in the lists
//! of the app: nothing in these files is run.

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::{GuestKind, HostId, Mux, StoreError};

/// A note older than this was left by a restart that never came.
const FRESH: Duration = Duration::from_secs(10 * 60);

/// `open.toml` for the setting, and `reopen.toml` for the one start after an update.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OpenTabs {
    /// The seconds since 1970, in a note for one start.
    #[serde(skip_serializing_if = "Option::is_none")]
    at: Option<u64>,
    /// Which tab was in front.
    pub active: usize,
    pub tabs: Vec<OpenTab>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OpenTab {
    /// Up to 0.1.3, only hosts were written down.
    Hosts(Vec<HostId>),
    Tab {
        /// Which of its panes had the keyboard.
        focus: usize,
        /// In reading order. The two sides of a split come after it.
        parts: Vec<OpenPart>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OpenPart {
    Split {
        across: bool,
        ratio: f32,
    },
    Host(HostId),
    Guest {
        host: HostId,
        kind: GuestKind,
        id: String,
        /// The Proxmox container it runs in, by number.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lxc: Option<String>,
    },
    Session {
        host: HostId,
        mux: Mux,
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lxc: Option<String>,
    },
    /// A local shell, by its name.
    Shell(String),
}

fn now() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |now| now.as_secs())
}

impl OpenTabs {
    /// Leaves a note for the next start.
    pub fn leave(mut self, path: &Path) -> Result<(), StoreError> {
        self.at = Some(now());
        crate::save(path, &self)
    }

    /// Takes the note, if there is one. It is gone before anything in it opens, so a crash can't
    /// repeat itself, and only one of two windows gets it.
    pub fn take(path: &Path) -> Option<OpenTabs> {
        let note = crate::load::<OpenTabs>(path);
        // Windows refuses while a virus scanner looks at it.
        let gone = (0..10).any(|attempt| {
            if attempt > 0 && path.exists() {
                std::thread::sleep(Duration::from_millis(50));
            }
            std::fs::remove_file(path).is_ok()
        });
        if !gone {
            return None;
        }
        let fresh = |at: u64| now().abs_diff(at) <= FRESH.as_secs();
        note.ok().filter(|note| note.at.is_some_and(fresh))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tabs() -> OpenTabs {
        let parts = vec![
            OpenPart::Split {
                across: true,
                ratio: 0.25,
            },
            OpenPart::Host(HostId(3)),
            OpenPart::Split {
                across: false,
                ratio: 0.5,
            },
            OpenPart::Guest {
                host: HostId(3),
                kind: GuestKind::Docker,
                id: "0123456789ab".into(),
                lxc: Some("102".into()),
            },
            OpenPart::Session {
                host: HostId(3),
                mux: Mux::Tmux,
                id: "$1".into(),
                lxc: None,
            },
        ];
        let shell = vec![OpenPart::Shell("bash".into())];
        OpenTabs {
            at: None,
            active: 1,
            tabs: vec![
                OpenTab::Tab { focus: 2, parts },
                OpenTab::Tab {
                    focus: 0,
                    parts: shell,
                },
            ],
        }
    }

    #[test]
    fn tabs_come_back_from_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("open.toml");
        crate::save(&path, &tabs()).unwrap();
        assert_eq!(crate::load::<OpenTabs>(&path).unwrap(), tabs());
    }

    #[test]
    fn a_list_of_hosts_still_loads() {
        let old: OpenTabs = toml::from_str("tabs = [[1, 2], [3]]").unwrap();
        let hosts = [vec![HostId(1), HostId(2)], vec![HostId(3)]];
        assert_eq!(old.tabs, hosts.map(OpenTab::Hosts));
        assert_eq!(old.active, 0);
    }

    #[test]
    fn a_note_is_good_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("reopen.toml");
        assert_eq!(OpenTabs::take(&path), None);
        tabs().leave(&path).unwrap();
        assert_eq!(OpenTabs::take(&path).unwrap().tabs, tabs().tabs);
        assert_eq!(OpenTabs::take(&path), None);
    }

    #[test]
    fn a_note_that_is_old_or_broken_is_thrown_away() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("reopen.toml");
        let old = OpenTabs {
            at: Some(now() - FRESH.as_secs() - 60),
            ..tabs()
        };
        for text in [toml::to_string(&old).unwrap(), "tabs = 1".into()] {
            std::fs::write(&path, text).unwrap();
            assert_eq!(OpenTabs::take(&path), None);
            assert!(!path.exists());
        }
    }
}
