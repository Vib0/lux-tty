//! The dialog for a new host or a changed one.

use tty_lang::{later, t, tf};

use rune::{El, FileDialogOptions, TextEdit, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, SegmentedControl, Switch, TextInput};
use tty_core::{Host, HostId, Protocol, SerialSettings};

use crate::dialogs::{Dialog, buttons, cancel, labelled, paragraph, primary, setting};
use crate::identity::{self, SignIn};
use crate::keys::MAC;
use crate::look::{BODY, Look, SMALL};
use crate::serial::SerialMenu;
use crate::state::{Window, field};

/// The field that has the keyboard after "More…".
const STARTUP: &str = "startup-command";

pub struct HostForm {
    pub host: Host,
    /// The host as it was when the form opened.
    pub opened: Host,
    address: TextEdit,
    port: TextEdit,
    pub user: TextEdit,
    pub(crate) name: TextEdit,
    pub(crate) folder: TextEdit,
    pub key_file: TextEdit,
    /// Which question for a key file is this form's. A dialog does not keep other forms away.
    asked: u64,
    jump: TextEdit,
    start: TextEdit,
    /// For a new host: whether it may be one of this computer's shells, and whether those show.
    is_new: bool,
    local: bool,
    /// The settings that few hosts need are unfolded.
    more: bool,
    pub sign: SignIn,
    /// The ways to sign in are unfolded.
    pub choosing: bool,
    /// The serial settings typed in the dialog, when this is a serial host.
    pub serial_port: TextEdit,
    pub serial_speed: TextEdit,
    /// The serial ports that were listed when the dialog opened or refreshed.
    pub serial_ports: Vec<tty_serial::PortInfo>,
    /// True while a background port scan is in flight.
    pub serial_ports_loading: bool,
    /// Window-wide request token so stale or cross-dialog background port scans are ignored.
    pub serial_ports_req: u64,
    /// Error from the last background port scan, if the worker task failed.
    pub serial_ports_error: Option<String>,
    /// Which serial list is open.
    pub serial_menu: Option<SerialMenu>,
    error: Option<String>,
}

impl HostForm {
    pub fn new(host: Host) -> HostForm {
        let port = if host.port == 0 {
            String::new()
        } else {
            host.port.to_string()
        };
        let serial = host.serial.clone().unwrap_or_default();
        HostForm {
            asked: 0,
            address: field(&host.address),
            port: field(&port),
            user: field(&host.user),
            name: field(&host.name),
            folder: field(&host.folder),
            key_file: field(&host.key_file),
            jump: field(&host.jump),
            start: field(&host.start),
            is_new: false,
            local: false,
            more: !host.start.is_empty() || host.outdated,
            sign: SignIn::of(&host),
            choosing: false,
            serial_port: field(&serial.port),
            serial_speed: field(&serial.speed.to_string()),
            serial_ports: Vec::new(),
            serial_ports_loading: false,
            serial_ports_req: 0,
            serial_ports_error: None,
            serial_menu: None,
            error: None,
            opened: host.clone(),
            host,
        }
    }

    /// Takes the protocol picked in the top switch, keeping what was typed for serial.
    pub fn pick_protocol(&mut self, protocol: Protocol) {
        // Leaving serial, or picking it again after a trip to Local, must keep what was typed.
        if self.host.protocol == Protocol::Serial {
            self.sync_serial();
        }
        self.serial_menu = None;
        if self.host.protocol == protocol {
            return;
        }
        self.error = None;
        self.serial_ports_req = 0;
        self.serial_ports_loading = false;
        self.serial_ports_error = None;
        self.host.protocol = protocol;
        if protocol == Protocol::Serial {
            self.host.serial.get_or_insert_with(SerialSettings::default);
            self.load_serial();
        }
    }

    pub fn clear_error(&mut self) {
        self.error = None;
    }

    fn load_serial(&mut self) {
        if let Some(serial) = &self.host.serial {
            self.serial_port = field(&serial.port);
            self.serial_speed = field(&serial.speed.to_string());
        }
    }

    /// Saves what was typed in the serial fields, before the protocol is changed or the host saved.
    fn sync_serial(&mut self) {
        if let Some(serial) = &mut self.host.serial {
            serial.port = self.serial_port.text.trim().to_owned();
            if let Ok(speed) = self.serial_speed.text.trim().parse::<u32>() {
                serial.speed = speed;
            }
        }
    }

    fn read(&self) -> Result<Host, String> {
        let of = |edit: &TextEdit| edit.text.trim().to_owned();
        let port = match (
            self.host.protocol == Protocol::Serial,
            self.port.text.trim(),
        ) {
            // The port field is hidden for serial hosts and does not belong to them.
            (true, _) => 0,
            (false, "") => 0,
            (false, typed) => match typed.parse() {
                Ok(port) if port != 0 => port,
                _ => return Err(t("The port is a number from 1 to 65535").into()),
            },
        };
        let mut host = Host {
            address: of(&self.address),
            port,
            user: of(&self.user),
            name: of(&self.name),
            folder: of(&self.folder),
            key_file: of(&self.key_file),
            jump: of(&self.jump),
            start: of(&self.start),
            // Whoever saves the dialog has seen them.
            import_notes: Vec::new(),
            ..self.host.clone()
        };
        if host.protocol == Protocol::Serial {
            let port = of(&self.serial_port);
            if port.is_empty() {
                return Err(t("Choose a serial port").into());
            }
            let speed = match self.serial_speed.text.trim() {
                "" => 0,
                typed => typed
                    .parse::<u32>()
                    .map_err(|_| t("Serial speed must be from 50 to 12000000").to_owned())?,
            };
            let serial = host.serial.get_or_insert_with(SerialSettings::default);
            serial.port = port;
            serial.speed = speed;
            // Fields of the other kinds of host do not belong to a serial one.
            host.address.clear();
            host.port = 0;
            host.user.clear();
            host.key_file.clear();
            host.jump.clear();
            host.x11 = false;
            host.outdated = false;
            host.undetected = false;
            host.look_at_start = false;
            host.own_window = false;
            host.own_clipboard = false;
            host.scaled = false;
            host.never_save = false;
            host.start.clear();
            host.containers.clear();
            host.ports.clear();
            host.remote_ports.clear();
        } else {
            host.serial = None;
        }
        // People paste whole targets here.
        if host.address.contains(['@', ':'])
            && let Some(target) = Host::parse_target(&host.address)
        {
            host.address = target.address;
            host.user = if host.user.is_empty() {
                target.user
            } else {
                host.user
            };
            host.port = if host.port == 0 {
                target.port
            } else {
                host.port
            };
        }
        host.check()?;
        Ok(host)
    }
}

impl Dialog {
    pub fn new_host(folder: String) -> Dialog {
        let mut form = HostForm::new(Host {
            folder,
            ..Host::default()
        });
        form.is_new = true;
        Dialog::Host(Box::new(form))
    }

    /// The shells of this computer, as a kind of new host.
    pub fn local_shells() -> Dialog {
        let mut form = HostForm::new(Host::default());
        (form.is_new, form.local) = (true, true);
        Dialog::Host(Box::new(form))
    }

    pub fn for_host(host: Host) -> Dialog {
        Dialog::Host(Box::new(HostForm::new(host)))
    }
}

impl Window {
    pub fn edit_host(&mut self, id: HostId, tx: &mut Tx) {
        if let Some(host) = self.library.host(id).cloned() {
            self.show_host(HostForm::new(host), tx);
        }
    }

    pub fn duplicate_host(&mut self, id: HostId, tx: &mut Tx) {
        if let Some(host) = self.library.host(id) {
            let copy = Host {
                id: HostId(0),
                name: tf!("{host} copy", host = host.title()),
                safe: false,
                look_at_start: false,
                ..host.clone()
            };
            self.show(Dialog::for_host(copy), tx);
        }
    }

    pub fn save_host(&mut self, tx: &mut Tx) {
        let Some(Dialog::Host(form)) = &mut self.dialog else {
            return;
        };
        let serial = form.host.protocol == Protocol::Serial;
        let sign = match serial {
            true => SignIn::Usual,
            false => form.sign,
        };
        let ssh = form.host.protocol == Protocol::Ssh;
        let mut host = match form.read() {
            Ok(host) => host,
            Err(reason) => {
                form.error = Some(reason);
                return;
            }
        };
        host.safe = sign.is_account();
        let vnc = host.protocol == Protocol::Vnc;
        // The dialog only asks for what a way needs.
        if vnc && !host.jump.is_empty() {
            host.user.clear();
        }
        if ssh && sign == SignIn::Usual {
            host.key_file.clear();
        }
        if serial {
            host.safe = false;
            host.user.clear();
            host.key_file.clear();
            host.jump.clear();
        }
        if let SignIn::Account(id) = sign {
            let safe = self.safe.opened_safe();
            let Some(account) = safe.and_then(|safe| safe.account(id)) else {
                if let Some(form) = self.host_form() {
                    form.error = Some(
                        t("Password safe is locked. Unlock it or change the sign-in method").into(),
                    );
                }
                return;
            };
            // The user of a VNC host is for SSH. VNC has only passwords.
            if !vnc {
                host.user.clone_from(&account.user);
            }
        }
        self.look_at_hosts();
        // Another window may have changed the host, or given its number to another one.
        let now = self.library.host(host.id).cloned();
        let same = |now: &Host| now.leads_like(&host) && now.user == host.user;
        let leads_elsewhere = !now.as_ref().is_some_and(same);
        let detects_again = !host.undetected && now.as_ref().is_some_and(|now| now.undetected);
        let Some(form) = self.host_form() else { return };
        if now.is_some_and(|now| now != form.opened) {
            form.error = Some(t("Host was changed in another window. Reopen this dialog").into());
            return;
        }
        let before = self.library.clone();
        host.id = self.library.put(host.clone());
        if !self.save_library() {
            if self.library.host(host.id) == Some(&host) {
                self.library = before;
            }
            if let Some(form) = self.host_form() {
                form.error = Some(t("Host is not saved").into());
            }
            return;
        }
        self.close_dialog(tx);
        self.show_in_list(host.id, tx);
        if !serial {
            self.settle_sign_in(&host, sign);
        }
        if !serial && (leads_elsewhere || detects_again) {
            self.visit_new(host.id);
        }
    }
}

pub fn pick_key_file(s: &mut Window, tx: &mut Tx) {
    let number = s.id();
    match s.host_form() {
        Some(form) => form.asked = number,
        None => return,
    }
    let directory = std::env::home_dir()
        .map(|h| h.join(".ssh"))
        .filter(|d| d.is_dir());
    let options = FileDialogOptions {
        title: t("Key file").into(),
        directory,
        ..Default::default()
    };
    crate::picker::open_file(&s.link, tx, options, move |s: &mut Window, picked, _| {
        let form = s.host_form().filter(|f| f.asked == number);
        if let (Ok(Some(path)), Some(form)) = (picked, form) {
            form.key_file = field(&path.to_string_lossy());
        }
    });
}

pub fn view(s: &Window, l: &'static Look, form: &HostForm, layer: &mut Vec<El>) {
    let is = |protocol: &Protocol| *protocol == form.host.protocol;
    let mut kinds = Vec::with_capacity(4);
    let mut names = Vec::with_capacity(5);
    kinds.push(Protocol::Ssh);
    names.push("SSH");
    // Nothing on a Mac shows a remote desktop yet. An imported one stays what it is.
    if !MAC || is(&Protocol::Rdp) {
        kinds.push(Protocol::Rdp);
        names.push("RDP");
    }
    kinds.push(Protocol::Vnc);
    names.push("VNC");
    // Only offer Serial on platforms with a native backend; imported ones can still be viewed.
    if tty_serial::is_supported() || is(&Protocol::Serial) {
        kinds.push(Protocol::Serial);
        names.push("Serial");
    }
    let vnc = is(&Protocol::Vnc);
    let serial = is(&Protocol::Serial);
    names.extend(form.is_new.then_some(t("Local")));
    let kind = match form.local {
        true => Some(kinds.len()),
        false => kinds.iter().position(is),
    };
    let protocols = SegmentedControl::new(&names, kind)
        .label(t("Kind"))
        .fit()
        .on_pick(move |s: &mut Window, at, _| {
            let mut needs_refresh = false;
            if let Some(Dialog::Host(form)) = &mut s.dialog {
                let was_serial = form.host.protocol == Protocol::Serial && !form.local;
                form.local = at == kinds.len();
                if form.local {
                    form.serial_menu = None;
                    form.error = None;
                }
                if let Some(protocol) = kinds.get(at).copied() {
                    form.pick_protocol(protocol);
                    if protocol == Protocol::Serial && !was_serial {
                        needs_refresh = true;
                    }
                }
            }
            if needs_refresh {
                s.refresh_host_serial_ports();
            }
        })
        .build(&l.kit);
    if form.local {
        let body = col().w_full().gap(14.0).child(protocols);
        s.frame(t("New host"), 460.0, Window::close_dialog)
            .child(body.child(crate::shells::choice(s, l)))
            .footer(buttons(vec![
                primary(l, t("Done"), false, Window::close_dialog).key(s.first()),
            ]))
            .build(&l.kit, layer);
        return;
    }
    let notes = &form.host.import_notes;
    let notes = (!notes.is_empty()).then(|| {
        text(notes.join("\n"))
            .font(BODY)
            .color(l.test)
            .wrap_anywhere()
            .w_full()
    });
    let mut body = col().w_full().gap(14.0).children(notes).child(protocols);
    if serial {
        body = crate::serial::basic(s, l, form, body, layer);
    } else {
        body = address(s, l, form, body);
        body = sign_in(s, l, form, body, layer);
        if vnc {
            body = body.child(paragraph(l, &crate::desktop::advice()));
        }
    }
    body = body.child(labelled(l, t("Tag"), tags(s, l, form)));
    if serial {
        body = crate::serial::advanced(s, l, form, body, layer);
    }
    body = switches(l, form, body);
    body = more(l, form, body);
    if let Some(error) = &form.error {
        body = body.child(
            text(error.as_str())
                .font(BODY)
                .color(l.prod)
                .wrap()
                .role("alert"),
        );
    }
    let title = if form.host.id == HostId(0) {
        t("New host")
    } else {
        t("Edit host")
    };
    s.frame(title, 460.0, Window::close_dialog)
        .child(body)
        .footer(buttons(vec![
            cancel(l, Window::close_dialog),
            primary(l, t("Save"), false, Window::save_host),
        ]))
        .build(&l.kit, layer);
}

/// Address and port, name and folder.
fn address(s: &Window, l: &Look, form: &HostForm, body: El) -> El {
    let pair = |left: El, right: El| {
        let half = |e: El| col().flex_basis(0.0).grow(1.0).min_w(0.0).child(e);
        row()
            .w_full()
            .gap(12.0)
            .items_start()
            .child(half(left))
            .child(half(right))
    };
    let port = form.host.protocol.default_port().to_string();
    body.child(
        row()
            .w_full()
            .gap(12.0)
            .child(
                col().grow(1.0).min_w(0.0).child(labelled(
                    l,
                    t("Address"),
                    input(l, &form.address, t("Address"), t("Hostname or IP"), |f| {
                        &mut f.address
                    })
                    .key(s.first()),
                )),
            )
            .child(col().w(84.0).child(labelled(
                l,
                t("Port"),
                input(l, &form.port, t("Port"), &port, |f| &mut f.port),
            ))),
    )
    .child(pair(
        labelled(
            l,
            t("Name"),
            input(l, &form.name, t("Name"), t("Same as address"), |f| {
                &mut f.name
            }),
        ),
        labelled(
            l,
            t("Folder"),
            input(l, &form.folder, t("Folder"), t("Work/Web servers"), |f| {
                &mut f.folder
            }),
        ),
    ))
}

/// Who signs in and how, and the way there.
fn sign_in(s: &Window, l: &'static Look, form: &HostForm, mut body: El, layer: &mut Vec<El>) -> El {
    let ssh = form.host.protocol == Protocol::Ssh;
    let vnc = form.host.protocol == Protocol::Vnc;
    let choice = identity::field(s, l, form, layer);
    body = body.child(labelled(l, t("Identity"), choice));
    // An account brings its own. VNC knows none, but the SSH connection to that computer does.
    if vnc {
        if form.jump.text.trim().is_empty() {
            let user = input(l, &form.user, t("SSH user"), t("Prompt"), |f| &mut f.user);
            body = body.child(labelled(l, t("SSH user"), user));
        }
    } else if !form.sign.is_account() {
        let user = input(l, &form.user, t("User"), t("Prompt"), |f| &mut f.user);
        body = body.child(labelled(l, t("User"), user));
    }
    if ssh && form.sign == SignIn::KeyFile {
        let pick = Button::new(t("Choose…"))
            .variant(ButtonVariant::Neutral)
            .on_press(pick_key_file)
            .build(&l.kit);
        let key = input(l, &form.key_file, t("Key file"), "", |f| &mut f.key_file);
        let line = row()
            .gap(8.0)
            .items_center()
            .child(col().grow(1.0).min_w(0.0).child(key.w_full()))
            .child(pick);
        body = body.child(labelled(l, t("Key file"), line));
    }
    if ssh || vnc {
        let hint = match vnc {
            true => t("This host, or another host's name"),
            false => t("Another host's name, or user@gateway"),
        };
        let jump = input(l, &form.jump, t("Jump host"), hint, |f| &mut f.jump);
        body = body.child(labelled(l, t("Jump host"), jump));
    }
    body
}

fn tags(s: &Window, l: &Look, form: &HostForm) -> El {
    let chip = |key: String, label: &str, ink: rune::Color, on: bool| {
        let words = text(label)
            .font(SMALL)
            .color(if on { ink } else { l.muted });
        let chip = row()
            .key(key)
            .h(26.0)
            .px(10.0)
            .items_center()
            .radius(13.0)
            .focusable(true)
            .child(words.truncate().max_w(180.0));
        match on {
            true => chip.fill(ink.alpha(0.16)),
            false => chip.fill(l.hover).hover_fill(l.active),
        }
    };
    let tag = |key: String, label: &str, name: &str, ink: rune::Color| {
        let (on, name) = (form.host.tag == name, name.to_owned());
        chip(key, label, ink, on)
            .role("radio")
            .checked(on)
            .on_press(move |s: &mut Window| {
                if let Some(form) = s.host_form() {
                    form.host.tag.clone_from(&name);
                }
            })
    };
    let each = s.library.tags().iter().enumerate();
    let each = each.map(|(at, t)| tag(format!("tag-{at}"), &t.name, &t.name, l.tag(t.color)));
    let edit = chip("edit-tags".into(), t("Edit…"), l.muted, false)
        .role("button")
        .on_press(Window::show_tags);
    row()
        .flex_wrap()
        .gap(6.0)
        .child(tag("no-tag".into(), t("None"), "", l.muted))
        .children(each)
        .child(edit)
}

/// A line with a switch that needs no more words.
fn plain(l: &Look, label: &str, on: bool, toggle: fn(&mut Host)) -> El {
    let switch = Switch::new(on)
        .label(label)
        .hide_label()
        .on_toggle(move |s: &mut Window| {
            if let Some(form) = s.host_form() {
                toggle(&mut form.host);
            }
        })
        .build(&l.kit);
    let words = text(label).font(BODY).color(l.text).grow(1.0);
    let line = row().w_full().gap(12.0).items_center();
    line.child(words).child(switch)
}

/// What only some kinds of host can switch on.
fn switches(l: &Look, form: &HostForm, mut body: El) -> El {
    let is = |protocol: &Protocol| *protocol == form.host.protocol;
    let ssh = is(&Protocol::Ssh);
    if ssh {
        let toggle = |host: &mut Host| host.undetected = !host.undetected;
        let words = t("Detect containers and VMs");
        body = body.child(plain(l, words, !form.host.undetected, toggle));
    }
    // Example pictures are made on a system without.
    if ssh && (tty_x11::is_here() || cfg!(feature = "demo")) {
        const WORDS: &str = later("X11 forwarding");
        let toggle = |host: &mut Host| host.x11 = !host.x11;
        body = body.child(plain(l, t(WORDS), form.host.x11, toggle));
    }
    // Example pictures are made on a system without.
    if is(&Protocol::Rdp) && (tty_rdp::is_here() || cfg!(feature = "demo")) {
        let own = Switch::new(form.host.own_window)
            .label(t("Open in separate window"))
            .hide_label()
            .on_toggle(|s: &mut Window| {
                if let Some(form) = s.host_form() {
                    form.host.own_window = !form.host.own_window;
                }
            })
            .build(&l.kit);
        if !form.host.own_window {
            let share = Switch::new(!form.host.own_clipboard)
                .label(t("Clipboard sharing"))
                .hide_label()
                .on_toggle(|s: &mut Window| {
                    if let Some(form) = s.host_form() {
                        form.host.own_clipboard = !form.host.own_clipboard;
                    }
                })
                .build(&l.kit);
            let about = t(crate::rdp::CLIPBOARD);
            body = body.child(setting(l, t("Clipboard sharing"), about, share));
        }
        let about = "";
        body = body.child(setting(l, t("Open in separate window"), about, own));
    }
    body
}

/// The settings that few hosts need.
fn more(l: &Look, form: &HostForm, mut body: El) -> El {
    if form.host.protocol != Protocol::Ssh {
        return body;
    }
    if !form.more {
        let more = Button::new(t("More…"))
            .variant(ButtonVariant::Ghost)
            .on_press(|s: &mut Window, tx: &mut Tx| {
                if let Some(Dialog::Host(form)) = &mut s.dialog {
                    form.more = true;
                    // The button goes away. Without this the keyboard is at the one that closes.
                    tx.focus_when_shown(STARTUP, false);
                }
            })
            .build(&l.kit);
        body = body.child(row().child(more));
    } else {
        let start = input(l, &form.start, t("Startup command"), "sudo -i", |f| {
            &mut f.start
        })
        .key(STARTUP);
        let outdated = Switch::new(form.host.outdated)
            .label(t("Allow outdated encryption"))
            .hide_label()
            .on_toggle(|s: &mut Window| {
                if let Some(Dialog::Host(form)) = &mut s.dialog {
                    form.host.outdated = !form.host.outdated;
                }
            })
            .build(&l.kit);
        let words = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(
                text(t("Allow outdated encryption"))
                    .font(BODY)
                    .color(l.text),
            )
            .child(
                text(t(
                    "Legacy devices only. Weak encryption can be intercepted.",
                ))
                .font(SMALL)
                .color(l.muted)
                .wrap(),
            );
        let line = row().w_full().gap(16.0).items_center();
        body = body
            .child(labelled(l, t("Startup command"), start))
            .child(line.child(words).child(outdated));
    }
    body
}

/// A field of the form: `of` picks the text that it edits.
pub(crate) fn input(
    l: &Look,
    edit: &TextEdit,
    label: &str,
    hint: &str,
    of: fn(&mut HostForm) -> &mut TextEdit,
) -> El {
    TextInput::new(edit)
        .label(label)
        .placeholder(hint)
        .on_edit_opt(move |s: &mut Window| match &mut s.dialog {
            Some(Dialog::Host(form)) => Some(of(form)),
            _ => None,
        })
        .on_submit(Window::save_host)
        .build(&l.kit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::field;

    #[test]
    fn a_serial_host_has_no_startup_command() {
        let form = HostForm::new(Host {
            protocol: Protocol::Serial,
            serial: Some(SerialSettings {
                port: "COM3".into(),
                ..SerialSettings::default()
            }),
            start: "sudo -i".into(),
            ..Host::default()
        });
        let host = form.read().unwrap();
        assert!(host.start.is_empty());
    }

    #[test]
    fn a_serial_host_needs_a_port() {
        let form = HostForm::new(Host {
            protocol: Protocol::Serial,
            serial: Some(SerialSettings::default()),
            ..Host::default()
        });
        assert_eq!(form.read().unwrap_err(), "Choose a serial port");
    }

    #[test]
    fn serial_input_survives_a_trip_through_local() {
        let mut form = HostForm::new(Host::default());
        form.serial_ports.push(tty_serial::PortInfo {
            name: "/dev/ttyUSB0".into(),
            description: String::new(),
            stable_path: None,
        });
        form.pick_protocol(Protocol::Serial);
        form.serial_port = field("COM3");
        form.serial_speed = field("115200");

        // Local does not change the host's protocol; returning to Serial keeps the field text.
        form.local = true;
        form.local = false;
        form.pick_protocol(Protocol::Serial);
        assert_eq!(form.serial_port.text, "COM3");
        assert_eq!(form.serial_speed.text, "115200");

        // Picking the protocol that is already picked does not reset the fields either.
        form.pick_protocol(Protocol::Serial);
        assert_eq!(form.serial_port.text, "COM3");
        assert_eq!(form.serial_speed.text, "115200");
    }
}
