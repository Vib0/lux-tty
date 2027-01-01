//! Serial ports: which ones exist, opening one with its line settings, and a [`Wire`] to drive it.

use std::cmp::Ordering;
use std::fmt;

use tty_core::SerialSettings;
use tty_lang::{t, tf};
use tty_session::Wire;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(windows)]
use windows as platform;

#[cfg(not(any(target_os = "linux", windows)))]
mod platform {
    use tty_core::SerialSettings;
    use tty_lang::t;
    use tty_session::Wire;

    use super::{PortInfo, SerialError};

    pub fn try_list_ports(_sysfs_only: bool) -> Result<Vec<PortInfo>, SerialError> {
        Err(SerialError::Unsupported(
            t("Serial ports are not supported on this system").into(),
        ))
    }

    pub fn port_exists(_port: &str) -> bool {
        false
    }

    pub fn open_serial(_config: &SerialSettings) -> Result<Wire, SerialError> {
        Err(SerialError::Unsupported(
            t("Serial ports are not supported on this system").into(),
        ))
    }
}

/// A serial port that is there now, with what the system knows of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortInfo {
    /// Device name used to open the port: `COM3` on Windows, `/dev/ttyUSB0` on Linux.
    pub name: String,
    /// Human-readable description when available (e.g. `USB-SERIAL CH340`, `FT232R USB UART`).
    pub description: String,
    /// Stable symlink path on Linux (`/dev/serial/by-id/...`) if available.
    pub stable_path: Option<String>,
}

impl PortInfo {
    /// The name with its description beside it, such as `COM3 — USB-SERIAL CH340`.
    pub fn label(&self) -> String {
        match self.description.is_empty() {
            true => self.name.clone(),
            false => format!("{} — {}", self.name, self.description),
        }
    }
}

/// Why a serial port could not be opened or used.
#[derive(Debug)]
pub enum SerialError {
    /// The port is not there, or was unplugged.
    NotFound(String),
    /// Another program holds the port.
    Busy(String),
    /// This user may not open the port.
    AccessDenied(String),
    /// The port or its settings cannot be used here.
    Unsupported(String),
    /// Something else went wrong.
    Io(String),
}

impl fmt::Display for SerialError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SerialError::NotFound(port) => {
                let text = tf!(
                    "Serial port {port} does not exist or is not connected",
                    port
                );
                f.write_str(&text)
            }
            SerialError::Busy(port) => {
                let text = tf!("Serial port {port} is in use by another program", port);
                f.write_str(&text)
            }
            SerialError::AccessDenied(message)
            | SerialError::Unsupported(message)
            | SerialError::Io(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for SerialError {}

#[cfg(any(target_os = "linux", windows))]
pub(crate) mod gate {
    use std::collections::HashMap;
    use std::sync::{Arc, Condvar, Mutex, OnceLock};
    use std::time::{Duration, Instant};

    use tty_lang::tf;

    use crate::SerialError;

    const CLOSE_WAIT: Duration = Duration::from_secs(2);

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum GatePhase {
        Active,
        Closing,
        Closed,
    }

    struct State {
        closing: bool,
        closed: bool,
    }

    pub(crate) struct PortGate {
        state: Mutex<State>,
        changed: Condvar,
    }

    impl PortGate {
        pub(crate) fn mark_closing(&self) {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if !state.closed && !state.closing {
                state.closing = true;
                self.changed.notify_all();
            }
        }

        pub(crate) fn phase(&self) -> GatePhase {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.closed {
                GatePhase::Closed
            } else if state.closing {
                GatePhase::Closing
            } else {
                GatePhase::Active
            }
        }

        fn finish(&self) {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.closing = true;
            state.closed = true;
            self.changed.notify_all();
        }

        fn wait_until_closed(&self, deadline: Instant) -> bool {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            while state.closing && !state.closed {
                let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                    return false;
                };
                let (guard, wait) = self
                    .changed
                    .wait_timeout(state, remaining)
                    .unwrap_or_else(|e| e.into_inner());
                state = guard;
                if wait.timed_out() && state.closing && !state.closed {
                    return false;
                }
            }
            true
        }
    }

    pub(crate) struct PortGateGuard {
        key: String,
        gate: Arc<PortGate>,
    }

    impl Drop for PortGateGuard {
        fn drop(&mut self) {
            {
                let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
                if map
                    .get(&self.key)
                    .is_some_and(|entry| Arc::ptr_eq(entry, &self.gate))
                {
                    map.remove(&self.key);
                }
            }
            self.gate.finish();
        }
    }

    fn registry() -> &'static Mutex<HashMap<String, Arc<PortGate>>> {
        static GATES: OnceLock<Mutex<HashMap<String, Arc<PortGate>>>> = OnceLock::new();
        GATES.get_or_init(|| Mutex::new(HashMap::new()))
    }

    /// Atomically claims in-process exclusive ownership of `key`.
    ///
    /// - If no session holds `key`, immediately registers a new active claim.
    /// - If an active (non-closing) session holds `key`, fails immediately with `Busy`.
    /// - If an earlier session on `key` is closing, waits up to `CLOSE_WAIT` for its OS handle/fd
    ///   to finish closing, then claims `key`; returns an explicit timeout error if closing stalls.
    pub(crate) fn acquire(
        key: String,
        port: &str,
    ) -> Result<(Arc<PortGate>, PortGateGuard), SerialError> {
        let deadline = Instant::now() + CLOSE_WAIT;
        loop {
            let existing = {
                let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
                match map.get(&key) {
                    None => {
                        let gate = Arc::new(PortGate {
                            state: Mutex::new(State {
                                closing: false,
                                closed: false,
                            }),
                            changed: Condvar::new(),
                        });
                        map.insert(key.clone(), gate.clone());
                        let guard = PortGateGuard {
                            key,
                            gate: gate.clone(),
                        };
                        return Ok((gate, guard));
                    }
                    Some(existing) => existing.clone(),
                }
            };
            match existing.phase() {
                GatePhase::Active => return Err(SerialError::Busy(port.to_owned())),
                GatePhase::Closing => {
                    if !existing.wait_until_closed(deadline) {
                        return Err(SerialError::Io(tf!(
                            "Timed out waiting for serial port {port} to close",
                            port
                        )));
                    }
                }
                GatePhase::Closed => {
                    // The previous holder finished closing right after we cloned its Arc; retry
                    // claiming the now-free slot rather than falsely returning Busy.
                }
            }
        }
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn wait_until_idle(key: &str, port: &str) -> Result<(), SerialError> {
        let deadline = Instant::now() + CLOSE_WAIT;
        loop {
            let existing = {
                let map = registry().lock().unwrap_or_else(|e| e.into_inner());
                map.get(key).cloned()
            };
            let Some(existing) = existing else {
                return Ok(());
            };
            match existing.phase() {
                GatePhase::Active => return Err(SerialError::Busy(port.to_owned())),
                GatePhase::Closing => {
                    if !existing.wait_until_closed(deadline) {
                        return Err(SerialError::Io(tf!(
                            "Timed out waiting for serial port {port} to close",
                            port
                        )));
                    }
                }
                GatePhase::Closed => {}
            }
        }
    }
}

/// Outcome of [`send_output`] on the bounded RX channel.
#[cfg(any(target_os = "linux", windows))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SendOutcome {
    Sent,
    Cancelled,
    Disconnected,
}

/// Sends one RX message on the bounded `output` queue while remaining immediately cancellable by
/// `cancel` and periodically checking `is_disconnected` so passive unplugs release the port even
/// while the RX queue is full and TX is idle.
#[cfg(any(target_os = "linux", windows))]
pub(crate) fn send_output(
    runtime: &tokio::runtime::Runtime,
    output: &tokio::sync::mpsc::Sender<tty_session::FromProgram>,
    cancel: &mut tokio::sync::watch::Receiver<bool>,
    is_disconnected: impl Fn() -> bool,
    msg: tty_session::FromProgram,
) -> SendOutcome {
    use std::time::Duration;
    use tokio::sync::mpsc::error::TrySendError;

    if *cancel.borrow() || output.is_closed() {
        return SendOutcome::Cancelled;
    }
    match output.try_send(msg) {
        Ok(()) => SendOutcome::Sent,
        Err(TrySendError::Closed(_)) => SendOutcome::Cancelled,
        Err(TrySendError::Full(msg)) => runtime.block_on(async {
            loop {
                if *cancel.borrow() {
                    return SendOutcome::Cancelled;
                }
                if is_disconnected() {
                    return SendOutcome::Disconnected;
                }
                tokio::select! {
                    biased;
                    changed = cancel.changed() => {
                        if changed.is_err() || *cancel.borrow() {
                            return SendOutcome::Cancelled;
                        }
                    }
                    permit = output.reserve() => {
                        match permit {
                            Ok(permit) => {
                                if *cancel.borrow() {
                                    return SendOutcome::Cancelled;
                                }
                                permit.send(msg);
                                return SendOutcome::Sent;
                            }
                            Err(_) => return SendOutcome::Cancelled,
                        }
                    }
                    () = tokio::time::sleep(Duration::from_millis(50)) => {}
                }
            }
        }),
    }
}

/// Pure Win32 DCB bitfield and read-back verification logic, kept platform-independent so every
/// bitmask edge case is unit-tested on Linux CI as well as Windows.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) mod dcb {
    use tty_core::{FlowControl, Parity, SerialSettings};

    use crate::speed_matches;

    pub const FBINARY: u32 = 1 << 0;
    pub const FPARITY: u32 = 1 << 1;
    pub const FOUTXCTSFLOW: u32 = 1 << 2;
    pub const FOUTXDSRFLOW: u32 = 1 << 3;
    pub const FDTRCONTROL: u32 = 0b11 << 4;
    pub const FDSRSENSITIVITY: u32 = 1 << 6;
    pub const FTXCONTINUEONXOFF: u32 = 1 << 7;
    pub const FOUTX: u32 = 1 << 8;
    pub const FINX: u32 = 1 << 9;
    pub const FERRORCHAR: u32 = 1 << 10;
    pub const FNULL: u32 = 1 << 11;
    pub const FRTSCONTROL: u32 = 0b11 << 12;
    pub const FABORTONERROR: u32 = 1 << 14;

    pub const DTR_CONTROL_ENABLE: u32 = 1;
    pub const DTR_CONTROL_HANDSHAKE: u32 = 2;
    pub const RTS_CONTROL_ENABLE: u32 = 1;
    pub const RTS_CONTROL_HANDSHAKE: u32 = 2;

    pub const XON_CHAR: u8 = 0x11;
    pub const XOFF_CHAR: u8 = 0x13;

    /// All DCB control bits actively managed by [`apply_bits`] and verified on read-back.
    pub const CHECKED_BITS: u32 = FBINARY
        | FPARITY
        | FOUTXCTSFLOW
        | FOUTXDSRFLOW
        | FDTRCONTROL
        | FDSRSENSITIVITY
        | FTXCONTINUEONXOFF
        | FOUTX
        | FINX
        | FERRORCHAR
        | FNULL
        | FRTSCONTROL
        | FABORTONERROR;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Fields {
        pub baud: u32,
        pub byte_size: u8,
        pub stop_bits: u8,
        pub parity: u8,
        pub bits: u32,
        pub xon_char: u8,
        pub xoff_char: u8,
    }

    pub fn apply_bits(orig_bits: u32, config: &SerialSettings) -> u32 {
        let mut bits = orig_bits & !CHECKED_BITS;
        bits |= FBINARY;
        if config.parity != Parity::None {
            bits |= FPARITY;
        }
        bits |= DTR_CONTROL_ENABLE << 4;
        bits |= RTS_CONTROL_ENABLE << 12;
        match config.flow_control {
            FlowControl::None => {}
            FlowControl::XonXoff => bits |= FOUTX | FINX,
            FlowControl::RtsCts => {
                bits &= !FRTSCONTROL;
                bits |= FOUTXCTSFLOW | (RTS_CONTROL_HANDSHAKE << 12);
            }
            FlowControl::DsrDtr => {
                bits &= !FDTRCONTROL;
                bits |= FOUTXDSRFLOW | (DTR_CONTROL_HANDSHAKE << 4);
            }
        }
        bits
    }

    pub fn matches(actual: Fields, wanted: Fields, config: &SerialSettings) -> bool {
        if actual.byte_size != wanted.byte_size
            || actual.stop_bits != wanted.stop_bits
            || actual.parity != wanted.parity
            || !speed_matches(actual.baud, config.speed)
        {
            return false;
        }
        if (actual.bits & CHECKED_BITS) != (wanted.bits & CHECKED_BITS) {
            return false;
        }
        if config.flow_control == FlowControl::XonXoff
            && (actual.xon_char != XON_CHAR || actual.xoff_char != XOFF_CHAR)
        {
            return false;
        }
        true
    }
}

/// Whether this platform has a native serial backend.
pub const fn is_supported() -> bool {
    cfg!(any(target_os = "linux", windows))
}

/// Whether the actual baud rate reported back by the driver is within 3% UART clock tolerance of
/// what was requested.
#[cfg_attr(not(any(target_os = "linux", windows)), allow(dead_code))]
pub(crate) fn speed_matches(actual: u32, requested: u32) -> bool {
    if actual == 0 || requested == 0 {
        return false;
    }
    let diff = actual.abs_diff(requested) as u64;
    diff * 100 <= requested as u64 * 3
}

/// Lists only serial ports that currently exist on this machine, sorted naturally.
pub fn list_ports() -> Vec<PortInfo> {
    list_ports_with(false)
}

/// The same, with `sysfs_only` asking Linux to look only at `/sys/class/tty` and skip the
/// `/dev` fallback scan. Other systems ignore it.
pub fn list_ports_with(sysfs_only: bool) -> Vec<PortInfo> {
    try_list_ports_with(sysfs_only).unwrap_or_default()
}

/// Fallible counterpart to [`list_ports_with`] that reports underlying OS enumeration failures
/// instead of silently presenting them as an empty list.
pub fn try_list_ports_with(sysfs_only: bool) -> Result<Vec<PortInfo>, SerialError> {
    platform::try_list_ports(sysfs_only)
}

/// Checks whether `port` currently exists as an active serial port on this machine.
pub fn port_exists(port: &str) -> bool {
    platform::port_exists(port)
}

/// Opens the serial port with `config`, starts dedicated reader/writer threads,
/// and returns a [`Wire`] ready for `Session::start_with_options`.
pub fn open_serial(config: &SerialSettings) -> Result<Wire, SerialError> {
    if config.port.trim().is_empty() {
        return Err(SerialError::Unsupported(t("Choose a serial port").into()));
    }
    if config.port.chars().any(char::is_control) {
        return Err(SerialError::Unsupported(t("Invalid serial port").into()));
    }
    if !(50..=12_000_000).contains(&config.speed) {
        return Err(SerialError::Unsupported(
            t("Serial speed must be from 50 to 12000000").into(),
        ));
    }
    platform::open_serial(config)
}

/// Whether this is a device that can be plugged in and removed, which comes first in the list.
#[cfg_attr(not(any(target_os = "linux", windows)), allow(dead_code))]
fn is_hotplug(name: &str) -> bool {
    let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
    ["ttyUSB", "ttyACM", "rfcomm"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

/// Puts USB and ACM devices first, then the rest in the order people read them.
#[cfg_attr(not(any(target_os = "linux", windows)), allow(dead_code))]
pub(crate) fn sort_ports(ports: &mut [PortInfo]) {
    ports.sort_by(|a, b| {
        is_hotplug(&b.name)
            .cmp(&is_hotplug(&a.name))
            .then_with(|| natural_cmp(&a.name, &b.name))
    });
}

/// Order for people: `COM3` comes before `COM10`, and `ttyUSB2` before `ttyUSB10`.
#[cfg_attr(not(any(target_os = "linux", windows)), allow(dead_code))]
pub(crate) fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a, b);
    loop {
        let (Some(x), Some(y)) = (a.chars().next(), b.chars().next()) else {
            return a.len().cmp(&b.len());
        };
        if x.is_ascii_digit() && y.is_ascii_digit() {
            let digits =
                |s: &str| s.len() - s.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            let (n, m) = (digits(a), digits(b));
            let (p, q) = (
                a[..n].trim_start_matches('0'),
                b[..m].trim_start_matches('0'),
            );
            match p
                .len()
                .cmp(&q.len())
                .then_with(|| p.cmp(q))
                .then_with(|| n.cmp(&m))
            {
                Ordering::Equal => (a, b) = (&a[n..], &b[m..]),
                other => return other,
            }
        } else {
            let lower = |c: char| c.to_ascii_lowercase();
            match lower(x).cmp(&lower(y)) {
                Ordering::Equal => (a, b) = (&a[x.len_utf8()..], &b[y.len_utf8()..]),
                other => return other,
            }
        }
    }
}

/// `COM3` stays so, `com12` becomes `COM12`, and the `\\.\` of a device path is not part of it.
#[cfg_attr(not(windows), allow(dead_code))]
fn canonical_port(port: &str) -> String {
    let port = port.trim();
    let bare = port.strip_prefix(r"\\.\").unwrap_or(port);
    if bare.len() > 3
        && bare.as_bytes()[..3].eq_ignore_ascii_case(b"COM")
        && bare[3..].bytes().all(|b| b.is_ascii_digit())
    {
        format!("COM{}", &bare[3..])
    } else {
        bare.to_owned()
    }
}

/// The device path `CreateFileW` needs. `COM10` and up fail without the `\\.\` prefix.
#[cfg_attr(not(windows), allow(dead_code))]
fn device_path(port: &str) -> String {
    format!(r"\\.\{}", canonical_port(port))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serial_names_sort_naturally() {
        let mut names = vec!["COM10", "COM3", "COM4", "COM25"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(names, ["COM3", "COM4", "COM10", "COM25"]);

        let mut names = vec!["ttyUSB10", "ttyUSB2", "ttyUSB0"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(names, ["ttyUSB0", "ttyUSB2", "ttyUSB10"]);
    }

    #[test]
    fn hotplug_ports_come_first() {
        let info = |name: &str| PortInfo {
            name: name.into(),
            description: String::new(),
            stable_path: None,
        };
        let mut ports = vec![
            info("/dev/ttyS0"),
            info("/dev/ttyUSB10"),
            info("/dev/ttyAMA0"),
            info("/dev/ttyUSB2"),
            info("/dev/ttyACM0"),
        ];
        sort_ports(&mut ports);
        let names: Vec<&str> = ports.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "/dev/ttyACM0",
                "/dev/ttyUSB2",
                "/dev/ttyUSB10",
                "/dev/ttyAMA0",
                "/dev/ttyS0",
            ]
        );
    }

    #[test]
    fn a_windows_port_gets_its_device_path() {
        assert_eq!(device_path("COM3"), r"\\.\COM3");
        assert_eq!(device_path("com12"), r"\\.\COM12");
        assert_eq!(device_path(r"\\.\COM12"), r"\\.\COM12");
        assert_eq!(device_path(r"\\.\com3"), r"\\.\COM3");
        assert_eq!(canonical_port("/dev/ttyUSB0"), "/dev/ttyUSB0");
    }

    #[test]
    fn windows_dcb_verification_checks_both_enabled_and_disabled_flags() {
        use tty_core::{FlowControl, Parity};

        let make = |config: &SerialSettings| dcb::Fields {
            baud: config.speed,
            byte_size: 8,
            stop_bits: 0,
            parity: 0,
            bits: dcb::apply_bits(0, config),
            xon_char: dcb::XON_CHAR,
            xoff_char: dcb::XOFF_CHAR,
        };

        let none = SerialSettings::default();
        let wanted = make(&none);
        assert!(dcb::matches(wanted, wanted, &none));

        // Any unexpected stale flag (CTS/DSR/XON/FNULL/FERRORCHAR/FPARITY/RTS handshake) fails.
        for extra in [
            dcb::FOUTXCTSFLOW,
            dcb::FOUTXDSRFLOW,
            dcb::FOUTX,
            dcb::FINX,
            dcb::FNULL,
            dcb::FERRORCHAR,
            dcb::FABORTONERROR,
            dcb::FDSRSENSITIVITY,
            dcb::FPARITY,
        ] {
            let mut bad = wanted;
            bad.bits |= extra;
            assert!(!dcb::matches(bad, wanted, &none), "extra bit {extra:#x}");
        }
        // Stale RTS handshake under FlowControl::None must be rejected.
        let mut stale_rts = wanted;
        stale_rts.bits = (stale_rts.bits & !dcb::FRTSCONTROL) | (dcb::RTS_CONTROL_HANDSHAKE << 12);
        assert!(!dcb::matches(stale_rts, wanted, &none));

        // Xon/Xoff requires FOUTX|FINX, standard 0x11/0x13 chars, AND no hardware flow bits.
        let xon = SerialSettings {
            flow_control: FlowControl::XonXoff,
            parity: Parity::Even,
            ..SerialSettings::default()
        };
        let wanted_xon = make(&xon);
        assert!(dcb::matches(wanted_xon, wanted_xon, &xon));
        let mut bad_xon_char = wanted_xon;
        bad_xon_char.xon_char = 0x12;
        assert!(!dcb::matches(bad_xon_char, wanted_xon, &xon));
        let mut bad_cts = wanted_xon;
        bad_cts.bits |= dcb::FOUTXCTSFLOW;
        assert!(!dcb::matches(bad_cts, wanted_xon, &xon));
        let mut missing_fparity = wanted_xon;
        missing_fparity.bits &= !dcb::FPARITY;
        assert!(!dcb::matches(missing_fparity, wanted_xon, &xon));

        // RTS/CTS rejects leftover DSR flow or Xon/Xoff.
        let rts = SerialSettings {
            flow_control: FlowControl::RtsCts,
            ..SerialSettings::default()
        };
        let wanted_rts = make(&rts);
        assert!(dcb::matches(wanted_rts, wanted_rts, &rts));
        let mut stale_dsr = wanted_rts;
        stale_dsr.bits |= dcb::FOUTXDSRFLOW;
        assert!(!dcb::matches(stale_dsr, wanted_rts, &rts));
    }

    #[cfg(any(target_os = "linux", windows))]
    #[test]
    fn port_gate_distinguishes_active_closing_and_closed() {
        let key = format!("test-gate-{}", std::process::id());
        let (first_gate, first_guard) = gate::acquire(key.clone(), "COM1").unwrap();
        assert_eq!(first_gate.phase(), gate::GatePhase::Active);
        assert!(matches!(
            gate::acquire(key.clone(), "COM1"),
            Err(SerialError::Busy(_))
        ));

        first_gate.mark_closing();
        assert_eq!(first_gate.phase(), gate::GatePhase::Closing);
        let waiter_key = key.clone();
        let started = std::sync::Arc::new(std::sync::Barrier::new(2));
        let started_waiter = started.clone();
        let waiter = std::thread::spawn(move || {
            started_waiter.wait();
            gate::acquire(waiter_key, "COM1")
        });
        started.wait();
        drop(first_guard);
        assert_eq!(first_gate.phase(), gate::GatePhase::Closed);

        let (second_gate, second_guard) = waiter.join().unwrap().expect("waiter acquired gate");
        assert_eq!(second_gate.phase(), gate::GatePhase::Active);
        drop(second_guard);
        assert_eq!(second_gate.phase(), gate::GatePhase::Closed);
    }
}
