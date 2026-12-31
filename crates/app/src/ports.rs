//! Forwarded ports: of this computer to what a server can reach, and of a server to what this
//! computer can reach.

use std::sync::{Arc, Weak};
use tty_lang::{t, tf};

use rune::{El, TextEdit, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, SegmentedControl, TextInput};
use tty_core::{Forward, HostId};
use tty_ssh::{Connection, Tunnel};

use crate::dialogs::{Dialog, buttons, labelled, paragraph, primary};
use crate::icons;
use crate::layout::PaneId;
use crate::look::{BODY, Look, SMALL, STRONG};
use crate::state::{Link, Pane, Window, field};
use crate::view::icon_button;

/// A port that is open, or should be. It lasts until the last terminal on its connection closes.
pub struct Port {
    id: u64,
    connection: Weak<Connection>,
    forward: Forward,
    state: State,
}

enum State {
    Opening,
    Open(#[allow(dead_code, reason = "closes the port when it is dropped")] Tunnel),
    Failed(String),
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Local,
    Remote,
    Dynamic,
}

const KINDS: [Kind; 3] = [Kind::Local, Kind::Remote, Kind::Dynamic];

pub struct PortsForm {
    /// The terminal whose connection the ports go through.
    pane: Option<PaneId>,
    /// The host in the list that they are kept for, and opened for if it is connected.
    host: Option<HostId>,
    kind: Kind,
    here: TextEdit,
    to: TextEdit,
    error: Option<String>,
}

/// What to say when a port can't be opened here.
fn reason(e: &std::io::Error) -> String {
    use std::io::ErrorKind;
    match e.kind() {
        ErrorKind::AddrInUse => t("Port in use").into(),
        ErrorKind::PermissionDenied => t("Port not permitted by the system").into(),
        _ => e.to_string(),
    }
}

impl Window {
    pub fn show_ports(&mut self, tx: &mut Tx) {
        let Some(id) = self.focused() else {
            return self.say(t("Connect to a host first"));
        };
        if self.connection_of(id).is_none() && !cfg!(feature = "demo") {
            return self.say(t("Connect to a server first"));
        }
        let host = self.panes.get(&id).and_then(|p| p.host()).map(|h| h.id);
        let host = host.filter(|id| self.library.host(*id).is_some());
        self.show(Dialog::ports(Some(id), host), tx);
    }

    /// The ports of a host in the list, whether it is connected or not.
    pub fn show_host_ports(&mut self, host: HostId, tx: &mut Tx) {
        self.show(Dialog::ports(None, Some(host)), tx);
    }

    /// The connections to a host in the list, of terminals, containers and sessions there.
    fn connections_to(&self, host: HostId) -> impl Iterator<Item = &Arc<Connection>> {
        let to = move |p: &&Pane| !p.is_desktop() && p.host().is_some_and(|h| h.id == host);
        let panes = self.panes.values().filter(to);
        panes.filter_map(|p| p.connection.as_ref())
    }

    /// The connection that a dialog's ports go through now.
    fn connection_for(
        &self,
        pane: Option<PaneId>,
        host: Option<HostId>,
    ) -> Option<Arc<Connection>> {
        let own = pane.and_then(|id| self.connection_of(id));
        own.or_else(|| self.connections_to(host?).next().cloned())
    }

    fn connection_of(&self, id: PaneId) -> Option<Arc<Connection>> {
        // A desktop's connection belongs to another host, the one on the way there.
        let pane = self.panes.get(&id).filter(|p| !p.is_desktop())?;
        pane.connection.clone()
    }

    /// Opens the ports that are kept for a host, once it is connected.
    pub fn open_ports(&mut self, host: HostId, connection: &Arc<Connection>) {
        let kept = self
            .library
            .host(host)
            .map(|h| h.forwards().cloned().collect::<Vec<_>>());
        for forward in kept.unwrap_or_default() {
            let open = |p: &Port| p.leads(connection) && p.forward == forward;
            if !self.ports.iter().any(open) {
                self.open_port(connection, forward);
            }
        }
    }

    fn open_port(&mut self, connection: &Arc<Connection>, forward: Forward) {
        let id = self.id();
        self.ports.push(Port {
            id,
            connection: Arc::downgrade(connection),
            forward: forward.clone(),
            state: State::Opening,
        });
        let link: Link = self.link.clone();
        let (place, remote) = (forward.target(), forward.remote);
        let refused = move |e| {
            let words = match remote {
                true => tf!("Remote forward to {place} failed. {e}", place, e),
                false => tf!("Server could not reach {place}. {e}", place, e),
            };
            link.app.update(move |s, _| s.say(words));
        };
        let connection = connection.clone();
        let here = forward.here;
        let open = async move { Tunnel::open(&connection, &forward, refused).await };
        self.link.run(open, move |s, opened, _| {
            // Without its entry it is not wanted any more, and closes again here.
            let Some(port) = s.ports.iter_mut().find(|p| p.id == id) else {
                return;
            };
            match opened {
                Ok(tunnel) => port.state = State::Open(tunnel),
                Err(e) => {
                    let reason = reason(&e);
                    port.state = State::Failed(reason.clone());
                    s.say(tf!("Port {here} is not open. {reason}", here, reason));
                }
            }
        });
    }

    /// Closes the ports whose connection has no terminal any more, and what is open as root there.
    pub fn close_unused(&mut self) {
        self.close_unused_access();
        let panes = &self.panes;
        self.ports.retain(|port| {
            let mut used = panes.values().filter_map(|p| p.connection.as_ref());
            used.any(|c| port.leads(c))
        });
    }

    fn add_port(&mut self, tx: &mut Tx) {
        let Some(Dialog::Ports(form)) = &mut self.dialog else {
            return;
        };
        let (pane, host) = (form.pane, form.host);
        form.error = None;
        let (here, to) = (&form.here.text, &form.to.text);
        let forward = match form.kind {
            Kind::Local => Forward::parse(here, to),
            Kind::Remote => Forward::parse_remote(here, to),
            Kind::Dynamic => Forward::parse(here, Forward::ANYWHERE),
        };
        let forward = match forward {
            Ok(forward) => forward,
            Err(reason) => return form.error = Some(reason.into()),
        };
        let connection = self.connection_for(pane, host);
        if connection.is_none() && host.is_none() {
            return self.port_error(t("The connection has ended"));
        }
        let kept = host.and_then(|id| self.library.host(id));
        // One that is kept can be tried again, but not lead elsewhere too.
        let taken = |p: &Forward| p.collides(&forward) && (connection.is_none() || *p != forward);
        if kept.is_some_and(|h| h.forwards().any(taken)) {
            return self.port_error(&tf!("Port {here} already added", here = forward.here));
        }
        if let Some(connection) = &connection {
            // A port of a server is only taken there.
            let taken = |p: &Port| {
                p.forward.collides(&forward)
                    && (!forward.remote || p.leads(connection))
                    && !matches!(p.state, State::Failed(_))
            };
            if self.ports.iter().any(taken) {
                return self.port_error(&tf!("Port {here} already open", here = forward.here));
            }
            // One that did not open before gets another try.
            let same = |p: &Port| p.leads(connection) && p.forward.collides(&forward);
            self.ports.retain(|p| !same(p));
        }
        if let Some(host) = host.and_then(|id| self.library.host_mut(id)) {
            host.add_forward(forward.clone());
            self.save_library();
        }
        if let Some(connection) = connection {
            self.open_port(&connection, forward);
        }
        if let Some(Dialog::Ports(form)) = &mut self.dialog {
            (form.here, form.to) = (field(""), field(""));
        }
        tx.focus_when_shown(self.first(), false);
    }

    fn port_error(&mut self, words: &str) {
        if let Some(Dialog::Ports(form)) = &mut self.dialog {
            form.error = Some(words.into());
        }
    }

    /// What the dialog lists: the ports of its connection, or without one those that are kept.
    fn listed_ports(&self, form: &PortsForm) -> Vec<(Forward, Option<&State>)> {
        let connection = self.connection_for(form.pane, form.host);
        let demo = cfg!(feature = "demo") && form.pane.is_some();
        if connection.is_some() || demo {
            let mine = |p: &&Port| connection.as_ref().map_or(demo, |c| p.leads(c));
            let mine = self.ports.iter().filter(mine);
            return mine.map(|p| (p.forward.clone(), Some(&p.state))).collect();
        }
        let host = form.host.and_then(|id| self.library.host(id));
        let kept = host.into_iter().flat_map(|h| h.forwards());
        kept.map(|f| (f.clone(), None)).collect()
    }

    fn remove_port(&mut self, forward: &Forward) {
        let Some(Dialog::Ports(form)) = &self.dialog else {
            return;
        };
        let (pane, host) = (form.pane, form.host);
        // Also where another connection to the host has it open.
        let mut from: Vec<_> = pane
            .and_then(|id| self.connection_of(id))
            .into_iter()
            .collect();
        if let Some(host) = host {
            from.extend(self.connections_to(host).cloned());
        }
        let gone = |p: &Port| p.forward == *forward && from.iter().any(|c| p.leads(c));
        self.ports.retain(|p| !gone(p));
        if let Some(host) = host.and_then(|id| self.library.host_mut(id)) {
            host.remove_forward(forward);
            self.save_library();
        }
    }

    #[cfg(all(test, feature = "demo"))]
    pub fn type_port(&mut self, kind: usize, here: &str, to: &str, tx: &mut Tx) {
        if let Some(Dialog::Ports(form)) = &mut self.dialog {
            (form.kind, form.here, form.to) = (KINDS[kind], field(here), field(to));
        }
        self.add_port(tx);
    }

    #[cfg(feature = "demo")]
    pub fn picture_kept_ports(&mut self) {
        let Some(id) = self.library.hosts().first().map(|h| h.id) else {
            return;
        };
        let ports = [
            Forward::parse("8080", "80"),
            Forward::parse("15432", "db.example:5432"),
            Forward::parse_remote("2222", "22"),
            Forward::parse("1080", Forward::ANYWHERE),
        ];
        if let Some(host) = self.library.host_mut(id) {
            ports
                .into_iter()
                .flatten()
                .for_each(|f| host.add_forward(f));
        }
        self.dialog = Some(Dialog::ports(None, Some(id)));
        if let Some(Dialog::Ports(form)) = &mut self.dialog {
            form.kind = Kind::Remote;
        }
    }

    #[cfg(feature = "demo")]
    pub fn picture_ports(&mut self) {
        let forward = |here, host: &str, port| Forward {
            here,
            remote: false,
            host: host.into(),
            port,
        };
        let remote = Forward::parse_remote("2222", "22").expect("a remote forward");
        let taken = State::Failed(t("Port in use").into());
        for (forward, state) in [
            (forward(8080, "localhost", 8080), State::Opening),
            (forward(15432, "db-01.example", 5432), taken),
            (remote, State::Opening),
        ] {
            let id = self.id();
            self.ports.push(Port {
                id,
                connection: Weak::new(),
                forward,
                state,
            });
        }
        self.dialog = Some(Dialog::ports(Some(PaneId(1)), None));
    }
}

impl Port {
    fn leads(&self, connection: &Arc<Connection>) -> bool {
        std::ptr::eq(self.connection.as_ptr(), Arc::as_ptr(connection))
    }
}

impl Dialog {
    fn ports(pane: Option<PaneId>, host: Option<HostId>) -> Dialog {
        Dialog::Ports(Box::new(PortsForm {
            pane,
            host,
            kind: Kind::Local,
            here: field(""),
            to: field(""),
            error: None,
        }))
    }
}

pub fn view(s: &Window, l: &'static Look, form: &PortsForm, layer: &mut Vec<El>) {
    let pane = form.pane.and_then(|id| s.panes.get(&id));
    let host = form.host.and_then(|id| s.library.host(id));
    let server = match (host, pane) {
        (Some(host), _) => host.title(),
        (None, Some(pane)) => pane.host().map_or(pane.name(), |h| h.title()),
        (None, None) => return,
    };
    let mut words = match form.kind {
        Kind::Local => tf!(
            "Port on this computer, localhost only, to a target {server} can reach.",
            server
        ),
        Kind::Remote => tf!(
            "Port on {server} to a target this computer can reach.",
            server
        ),
        Kind::Dynamic => tf!(
            "SOCKS proxy on this computer, localhost only, through {server}.",
            server
        ),
    };
    if host.is_some() {
        words += &tf!(" Opened on every connection to {server}.", server);
    }
    let input =
        |edit: &TextEdit, label: &str, hint: &str, of: fn(&mut PortsForm) -> &mut TextEdit| {
            TextInput::new(edit)
                .label(label)
                .placeholder(hint)
                .on_edit_opt(move |s: &mut Window| match &mut s.dialog {
                    Some(Dialog::Ports(form)) => Some(of(form)),
                    _ => None,
                })
                .on_submit(Window::add_port)
                .build(&l.kit)
        };
    let at = KINDS.iter().position(|k| *k == form.kind);
    let kinds = SegmentedControl::new(&[t("Local"), t("Remote"), t("Dynamic")], at)
        .label(t("Kind"))
        .fit()
        .on_pick(|s: &mut Window, at, _| {
            if let Some(Dialog::Ports(form)) = &mut s.dialog {
                form.kind = KINDS[at];
                form.error = None;
            }
        })
        .build(&l.kit);
    let (port, hint) = match form.kind {
        Kind::Local => (t("Local port"), t("Same")),
        Kind::Remote => (t("Remote port"), t("Same")),
        Kind::Dynamic => (t("Local port"), "1080"),
    };
    let here = input(&form.here, port, hint, |f| &mut f.here);
    let connected = s.connection_for(form.pane, form.host).is_some()
        || cfg!(feature = "demo") && pane.is_some();
    let add = Button::new(if connected { t("Open") } else { t("Add") })
        .variant(ButtonVariant::Neutral)
        .on_press(Window::add_port)
        .build(&l.kit);
    let line = row().w_full().gap(12.0).items_end();
    let line = match form.kind {
        Kind::Dynamic => line.child(col().grow(1.0).min_w(0.0).child(labelled(
            l,
            port,
            here.key(s.first()),
        ))),
        Kind::Local | Kind::Remote => {
            let hint = t("8080 or db.example:5432");
            let to = input(&form.to, t("Target"), hint, |f| &mut f.to);
            line.child(col().grow(1.0).min_w(0.0).child(labelled(
                l,
                t("Target"),
                to.key(s.first()),
            )))
            .child(col().w(96.0).child(labelled(l, port, here)))
        }
    };
    let listed = s.listed_ports(form).into_iter();
    let listed = listed.map(|(forward, state)| port_row(l, forward, state));
    let mut body = col()
        .w_full()
        .gap(14.0)
        .child(col().w_full().gap(2.0).children(listed))
        .child(kinds)
        .child(paragraph(l, &words))
        .child(line.child(add));
    if let Some(error) = &form.error {
        let error = text(error.as_str()).font(BODY).color(l.prod).wrap();
        body = body.child(error.role("alert"));
    }
    s.frame(
        &tf!("Ports through {server}", server),
        460.0,
        Window::close_dialog,
    )
    .child(body)
    .footer(buttons(vec![primary(
        l,
        t("Done"),
        false,
        Window::close_dialog,
    )]))
    .build(&l.kit, layer);
}

fn port_row(l: &'static Look, forward: Forward, state: Option<&State>) -> El {
    let failed = match state {
        Some(State::Failed(reason)) => Some(reason.as_str()),
        Some(State::Opening | State::Open(_)) | None => None,
    };
    let (here, target) = (forward.here, forward.target());
    let (name, leads) = match (forward.remote, forward.is_anywhere()) {
        (true, _) => (
            tf!("Remote port {here}", here),
            tf!("to {target} from this computer", target),
        ),
        (false, true) => (format!("127.0.0.1:{here}"), t("SOCKS proxy").into()),
        (false, false) => (format!("127.0.0.1:{here}"), tf!("to {target}", target)),
    };
    let key = format!("{}{here}", if forward.remote { "remote-" } else { "" });
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(
            text(name)
                .font(STRONG)
                .color(if failed.is_some() { l.muted } else { l.text })
                .selectable(true),
        )
        .child(text(leads).font(SMALL).color(l.muted).truncate())
        .children(failed.map(|reason| text(reason).font(SMALL).color(l.prod).wrap()));
    let close = icon_button(
        l,
        format!("port-{key}"),
        &icons::CLOSE,
        t("Close this port"),
    )
    .on_press(move |s: &mut Window| s.remove_port(&forward));
    row()
        .key(format!("port-row-{key}"))
        .w_full()
        .py(6.0)
        .gap(12.0)
        .items_center()
        .child(words)
        .child(close)
}
