//! The whole setup in one file: writing it, and a look at what one would change before it does.

use std::collections::HashMap;
use std::path::PathBuf;
use tty_lang::{fill, later, t, tf};

use rune::{El, FileDialogOptions, TextEdit, TextStyle, Tx, col, text};
use rune_kit::{Button, ButtonVariant, Switch, TextInput};
use tty_core::setup::{Count, Setup, missing_keys};
use tty_core::{HostId, NAME, Settings, setup};
use tty_safe::{Counts, Error, Parcel, Place};
use tty_ssh::Zeroizing;

use crate::dialogs::{Act, Dialog, buttons, cancel, labelled, paragraph, primary, setting};
use crate::identity::Waiting;
use crate::look::Look;
use crate::safe::{NEW, Twice, alert, place};
use crate::state::{Window, field};

/// How many things to look at are listed. All of them can be read, so nothing hides behind others.
const MOST_NOTES: usize = 500;

pub struct SetupForm {
    page: Page,
    /// A key is being made, which takes a moment.
    busy: bool,
    error: Option<String>,
    /// The master password was typed for it, so passwords may leave the safe.
    pub proven: bool,
}

enum Page {
    Export {
        identities: bool,
        password: Box<Twice>,
    },
    /// A file that is encrypted.
    Sealed {
        name: String,
        bytes: Vec<u8>,
        password: Box<TextEdit>,
    },
    Look(Box<Preview>),
}

/// What a file has, what of it to take, and what that would do.
struct Preview {
    setup: Setup,
    parcel: Option<Parcel>,
    take: Take,
    hosts: Count,
    tags: Count,
    themes: Count,
    commands: usize,
    settings: bool,
    /// Unknown while the safe is locked.
    identities: Option<Counts>,
    /// What someone who did not write the file themselves should know.
    notes: String,
    /// Identities that are not taken from the file.
    bad_identities: usize,
    missing_keys: usize,
}

#[derive(Clone, Copy)]
struct Take {
    hosts: bool,
    themes: bool,
    commands: bool,
    settings: bool,
    identities: bool,
    /// What is here but differs is replaced.
    replace: bool,
}

impl SetupForm {
    fn new(page: Page) -> SetupForm {
        SetupForm {
            page,
            busy: false,
            error: None,
            proven: false,
        }
    }
}

impl Dialog {
    pub fn export_setup() -> Dialog {
        Dialog::Setup(Box::new(SetupForm::new(Page::Export {
            identities: false,
            password: Box::new(Twice::new("backup")),
        })))
    }
}

/// Whether a file has a whole setup in it, readable or not, or a list of hosts as Lux keeps it.
pub fn is_one(bytes: &[u8]) -> bool {
    Parcel::is_one(bytes) || setup::is_setup(bytes) || setup::is_host_list(bytes)
}

impl Preview {
    fn new(setup: Setup, parcel: Option<Parcel>, here: &Settings) -> Preview {
        // Settings that were never changed are no loss.
        let untouched = Setup::default().settings_for(here) == *here;
        Preview {
            setup,
            bad_identities: parcel.as_ref().map_or(0, Parcel::left_out),
            parcel: parcel.filter(|p| !p.is_empty()),
            take: Take {
                hosts: true,
                themes: true,
                commands: true,
                settings: untouched,
                identities: true,
                replace: false,
            },
            hosts: Count::default(),
            tags: Count::default(),
            themes: Count::default(),
            commands: 0,
            settings: false,
            identities: None,
            notes: String::new(),
            missing_keys: 0,
        }
    }

    fn has_news(&self) -> bool {
        let differ = |c: &Count| c.new + c.other > 0;
        let identities = self.identities.is_none_or(|c| c.new + c.other > 0);
        differ(&self.hosts)
            || differ(&self.tags)
            || differ(&self.themes)
            || self.commands > 0
            || self.settings
            || self.parcel.is_some() && identities
    }

    /// How many things that differ could be replaced.
    fn differ(&self) -> usize {
        let count = |on: bool, n: usize| if on { n } else { 0 };
        count(self.take.hosts, self.hosts.other + self.tags.other)
            + count(self.take.themes, self.themes.other)
            + count(self.take.identities, self.identities.map_or(0, |c| c.other))
    }

    fn look(&mut self, s: &Window) {
        self.hosts = self.setup.compare_hosts(&s.library);
        self.tags = self.setup.compare_tags(&s.library);
        self.themes = self.setup.compare_themes(s.own_themes());
        self.commands = self.setup.new_commands(&s.settings).len();
        self.settings = self.setup.settings_for(&s.settings) != s.settings;
        let safe = s.safe.opened_safe().zip(self.parcel.as_ref());
        self.identities = safe.and_then(|(safe, parcel)| safe.compare(parcel).ok());

        let hosts = match self.take.hosts {
            true => self.setup.arriving(&s.library, self.take.replace),
            false => Vec::new(),
        };
        self.missing_keys = missing_keys(&hosts);
        let mut notes = match self.take.hosts {
            true => self.setup.warnings(&s.library, self.take.replace),
            false => Vec::new(),
        };
        // First and never cut, so that a long file can't hide one.
        let mut opens = Vec::new();
        for host in hosts {
            let name = host.title();
            if !host.start.is_empty() {
                notes.push(tf!(
                    "{name}: startup command \"{start}\"",
                    name,
                    start = host.start
                ));
            }
            for c in &host.containers {
                let (start, guest) = (&c.start, &c.guest);
                notes.push(tf!(
                    "{name}: startup command \"{start}\" in container {guest}",
                    name,
                    start,
                    guest
                ));
            }
            for p in &host.remote_ports {
                opens.push(tf!(
                    "{name}: remote port {port} leads to {target} from this computer",
                    name,
                    port = p.here,
                    target = p.target()
                ));
            }
            if !host.ports.is_empty() {
                let ports: Vec<String> = host.ports.iter().map(|p| p.here.to_string()).collect();
                opens.push(tf!(
                    "{name}: opens port {ports} here",
                    name,
                    ports = ports.join(t(", "))
                ));
            }
            if host.x11 {
                notes.push(tf!("{name}: X11 forwarding", name));
            }
            if host.outdated {
                notes.push(tf!("{name}: outdated encryption allowed", name));
            }
        }
        if self.take.settings && self.settings {
            let new = &self.setup.settings;
            if new.log_sessions && !s.settings.log_sessions {
                notes.push(t("Settings: session logging on").into());
            }
            if !new.confirm_multiline_paste && s.settings.confirm_multiline_paste {
                notes.push(t("Settings: multi-line paste confirmation off").into());
            }
        }
        if self.take.settings && self.settings {
            let new = &self.setup.settings;
            if !new.frame_prod && s.settings.frame_prod {
                notes.push(t("Settings: production frame off").into());
            }
            if !new.look_for_updates && s.settings.look_for_updates {
                notes.push(t("Settings: don't look for updates").into());
            }
            if new.check_hosts && !s.settings.check_hosts {
                notes.push(t("Settings: ask hosts at the start whether they answer").into());
            }
            if !new.confirm_prod && s.settings.confirm_prod {
                notes.push(t("Settings: production close confirmation off").into());
            }
            if new.leave_backups && !s.settings.leave_backups {
                notes.push(t("Settings: keep .bak on save").into());
            }
            if new.files_follow_sudo && !s.settings.files_follow_sudo {
                notes.push(t("Settings: files follow sudo").into());
            }
            if new.lock_after > s.settings.lock_after {
                let minutes = new.lock_after;
                notes.push(tf!("Settings: safe auto-lock {minutes} minutes", minutes));
            }
        }
        let more = notes.len().saturating_sub(MOST_NOTES);
        notes.truncate(MOST_NOTES);
        if more > 0 {
            notes.push(tf!("and {more} more", more));
        }
        opens.append(&mut notes);
        self.notes = opens.join("\n");
    }
}

impl Window {
    fn setup_form(&mut self) -> Option<&mut SetupForm> {
        match &mut self.dialog {
            Some(Dialog::Setup(form)) => Some(form),
            _ => None,
        }
    }

    fn preview(&mut self) -> Option<&mut Preview> {
        match &mut self.setup_form()?.page {
            Page::Look(preview) => Some(preview),
            _ => None,
        }
    }

    fn setup_failed(&mut self, error: impl Into<String>) {
        let error = error.into();
        match self.setup_form() {
            Some(form) => form.error = Some(error),
            None => self.say(error),
        }
    }

    /// Compares the file with what is here again, after either may have changed.
    pub fn look_at_setup(&mut self) {
        let Some(Dialog::Setup(mut form)) = self.dialog.take() else {
            return;
        };
        if let Page::Look(preview) = &mut form.page {
            preview.look(self);
        }
        self.dialog = Some(Dialog::Setup(form));
        self.note_capture_change();
    }

    /// Lets the safe have the dialog, to unlock it or to make one.
    fn unlock_for_setup(&mut self, tx: &mut Tx) {
        match self.dialog.take() {
            Some(Dialog::Setup(form)) => {
                self.waiting = Some(Waiting::Setup(form));
                self.show_safe(Vec::new(), tx);
            }
            other => self.dialog = other,
        }
        self.note_capture_change();
    }

    // Export

    fn export_setup(&mut self, tx: &mut Tx) {
        let text = setup::write(&self.library, &self.settings, self.own_themes());
        let text = match text {
            Ok(text) => text,
            Err(e) => return self.setup_failed(e),
        };
        let Some(form) = self.setup_form().filter(|f| !f.busy) else {
            return;
        };
        form.error = None;
        let proven = form.proven;
        let password = match &mut form.page {
            Page::Export {
                identities: true,
                password,
            } => match password.read() {
                Some(password) => Some(password),
                None => return,
            },
            Page::Export { .. } => None,
            _ => return,
        };
        self.safe.touch();
        // Taken before the file is chosen, as the safe may lock meanwhile.
        let sealed = match (password, self.safe.opened_safe().filter(|_| proven)) {
            (None, _) => None,
            (Some(password), Some(safe)) => match safe.pack(text.clone()) {
                Ok(parcel) => Some((parcel, password)),
                Err(e) => return self.setup_failed(e.to_string()),
            },
            (Some(_), None) => return self.setup_failed(t("Unlock the password safe first")),
        };
        let kind = if sealed.is_some() { "lux" } else { "toml" };
        let options = FileDialogOptions {
            title: tf!("Export {NAME} backup", NAME),
            file_name: Some(format!("lux-setup-{}.{kind}", crate::sessions::today())),
            ..Default::default()
        };
        crate::picker::save_file(
            &self.link,
            tx,
            options,
            move |s: &mut Window, picked, tx| match picked {
                Ok(Some(path)) => match sealed {
                    Some((parcel, password)) => s.seal_setup(path, parcel, password),
                    None => {
                        let done = tty_core::write(&path, text.as_bytes());
                        s.exported(&path, done.map_err(|e| e.to_string()), tx);
                    }
                },
                Ok(None) => {}
                Err(e) => s.setup_failed(tf!("File dialog failed. {e}", e)),
            },
        );
    }

    fn seal_setup(&mut self, path: PathBuf, parcel: Parcel, password: Zeroizing<String>) {
        if let Some(form) = self.setup_form() {
            form.busy = true;
        }
        let to = path.clone();
        let work = move || {
            let bytes = parcel.seal(&password).map_err(|e| e.to_string())?;
            tty_core::write(&to, &bytes).map_err(|e| e.to_string())
        };
        let work = async { tokio::task::spawn_blocking(work).await };
        self.link.run(work, move |s, done, tx| {
            let done = done.unwrap_or_else(|_| Err(t("Could not create the file").into()));
            s.exported(&path, done, tx);
        });
    }

    fn exported(&mut self, path: &std::path::Path, done: Result<(), String>, tx: &mut Tx) {
        if let Some(form) = self.setup_form() {
            form.busy = false;
        }
        match done {
            Ok(()) => {
                if self.setup_form().is_some() {
                    self.close_dialog(tx);
                }
                let missing = self.not_exported();
                self.say(tf!(
                    "Backup saved to {path}{missing}",
                    path = path.display(),
                    missing
                ));
            }
            Err(e) => self.setup_failed(e),
        }
    }

    // Import

    /// Shows what is in a file, or asks for its password first.
    pub fn open_setup(&mut self, name: &str, bytes: Vec<u8>, tx: &mut Tx) {
        if Parcel::is_one(&bytes) {
            let page = Page::Sealed {
                name: name.into(),
                bytes,
                password: Box::new(field("").secure()),
            };
            return self.show(Dialog::Setup(Box::new(SetupForm::new(page))), tx);
        }
        let read = match setup::is_host_list(&bytes) {
            true => setup::read_host_list(&bytes),
            false => setup::read(&bytes),
        };
        match read {
            Ok(setup) => self.show_setup(setup, None, tx),
            Err(e) => self.say(format!("{name}: {e}")),
        }
    }

    fn show_setup(&mut self, setup: Setup, parcel: Option<Parcel>, tx: &mut Tx) {
        let mut preview = Preview::new(setup, parcel, &self.settings);
        preview.look(self);
        let dialog = match preview.has_news() {
            true => Dialog::Setup(Box::new(SetupForm::new(Page::Look(Box::new(preview))))),
            false => {
                let mut words = String::from(t("Everything in this file already exists."));
                words.push_str(&left_out(&preview.setup));
                Dialog::message(t("Nothing new to import"), words)
            }
        };
        self.show(dialog, tx);
    }

    fn unseal_setup(&mut self, tx: &mut Tx) {
        let Some(form) = self.setup_form().filter(|f| !f.busy) else {
            return;
        };
        let Page::Sealed {
            bytes, password, ..
        } = &mut form.page
        else {
            return;
        };
        if password.text.is_empty() {
            return;
        }
        let typed = Zeroizing::new(std::mem::take(&mut password.text));
        **password = field("").secure();
        let bytes = bytes.clone();
        form.busy = true;
        form.error = None;
        tx.instant();
        let work = async move {
            tokio::task::spawn_blocking(move || {
                let parcel = Parcel::open(&bytes, &typed, setup::is_word).map_err(|e| match e {
                    Error::Sealed => t("Wrong file password").into(),
                    Error::NotASafe => t("The file is damaged").into(),
                    Error::TooNew => tf!("File is from a newer {NAME} version", NAME),
                    e => e.to_string(),
                })?;
                Ok::<_, String>((setup::read(parcel.text().as_bytes())?, parcel))
            })
            .await
        };
        self.link.run(work, |s, opened, tx| {
            // Closed or changed to something else meanwhile, so it is not wanted any more.
            let waits = |f: &&mut SetupForm| f.busy && matches!(f.page, Page::Sealed { .. });
            let Some(form) = s.setup_form().filter(waits) else {
                return;
            };
            form.busy = false;
            match opened {
                Ok(Ok((setup, parcel))) => s.show_setup(setup, Some(parcel), tx),
                Ok(Err(e)) => {
                    form.error = Some(e);
                    s.focus_dialog(tx);
                }
                Err(_) => form.error = Some(t("The file could not be opened").into()),
            }
        });
    }

    fn import_setup(&mut self, tx: &mut Tx) {
        let form = match self.dialog.take() {
            Some(Dialog::Setup(form)) => form,
            other => return self.dialog = other,
        };
        let Page::Look(p) = &form.page else {
            return self.dialog = Some(Dialog::Setup(form));
        };
        let take = p.take;
        let mut library = self.library.clone();
        let mut ids: HashMap<HostId, HostId> = p.setup.merge_hosts(&mut library, take.replace);
        if !take.hosts {
            // The identities still find the hosts that were here before.
            library.clone_from(&self.library);
            ids.retain(|_, id| library.host(*id).is_some());
        }
        let mut done = Vec::new();
        // First, because it is the part that can fail, and then nothing is changed.
        let parcel = p.parcel.as_ref().filter(|_| take.identities);
        if let Some(parcel) = parcel.filter(|_| self.safe.is_open()) {
            let here = |there: &Place| {
                if there.host == 0 {
                    return Some(there.clone());
                }
                // Only for the very address it was given to.
                let mine = place(library.host(*ids.get(&HostId(there.host))?)?);
                let same = (&mine.address, mine.port) == (&there.address, there.port);
                same.then_some(mine)
            };
            match self.unpack(parcel, take.replace, here) {
                Ok(given) => {
                    for at in given {
                        if let Some(host) = library.host_mut(HostId(at.host)) {
                            host.safe = true;
                        }
                    }
                    if let Some(c) = p.identities {
                        let n = c.new + if take.replace { c.other } else { 0 };
                        done.push((n, later("1 identity"), later("{n} identities")));
                    }
                }
                Err(e) => {
                    self.dialog = Some(Dialog::Setup(form));
                    return self.setup_failed(e.to_string());
                }
            }
        }
        if library != self.library {
            self.change_hosts(|l| *l = library);
        }
        if take.hosts {
            let n = p.hosts.new + if take.replace { p.hosts.other } else { 0 };
            done.insert(0, (n, later("1 host"), later("{n} hosts")));
            let n = p.tags.new + if take.replace { p.tags.other } else { 0 };
            done.insert(1, (n, later("1 tag"), later("{n} tags")));
        }
        let mut failed = None;
        if take.themes {
            let themes = p.setup.arriving_themes(self.own_themes(), take.replace);
            let results = themes.iter().map(|t| self.keep_theme((*t).clone()));
            let results: Vec<_> = results.collect();
            done.push((
                results.iter().filter(|r| r.is_ok()).count(),
                later("1 theme"),
                later("{n} themes"),
            ));
            failed = results.into_iter().find_map(Result::err);
            self.read_themes();
        }
        let commands = match take.commands {
            true => p.setup.new_commands(&self.settings),
            false => Vec::new(),
        };
        done.push((
            commands.len(),
            later("1 saved command"),
            later("{n} saved commands"),
        ));
        let mut settings = match take.settings {
            true => p.setup.settings_for(&self.settings),
            false => self.settings.clone(),
        };
        let changed = settings != self.settings;
        settings.commands.extend(commands);
        if settings != self.settings {
            self.use_settings(settings, tx);
        }
        self.close_dialog(tx);
        let mut words: Vec<String> = done
            .into_iter()
            .filter(|(n, ..)| *n > 0)
            .map(|(n, one, many)| match n {
                1 => t(one).to_owned(),
                n => fill(t(many), &[("n", &n)]),
            })
            .collect();
        if changed {
            words.push(t("the settings").into());
        }
        self.say(match (failed, words.is_empty()) {
            (Some(e), _) => e,
            (None, true) => t("Nothing was imported").into(),
            (None, false) => tf!("Imported {words}", words = words.join(t(", "))),
        });
    }
}

/// What a file had that can't be used, to put behind other words.
fn left_out(setup: &Setup) -> String {
    let mut out = String::new();
    if !setup.skipped.is_empty() {
        const MOST: usize = 5;
        let names: Vec<&str> = setup
            .skipped
            .iter()
            .take(MOST)
            .map(String::as_str)
            .collect();
        out.push_str(&tf!(
            " Skipped invalid: {names}",
            names = names.join(t(", "))
        ));
        match setup.skipped.len().saturating_sub(MOST) {
            0 => out.push_str(t("end|.")),
            more => out.push_str(&tf!(" and {more} more.", more)),
        }
    }
    if setup.keys_elsewhere > 0 {
        out.push_str(t(
            " Network key files skipped: opening them could leak the Windows password.",
        ));
    }
    out
}

/// `12 new, 3 differ from yours, 5 already here`
fn counted(new: usize, other: usize, same: usize) -> String {
    let differ = match other {
        1 => t("1 differs").to_owned(),
        n => tf!("{n} differ", n),
    };
    let parts = [
        (new, tf!("{new} new", new)),
        (other, differ),
        (same, tf!("{same} already here", same)),
    ];
    let parts = parts.into_iter().filter(|(n, _)| *n > 0);
    let parts: Vec<String> = parts.map(|(_, words)| words).collect();
    parts.join(t(", "))
}

// Views

fn quiet(l: &Look, label: &str, act: Act) -> El {
    Button::new(label)
        .variant(ButtonVariant::Neutral)
        .on_press(act)
        .build(&l.kit)
}

pub fn view(s: &Window, l: &'static Look, form: &SetupForm, layer: &mut Vec<El>) {
    let close: Act = Window::close_dialog;
    let mut body = col().w_full().gap(12.0);
    let (title, footer) = match &form.page {
        Page::Export {
            identities,
            password,
        } => {
            body = body.child(paragraph(
                l,
                t("Hosts, folders, settings, themes and saved commands."),
            ));
            if s.safe.exists() {
                let control = match form.proven && s.safe.is_open() {
                    true => Switch::new(*identities)
                        .label(t("Include identities and passwords"))
                        .hide_label()
                        .on_toggle(|s: &mut Window| {
                            if let Some(Page::Export { identities, .. }) =
                                s.setup_form().map(|f| &mut f.page)
                            {
                                *identities = !*identities;
                            }
                        })
                        .build(&l.kit),
                    false => quiet(l, t("Unlock…"), Window::unlock_for_setup),
                };
                body = body.child(setting(
                    l,
                    t("Include identities and passwords"),
                    t("Encrypts the whole file with a password."),
                    control,
                ));
            }
            let sealed = *identities && form.proven && s.safe.is_open();
            body = match sealed {
                true => body.child(password.view(
                    l,
                    t("Password for this file"),
                    NEW.into(),
                    form.busy,
                    |s| match &mut s.setup_form()?.page {
                        Page::Export { password, .. } => Some(password),
                        _ => None,
                    },
                    Window::export_setup,
                )),
                false => body.child(paragraph(
                    l,
                    t("No passwords included. Unencrypted: host names and addresses are readable."),
                )),
            };
            body = body.child(paragraph(l, t("Key files are not included.")));
            let export = if form.busy {
                t("Exporting…")
            } else {
                t("Export…")
            };
            let export = primary(l, export, false, Window::export_setup).key(s.first());
            (
                tf!("Export {NAME} backup", NAME),
                vec![cancel(l, close), export],
            )
        }
        Page::Sealed { name, password, .. } => {
            let input = TextInput::new(password)
                .label(t("Password for this file"))
                .on_edit_opt(|s: &mut Window| match &mut s.setup_form()?.page {
                    Page::Sealed { password, .. } => Some(password),
                    _ => None,
                })
                .on_submit(Window::unseal_setup)
                .secure()
                .build(&l.kit)
                .key(s.first());
            body = body
                .child(paragraph(
                    l,
                    &tf!("{name} is encrypted. Enter its export password.", name),
                ))
                .child(labelled(l, t("Password for this file"), input));
            let open = if form.busy {
                t("Opening…")
            } else {
                t("Open")
            };
            let open = primary(l, open, false, Window::unseal_setup);
            (
                tf!("Open {NAME} backup", NAME),
                vec![cancel(l, close), open],
            )
        }
        Page::Look(preview) => {
            body = look(s, l, preview, body);
            let import = primary(l, t("Import"), false, Window::import_setup).key(s.first());
            let title = match preview.setup.hosts_only {
                true => t("Import hosts?").into(),
                false => tf!("Import {NAME} backup?", NAME),
            };
            (title, vec![cancel(l, close), import])
        }
    };
    if let Some(error) = &form.error {
        body = body.child(alert(l, error));
    }
    s.frame(&title, 460.0, close)
        .body_scrollable(true)
        .child(body)
        .footer(buttons(footer))
        .build(&l.kit, layer);
}

fn notes(l: &Look, words: &str) -> El {
    let words = text(words)
        .font(TextStyle::new(12.0, 400.0).mono())
        .color(l.text)
        .wrap_anywhere();
    col()
        .key("setup-notes")
        .w_full()
        .max_h(150.0)
        .padding(10.0)
        .radius(7.0)
        .fill(l.hover)
        .child(words)
        .scroll(rune::ScrollSpec::default())
}

/// What the file would do here, part by part.
fn look(s: &Window, l: &'static Look, p: &Preview, mut body: El) -> El {
    let switch = |on: bool, label: &str, of: fn(&mut Take) -> &mut bool| {
        Switch::new(on)
            .label(label)
            .hide_label()
            .on_toggle(move |s: &mut Window| {
                if let Some(preview) = s.preview() {
                    let on = of(&mut preview.take);
                    *on = !*on;
                }
                s.look_at_setup();
            })
            .build(&l.kit)
    };
    let told = |c: Count| counted(c.new, c.other, c.same);
    // Tags are on hosts, so they come along with them.
    let tags = p.tags.new + p.tags.other > 0;
    if p.hosts != Count::default() || tags {
        let control = switch(p.take.hosts, t("Hosts"), |t| &mut t.hosts);
        let mut about = told(p.hosts);
        if tags {
            about = tf!("{about}\nTags: {tags}", about, tags = told(p.tags));
        }
        body = body.child(setting(l, t("Hosts"), about.trim(), control));
    }
    if let Some(parcel) = &p.parcel {
        let (about, control) = match p.identities {
            Some(c) => (
                counted(c.new, c.other, c.same),
                switch(p.take.identities, t("Identities"), |t| &mut t.identities),
            ),
            None => {
                let (what, button) = match s.safe.exists() {
                    true => (t("Unlock password safe"), t("Unlock…")),
                    false => (t("Create password safe"), t("Create…")),
                };
                (
                    tf!(
                        "{n} in the file. {what} to import them.",
                        n = parcel.len(),
                        what
                    ),
                    quiet(l, button, Window::unlock_for_setup),
                )
            }
        };
        body = body.child(setting(l, t("Identities"), &about, control));
    }
    if p.themes != Count::default() {
        let control = switch(p.take.themes, t("Themes"), |t| &mut t.themes);
        body = body.child(setting(l, t("Themes"), &told(p.themes), control));
    }
    if p.commands > 0 {
        let control = switch(p.take.commands, t("Saved commands"), |t| &mut t.commands);
        let about = counted(p.commands, 0, 0);
        body = body.child(setting(l, t("Saved commands"), &about, control));
    }
    if p.settings {
        let control = switch(p.take.settings, t("Settings"), |t| &mut t.settings);
        let about = t("Replaces current settings. Shell is kept.");
        body = body.child(setting(l, t("Settings"), about, control));
    }
    if p.differ() > 0 {
        let control = switch(p.take.replace, t("Replace what differs"), |t| {
            &mut t.replace
        });
        let about = match p.take.replace {
            true => t("The file wins on differences."),
            false => t("Off: local values are kept."),
        };
        body = body.child(setting(l, t("Replace what differs"), about, control));
    }
    if !p.notes.is_empty() {
        body = body
            .child(paragraph(l, t("Review if the file is from someone else:")))
            .child(notes(l, &p.notes));
    }
    let mut words = left_out(&p.setup);
    if p.bad_identities > 0 {
        words.push_str(&tf!(
            " {n} invalid identities skipped.",
            n = p.bad_identities
        ));
    }
    if p.missing_keys > 0 {
        words.push_str(&match p.missing_keys {
            1 => t(" 1 host uses a key file that is not on this computer.").to_owned(),
            n => tf!(" {n} hosts use key files that are not on this computer.", n),
        });
    }
    match words.trim() {
        "" => body,
        words => body.child(paragraph(l, words)),
    }
}

/// Dialogs to take pictures of, and to press in tests.
#[cfg(feature = "demo")]
pub mod demo {
    use tty_core::{Host, Library, Theme};

    use super::*;

    pub fn export(s: &mut Window) {
        s.dialog = Some(Dialog::export_setup());
    }

    /// A setup much like the one here, with a few things that differ.
    pub fn import(s: &mut Window) {
        let mut theirs: Library = s.library.clone();
        for host in s.library.hosts() {
            let host = match host.title() {
                "db-01" => Host {
                    user: "admin".into(),
                    ..host.clone()
                },
                "nas" => Host {
                    id: HostId(0),
                    name: "backup".into(),
                    address: "backup.example".into(),
                    start: "sudo -i".into(),
                    key_file: "~/.ssh/backup_key".into(),
                    ..host.clone()
                },
                _ => continue,
            };
            theirs.put(host);
        }
        let settings = Settings {
            font_size: 15.0,
            commands: vec!["df -h /var".into(), "uptime".into()],
            ..s.settings.clone()
        };
        let theme = Theme {
            name: "Evening".into(),
            ..Theme::default_dark()
        };
        let text = setup::write(&theirs, &settings, &[theme]).unwrap_or_default();
        if let Ok(setup) = setup::read(text.as_bytes()) {
            let mut preview = Preview::new(setup, None, &s.settings);
            preview.look(s);
            let form = SetupForm::new(Page::Look(Box::new(preview)));
            s.dialog = Some(Dialog::Setup(Box::new(form)));
        }
    }
}

#[cfg(all(test, feature = "demo"))]
mod tests {
    use rune::{App, AppSpec, Env, Runtime};
    use tty_core::{Host, Library, Paths};
    use tty_safe::Safe;

    use super::*;
    use crate::safe::Keeper;
    use crate::state::Link;

    const MASTER: &str = "correct horse battery staple 9";

    fn library(user: &str) -> Library {
        let mut out = Library::default();
        for name in ["one", "web"] {
            out.put(Host {
                name: name.into(),
                address: format!("{name}.example"),
                user: user.into(),
                ..Host::default()
            });
        }
        out
    }

    /// An import from an encrypted file into a Lux that has one of the hosts, pressed as a user does.
    #[test]
    fn a_whole_setup_moves_to_another_computer() {
        let dir = tempfile::tempdir().unwrap();
        let (there, here) = (dir.path().join("there.safe"), dir.path().join("here"));
        let mut safe = Safe::create(&there, MASTER).unwrap();
        let id = safe.add("Work", "kim", "secret").unwrap();
        let old = library("kim");
        let web = old.by_title("web").unwrap().clone();
        safe.assign(&[place(&web)], Some(id)).unwrap();
        let settings = Settings {
            font_size: 18.0,
            commands: vec!["uptime".into()],
            files_follow_sudo: true,
            ..Settings::default()
        };
        let text = setup::write(&old, &settings, &[]).unwrap();
        let sealed = safe
            .pack(text)
            .unwrap()
            .seal("the file's own 7 words")
            .unwrap();
        assert!(is_one(&sealed));
        let parcel = Parcel::open(&sealed, "the file's own 7 words", setup::is_word).unwrap();

        let threads = tokio::runtime::Runtime::new().unwrap();
        let size = (1180.0, 760.0);
        let app = App::new(AppSpec::without_init(NAME, size, crate::view::view));
        let link = Link {
            app: app.handle(),
            runtime: threads.handle().clone(),
        };
        let paths = Paths::in_dir(&here);
        let mut window = Window::new(link, Some(paths.clone()));
        // The same host has number 1 here, and another number there.
        window.library.put(Host {
            id: HostId(0),
            ..web
        });
        window.safe = Keeper::at(Some(tty_safe::Memory::new(
            paths.safe.clone(),
            paths.safe_key.clone(),
        )));
        window
            .safe
            .open_for_test(Safe::create(&paths.safe, MASTER).unwrap());
        let setup = setup::read(parcel.text().as_bytes()).unwrap();
        let mut preview = Preview::new(setup, Some(parcel), &window.settings);
        preview.look(&window);
        assert_eq!((preview.hosts.new, preview.hosts.same), (1, 1));
        assert!(preview.take.settings, "nothing was set here yet");
        assert_eq!(preview.notes, "Settings: files follow sudo");
        let form = SetupForm::new(Page::Look(Box::new(preview)));
        window.dialog = Some(Dialog::Setup(Box::new(form)));

        let mut run = Runtime::new(window, crate::view::view, size, Env::default());
        run.frame(0.016);
        let first = run.state.first();
        let ([x, y, w, h], _) = run.presented(&first).unwrap();
        run.pointer_move(x + w / 2.0, y + h / 2.0);
        run.frame(0.016);
        run.pointer_down(x + w / 2.0, y + h / 2.0);
        run.pointer_up(x + w / 2.0, y + h / 2.0);
        run.frame(0.016);

        let s = &run.state;
        assert!(s.dialog.is_none());
        assert_eq!(
            s.notice.as_deref(),
            Some("Imported 1 host, 1 identity, 1 saved command, the settings")
        );
        assert_eq!(s.settings.font_size, 18.0);
        let web = s.library.by_title("web").unwrap();
        assert!(web.safe);
        let safe = s.safe.opened_safe().unwrap();
        let account = safe.account_at(&place(web)).unwrap();
        assert_eq!(*safe.password(account.id).unwrap(), "secret");
        let one = s.library.by_title("one").unwrap();
        assert!(!one.safe && safe.account_at(&place(one)).is_none());
        // And it is on the disk.
        let saved: Library = tty_core::load(&paths.hosts).unwrap();
        assert_eq!(saved, s.library);
        assert_eq!(
            tty_core::load::<Settings>(&paths.settings).unwrap(),
            s.settings
        );
    }

    #[test]
    fn a_list_of_hosts_is_imported_and_the_settings_stay() {
        let dir = tempfile::tempdir().unwrap();
        let threads = tokio::runtime::Runtime::new().unwrap();
        let size = (1180.0, 760.0);
        let app = App::new(AppSpec::without_init(NAME, size, crate::view::view));
        let link = Link {
            app: app.handle(),
            runtime: threads.handle().clone(),
        };
        let mut window = Window::new(link, Some(Paths::in_dir(dir.path())));
        window.library = library("kim");
        window.settings.font_size = 18.0;
        let text = r#"
            [[host]]
            name = "web"
            address = "web.example"
            user = "root"
            [[host]]
            name = "new"
            address = "new.example"
            start = "sudo -i"
        "#;
        assert!(is_one(text.as_bytes()));
        let mut run = Runtime::new(window, crate::view::view, size, Env::default());
        run.update(|s, tx| s.open_setup("hosts.toml", text.into(), tx));
        run.frame(0.016);
        let preview = run.state.preview().unwrap();
        assert_eq!((preview.hosts.new, preview.hosts.other), (1, 1));
        assert!(!preview.settings);
        assert_eq!(preview.notes, "new: startup command \"sudo -i\"");
        run.update(|s, tx| s.import_setup(tx));
        let s = &run.state;
        assert!(s.dialog.is_none());
        assert_eq!(s.notice.as_deref(), Some("Imported 1 host"));
        assert_eq!(s.library.hosts().len(), 3);
        assert_eq!(s.library.by_title("web").unwrap().user, "kim");
        assert_eq!(s.settings.font_size, 18.0);
    }
}
