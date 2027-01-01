//! Hosts from other programs and files, and the list written out.

use tty_lang::{t, tf};

use rune::{FileDialogOptions, Tx};
use tty_core::import::readable;
use tty_core::setup::lacks_key;
use tty_core::{Forward, Host, import};

use crate::confirms::Sure;
use crate::dialogs::Dialog;
use crate::state::Window;

/// More than any session file, and little enough to read at once.
const LARGEST_IMPORT: u64 = 16 << 20;

impl Window {
    /// Any file with hosts in it, whoever wrote it.
    pub fn pick_import(&mut self, tx: &mut Tx) {
        let options = FileDialogOptions {
            title: t("Import from Lux, MobaXterm, PuTTY, mRemoteNG, Devolutions, CSV and more")
                .into(),
            ..Default::default()
        };
        crate::picker::open_file(&self.link, tx, options, |s: &mut Window, picked, tx| {
            let path = match picked {
                Ok(Some(path)) => path,
                Ok(None) => return,
                Err(e) => return s.say(tf!("File dialog failed. {e}", e)),
            };
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let bytes = match read(&path) {
                Ok(bytes) => bytes,
                Err(e) => return s.say(format!("{name}: {e}")),
            };
            if crate::setup::is_one(&bytes) {
                return s.open_setup(&name, bytes, tx);
            }
            match import::any(&name, &bytes) {
                Ok(found) => s.offer_import(found, tx),
                Err(e) => s.say(format!("{name}: {e}")),
            }
        });
    }

    /// Reads PuTTY's sessions from where it keeps them on this PC.
    pub fn import_putty(&mut self, tx: &mut Tx) {
        #[cfg(windows)]
        match import::saved_putty() {
            Ok(found) => self.offer_import(found, tx),
            Err(e) => self.say(tf!("Reading PuTTY sessions failed. {e}", e)),
        }
        #[cfg(not(windows))]
        self.pick_import(tx);
    }

    /// What to add when the hosts were exported.
    pub fn not_exported(&self) -> String {
        match self.library.problems().len() {
            0 => String::new(),
            1 => t(", excluding 1 invalid").into(),
            n => tf!(", excluding {n} invalid", n),
        }
    }

    pub fn export_hosts(&mut self, tx: &mut Tx) {
        let options = FileDialogOptions {
            title: t("Export hosts").into(),
            file_name: Some("hosts.csv".into()),
            ..Default::default()
        };
        crate::picker::save_file(
            &self.link,
            tx,
            options,
            |s: &mut Window, picked, _| match picked {
                Ok(Some(path)) => {
                    // With the mark that tells Excel which letters these are.
                    let table = format!("\u{feff}{}", import::export(&s.library));
                    match std::fs::write(&path, table) {
                        Ok(()) => {
                            let missing = s.not_exported();
                            s.say(tf!(
                                "Hosts exported to {path}{missing}",
                                path = path.display(),
                                missing
                            ));
                        }
                        Err(e) => s.say(format!("{}: {e}", path.display())),
                    }
                }
                Ok(None) => {}
                Err(e) => s.say(tf!("File dialog failed. {e}", e)),
            },
        );
    }

    pub fn import_ssh_config(&mut self, tx: &mut Tx) {
        let Some(path) = std::env::home_dir().map(|h| h.join(".ssh").join("config")) else {
            return;
        };
        match import::ssh_config_file(&path) {
            Ok(found) => self.offer_import(found, tx),
            Err(e) => self.say(format!("{}: {e}", path.display())),
        }
    }

    pub fn offer_import(&mut self, found: import::Imported, tx: &mut Tx) {
        let dialog = self.import_dialog(found);
        self.show(dialog, tx);
    }

    /// The question before hosts are added, with what does not come along and what they do.
    pub fn import_dialog(&self, found: import::Imported) -> Dialog {
        let default_serial = tty_core::SerialSettings::default();
        let known = |h: &Host| {
            let same = |o: &Host| {
                (o.protocol, o.title(), o.target(), &o.folder)
                    == (h.protocol, h.title(), h.target(), &h.folder)
                    && (o.protocol != tty_core::Protocol::Serial
                        || o.serial.as_ref().unwrap_or(&default_serial)
                            == h.serial.as_ref().unwrap_or(&default_serial))
            };
            self.library.hosts().iter().any(same)
        };
        let all = found.hosts.len();
        let new = found.hosts.into_iter().filter(|h| !known(h));
        let (risky, mut new): (Vec<Host>, Vec<Host>) =
            new.partition(|h| self.library.takes_over(h.title()));
        for host in new.iter_mut().filter(|h| lacks_key(h)) {
            let path = readable(&host.key_file);
            host.import_notes
                .push(tf!("Key file not found: {path}", path));
        }
        let mut words = String::from(t("Passwords are not imported."));
        let here = all - new.len() - risky.len();
        if here > 0 {
            words.push_str(&tf!(" {here} already in the list.", here));
        }
        if !risky.is_empty() {
            let names: Vec<&str> = risky.iter().map(Host::title).collect();
            words.push_str(&tf!(
                " Skipped, existing hosts would route through them: {names}.",
                names = names.join(t(", "))
            ));
        }
        if !found.skipped.is_empty() {
            // A vault has many entries that are no hosts, more than a dialog can list.
            const NAMED: usize = 12;
            let mut names = found.skipped[..found.skipped.len().min(NAMED)].join(t(", "));
            if let Some(more) = found.skipped.len().checked_sub(NAMED + 1) {
                names.push_str(&tf!(" and {more} more", more = more + 1));
            }
            words.push_str(&tf!(" Skipped, unsupported: {names}.", names));
        }
        if found.keys_elsewhere > 0 {
            let which = match found.keys_elsewhere {
                1 => t("1 key file on a network path skipped").to_owned(),
                n => tf!("{n} key files on network paths skipped", n),
            };
            words.push_str(&tf!(
                " {which}: opening it could leak the Windows password.",
                which
            ));
        }
        if !found.ignored.is_empty() {
            let names: Vec<&str> = found.ignored.iter().copied().collect();
            words.push_str(&tf!(
                " Unsupported settings not imported: {names}.",
                names = names.join(t(", "))
            ));
        }
        // What the hosts do comes first, as a long list scrolls.
        let title = |host: &Host| readable(host.title());
        let mut details = Vec::new();
        let mut section = |head: &str, lines: Vec<String>| {
            if !lines.is_empty() {
                details.push(format!("{head}\n{}", lines.join("\n")));
            }
        };
        let starts = new.iter().filter(|h| !h.start.is_empty());
        let starts = starts.map(|h| format!("{}: {}", title(h), h.start));
        let starts: Vec<String> = starts.collect();
        if !starts.is_empty() {
            let count = starts.len();
            words.push_str(&tf!(" Startup commands: {count}.", count));
        }
        section(t("Startup commands, typed on connect:"), starts);
        let ports = new.iter().flat_map(|host| {
            let line = move |p: &Forward| match p.is_anywhere() {
                true => tf!(
                    "{host}: {port} leads anywhere (socks)",
                    host = title(host),
                    port = p.here
                ),
                false => tf!(
                    "{host}: {port} leads to {target}",
                    host = title(host),
                    port = p.here,
                    target = p.target()
                ),
            };
            host.ports.iter().map(line)
        });
        let ports: Vec<String> = ports.collect();
        if !ports.is_empty() {
            let count = ports.len();
            words.push_str(&tf!(" Local ports opened on connect: {count}.", count));
        }
        section(t("Local ports opened on connect:"), ports);
        let remotes = new.iter().flat_map(|host| {
            let line = move |p: &Forward| {
                tf!(
                    "{host}: remote port {port} leads to {target} from this computer",
                    host = title(host),
                    port = p.here,
                    target = p.target()
                )
            };
            host.remote_ports.iter().map(line)
        });
        let remotes: Vec<String> = remotes.collect();
        if !remotes.is_empty() {
            let count = remotes.len();
            words.push_str(&tf!(" Remote ports opened on connect: {count}.", count));
        }
        section(t("Remote ports opened on connect:"), remotes);
        let notes = new.iter().flat_map(|host| {
            let notes = host.import_notes.iter();
            notes.map(|note| format!("{}: {note}", title(host)))
        });
        section(t("Needs attention, marked in the list:"), notes.collect());
        let details = details.join("\n\n");
        if found.locked > 0 {
            words.push_str(&tf!(" {n} encrypted entries skipped.", n = found.locked));
        }
        let mut dialog = match new.len() {
            0 => Dialog::message(t("Nothing new to import"), words),
            1 => Dialog::confirm(
                t("Import 1 host?").into(),
                &words,
                t("Import"),
                false,
                Sure::Import(new),
            ),
            n => Dialog::confirm(
                tf!("Import {n} hosts?", n),
                &words,
                t("Import"),
                false,
                Sure::Import(new),
            ),
        };
        if let Dialog::Confirm(confirm) = &mut dialog {
            confirm.quote = details;
        }
        dialog
    }
}

fn read(path: &std::path::Path) -> std::io::Result<Vec<u8>> {
    if std::fs::metadata(path)?.len() > LARGEST_IMPORT {
        return Err(std::io::Error::other(t("file too large")));
    }
    std::fs::read(path)
}
