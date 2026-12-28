//! Ports of this computer that lead to a server, or to what it can reach.

use std::sync::{Arc, Weak};
use tty_lang::{t, tf};

use rune::{El, TextEdit, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, TextInput};
use tty_core::{Forward, HostId};
use tty_ssh::{Connection, Tunnel};

use crate::dialogs::{Dialog, buttons, labelled, paragraph, primary};
use crate::icons;
use crate::layout::PaneId;
use crate::look::{BODY, Look, SMALL, STRONG};
use crate::state::{Link, Window, field};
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

pub struct PortsForm {
    pane: PaneId,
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
        self.show(Dialog::ports(id), tx);
    }

    fn connection_of(&self, id: PaneId) -> Option<Arc<Connection>> {
        // A desktop's connection belongs to another host, the one on the way there.
        let pane = self.panes.get(&id).filter(|p| !p.is_desktop())?;
        pane.connection.clone()
    }

    /// Opens the ports that are kept for a host, once it is connected.
    pub fn open_ports(&mut self, host: HostId, connection: &Arc<Connection>) {
        let kept = self.library.host(host).map(|h| h.ports.clone());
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
        let place = forward.target();
        let refused = move |e| {
            let words = tf!("Server could not reach {place}. {e}", place, e);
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
        let id = form.pane;
        form.error = None;
        let forward = match Forward::parse(&form.here.text, &form.to.text) {
            Ok(forward) => forward,
            Err(reason) => return form.error = Some(reason.into()),
        };
        let Some(connection) = self.connection_of(id) else {
            return self.port_error(t("The connection has ended"));
        };
        let taken =
            |p: &Port| p.forward.here == forward.here && !matches!(p.state, State::Failed(_));
        if self.ports.iter().any(taken) {
            return self.port_error(&tf!("Port {here} already open", here = forward.here));
        }
        // One that did not open before gets another try.
        let same = |p: &Port| p.leads(&connection) && p.forward == forward;
        self.ports.retain(|p| !same(p));
        if let Some(host) = self.kept_host(id)
            && !host.ports.contains(&forward)
        {
            host.ports.push(forward.clone());
            self.save_library();
        }
        self.open_port(&connection, forward);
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

    /// The host of a pane, if it is one from the list.
    fn kept_host(&mut self, id: PaneId) -> Option<&mut tty_core::Host> {
        let host = self.panes.get(&id)?.host()?.id;
        self.library.host_mut(host)
    }

    fn remove_port(&mut self, id: u64) {
        let Some(Dialog::Ports(form)) = &self.dialog else {
            return;
        };
        let pane = form.pane;
        let Some(at) = self.ports.iter().position(|p| p.id == id) else {
            return;
        };
        let forward = self.ports.remove(at).forward;
        if let Some(host) = self.kept_host(pane) {
            host.ports.retain(|f| *f != forward);
            self.save_library();
        }
    }

    #[cfg(feature = "demo")]
    pub fn picture_ports(&mut self) {
        let forward = |here, host: &str, port| Forward {
            here,
            host: host.into(),
            port,
        };
        let taken = State::Failed(t("Port in use").into());
        for (forward, state) in [
            (forward(8080, "localhost", 8080), State::Opening),
            (forward(15432, "db-01.example", 5432), taken),
        ] {
            let id = self.id();
            self.ports.push(Port {
                id,
                connection: Weak::new(),
                forward,
                state,
            });
        }
        self.dialog = Some(Dialog::ports(PaneId(1)));
    }
}

impl Port {
    fn leads(&self, connection: &Arc<Connection>) -> bool {
        std::ptr::eq(self.connection.as_ptr(), Arc::as_ptr(connection))
    }
}

impl Dialog {
    fn ports(pane: PaneId) -> Dialog {
        Dialog::Ports(Box::new(PortsForm {
            pane,
            here: field(""),
            to: field(""),
            error: None,
        }))
    }
}

pub fn view(s: &Window, l: &'static Look, form: &PortsForm, layer: &mut Vec<El>) {
    let Some(pane) = s.panes.get(&form.pane) else {
        return;
    };
    let server = pane.host().map_or(pane.name(), |h| h.title());
    let kept = pane.host().is_some_and(|h| s.library.host(h.id).is_some());
    let mut words = tf!(
        "Local forwards through {server}, this computer only.",
        server
    );
    if kept {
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
    let to = input(
        &form.to,
        t("Target"),
        t("8080, db.example:5432, or socks"),
        |f| &mut f.to,
    );
    let here = input(&form.here, t("Local port"), t("Same"), |f| &mut f.here);
    let add = Button::new(t("Open"))
        .variant(ButtonVariant::Neutral)
        .on_press(Window::add_port)
        .build(&l.kit);
    let line = row()
        .w_full()
        .gap(12.0)
        .items_end()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(labelled(l, t("Target"), to.key(s.first()))),
        )
        .child(col().w(96.0).child(labelled(l, t("Local port"), here)))
        .child(add);
    let connection = pane.connection.as_ref();
    let mine = s.ports.iter().filter(|p| match connection {
        Some(connection) => p.leads(connection),
        None => cfg!(feature = "demo"),
    });
    let mut body = col()
        .w_full()
        .gap(14.0)
        .child(paragraph(l, &words))
        .child(
            col()
                .w_full()
                .gap(2.0)
                .children(mine.map(|p| port_row(l, p))),
        )
        .child(line);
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

fn port_row(l: &'static Look, port: &Port) -> El {
    let failed = match &port.state {
        State::Failed(reason) => Some(reason.as_str()),
        State::Opening | State::Open(_) => None,
    };
    let id = port.id;
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(
            text(format!("127.0.0.1:{}", port.forward.here))
                .font(STRONG)
                .color(if failed.is_some() { l.muted } else { l.text })
                .selectable(true),
        )
        .child(
            text(match port.forward.is_anywhere() {
                true => t("SOCKS proxy").into(),
                false => tf!("to {target}", target = port.forward.target()),
            })
            .font(SMALL)
            .color(l.muted)
            .truncate(),
        )
        .children(failed.map(|reason| text(reason).font(SMALL).color(l.prod).wrap()));
    let close = icon_button(l, format!("port-{id}"), &icons::CLOSE, t("Close this port"))
        .on_press(move |s: &mut Window| s.remove_port(id));
    row()
        .key(format!("port-row-{id}"))
        .w_full()
        .py(6.0)
        .gap(12.0)
        .items_center()
        .child(words)
        .child(close)
}
