//! Serial host settings, and choosing a serial port when a session starts.

use rune::{El, TextEdit, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, Select, SelectAppearance, SelectOption, Switch, TextInput};
use tty_core::{
    DataBits, FlowControl, Host, Parity, ReceiveNewline, SendNewline, SerialSettings, StopBits,
};
use tty_lang::{t, tf};

use crate::dialogs::{Dialog, buttons, cancel, labelled, paragraph, primary, setting};
use crate::hostform::HostForm;
use crate::icons;
use crate::layout::PaneId;
use crate::look::{BODY, Look, SMALL};
use crate::state::{Run, Source, Window, field};

/// The speeds people choose from. Any other number can be typed in.
const SPEEDS: [&str; 15] = [
    "1200", "2400", "4800", "9600", "19200", "38400", "57600", "115200", "230400", "460800",
    "921600", "1000000", "1500000", "2000000", "3000000",
];

/// Which serial list is open in the host dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SerialMenu {
    Port,
    Speed,
    DataBits,
    StopBits,
    Parity,
    FlowControl,
    Receive,
    Send,
}

/// The value kept for a port: its stable `/dev/serial/by-id` path when it has one.
fn port_value(info: &tty_serial::PortInfo) -> &str {
    info.stable_path.as_deref().unwrap_or(info.name.as_str())
}

/// The compact line under a serial pane's title: `COM3 · 115200 8N1 · XON/XOFF`.
pub fn about(host: &Host) -> String {
    let default = SerialSettings::default();
    let serial = host.serial.as_ref().unwrap_or(&default);
    let summary = serial.summary();
    match serial.port.as_str() {
        "" => summary,
        port => format!("{port} · {summary}"),
    }
}

/// The chevron at the end of a text field that opens a list of choices. The field still takes
/// typing, so a value can be picked or typed in the same control.
#[allow(clippy::too_many_arguments)]
fn editable_select<T, C, X>(
    l: &'static Look,
    layer: &mut Vec<El>,
    key: &str,
    options: &[SelectOption],
    current: Option<&str>,
    open: bool,
    label: &str,
    menu_width: f32,
    on_toggle: T,
    on_close: C,
    on_choose: X,
) -> El
where
    T: Fn(&mut Window) + Clone + 'static,
    C: Fn(&mut Window) + Clone + 'static,
    X: Fn(&mut Window, &str) + Clone + 'static,
{
    let empty = options.is_empty();
    let base = || {
        Select::options(key.to_owned(), options.to_vec())
            .label(label.to_owned())
            .current(current)
            .current_label(Some(""))
            .placeholder("")
            .appearance(SelectAppearance::Inline)
            .focus_highlight(true)
            .menu_width(menu_width)
            .max_height(300.0)
            .disabled(empty)
            .open(open && !empty)
            .on_toggle(on_toggle.clone())
            .on_close(on_close.clone())
    };
    let trigger = base()
        .on_choose({
            let on_choose = on_choose.clone();
            move |s: &mut Window, id, _| on_choose(s, id)
        })
        .build_trigger(&l.kit);
    base()
        .on_choose(move |s: &mut Window, id, _| on_choose(s, id))
        .build_overlay(&l.kit, layer);
    trigger
}

/// The serial settings of a host in its dialog: the port and its speed, then name and folder.
pub fn basic(
    s: &Window,
    l: &'static Look,
    form: &HostForm,
    mut body: El,
    layer: &mut Vec<El>,
) -> El {
    let port_text = form.serial_port.text.trim().to_owned();
    let bare_port = port_text.strip_prefix(r"\\.\").unwrap_or(&port_text);
    let port_options: Vec<SelectOption> = form
        .serial_ports
        .iter()
        .map(|info| SelectOption::new(port_value(info), info.label()))
        .collect();
    let matching = form.serial_ports.iter().find(|p| {
        port_value(p).eq_ignore_ascii_case(&port_text)
            || p.name.eq_ignore_ascii_case(&port_text)
            || p.name.eq_ignore_ascii_case(bare_port)
    });
    let port_current = matching.map(port_value);
    let port_trigger = editable_select(
        l,
        layer,
        "serial-port",
        &port_options,
        port_current,
        form.serial_menu == Some(SerialMenu::Port),
        t("Serial port"),
        340.0,
        |s: &mut Window| toggle_menu(s, SerialMenu::Port),
        |s: &mut Window| close_menu(s, SerialMenu::Port),
        |s: &mut Window, id: &str| {
            if let Some(form) = s.host_form() {
                form.serial_port = field(id);
                form.serial_menu = None;
                form.clear_error();
            }
        },
    );
    let refresh = crate::view::icon_button(l, "serial-refresh", &icons::REFRESH, t("Refresh"))
        .on_press(|s: &mut Window, _: &mut Tx| {
            s.refresh_host_serial_ports();
        });
    let port_input = TextInput::new(&form.serial_port)
        .label(t("Serial port"))
        .placeholder(t("COM3 or /dev/ttyUSB0"))
        .trailing(port_trigger)
        .on_edit_opt(|s: &mut Window| match &mut s.dialog {
            Some(Dialog::Host(form)) => Some(&mut form.serial_port),
            _ => None,
        })
        .on_submit(Window::save_host)
        .build(&l.kit)
        .w_full()
        .key(s.first());

    let speed_text = form.serial_speed.text.trim().to_owned();
    let speed_options: Vec<SelectOption> = SPEEDS
        .iter()
        .map(|speed| SelectOption::new(*speed, *speed))
        .collect();
    let speed_current = SPEEDS
        .contains(&speed_text.as_str())
        .then_some(speed_text.as_str());
    let speed_trigger = editable_select(
        l,
        layer,
        "serial-speed",
        &speed_options,
        speed_current,
        form.serial_menu == Some(SerialMenu::Speed),
        t("Speed (bps)"),
        160.0,
        |s: &mut Window| toggle_menu(s, SerialMenu::Speed),
        |s: &mut Window| close_menu(s, SerialMenu::Speed),
        |s: &mut Window, id: &str| {
            if let Some(form) = s.host_form() {
                form.serial_speed = field(id);
                form.serial_menu = None;
                form.clear_error();
            }
        },
    );
    let speed_input = TextInput::new(&form.serial_speed)
        .label(t("Speed (bps)"))
        .placeholder("115200")
        .trailing(speed_trigger)
        .on_edit_opt(|s: &mut Window| match &mut s.dialog {
            Some(Dialog::Host(form)) => Some(&mut form.serial_speed),
            _ => None,
        })
        .on_submit(Window::save_host)
        .build(&l.kit)
        .w_full();

    // The port's refresh sits at the end of its label line. Both labels have the same height,
    // so the fields under them start on the same line.
    let field = |label: &str, trailing: Option<El>, control: El| {
        let mut head = row()
            .w_full()
            .h(28.0)
            .items_center()
            .gap(6.0)
            .child(text(label).font(SMALL).color(l.muted).grow(1.0));
        if let Some(trailing) = trailing {
            head = head.child(trailing);
        }
        col().w_full().gap(5.0).child(head).child(control)
    };
    // A serial host has to say which port to open; a star marks the field as required.
    let port_label = format!("{} *", t("Serial port"));
    let half = |e: El| col().flex_basis(0.0).grow(1.0).min_w(0.0).child(e);
    body = body.child(
        row()
            .w_full()
            .gap(12.0)
            .items_start()
            .child(half(field(&port_label, Some(refresh), port_input)))
            .child(half(field(t("Speed (bps)"), None, speed_input))),
    );
    if !tty_serial::is_supported() {
        body = body.child(
            text(t("Serial ports are not supported on this system"))
                .font(SMALL)
                .color(l.test)
                .wrap(),
        );
    } else if let Some(err) = &form.serial_ports_error {
        body = body.child(
            text(tf!("Could not list serial ports. {err}", err))
                .font(SMALL)
                .color(l.prod)
                .wrap(),
        );
    } else if form.serial_ports.is_empty() && !form.serial_ports_loading {
        body = body.child(text(t("No serial ports found")).font(SMALL).color(l.muted));
    }
    let half = |e: El| col().flex_basis(0.0).grow(1.0).min_w(0.0).child(e);
    body.child(
        row()
            .w_full()
            .gap(12.0)
            .items_start()
            .child(half(labelled(
                l,
                t("Name"),
                crate::hostform::input(l, &form.name, t("Name"), t("Same as serial port"), |f| {
                    &mut f.name
                }),
            )))
            .child(half(labelled(
                l,
                t("Folder"),
                crate::hostform::input(l, &form.folder, t("Folder"), t("Work/Web servers"), |f| {
                    &mut f.folder
                }),
            ))),
    )
}

/// The advanced serial settings: data bits, stop bits, parity, flow control, auto CRLF.
pub fn advanced(
    _s: &Window,
    l: &'static Look,
    form: &HostForm,
    mut body: El,
    layer: &mut Vec<El>,
) -> El {
    let serial = form.host.serial.clone().unwrap_or_default();
    body = body.child(
        text(t("Advanced serial settings"))
            .font(SMALL)
            .color(l.muted),
    );

    let data_options: Vec<SelectOption> = DataBits::ALL
        .iter()
        .map(|v| SelectOption::new(v.label(), v.label()))
        .collect();
    let stop_options: Vec<SelectOption> = StopBits::ALL
        .iter()
        .map(|v| SelectOption::new(v.label(), v.label()))
        .collect();
    let parity_label = |p: &Parity| match p {
        Parity::None => t("None"),
        Parity::Odd => t("Odd"),
        Parity::Even => t("Even"),
        Parity::Mark => t("Mark"),
        Parity::Space => t("Space"),
    };
    let parity_options: Vec<SelectOption> = Parity::ALL
        .iter()
        .map(|v| SelectOption::new(v.label(), parity_label(v)))
        .collect();
    let flow_label = |f: &FlowControl| match f {
        FlowControl::None => t("None"),
        FlowControl::XonXoff => t("Xon/Xoff"),
        FlowControl::RtsCts => t("RTS/CTS"),
        FlowControl::DsrDtr => t("DSR/DTR"),
    };
    let flow_options: Vec<SelectOption> = FlowControl::ALL
        .iter()
        .map(|v| SelectOption::new(v.label(), flow_label(v)))
        .collect();

    let set_data_bits = |form: &mut HostForm, id: &str| {
        if let Some(value) = DataBits::from_label(id) {
            form.host
                .serial
                .get_or_insert_with(SerialSettings::default)
                .data_bits = value;
        }
    };
    let set_stop_bits = |form: &mut HostForm, id: &str| {
        if let Some(value) = StopBits::from_label(id) {
            form.host
                .serial
                .get_or_insert_with(SerialSettings::default)
                .stop_bits = value;
        }
    };
    let set_parity = |form: &mut HostForm, id: &str| {
        if let Some(value) = Parity::from_label(id) {
            form.host
                .serial
                .get_or_insert_with(SerialSettings::default)
                .parity = value;
        }
    };
    let set_flow = |form: &mut HostForm, id: &str| {
        if let Some(value) = FlowControl::from_label(id) {
            form.host
                .serial
                .get_or_insert_with(SerialSettings::default)
                .flow_control = value;
        }
    };
    let data_bits = select_setting(
        l,
        layer,
        "serial-data-bits",
        t("Data bits"),
        &data_options,
        serial.data_bits.label(),
        form.serial_menu == Some(SerialMenu::DataBits),
        SerialMenu::DataBits,
        set_data_bits,
    );
    let stop_bits = select_setting(
        l,
        layer,
        "serial-stop-bits",
        t("Stop bits"),
        &stop_options,
        serial.stop_bits.label(),
        form.serial_menu == Some(SerialMenu::StopBits),
        SerialMenu::StopBits,
        set_stop_bits,
    );
    let parity = select_setting(
        l,
        layer,
        "serial-parity",
        t("Parity"),
        &parity_options,
        serial.parity.label(),
        form.serial_menu == Some(SerialMenu::Parity),
        SerialMenu::Parity,
        set_parity,
    );
    let flow = select_setting(
        l,
        layer,
        "serial-flow-control",
        t("Flow control"),
        &flow_options,
        serial.flow_control.label(),
        form.serial_menu == Some(SerialMenu::FlowControl),
        SerialMenu::FlowControl,
        set_flow,
    );
    let quarter = |e: El| col().flex_basis(0.0).grow(1.0).min_w(0.0).child(e);
    body = body.child(
        row()
            .w_full()
            .gap(8.0)
            .items_start()
            .child(quarter(labelled(l, t("Data bits"), data_bits)))
            .child(quarter(labelled(l, t("Stop bits"), stop_bits)))
            .child(quarter(labelled(l, t("Parity"), parity)))
            .child(quarter(labelled(l, t("Flow control"), flow))),
    );

    // Linux lacks two of the line settings. Say so before the port is tried.
    if cfg!(target_os = "linux") {
        if serial.stop_bits == StopBits::OnePointFive {
            body = body.child(
                text(t("Linux does not support 1.5 stop bits. Use 1 or 2"))
                    .font(SMALL)
                    .color(l.muted)
                    .wrap(),
            );
        }
        if serial.flow_control == FlowControl::DsrDtr {
            body = body.child(
                text(t(
                    "Linux does not support DSR/DTR flow control. It is only available on Windows",
                ))
                .font(SMALL)
                .color(l.muted)
                .wrap(),
            );
        }
    }

    let receive_options: Vec<SelectOption> = ReceiveNewline::ALL
        .iter()
        .map(|v| SelectOption::new(v.label(), v.label()))
        .collect();
    let send_options: Vec<SelectOption> = SendNewline::ALL
        .iter()
        .map(|v| SelectOption::new(v.label(), v.label()))
        .collect();
    let set_receive = |form: &mut HostForm, id: &str| {
        if let Some(value) = ReceiveNewline::from_label(id) {
            form.host
                .serial
                .get_or_insert_with(SerialSettings::default)
                .receive_newline = value;
        }
    };
    let set_send = |form: &mut HostForm, id: &str| {
        if let Some(value) = SendNewline::from_label(id) {
            form.host
                .serial
                .get_or_insert_with(SerialSettings::default)
                .send_newline = value;
        }
    };
    let receive = select_setting(
        l,
        layer,
        "serial-receive-newline",
        t("Receive newline"),
        &receive_options,
        serial.receive_newline.label(),
        form.serial_menu == Some(SerialMenu::Receive),
        SerialMenu::Receive,
        set_receive,
    );
    let send = select_setting(
        l,
        layer,
        "serial-send-newline",
        t("Send newline"),
        &send_options,
        serial.send_newline.label(),
        form.serial_menu == Some(SerialMenu::Send),
        SerialMenu::Send,
        set_send,
    );
    let half = |e: El| col().flex_basis(0.0).grow(1.0).min_w(0.0).child(e);
    body = body.child(
        row()
            .w_full()
            .gap(8.0)
            .items_start()
            .child(half(labelled(l, t("Receive newline"), receive)))
            .child(half(labelled(l, t("Send newline"), send))),
    );

    let echo = t("Local echo");
    let echo_toggle = Switch::new(serial.local_echo)
        .label(echo)
        .hide_label()
        .on_toggle(|s: &mut Window| {
            if let Some(form) = s.host_form() {
                let serial = form.host.serial.get_or_insert_with(SerialSettings::default);
                serial.local_echo = !serial.local_echo;
            }
        })
        .build(&l.kit);
    body = body.child(setting(
        l,
        echo,
        t("Show what you type in the terminal"),
        echo_toggle,
    ));

    // Linux can hide the `/dev` fallback when only kernel ports should be listed.
    if cfg!(target_os = "linux") {
        let toggle = Switch::new(serial.sysfs_only)
            .label(t("/sys/class/tty only"))
            .hide_label()
            .on_toggle(|s: &mut Window| {
                let toggled = if let Some(form) = s.host_form() {
                    let serial = form.host.serial.get_or_insert_with(SerialSettings::default);
                    serial.sysfs_only = !serial.sysfs_only;
                    true
                } else {
                    false
                };
                if toggled {
                    s.refresh_host_serial_ports();
                }
            })
            .build(&l.kit);
        body = body.child(setting(
            l,
            t("/sys/class/tty only"),
            t("Only scan /sys/class/tty, without the /dev fallback"),
            toggle,
        ));
    }

    let reset = Button::new(t("Reset defaults"))
        .variant(ButtonVariant::Ghost)
        .on_press(|s: &mut Window, _: &mut Tx| {
            let mut rescan = false;
            if let Some(form) = s.host_form() {
                let usual = SerialSettings::default();
                let was_sysfs_only = {
                    let serial = form.host.serial.get_or_insert_with(SerialSettings::default);
                    serial.data_bits = usual.data_bits;
                    serial.stop_bits = usual.stop_bits;
                    serial.parity = usual.parity;
                    serial.flow_control = usual.flow_control;
                    serial.receive_newline = usual.receive_newline;
                    serial.send_newline = usual.send_newline;
                    serial.local_echo = usual.local_echo;
                    let before = serial.sysfs_only;
                    serial.sysfs_only = usual.sysfs_only;
                    before
                };
                rescan = was_sysfs_only != usual.sysfs_only;
                form.serial_menu = None;
            }
            if rescan {
                s.refresh_host_serial_ports();
            }
        })
        .build(&l.kit);
    body.child(row().w_full().child(reset))
}

fn toggle_menu(s: &mut Window, menu: SerialMenu) {
    if let Some(form) = s.host_form() {
        form.serial_menu = if form.serial_menu == Some(menu) {
            None
        } else {
            Some(menu)
        };
    }
}

fn close_menu(s: &mut Window, menu: SerialMenu) {
    if let Some(form) = s.host_form()
        && form.serial_menu == Some(menu)
    {
        form.serial_menu = None;
    }
}

#[allow(clippy::too_many_arguments)]
fn select_setting(
    l: &'static Look,
    layer: &mut Vec<El>,
    key: &str,
    label: &str,
    options: &[SelectOption],
    current: &str,
    open: bool,
    menu: SerialMenu,
    set: fn(&mut HostForm, &str),
) -> El {
    Select::options(key, options)
        .label(label)
        .current(Some(current))
        .appearance(SelectAppearance::Field)
        .fill()
        .open(open)
        .on_toggle(move |s: &mut Window| toggle_menu(s, menu))
        .on_close(move |s: &mut Window| close_menu(s, menu))
        .on_choose(move |s: &mut Window, id, _| {
            if let Some(form) = s.host_form() {
                set(form, id);
                form.serial_menu = None;
            }
        })
        .build(&l.kit, layer)
}

/// The dialog for a serial host whose port was left to choose when the session starts.
pub struct SerialPick {
    pub pane: PaneId,
    pub host: Host,
    pub port: TextEdit,
    pub ports: Vec<tty_serial::PortInfo>,
    pub loading: bool,
    pub ports_req: u64,
    pub ports_error: Option<String>,
    pub menu_open: bool,
    pub error: Option<String>,
}

impl SerialPick {
    pub fn new(pane: PaneId, host: Host) -> SerialPick {
        SerialPick {
            pane,
            host,
            port: field(""),
            ports: Vec::new(),
            loading: false,
            ports_req: 0,
            ports_error: None,
            menu_open: false,
            error: None,
        }
    }
}

impl Window {
    /// Refreshes the serial port list in the host dialog on a background thread, using a
    /// window-wide monotonic request token so stale or cross-dialog completions are ignored.
    pub fn refresh_host_serial_ports(&mut self) {
        let token = self.id();
        let Some(form) = self.host_form() else {
            return;
        };
        if !tty_serial::is_supported() {
            form.serial_ports.clear();
            form.serial_ports_loading = false;
            form.serial_ports_error = None;
            return;
        }
        form.serial_ports_req = token;
        form.serial_ports_loading = true;
        form.serial_ports_error = None;
        let sysfs_only = form.host.serial.as_ref().is_some_and(|s| s.sysfs_only);
        let work = async move {
            match tokio::task::spawn_blocking(move || tty_serial::try_list_ports_with(sysfs_only))
                .await
            {
                Ok(Ok(ports)) => Ok(ports),
                Ok(Err(err)) => Err(err.to_string()),
                Err(err) => Err(err.to_string()),
            }
        };
        self.link.run(work, move |s, result, _| {
            if let Some(form) = s.host_form()
                && form.host.protocol == tty_core::Protocol::Serial
                && form.serial_ports_req == token
                && form.host.serial.as_ref().is_some_and(|cfg| cfg.sysfs_only) == sysfs_only
            {
                match result {
                    Ok(ports) => {
                        form.serial_ports = ports;
                        form.serial_ports_error = None;
                    }
                    Err(err) => {
                        form.serial_ports.clear();
                        form.serial_ports_error = Some(err);
                    }
                }
                form.serial_ports_loading = false;
                if form.serial_ports.is_empty() && form.serial_menu == Some(SerialMenu::Port) {
                    form.serial_menu = None;
                }
            }
        });
    }

    /// Refreshes the serial port list in the session-start picker on a background thread.
    pub fn refresh_pick_serial_ports(&mut self) {
        let token = self.id();
        let Some(Dialog::SerialPick(pick)) = &mut self.dialog else {
            return;
        };
        if !tty_serial::is_supported() {
            pick.ports.clear();
            pick.loading = false;
            pick.ports_error = None;
            return;
        }
        pick.ports_req = token;
        pick.loading = true;
        pick.ports_error = None;
        let pane = pick.pane;
        let sysfs_only = pick.host.serial.as_ref().is_some_and(|s| s.sysfs_only);
        let work = async move {
            match tokio::task::spawn_blocking(move || tty_serial::try_list_ports_with(sysfs_only))
                .await
            {
                Ok(Ok(ports)) => Ok(ports),
                Ok(Err(err)) => Err(err.to_string()),
                Err(err) => Err(err.to_string()),
            }
        };
        self.link.run(work, move |s, result, _| {
            if let Some(Dialog::SerialPick(pick)) = &mut s.dialog
                && pick.ports_req == token
                && pick.pane == pane
                && pick.host.serial.as_ref().is_some_and(|cfg| cfg.sysfs_only) == sysfs_only
            {
                match result {
                    Ok(ports) => {
                        pick.ports = ports;
                        pick.ports_error = None;
                    }
                    Err(err) => {
                        pick.ports.clear();
                        pick.ports_error = Some(err);
                    }
                }
                pick.loading = false;
                if pick.ports.is_empty() {
                    pick.menu_open = false;
                }
            }
        });
    }

    /// Asks which serial port a session should open.
    pub fn choose_serial_port(&mut self, id: PaneId, host: Host, tx: &mut Tx) {
        let pick = SerialPick::new(id, host);
        self.show_in_turn(Dialog::SerialPick(Box::new(pick)), tx);
    }

    /// Opens the port chosen in the dialog.
    pub fn confirm_serial_pick(&mut self, tx: &mut Tx) {
        if !matches!(self.dialog.as_ref(), Some(Dialog::SerialPick(_))) {
            return;
        }
        let Some(Dialog::SerialPick(pick)) = self.dialog.take() else {
            return;
        };
        let port = pick.port.text.trim().to_owned();
        if port.is_empty() {
            let mut pick = pick;
            pick.error = Some(t("Choose a serial port").into());
            pick.menu_open = false;
            self.dialog = Some(Dialog::SerialPick(pick));
            return;
        }
        if port.chars().any(char::is_control) {
            let mut pick = pick;
            pick.error = Some(t("Invalid serial port").into());
            pick.menu_open = false;
            self.dialog = Some(Dialog::SerialPick(pick));
            return;
        }
        let pane = pick.pane;
        let chosen = match self.panes.get_mut(&pane) {
            Some(pane) => match &mut pane.source {
                Source::Serial(host) => {
                    let serial = host.serial.get_or_insert_with(SerialSettings::default);
                    serial.port = port;
                    true
                }
                _ => false,
            },
            None => false,
        };
        self.close_dialog(tx);
        if chosen {
            self.start(pane, tx);
        }
    }

    /// Closes the picker without opening a port, so the pane offers a retry instead.
    pub fn cancel_serial_pick(&mut self, tx: &mut Tx) {
        if !matches!(self.dialog.as_ref(), Some(Dialog::SerialPick(_))) {
            return;
        }
        if let Some(Dialog::SerialPick(pick)) = self.dialog.take()
            && let Some(pane) = self.panes.get_mut(&pick.pane)
        {
            pane.run = Run::Failed {
                title: t("No serial port chosen").into(),
                detail: t("Choose a serial port to connect.").into(),
            };
        }
        self.close_dialog(tx);
    }
}

pub fn pick_view(s: &Window, l: &'static Look, pick: &SerialPick, layer: &mut Vec<El>) {
    let mut body = col().w_full().gap(14.0).child(paragraph(
        l,
        &tf!("Choose a serial port for {host}", host = pick.host.title()),
    ));
    let port_text = pick.port.text.trim().to_owned();
    let bare_port = port_text.strip_prefix(r"\\.\").unwrap_or(&port_text);
    let options: Vec<SelectOption> = pick
        .ports
        .iter()
        .map(|info| SelectOption::new(port_value(info), info.label()))
        .collect();
    let matching = pick.ports.iter().find(|info| {
        port_value(info).eq_ignore_ascii_case(&port_text)
            || info.name.eq_ignore_ascii_case(&port_text)
            || info.name.eq_ignore_ascii_case(bare_port)
    });
    let current = matching.map(port_value);
    let trigger = editable_select(
        l,
        layer,
        "serial-pick-port",
        &options,
        current,
        pick.menu_open,
        t("Serial port"),
        340.0,
        |s: &mut Window| {
            if let Some(Dialog::SerialPick(pick)) = &mut s.dialog {
                pick.menu_open = !pick.menu_open;
            }
        },
        |s: &mut Window| {
            if let Some(Dialog::SerialPick(pick)) = &mut s.dialog {
                pick.menu_open = false;
            }
        },
        |s: &mut Window, id: &str| {
            if let Some(Dialog::SerialPick(pick)) = &mut s.dialog {
                pick.port = field(id);
                pick.menu_open = false;
                pick.error = None;
            }
        },
    );
    let refresh = crate::view::icon_button(l, "serial-pick-refresh", &icons::REFRESH, t("Refresh"))
        .on_press(|s: &mut Window, _: &mut Tx| {
            if let Some(Dialog::SerialPick(pick)) = &mut s.dialog {
                pick.error = None;
            }
            s.refresh_pick_serial_ports();
        });
    let input = TextInput::new(&pick.port)
        .label(t("Serial port"))
        .placeholder(t("Choose a serial port"))
        .trailing(row().items_center().gap(2.0).child(refresh).child(trigger))
        .on_edit_opt(|s: &mut Window| match &mut s.dialog {
            Some(Dialog::SerialPick(pick)) => Some(&mut pick.port),
            _ => None,
        })
        .on_submit(Window::confirm_serial_pick)
        .build(&l.kit)
        .w_full()
        .key(s.first());
    body = body.child(input);
    if !tty_serial::is_supported() {
        body = body.child(
            text(t("Serial ports are not supported on this system"))
                .font(SMALL)
                .color(l.test)
                .wrap_anywhere()
                .w_full(),
        );
    } else if let Some(err) = &pick.ports_error {
        body = body.child(
            text(tf!("Could not list serial ports. {err}", err))
                .font(SMALL)
                .color(l.prod)
                .wrap_anywhere()
                .w_full(),
        );
    } else if pick.ports.is_empty() && !pick.loading {
        body = body.child(
            text(t("No serial ports found"))
                .font(SMALL)
                .color(l.muted)
                .wrap_anywhere()
                .w_full(),
        );
    }
    if let Some(error) = &pick.error {
        body = body.child(
            text(error.as_str())
                .font(BODY)
                .color(l.prod)
                .wrap()
                .role("alert"),
        );
    }
    s.frame(t("Choose serial port"), 460.0, Window::cancel_serial_pick)
        .child(body)
        .footer(buttons(vec![
            cancel(l, Window::cancel_serial_pick),
            primary(l, t("Connect"), false, Window::confirm_serial_pick),
        ]))
        .build(&l.kit, layer);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stable_path_is_preferred_for_a_port() {
        let info = |name: &str, stable: Option<&str>| tty_serial::PortInfo {
            name: name.into(),
            description: String::new(),
            stable_path: stable.map(str::to_owned),
        };
        assert_eq!(
            port_value(&info(
                "/dev/ttyUSB0",
                Some("/dev/serial/by-id/usb-FTDI-if00")
            )),
            "/dev/serial/by-id/usb-FTDI-if00"
        );
        assert_eq!(port_value(&info("COM3", None)), "COM3");
    }

    #[test]
    fn the_about_line_has_the_port_and_settings() {
        let host = Host {
            protocol: tty_core::Protocol::Serial,
            serial: Some(SerialSettings {
                port: "/dev/ttyUSB0".into(),
                speed: 115200,
                parity: Parity::Even,
                stop_bits: StopBits::Two,
                flow_control: FlowControl::RtsCts,
                ..SerialSettings::default()
            }),
            ..Host::default()
        };
        assert_eq!(about(&host), "/dev/ttyUSB0 · 115200 8E2 · RTS/CTS");

        let empty = Host {
            protocol: tty_core::Protocol::Serial,
            serial: Some(SerialSettings::default()),
            ..Host::default()
        };
        assert_eq!(about(&empty), "115200 8N1");
    }
}
