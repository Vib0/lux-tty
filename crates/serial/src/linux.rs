//! Serial ports on Linux: real devices only, line settings by termios, and a polled reader.

use std::ffi::CString;
use std::fs::{self, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use tokio::sync::{mpsc, watch};
use tty_core::{DataBits, FlowControl, Parity, SerialSettings, StopBits};
use tty_lang::{t, tf};
use tty_session::{
    DropGuard, End, FromProgram, OUTPUT_QUEUE, SERIAL_TX_LIMIT, SERIAL_TX_QUEUE, TxChunk, Wire,
    WireInput,
};

use crate::gate::{self, PortGate, PortGateGuard};
use crate::{PortInfo, SendOutcome, SerialError, send_output, sort_ports, speed_matches};

const SYSFS: &str = "/sys/class/tty";
const SYSFS_DEV_CHAR: &str = "/sys/dev/char";
const DEV: &str = "/dev";
const BY_ID: &str = "/dev/serial/by-id";
const LOCK_DIRS: [&str; 2] = ["/run/lock", "/var/lock"];

/// Not in libc's Linux tables, though the kernel's termios header defines it.
const CMSPAR: libc::tcflag_t = 0o10_000_000_000;
const XON: libc::cc_t = 0x11;
const XOFF: libc::cc_t = 0x13;

/// Best-effort UUCP lockfile owned by this open port.
///
/// Keeps `file` open for the full lifetime of the guard so the filesystem cannot reuse `(dev, ino)`
/// if another process unlinks `path` and creates a replacement lockfile. `Drop` verifies both that
/// our pinned inode still has links (`nlink > 0`) and that `path` still points to `(dev, ino)`
/// before removing `path`.
struct UucpLock {
    path: PathBuf,
    dev: u64,
    ino: u64,
    file: fs::File,
}

impl Drop for UucpLock {
    fn drop(&mut self) {
        if self.file.metadata().is_ok_and(|f| f.nlink() > 0)
            && fs::symlink_metadata(&self.path)
                .is_ok_and(|m| (m.dev(), m.ino()) == (self.dev, self.ino))
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

struct TempUnlink(PathBuf);

impl Drop for TempUnlink {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Owns an open serial fd together with its kernel exclusive (`TIOCEXCL`) claim, optional UUCP
/// lockfile, and close-completion gate.
///
/// Drop order is deliberate:
/// 1. `Drop::drop` clears `TIOCEXCL` via `TIOCNXCL` while `fd` is still open.
/// 2. `fd` drops (closing the descriptor and releasing `flock`).
/// 3. `_uucp_lock` drops (removing the `LCK..` file if our inode still owns it).
/// 4. `_gate` drops last, waking any `open_serial` call waiting for close completion.
struct ExclusivePort {
    fd: OwnedFd,
    exclusive: AtomicBool,
    _uucp_lock: Option<UucpLock>,
    _gate: PortGateGuard,
}

impl ExclusivePort {
    fn raw(&self) -> RawFd {
        self.fd.as_raw_fd()
    }
}

impl Drop for ExclusivePort {
    fn drop(&mut self) {
        if self.exclusive.swap(false, Ordering::AcqRel) {
            unsafe {
                libc::ioctl(self.fd.as_raw_fd(), libc::TIOCNXCL);
            }
        }
    }
}

pub fn try_list_ports(sysfs_only: bool) -> Result<Vec<PortInfo>, SerialError> {
    try_list_ports_in(
        Path::new(SYSFS),
        Path::new(DEV),
        Path::new(BY_ID),
        sysfs_only,
    )
}

#[cfg(test)]
fn list_ports_in(sysfs: &Path, dev: &Path, by_id: &Path, sysfs_only: bool) -> Vec<PortInfo> {
    try_list_ports_in(sysfs, dev, by_id, sysfs_only).unwrap_or_default()
}

/// Lists the ports in these folders, kept apart so a test can look at made-up ones. With
/// `sysfs_only`, only `/sys/class/tty` is read and the `/dev` fallback scan is skipped.
fn try_list_ports_in(
    sysfs: &Path,
    dev: &Path,
    by_id: &Path,
    sysfs_only: bool,
) -> Result<Vec<PortInfo>, SerialError> {
    let stable_links = stable_paths_in(by_id);
    let sysfs_res = list_in_with(sysfs, dev, &stable_links);
    if sysfs_only {
        let mut ports = sysfs_res.map_err(|e| SerialError::Io(e.to_string()))?;
        ports.retain(|p| {
            fs::metadata(&p.name)
                .is_ok_and(|m| is_serial_char_device(&m, Path::new(SYSFS_DEV_CHAR)))
        });
        return Ok(ports);
    }
    let (mut ports, sysfs_err) = match sysfs_res {
        Ok(ports) => (ports, None),
        Err(err) => (Vec::new(), Some(err)),
    };
    // Only real serial character devices are shown (not /dev/null or virtual consoles).
    ports.retain(|p| {
        fs::metadata(&p.name).is_ok_and(|m| is_serial_char_device(&m, Path::new(SYSFS_DEV_CHAR)))
    });
    // A node or symlink mapped into /dev without its sysfs entry (a PTY alias for tests, or a
    // container mount) can still be opened as a port.
    let dev_res = add_dev_ports_with(&mut ports, sysfs, dev, &stable_links);
    if let (Some(sys_err), Err(_)) = (sysfs_err, dev_res) {
        return Err(SerialError::Io(sys_err.to_string()));
    }
    sort_ports(&mut ports);
    Ok(ports)
}

/// Checks whether `(major, minor)` refers to a hardware serial tty in sysfs or a Unix98 PTY slave.
fn is_serial_rdev(rdev: libc::dev_t, sysfs_dev_char: &Path) -> bool {
    let major = libc::major(rdev);
    let minor = libc::minor(rdev);
    let char_dir = sysfs_dev_char.join(format!("{major}:{minor}"));
    if fs::symlink_metadata(&char_dir).is_ok() {
        let is_tty = fs::canonicalize(char_dir.join("subsystem"))
            .ok()
            .and_then(|p| p.file_name().map(|n| n == "tty"))
            .unwrap_or(false);
        if !is_tty {
            return false;
        }
        // Virtual consoles (tty0..63), /dev/tty, /dev/console and /dev/ptmx have no `device`.
        if fs::symlink_metadata(char_dir.join("device")).is_err() {
            return false;
        }
        if let Ok(real_sys) = fs::canonicalize(&char_dir)
            && let Some(name) = real_sys.file_name().and_then(|n| n.to_str())
            && is_legacy_tty_s(name)
            && !tty_s_has_hardware_at(&char_dir)
        {
            return false;
        }
        return true;
    }
    // Unix98 PTY slaves (/dev/pts/N, used by socat and PTY tests) have no /sys/dev/char entry.
    if (136..=143).contains(&major) {
        return true;
    }
    // In minimal containers without /sys/dev/char mounted, allow well-known serial majors.
    !sysfs_dev_char.exists() && matches!(major, 166 | 188 | 204 | 216)
}

fn is_serial_char_device(meta: &fs::Metadata, sysfs_dev_char: &Path) -> bool {
    meta.file_type().is_char_device() && is_serial_rdev(meta.rdev() as libc::dev_t, sysfs_dev_char)
}

/// The `/dev` names that are serial ports when they lead to a character device.
fn is_serial_name(name: &str) -> bool {
    ["ttyUSB", "ttyACM", "ttyAMA", "ttyTHS", "ttyO", "rfcomm"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

/// Legacy 8250 serial ports (`ttyS0`..`ttyS31`) that Linux pre-creates even without hardware.
/// Hardware UARTs with letter suffixes such as `ttySTM0`, `ttySAC0`, `ttySC0` are not these.
fn is_legacy_tty_s(name: &str) -> bool {
    name.strip_prefix("ttyS")
        .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
}

/// Adds ports in `/dev` that `/sys/class/tty` does not list.
#[cfg(test)]
fn add_dev_ports(ports: &mut Vec<PortInfo>, sysfs: &Path, dev: &Path, by_id: &Path) {
    let stable_links = stable_paths_in(by_id);
    let _ = add_dev_ports_with(ports, sysfs, dev, &stable_links);
}

fn add_dev_ports_with(
    ports: &mut Vec<PortInfo>,
    sysfs: &Path,
    dev: &Path,
    stable_links: &[(PathBuf, String)],
) -> io::Result<()> {
    let entries = fs::read_dir(dev)?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !is_serial_name(name) {
            continue;
        }
        let path = dev.join(name);
        let text = path.to_string_lossy();
        if ports.iter().any(|p| p.name.as_str() == text.as_ref()) {
            continue;
        }
        if !fs::metadata(&path).is_ok_and(|m| is_serial_char_device(&m, Path::new(SYSFS_DEV_CHAR)))
        {
            continue;
        }
        let description = description_of(&sysfs.join(name));
        let stable_path = stable_path_for(&path, stable_links);
        ports.push(PortInfo {
            name: text.into_owned(),
            description,
            stable_path,
        });
    }
    Ok(())
}

pub fn port_exists(port: &str) -> bool {
    let path = device_path(port);
    let meta = match fs::metadata(&path) {
        Ok(meta) => meta,
        Err(_) => return false,
    };
    if !is_serial_char_device(&meta, Path::new(SYSFS_DEV_CHAR)) {
        return false;
    }
    // A legacy ttyS with type 0 has no hardware behind it, even though its node exists.
    let real = fs::canonicalize(&path).unwrap_or(path);
    if let Some(name) = real.file_name().and_then(|n| n.to_str())
        && is_legacy_tty_s(name)
        && !tty_s_has_hardware(name)
    {
        return false;
    }
    true
}

/// `/dev/ttyUSB0` stays so, and a bare `ttyUSB0` is taken to be in `/dev`.
fn device_path(port: &str) -> PathBuf {
    let port = port.trim();
    match port.starts_with('/') {
        true => PathBuf::from(port),
        false => Path::new(DEV).join(port),
    }
}

fn tty_s_has_hardware(name: &str) -> bool {
    let type_file = Path::new(SYSFS).join(name).join("type");
    match fs::read_to_string(type_file) {
        Ok(text) => text.trim().parse::<u32>().is_ok_and(|t| t != 0),
        // Without a type file there is nothing that says it is a real port.
        Err(_) => false,
    }
}

/// Lists ports in a sysfs tree, kept apart so a test can look at made-up ones.
#[cfg(test)]
fn list_in(sysfs: &Path, dev: &Path, by_id: &Path) -> Vec<PortInfo> {
    let stable_links = stable_paths_in(by_id);
    list_in_with(sysfs, dev, &stable_links).unwrap_or_default()
}

fn list_in_with(
    sysfs: &Path,
    dev: &Path,
    stable_links: &[(PathBuf, String)],
) -> io::Result<Vec<PortInfo>> {
    let entries = fs::read_dir(sysfs)?;
    let mut ports = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let dir = sysfs.join(name);
        // Virtual terminals (tty0, tty, console, ptmx, pts) have no device behind them.
        if fs::symlink_metadata(dir.join("device")).is_err() {
            continue;
        }
        if is_legacy_tty_s(name) && !tty_s_has_hardware_at(&dir) {
            continue;
        }
        if !dev.join(name).exists() {
            continue;
        }
        let description = description_of(&dir);
        let device = dev.join(name);
        let stable_path = stable_path_for(&device, stable_links);
        ports.push(PortInfo {
            name: device.to_string_lossy().into_owned(),
            description,
            stable_path,
        });
    }
    sort_ports(&mut ports);
    Ok(ports)
}

fn tty_s_has_hardware_at(dir: &Path) -> bool {
    fs::read_to_string(dir.join("type"))
        .ok()
        .and_then(|text| text.trim().parse::<u32>().ok())
        .is_some_and(|t| t != 0)
}

/// The manufacturer and product of the USB device a port belongs to, when it has them.
fn description_of(tty_dir: &Path) -> String {
    let mut at = fs::canonicalize(tty_dir.join("device")).ok();
    for _ in 0..6 {
        let Some(dir) = at else { break };
        let read = |name: &str| -> Option<String> {
            fs::read_to_string(dir.join(name))
                .ok()
                .map(|text| text.trim().to_owned())
                .filter(|text| !text.is_empty())
        };
        let manufacturer = read("manufacturer");
        let product = read("product");
        match (manufacturer, product) {
            (Some(m), Some(p)) if m.eq_ignore_ascii_case(&p) => return p,
            (Some(m), Some(p)) => return format!("{m} {p}"),
            (Some(m), None) => return m,
            (None, Some(p)) => return p,
            (None, None) => {}
        }
        at = dir.parent().map(Path::to_path_buf);
    }
    String::new()
}

/// Reads `/dev/serial/by-id` once, sorted by symlink path for deterministic lookup.
fn stable_paths_in(by_id: &Path) -> Vec<(PathBuf, String)> {
    let Ok(entries) = fs::read_dir(by_id) else {
        return Vec::new();
    };
    let mut links: Vec<(PathBuf, String)> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let target = fs::canonicalize(&path).ok()?;
            Some((target, path.to_string_lossy().into_owned()))
        })
        .collect();
    links.sort_by(|a, b| a.1.cmp(&b.1));
    links
}

/// The `/dev/serial/by-id/...` symlink that leads to this device, if there is one.
fn stable_path_for(dev: &Path, stable_links: &[(PathBuf, String)]) -> Option<String> {
    if stable_links.is_empty() {
        return None;
    }
    let target = fs::canonicalize(dev).ok()?;
    stable_links
        .iter()
        .find(|(link_target, _)| *link_target == target)
        .map(|(_, path)| path.clone())
}

fn parse_uucp_pid(bytes: &[u8]) -> Option<libc::pid_t> {
    if let Ok(text) = std::str::from_utf8(bytes)
        && let Some(token) = text.split_whitespace().next()
        && let Ok(pid) = token.parse::<libc::pid_t>()
        && pid > 0
    {
        return Some(pid);
    }
    if bytes.len() == 4 {
        let pid = i32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as libc::pid_t;
        if pid > 0 {
            return Some(pid);
        }
    }
    None
}

fn pid_is_alive(pid: libc::pid_t) -> bool {
    if pid <= 0 || pid as u32 == std::process::id() {
        return false;
    }
    if unsafe { libc::kill(pid, 0) } == 0 {
        return true;
    }
    io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LockState {
    Missing,
    Live,
    Stale(libc::pid_t),
    SelfLock,
    Unknown,
}

fn stale_lock_error(lock_path: &Path, pid: libc::pid_t) -> SerialError {
    SerialError::Io(tf!(
        "Stale serial lock file {path} exists (process {pid} is not running). Remove it and try again",
        path = lock_path.display(),
        pid
    ))
}

fn inspect_uucp_file(file: &mut fs::File) -> LockState {
    if !file.metadata().is_ok_and(|m| m.file_type().is_file()) {
        return LockState::Unknown;
    }
    let mut buf = [0u8; 256];
    let Ok(n) = file.read(&mut buf) else {
        return LockState::Unknown;
    };
    let Some(pid) = parse_uucp_pid(&buf[..n]) else {
        return LockState::Unknown;
    };
    if pid as u32 == std::process::id() {
        return LockState::SelfLock;
    }
    if pid_is_alive(pid) {
        LockState::Live
    } else {
        LockState::Stale(pid)
    }
}

fn inspect_uucp_lock(lock_path: &Path) -> LockState {
    // Use O_NONBLOCK so a malformed FIFO or device node at `LCK..<name>` cannot block open(2).
    let mut file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(lock_path)
    {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return LockState::Missing,
        Err(_) => return LockState::Unknown,
    };
    inspect_uucp_file(&mut file)
}

#[cfg(test)]
fn uucp_lock_is_live(lock_path: &Path) -> bool {
    inspect_uucp_lock(lock_path) == LockState::Live
}

fn unique_lock_dirs(dirs: &[&Path]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for dir in dirs {
        if let Ok(real) = fs::canonicalize(dir)
            && real.is_dir()
            && !out.contains(&real)
        {
            out.push(real);
        }
    }
    out
}

fn dev_basename(path: &Path) -> Option<&str> {
    (path.parent() == Some(Path::new(DEV)))
        .then(|| path.file_name().and_then(|n| n.to_str()))
        .flatten()
}

/// Checks whether a cooperative tool (minicom, picocom, screen, cu, …) holds a live, stale, or
/// unrecognized UUCP lockfile for this `/dev/<tty>` device.
///
/// Stale lockfiles are reported conservatively instead of being automatically overwritten or
/// unlinked, because POSIX `rename`/`unlink` cannot atomically compare-and-replace against third-
/// party HDB tools that do not share an advisory `flock` protocol.
fn check_uucp_locks(
    lock_dirs: &[&Path],
    requested: &Path,
    real: &Path,
    port: &str,
) -> Result<(), SerialError> {
    let mut names = Vec::new();
    if let Some(name) = dev_basename(real) {
        names.push(name);
    }
    if let Some(name) = dev_basename(requested)
        && !names.contains(&name)
    {
        names.push(name);
    }
    if names.is_empty() {
        return Ok(());
    }
    for dir in unique_lock_dirs(lock_dirs) {
        for name in &names {
            let lock_path = dir.join(format!("LCK..{name}"));
            match inspect_uucp_lock(&lock_path) {
                LockState::Live => return Err(SerialError::Busy(port.to_owned())),
                LockState::Stale(pid) => return Err(stale_lock_error(&lock_path, pid)),
                LockState::Unknown => {
                    // Wait briefly in case a non-atomic tool is mid-write; never silently ignore
                    // an existing lockfile whose owner cannot be confirmed dead.
                    thread::sleep(Duration::from_millis(50));
                    match inspect_uucp_lock(&lock_path) {
                        LockState::Live | LockState::Unknown => {
                            return Err(SerialError::Busy(port.to_owned()));
                        }
                        LockState::Stale(pid) => return Err(stale_lock_error(&lock_path, pid)),
                        LockState::Missing | LockState::SelfLock => {}
                    }
                }
                LockState::Missing | LockState::SelfLock => {}
            }
        }
    }
    Ok(())
}

/// Atomically publishes an HDB UUCP lockfile by writing the complete PID into a same-directory
/// temp file and linking it into `LCK..<name>` (`link(2)` never overwrites an existing lockfile
/// and never exposes an empty file). Keeps the created file descriptor open in [`UucpLock`] to
/// prevent inode reuse, and conservatively refuses existing live, unknown, or stale lockfiles
/// without overwriting or blindly unlinking them.
fn acquire_uucp_lock(
    lock_dirs: &[&Path],
    requested: &Path,
    real: &Path,
    port: &str,
) -> Result<Option<UucpLock>, SerialError> {
    check_uucp_locks(lock_dirs, requested, real, port)?;
    let Some(name) = dev_basename(real) else {
        return Ok(None);
    };
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
    let content = format!("{:>10}\n", std::process::id());
    for dir in unique_lock_dirs(lock_dirs) {
        let lock_path = dir.join(format!("LCK..{name}"));
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path = dir.join(format!("LCK..{name}.tmp.{}.{seq}", std::process::id()));
        let mut tmp_file = match OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&tmp_path)
        {
            Ok(file) => file,
            Err(_) => continue,
        };
        let _unlink_tmp = TempUnlink(tmp_path.clone());
        if tmp_file.write_all(content.as_bytes()).is_err() || tmp_file.flush().is_err() {
            continue;
        }
        let Ok(meta) = tmp_file.metadata() else {
            continue;
        };
        let (dev, ino) = (meta.dev(), meta.ino());

        match fs::hard_link(&tmp_path, &lock_path) {
            Ok(()) => {
                // Keep `tmp_file` open in `UucpLock` so `(dev, ino)` stays pinned.
                return Ok(Some(UucpLock {
                    path: lock_path,
                    dev,
                    ino,
                    file: tmp_file,
                }));
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                match inspect_uucp_lock(&lock_path) {
                    LockState::Live => return Err(SerialError::Busy(port.to_owned())),
                    LockState::SelfLock => return Ok(None),
                    LockState::Stale(pid) => return Err(stale_lock_error(&lock_path, pid)),
                    LockState::Unknown => {
                        thread::sleep(Duration::from_millis(50));
                        match inspect_uucp_lock(&lock_path) {
                            LockState::Stale(pid) => return Err(stale_lock_error(&lock_path, pid)),
                            LockState::SelfLock => return Ok(None),
                            LockState::Missing => continue,
                            LockState::Live | LockState::Unknown => {
                                return Err(SerialError::Busy(port.to_owned()));
                            }
                        }
                    }
                    LockState::Missing => continue,
                }
            }
            Err(_) => continue,
        }
    }
    Ok(None)
}

fn device_gate_key(meta_dev: u64, rdev: libc::dev_t) -> String {
    let major = libc::major(rdev);
    let minor = libc::minor(rdev);
    if (136..=143).contains(&major) {
        // Include mount `st_dev` for Unix98 PTYs so separate devpts namespaces do not collide.
        format!("pty:{meta_dev}:{major}:{minor}")
    } else {
        format!("rdev:{major}:{minor}")
    }
}

/// Re-verifies the opened descriptor with `fstat` and `isatty`, and confirms its device number
/// still matches `expected_rdev` so path-vs-open swaps cannot configure a different device.
fn verify_open_fd(fd: RawFd, expected_rdev: libc::dev_t, port: &str) -> Result<(), SerialError> {
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut stat) } != 0 {
        return Err(io_failure());
    }
    if (stat.st_mode & libc::S_IFMT) != libc::S_IFCHR {
        return Err(SerialError::Unsupported(tf!(
            "{port} is not a serial port",
            port
        )));
    }
    if unsafe { libc::isatty(fd) } != 1 {
        return Err(SerialError::Unsupported(tf!(
            "{port} is not a serial port",
            port
        )));
    }
    if !is_serial_rdev(stat.st_rdev, Path::new(SYSFS_DEV_CHAR)) {
        return Err(SerialError::Unsupported(tf!(
            "{port} is not a serial port",
            port
        )));
    }
    if stat.st_rdev != expected_rdev {
        return Err(SerialError::Io(tf!(
            "Serial port {port} changed while opening",
            port
        )));
    }
    Ok(())
}

pub fn open_serial(config: &SerialSettings) -> Result<Wire, SerialError> {
    validate(config)?;
    let port = config.port.trim();
    if port.is_empty() {
        return Err(SerialError::NotFound(String::new()));
    }
    let path = device_path(port);
    let meta = fs::metadata(&path).map_err(|e| open_error(port, e))?;
    if !meta.file_type().is_char_device() {
        return Err(SerialError::Unsupported(tf!(
            "{port} is not a serial port",
            port
        )));
    }
    let real = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
    if let Some(name) = real.file_name().and_then(|n| n.to_str())
        && is_legacy_tty_s(name)
        && !tty_s_has_hardware(name)
    {
        return Err(SerialError::NotFound(port.to_owned()));
    }
    let expected_rdev = meta.rdev() as libc::dev_t;
    if !is_serial_rdev(expected_rdev, Path::new(SYSFS_DEV_CHAR)) {
        return Err(SerialError::Unsupported(tf!(
            "{port} is not a serial port",
            port
        )));
    }

    // Atomically claim in-process exclusivity (waiting if an earlier Lux session is closing, or
    // rejecting immediately with Busy if another active Lux session holds this device).
    let gate_key = device_gate_key(meta.dev(), expected_rdev);
    let (gate, gate_guard) = gate::acquire(gate_key, port)?;

    // Acquire cooperative UUCP lock before opening the device; dropped automatically on any error.
    let lock_dirs: Vec<&Path> = LOCK_DIRS.iter().map(Path::new).collect();
    let uucp_lock = acquire_uucp_lock(&lock_dirs, &path, &real, port)?;

    let fd = open_device(port, &path)?;
    verify_open_fd(fd.as_raw_fd(), expected_rdev, port)?;
    // Advisory flock blocks a second Lux open even as root and before we touch port settings.
    if unsafe { libc::flock(fd.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } < 0 {
        let err = io::Error::last_os_error();
        match err.raw_os_error() {
            Some(libc::EWOULDBLOCK) => return Err(SerialError::Busy(port.to_owned())),
            Some(libc::ENOSYS | libc::EOPNOTSUPP) => {}
            _ => return Err(SerialError::Io(err.to_string())),
        }
    }
    // Kernel-level tty exclusivity for non-root programs that do not use flock.
    if unsafe { libc::ioctl(fd.as_raw_fd(), libc::TIOCEXCL) } < 0 {
        let err = io::Error::last_os_error();
        return Err(tty_error(port, err));
    }

    let exclusive = ExclusivePort {
        fd,
        exclusive: AtomicBool::new(true),
        _uucp_lock: uucp_lock,
        _gate: gate_guard,
    };
    configure(exclusive.raw(), port, config)?;

    let (read_wake_rd, read_wake_wr) = pipe()?;
    let (write_wake_rd, write_wake_wr) = pipe()?;
    let read_wake_wr = Arc::new(read_wake_wr);
    let write_wake_wr = Arc::new(write_wake_wr);

    let (output, output_rx) = mpsc::channel::<FromProgram>(OUTPUT_QUEUE);
    let (input, input_rx) = WireInput::bounded(SERIAL_TX_LIMIT, SERIAL_TX_QUEUE);
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let (user_close_tx, user_close_rx) = watch::channel(false);
    let port_arc = Arc::new(exclusive);
    let write_failed = Arc::new(AtomicBool::new(false));

    let read_port = port_arc.clone();
    let read_gate = gate.clone();
    let read_shutdown_tx = shutdown_tx.clone();
    let read_shutdown_rx = shutdown_rx.clone();
    let read_write_wake = write_wake_wr.clone();
    let read_failed = write_failed.clone();
    let read_thread = thread::Builder::new()
        .name("serial output".into())
        .spawn(move || {
            read_loop(
                read_port,
                read_gate,
                read_wake_rd,
                read_write_wake,
                output,
                read_shutdown_tx,
                read_shutdown_rx,
                user_close_rx,
                read_failed,
            );
        })
        .map_err(|e| SerialError::Io(e.to_string()))?;
    let _ = read_thread;

    let write_port = port_arc;
    let write_gate = gate.clone();
    let write_read_wake = read_wake_wr.clone();
    let write_shutdown_tx = shutdown_tx.clone();
    let write_user_close = user_close_tx.clone();
    let write_spawned = thread::Builder::new()
        .name("serial input".into())
        .spawn(move || {
            write_loop(
                write_port,
                write_gate,
                input_rx,
                write_shutdown_tx,
                shutdown_rx,
                write_user_close,
                write_read_wake,
                write_wake_rd,
                write_failed,
            );
        });
    if let Err(e) = write_spawned {
        gate.mark_closing();
        let _ = user_close_tx.send(true);
        let _ = shutdown_tx.send(true);
        wake(read_wake_wr.as_raw_fd());
        return Err(SerialError::Io(e.to_string()));
    }

    let close_guard = DropGuard::new(move || {
        gate.mark_closing();
        let _ = user_close_tx.send(true);
        let _ = shutdown_tx.send(true);
        wake(read_wake_wr.as_raw_fd());
        wake(write_wake_wr.as_raw_fd());
    });

    Ok(Wire {
        output: output_rx,
        input,
        process: None,
        close_guard: Some(close_guard),
    })
}

fn validate(config: &SerialSettings) -> Result<(), SerialError> {
    if config.stop_bits == StopBits::OnePointFive {
        return Err(SerialError::Unsupported(
            t("Linux does not support 1.5 stop bits. Use 1 or 2").to_owned(),
        ));
    }
    if config.flow_control == FlowControl::DsrDtr {
        return Err(SerialError::Unsupported(
            t("Linux does not support DSR/DTR flow control. It is only available on Windows")
                .to_owned(),
        ));
    }
    Ok(())
}

fn open_device(port: &str, path: &Path) -> Result<OwnedFd, SerialError> {
    let path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| SerialError::NotFound(port.to_owned()))?;
    let flags = libc::O_RDWR | libc::O_NOCTTY | libc::O_NONBLOCK | libc::O_CLOEXEC;
    let fd = unsafe { libc::open(path.as_ptr(), flags) };
    if fd < 0 {
        return Err(open_error(port, io::Error::last_os_error()));
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn open_error(port: &str, err: io::Error) -> SerialError {
    match err.raw_os_error() {
        Some(libc::ENOENT) | Some(libc::ENODEV) | Some(libc::ENXIO) => {
            SerialError::NotFound(port.to_owned())
        }
        Some(libc::EBUSY) => SerialError::Busy(port.to_owned()),
        Some(libc::EACCES) | Some(libc::EPERM) => SerialError::AccessDenied(tf!(
            "No permission to open {port}. Check that your user is in the dialout (or uucp) group",
            port
        )),
        _ => SerialError::Io(err.to_string()),
    }
}

fn tty_error(port: &str, err: io::Error) -> SerialError {
    match err.raw_os_error() {
        Some(libc::ENOTTY) => SerialError::Unsupported(tf!("{port} is not a serial port", port)),
        _ => SerialError::Io(err.to_string()),
    }
}

fn io_failure() -> SerialError {
    SerialError::Io(io::Error::last_os_error().to_string())
}

fn expected_csize(data_bits: DataBits) -> libc::tcflag_t {
    match data_bits {
        DataBits::Five => libc::CS5,
        DataBits::Six => libc::CS6,
        DataBits::Seven => libc::CS7,
        DataBits::Eight => libc::CS8,
    }
}

fn expected_parity(parity: Parity) -> libc::tcflag_t {
    match parity {
        Parity::None => 0,
        Parity::Even => libc::PARENB,
        Parity::Odd => libc::PARENB | libc::PARODD,
        Parity::Mark => libc::PARENB | libc::PARODD | CMSPAR,
        Parity::Space => libc::PARENB | CMSPAR,
    }
}

fn apply_raw_settings(
    c_cflag: &mut libc::tcflag_t,
    c_iflag: &mut libc::tcflag_t,
    c_oflag: &mut libc::tcflag_t,
    c_lflag: &mut libc::tcflag_t,
    c_cc: &mut [libc::cc_t],
    config: &SerialSettings,
) {
    // Raw mode: no line editing, no echo, no translation of line ends.
    *c_cflag &=
        !(libc::CSIZE | libc::CSTOPB | libc::PARENB | libc::PARODD | CMSPAR | libc::CRTSCTS);
    *c_cflag |= libc::CREAD | libc::CLOCAL;
    *c_cflag |= expected_csize(config.data_bits);
    if config.stop_bits == StopBits::Two {
        *c_cflag |= libc::CSTOPB;
    }
    *c_cflag |= expected_parity(config.parity);
    *c_iflag &= !(libc::IGNBRK
        | libc::BRKINT
        | libc::IGNPAR
        | libc::PARMRK
        | libc::ISTRIP
        | libc::INLCR
        | libc::IGNCR
        | libc::ICRNL
        | libc::IXON
        | libc::IXOFF
        | libc::IXANY
        | libc::INPCK);
    *c_oflag &= !libc::OPOST;
    *c_lflag &=
        !(libc::ICANON | libc::ECHO | libc::ECHOE | libc::ECHONL | libc::ISIG | libc::IEXTEN);
    // With O_NONBLOCK and VMIN = 1, read() returns EAGAIN when empty and 0 only on hang-up/EOF.
    c_cc[libc::VMIN] = 1;
    c_cc[libc::VTIME] = 0;
    match config.flow_control {
        FlowControl::None => {}
        FlowControl::XonXoff => {
            *c_iflag |= libc::IXON | libc::IXOFF;
            c_cc[libc::VSTART] = XON;
            c_cc[libc::VSTOP] = XOFF;
        }
        FlowControl::RtsCts => *c_cflag |= libc::CRTSCTS,
        FlowControl::DsrDtr => unreachable!("checked before opening"),
    }
}

fn verify_line_settings(
    c_cflag: libc::tcflag_t,
    c_iflag: libc::tcflag_t,
    c_cc: &[libc::cc_t],
    config: &SerialSettings,
) -> bool {
    if (c_cflag & libc::CSIZE) != expected_csize(config.data_bits) {
        return false;
    }
    let want_cstopb = if config.stop_bits == StopBits::Two {
        libc::CSTOPB
    } else {
        0
    };
    if (c_cflag & libc::CSTOPB) != want_cstopb {
        return false;
    }
    if (c_cflag & (libc::PARENB | libc::PARODD | CMSPAR)) != expected_parity(config.parity) {
        return false;
    }
    let want_rtscts = if config.flow_control == FlowControl::RtsCts {
        libc::CRTSCTS
    } else {
        0
    };
    if (c_cflag & libc::CRTSCTS) != want_rtscts {
        return false;
    }
    let want_xonxoff = if config.flow_control == FlowControl::XonXoff {
        libc::IXON | libc::IXOFF
    } else {
        0
    };
    if (c_iflag & (libc::IXON | libc::IXOFF)) != want_xonxoff {
        return false;
    }
    if config.flow_control == FlowControl::XonXoff
        && (c_cc[libc::VSTART] != XON || c_cc[libc::VSTOP] != XOFF)
    {
        return false;
    }
    true
}

fn unsupported_line_settings() -> SerialError {
    SerialError::Unsupported(t("The serial port did not accept the requested line settings").into())
}

fn restore_termios2(fd: RawFd, orig: &libc::termios2, primary: SerialError) -> SerialError {
    if unsafe {
        libc::ioctl(
            fd,
            libc::TCSETS2,
            orig as *const libc::termios2 as *mut libc::c_void,
        )
    } < 0
    {
        let err = io::Error::last_os_error();
        return SerialError::Io(format!(
            "{primary} (failed to restore previous port settings: {err})"
        ));
    }
    primary
}

fn restore_legacy_termios(fd: RawFd, orig: &libc::termios, primary: SerialError) -> SerialError {
    if unsafe { libc::tcsetattr(fd, libc::TCSANOW, orig) } != 0 {
        let err = io::Error::last_os_error();
        return SerialError::Io(format!(
            "{primary} (failed to restore previous port settings: {err})"
        ));
    }
    primary
}

fn configure_legacy(
    fd: RawFd,
    port: &str,
    config: &SerialSettings,
    baud: libc::speed_t,
) -> Result<(), SerialError> {
    let mut orig: libc::termios = unsafe { std::mem::zeroed() };
    if unsafe { libc::tcgetattr(fd, &mut orig) } != 0 {
        return Err(tty_error(port, io::Error::last_os_error()));
    }
    // Never overwrite a port that currently holds a BOTHER custom speed when TCGETS2 is missing,
    // because legacy tcsetattr cannot restore the original custom rate on failure.
    if (orig.c_cflag & libc::CBAUD) == libc::BOTHER {
        return Err(unsupported_line_settings());
    }
    let mut termios = orig;
    apply_raw_settings(
        &mut termios.c_cflag,
        &mut termios.c_iflag,
        &mut termios.c_oflag,
        &mut termios.c_lflag,
        &mut termios.c_cc,
        config,
    );
    if unsafe { libc::cfsetispeed(&mut termios, baud) } != 0
        || unsafe { libc::cfsetospeed(&mut termios, baud) } != 0
    {
        return Err(io_failure());
    }
    if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &termios) } != 0 {
        let err = io::Error::last_os_error();
        let primary = match err.raw_os_error() {
            Some(libc::EINVAL) => unsupported_line_settings(),
            _ => SerialError::Io(err.to_string()),
        };
        return Err(restore_legacy_termios(fd, &orig, primary));
    }
    let mut actual: libc::termios = unsafe { std::mem::zeroed() };
    if unsafe { libc::tcgetattr(fd, &mut actual) } != 0 {
        return Err(restore_legacy_termios(fd, &orig, io_failure()));
    }
    let ospeed = unsafe { libc::cfgetospeed(&actual) };
    let ispeed = unsafe { libc::cfgetispeed(&actual) };
    let speed_ok = ospeed == baud && (ispeed == baud || ispeed == libc::B0);
    if !speed_ok || !verify_line_settings(actual.c_cflag, actual.c_iflag, &actual.c_cc, config) {
        return Err(restore_legacy_termios(
            fd,
            &orig,
            unsupported_line_settings(),
        ));
    }
    Ok(())
}

fn configure(fd: RawFd, port: &str, config: &SerialSettings) -> Result<(), SerialError> {
    // Always prefer TCGETS2/TCSETS2 for BOTH standard and custom rates so saving and rolling back
    // `orig` preserves any pre-existing BOTHER custom baud rate cleanly.
    let mut orig: libc::termios2 = unsafe { std::mem::zeroed() };
    if unsafe {
        libc::ioctl(
            fd,
            libc::TCGETS2,
            &mut orig as *mut libc::termios2 as *mut libc::c_void,
        )
    } < 0
    {
        let err = io::Error::last_os_error();
        if matches!(
            err.raw_os_error(),
            Some(libc::ENOTTY | libc::EINVAL | libc::ENOSYS)
        ) && let Some(baud) = standard_speed(config.speed)
        {
            configure_legacy(fd, port, config, baud)?;
            unsafe {
                libc::tcflush(fd, libc::TCIOFLUSH);
            }
            return Ok(());
        }
        return Err(tty_error(port, err));
    }

    let mut t2 = orig;
    apply_raw_settings(
        &mut t2.c_cflag,
        &mut t2.c_iflag,
        &mut t2.c_oflag,
        &mut t2.c_lflag,
        &mut t2.c_cc,
        config,
    );
    // Clear both output (CBAUD) and input (CIBAUD) baud fields so Linux applies a clean symmetric
    // rate without leaving a stale split input speed in CIBAUD.
    t2.c_cflag &= !(libc::CBAUD | libc::CBAUDEX | libc::CIBAUD);
    if let Some(baud) = standard_speed(config.speed) {
        t2.c_cflag |= baud;
    } else {
        t2.c_cflag |= libc::CBAUDEX | libc::BOTHER;
    }
    t2.c_ispeed = config.speed;
    t2.c_ospeed = config.speed;

    if unsafe {
        libc::ioctl(
            fd,
            libc::TCSETS2,
            &t2 as *const libc::termios2 as *mut libc::c_void,
        )
    } < 0
    {
        let err = io::Error::last_os_error();
        let primary = match err.raw_os_error() {
            Some(libc::EINVAL) => unsupported_line_settings(),
            _ => SerialError::Io(err.to_string()),
        };
        return Err(restore_termios2(fd, &orig, primary));
    }

    let mut actual: libc::termios2 = unsafe { std::mem::zeroed() };
    if unsafe {
        libc::ioctl(
            fd,
            libc::TCGETS2,
            &mut actual as *mut libc::termios2 as *mut libc::c_void,
        )
    } < 0
    {
        return Err(restore_termios2(fd, &orig, io_failure()));
    }
    let speed_ok = speed_matches(actual.c_ospeed, config.speed)
        && (actual.c_ispeed == 0 || speed_matches(actual.c_ispeed, config.speed));
    if !speed_ok || !verify_line_settings(actual.c_cflag, actual.c_iflag, &actual.c_cc, config) {
        return Err(restore_termios2(fd, &orig, unsupported_line_settings()));
    }

    unsafe {
        libc::tcflush(fd, libc::TCIOFLUSH);
    }
    Ok(())
}

fn standard_speed(speed: u32) -> Option<libc::speed_t> {
    Some(match speed {
        50 => libc::B50,
        75 => libc::B75,
        110 => libc::B110,
        134 => libc::B134,
        150 => libc::B150,
        200 => libc::B200,
        300 => libc::B300,
        600 => libc::B600,
        1200 => libc::B1200,
        1800 => libc::B1800,
        2400 => libc::B2400,
        4800 => libc::B4800,
        9600 => libc::B9600,
        19200 => libc::B19200,
        38400 => libc::B38400,
        57600 => libc::B57600,
        115200 => libc::B115200,
        230400 => libc::B230400,
        460800 => libc::B460800,
        500000 => libc::B500000,
        576000 => libc::B576000,
        921600 => libc::B921600,
        1_000_000 => libc::B1000000,
        1_152_000 => libc::B1152000,
        1_500_000 => libc::B1500000,
        2_000_000 => libc::B2000000,
        2_500_000 => libc::B2500000,
        3_000_000 => libc::B3000000,
        3_500_000 => libc::B3500000,
        4_000_000 => libc::B4000000,
        _ => return None,
    })
}

fn pipe() -> Result<(OwnedFd, OwnedFd), SerialError> {
    let mut fds = [0 as libc::c_int; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } != 0 {
        return Err(io_failure());
    }
    let read = unsafe { OwnedFd::from_raw_fd(fds[0]) };
    let write = unsafe { OwnedFd::from_raw_fd(fds[1]) };
    Ok((read, write))
}

fn wake(fd: RawFd) {
    let byte = 1u8;
    unsafe {
        libc::write(fd, (&byte as *const u8).cast(), 1);
    }
}

fn poll_disconnected(fd: RawFd) -> bool {
    // Non-blocking poll with `events = 0` checks POLLHUP / POLLERR / POLLNVAL without consuming
    // any readable bytes.
    let mut p = libc::pollfd {
        fd,
        events: 0,
        revents: 0,
    };
    let ready = unsafe { libc::poll(&mut p, 1, 0) };
    if ready < 0 {
        return io::Error::last_os_error().raw_os_error() != Some(libc::EINTR);
    }
    ready > 0 && (p.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL)) != 0
}

#[allow(clippy::too_many_arguments)]
fn read_loop(
    port: Arc<ExclusivePort>,
    gate: Arc<PortGate>,
    wake_read: OwnedFd,
    write_wake: Arc<OwnedFd>,
    output: mpsc::Sender<FromProgram>,
    shutdown_tx: watch::Sender<bool>,
    mut shutdown_rx: watch::Receiver<bool>,
    mut user_close_rx: watch::Receiver<bool>,
    write_failed: Arc<AtomicBool>,
) {
    let raw = port.raw();
    let wake_fd = wake_read.as_raw_fd();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build();
    let Ok(runtime) = runtime else {
        gate.mark_closing();
        let _ = shutdown_tx.send(true);
        wake(write_wake.as_raw_fd());
        drop(port);
        drop(wake_read);
        let _ = output.try_send(FromProgram::Ended(End::Lost(
            t("Serial port disconnected").into(),
        )));
        return;
    };
    let mut pollfds = [
        libc::pollfd {
            fd: raw,
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: wake_fd,
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    let mut buf = vec![0u8; 64 * 1024];
    let mut lost = false;
    'read: loop {
        if *shutdown_rx.borrow() || output.is_closed() {
            break;
        }
        pollfds[0].revents = 0;
        pollfds[1].revents = 0;
        let ready = unsafe { libc::poll(pollfds.as_mut_ptr(), pollfds.len() as libc::nfds_t, 200) };
        if ready == 0 {
            continue;
        }
        if ready < 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            lost = true;
            break;
        }
        let revents = pollfds[0].revents;
        let woken = pollfds[1].revents != 0;
        if revents & libc::POLLNVAL != 0 {
            lost = true;
            break;
        }
        if revents & libc::POLLIN != 0 {
            loop {
                if *shutdown_rx.borrow() || output.is_closed() {
                    break 'read;
                }
                let got = unsafe { libc::read(raw, buf.as_mut_ptr().cast(), buf.len()) };
                if got > 0 {
                    let bytes = buf[..got as usize].to_vec();
                    match send_output(
                        &runtime,
                        &output,
                        &mut shutdown_rx,
                        || poll_disconnected(raw),
                        FromProgram::Output(bytes),
                    ) {
                        SendOutcome::Sent => continue,
                        SendOutcome::Cancelled => break 'read,
                        SendOutcome::Disconnected => {
                            lost = true;
                            break 'read;
                        }
                    }
                }
                if got == 0 {
                    // With O_NONBLOCK and VMIN = 1, 0 bytes means EOF / hung-up port.
                    lost = true;
                    break 'read;
                }
                let err = io::Error::last_os_error();
                match err.raw_os_error() {
                    Some(libc::EINTR) => continue,
                    Some(libc::EAGAIN) => break,
                    _ => {
                        lost = true;
                        break 'read;
                    }
                }
            }
        }
        if revents & (libc::POLLHUP | libc::POLLERR) != 0 {
            lost = true;
            break;
        }
        // The wire or writer woke this thread. A port that hung up is handled above first.
        if woken {
            break;
        }
        if revents == 0 {
            continue;
        }
    }
    // Always signal shutdown and drop our port reference BEFORE delivering `End::Lost`, so the
    // writer wakes immediately and the OS fd + TIOCEXCL release even under RX backpressure.
    gate.mark_closing();
    let _ = shutdown_tx.send(true);
    wake(write_wake.as_raw_fd());
    drop(port);
    drop(wake_read);
    if (lost || write_failed.load(Ordering::Acquire)) && !*user_close_rx.borrow() {
        let _ = send_output(
            &runtime,
            &output,
            &mut user_close_rx,
            || false,
            FromProgram::Ended(End::Lost(t("Serial port disconnected").into())),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn write_loop(
    port: Arc<ExclusivePort>,
    gate: Arc<PortGate>,
    mut input: mpsc::Receiver<TxChunk>,
    shutdown_tx: watch::Sender<bool>,
    mut shutdown: watch::Receiver<bool>,
    user_close_tx: watch::Sender<bool>,
    read_wake: Arc<OwnedFd>,
    write_wake_rd: OwnedFd,
    write_failed: Arc<AtomicBool>,
) {
    let raw = port.raw();
    let read_wake_fd = read_wake.as_raw_fd();
    let write_wake_fd = write_wake_rd.as_raw_fd();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build();
    let Ok(runtime) = runtime else {
        write_failed.store(true, Ordering::Release);
        gate.mark_closing();
        let _ = shutdown_tx.send(true);
        wake(read_wake_fd);
        return;
    };
    runtime.block_on(async move {
        loop {
            if *shutdown.borrow() {
                break;
            }
            tokio::select! {
                message = input.recv() => match message {
                    Some(mut chunk) => {
                        if !write_all(raw, &mut chunk, &shutdown, write_wake_fd) {
                            // The device went away while it was being written to. The reader
                            // reports it, unless it already noticed the hang-up itself.
                            if !*shutdown.borrow() {
                                write_failed.store(true, Ordering::Release);
                                gate.mark_closing();
                                let _ = shutdown_tx.send(true);
                                wake(read_wake_fd);
                            }
                            break;
                        }
                    }
                    None => {
                        // The wire was dropped, so wake the reader and let both threads release
                        // the port.
                        gate.mark_closing();
                        let _ = user_close_tx.send(true);
                        let _ = shutdown_tx.send(true);
                        wake(read_wake_fd);
                        break;
                    }
                },
                _ = shutdown.changed() => {
                    if *shutdown.borrow() {
                        break;
                    }
                }
            }
        }
        // Dropping `input` drops all queued `TxChunk`s, returning their RAII permits to 0.
        drop(input);
    });
    drop(port);
}

fn write_all(
    fd: RawFd,
    chunk: &mut TxChunk,
    shutdown: &watch::Receiver<bool>,
    wake_fd: RawFd,
) -> bool {
    let mut offset = 0usize;
    while offset < chunk.bytes().len() {
        if *shutdown.borrow() {
            return false;
        }
        let slice = &chunk.bytes()[offset..];
        let written = unsafe { libc::write(fd, slice.as_ptr().cast(), slice.len()) };
        if written > 0 {
            let n = written as usize;
            chunk.release(n);
            offset += n;
            continue;
        }
        if written == 0 {
            return false;
        }
        let err = io::Error::last_os_error();
        match err.raw_os_error() {
            Some(libc::EINTR) => continue,
            Some(libc::EAGAIN) => {
                let mut pollfds = [
                    libc::pollfd {
                        fd,
                        events: libc::POLLOUT,
                        revents: 0,
                    },
                    libc::pollfd {
                        fd: wake_fd,
                        events: libc::POLLIN,
                        revents: 0,
                    },
                ];
                let ready =
                    unsafe { libc::poll(pollfds.as_mut_ptr(), pollfds.len() as libc::nfds_t, 100) };
                if ready < 0 && io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
                    return false;
                }
                if ready > 0
                    && (pollfds[1].revents != 0
                        || pollfds[0].revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL)
                            != 0)
                {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::time::Duration;

    use super::*;

    fn write_file(path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, text).unwrap();
    }

    fn mkdir(path: &Path) {
        fs::create_dir_all(path).unwrap();
    }

    #[test]
    fn only_real_ports_are_listed_in_order() {
        let root = tempfile::tempdir().unwrap();
        let sysfs = root.path().join("sys/class/tty");
        let dev = root.path().join("dev");
        let by_id = dev.join("serial/by-id");

        // Virtual tty0 has no device.
        mkdir(&sysfs.join("tty0"));
        write_file(&dev.join("tty0"), "");
        // A ghost ttyS1 is type 0.
        mkdir(&sysfs.join("ttyS1/device"));
        write_file(&sysfs.join("ttyS1/type"), "0\n");
        write_file(&dev.join("ttyS1"), "");
        // A real ttyS0 is type 1.
        mkdir(&sysfs.join("ttyS0/device"));
        write_file(&sysfs.join("ttyS0/type"), "1\n");
        write_file(&dev.join("ttyS0"), "");
        // Non-8250 UARTs starting with ttyS (like ttySTM0 / ttySAC0) are not legacy ttyS<n> ghosts.
        mkdir(&sysfs.join("ttySTM0/device"));
        write_file(&dev.join("ttySTM0"), "");

        let usb = root.path().join("sys/devices/usb1");
        mkdir(&usb);
        write_file(&usb.join("manufacturer"), "FTDI\n");
        write_file(&usb.join("product"), "FT232R USB UART\n");
        for name in ["ttyUSB0", "ttyUSB2", "ttyUSB10", "ttyACM0"] {
            mkdir(&sysfs.join(name));
            symlink(&usb, sysfs.join(name).join("device")).unwrap();
            write_file(&dev.join(name), "");
        }
        // A port without a node in /dev is not listed.
        mkdir(&sysfs.join("ttyUSB7"));
        symlink(&usb, sysfs.join("ttyUSB7/device")).unwrap();

        mkdir(&by_id);
        let stable = by_id.join("usb-FTDI_FT232R-if00-port0");
        symlink(dev.join("ttyUSB0"), &stable).unwrap();

        let ports = list_in(&sysfs, &dev, &by_id);
        let dev_name = |name: &str| dev.join(name).to_string_lossy().into_owned();
        let names: Vec<&str> = ports.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            [
                dev_name("ttyACM0"),
                dev_name("ttyUSB0"),
                dev_name("ttyUSB2"),
                dev_name("ttyUSB10"),
                dev_name("ttyS0"),
                dev_name("ttySTM0"),
            ]
        );
        let usb0 = ports.iter().find(|p| p.name.ends_with("/ttyUSB0")).unwrap();
        assert_eq!(usb0.description, "FTDI FT232R USB UART");
        assert_eq!(
            usb0.stable_path.as_deref(),
            Some(stable.to_string_lossy().as_ref())
        );
        let s0 = ports.iter().find(|p| p.name.ends_with("/ttyS0")).unwrap();
        assert_eq!(s0.description, "");
        assert_eq!(s0.stable_path, None);

        // Identical manufacturer and product strings are not repeated twice.
        let dup = root.path().join("sys/devices/usb_dup");
        mkdir(&dup);
        write_file(&dup.join("manufacturer"), "Arduino\n");
        write_file(&dup.join("product"), "arduino\n");
        mkdir(&sysfs.join("ttyACM9"));
        symlink(&dup, sysfs.join("ttyACM9/device")).unwrap();
        assert_eq!(description_of(&sysfs.join("ttyACM9")), "arduino");
    }

    #[test]
    fn sysfs_only_skips_dev_aliases() {
        let root = tempfile::tempdir().unwrap();
        let sysfs = root.path().join("sys/class/tty");
        let dev = root.path().join("dev");
        let by_id = dev.join("serial/by-id");
        mkdir(&dev);
        mkdir(&by_id);
        let (_m1, pty_acm) = open_pty();
        let (_m2, pty_usb) = open_pty();
        // One port in sysfs and one only in /dev, both leading to real serial/PTY char devices,
        // plus a bogus symlink to /dev/null that must never be listed.
        mkdir(&sysfs.join("ttyACM0/device"));
        symlink(&pty_acm, dev.join("ttyACM0")).unwrap();
        symlink(&pty_usb, dev.join("ttyUSB0")).unwrap();
        symlink("/dev/null", dev.join("ttyUSB9")).unwrap();

        let expected_acm = dev.join("ttyACM0").to_string_lossy().into_owned();
        let expected_usb = dev.join("ttyUSB0").to_string_lossy().into_owned();

        let sysfs_only = list_ports_in(&sysfs, &dev, &by_id, true);
        let names: Vec<&str> = sysfs_only.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, [expected_acm.as_str()]);

        let all = list_ports_in(&sysfs, &dev, &by_id, false);
        let names: Vec<&str> = all.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, [expected_acm.as_str(), expected_usb.as_str()]);
    }

    #[test]
    fn dev_aliases_not_in_sysfs_are_listed() {
        let root = tempfile::tempdir().unwrap();
        let dev = root.path().join("dev");
        let sysfs = root.path().join("sys");
        let by_id = dev.join("serial/by-id");
        mkdir(&dev);
        mkdir(&sysfs);
        mkdir(&by_id);
        let (_master, pty) = open_pty();
        // A symlink to a real serial/PTY character device is a port people can open.
        symlink(&pty, dev.join("ttyUSB0")).unwrap();
        // A symlink to /dev/null, other names, and plain files are not serial ports.
        symlink("/dev/null", dev.join("ttyUSB1")).unwrap();
        symlink(&pty, dev.join("not-a-port")).unwrap();
        write_file(&dev.join("ttyACM1"), "");

        let mut ports = Vec::new();
        add_dev_ports(&mut ports, &sysfs, &dev, &by_id);
        let expected = dev.join("ttyUSB0").to_string_lossy().into_owned();
        let names: Vec<&str> = ports.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, [expected.as_str()]);
    }

    #[test]
    fn non_serial_char_devices_are_rejected() {
        assert!(!port_exists("/dev/null"));
        assert!(!port_exists("/dev/zero"));
        assert!(!port_exists("/dev/ptmx"));
        if Path::new("/dev/tty").exists() {
            assert!(!port_exists("/dev/tty"));
        }
        for bogus in ["/dev/null", "/dev/zero"] {
            assert!(matches!(
                open_serial(&config_for(bogus)),
                Err(SerialError::Unsupported(_))
            ));
        }
    }

    #[test]
    fn a_bare_port_name_is_in_dev() {
        assert_eq!(device_path("/dev/ttyUSB0"), PathBuf::from("/dev/ttyUSB0"));
        assert_eq!(device_path("ttyUSB0"), PathBuf::from("/dev/ttyUSB0"));
        assert_eq!(
            device_path("/dev/serial/by-id/usb-FTDI-if00"),
            PathBuf::from("/dev/serial/by-id/usb-FTDI-if00")
        );
        assert_eq!(device_path("  ttyACM0  "), PathBuf::from("/dev/ttyACM0"));
    }

    #[test]
    fn unsupported_settings_are_refused_before_opening() {
        let one_point_five = SerialSettings {
            port: "/no/such/port".into(),
            stop_bits: StopBits::OnePointFive,
            ..SerialSettings::default()
        };
        assert!(matches!(
            open_serial(&one_point_five),
            Err(SerialError::Unsupported(_))
        ));
        let dsr_dtr = SerialSettings {
            port: "/no/such/port".into(),
            flow_control: FlowControl::DsrDtr,
            ..SerialSettings::default()
        };
        assert!(matches!(
            open_serial(&dsr_dtr),
            Err(SerialError::Unsupported(_))
        ));
        let missing = SerialSettings {
            port: "/no/such/port".into(),
            ..SerialSettings::default()
        };
        assert!(matches!(
            open_serial(&missing),
            Err(SerialError::NotFound(port)) if port == "/no/such/port"
        ));
        let empty = SerialSettings::default();
        assert!(matches!(
            crate::open_serial(&empty),
            Err(SerialError::Unsupported(_))
        ));
        let not_a_tty = SerialSettings {
            port: "/dev/null".into(),
            ..SerialSettings::default()
        };
        assert!(matches!(
            open_serial(&not_a_tty),
            Err(SerialError::Unsupported(msg)) if msg.contains("/dev/null")
        ));
    }

    fn open_pty() -> (OwnedFd, String) {
        let master = unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC) };
        assert!(master >= 0, "posix_openpt");
        assert_eq!(unsafe { libc::grantpt(master) }, 0);
        assert_eq!(unsafe { libc::unlockpt(master) }, 0);
        let mut name = [0i8; 256];
        assert_eq!(
            unsafe { libc::ptsname_r(master, name.as_mut_ptr(), name.len()) },
            0
        );
        let path = unsafe { std::ffi::CStr::from_ptr(name.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        (unsafe { OwnedFd::from_raw_fd(master) }, path)
    }

    fn wait_readable(fd: RawFd, ms: i32) -> bool {
        let mut p = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        unsafe { libc::poll(&mut p, 1, ms) > 0 && p.revents & libc::POLLIN != 0 }
    }

    fn config_for(path: &str) -> SerialSettings {
        SerialSettings {
            port: path.into(),
            speed: 115200,
            flow_control: FlowControl::None,
            ..SerialSettings::default()
        }
    }

    #[test]
    fn a_pty_moves_bytes_both_ways() {
        let (master, slave) = open_pty();
        let mut wire = open_serial(&config_for(&slave)).unwrap();
        assert!(port_exists(&slave));

        // What is typed reaches the other side as it was given.
        wire.input.send_input(b"ping\n".to_vec(), false).unwrap();
        assert!(
            wait_readable(master.as_raw_fd(), 3000),
            "no input at master"
        );
        let mut buf = [0u8; 32];
        let got = unsafe { libc::read(master.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
        assert!(got > 0);
        assert_eq!(&buf[..got as usize], b"ping\n");

        // The other side's bytes arrive as output, with binary bytes intact.
        let sent = b"pong\0\x0a\x1a";
        let put = unsafe { libc::write(master.as_raw_fd(), sent.as_ptr().cast(), sent.len()) };
        assert_eq!(put as usize, sent.len());
        let Some(FromProgram::Output(got)) = wire.output.blocking_recv() else {
            panic!("no output from the port");
        };
        assert_eq!(got, sent);

        // Closing the other side ends the session as a lost device.
        drop(master);
        let end = loop {
            match wire.output.blocking_recv() {
                Some(FromProgram::Output(_)) => continue,
                Some(FromProgram::Ended(end)) => break end,
                None => panic!("wire ended without a reason"),
            }
        };
        assert_eq!(end, End::Lost("Serial port disconnected".into()));
    }

    #[test]
    fn closing_the_wire_lets_go_of_the_port() {
        let (master, slave) = open_pty();
        let mut config = config_for(&slave);
        config.speed = 250_000; // a custom rate goes through termios2
        let wire = open_serial(&config).unwrap();
        drop(wire);
        // Reopening immediately after drop must wait deterministically for TIOCNXCL + close(fd)
        // and succeed on the first try — even when run as an unprivileged user (e.g. `nobody`).
        let reopened = open_serial(&config).expect("the port stayed open");
        assert!(!port_exists("/no/such/port"));
        drop(reopened);
        drop(master);
    }

    #[test]
    fn unsupported_line_settings_on_pty_are_rejected_and_restored() {
        let (_master, slave) = open_pty();
        // Set distinctive initial termios on the PTY slave so we can verify restoration on failure.
        {
            let raw = open_device(&slave, Path::new(&slave)).unwrap();
            let mut orig: libc::termios = unsafe { std::mem::zeroed() };
            assert_eq!(unsafe { libc::tcgetattr(raw.as_raw_fd(), &mut orig) }, 0);
            orig.c_lflag |= libc::ECHO;
            assert_eq!(unsafe { libc::cfsetospeed(&mut orig, libc::B38400) }, 0);
            assert_eq!(unsafe { libc::cfsetispeed(&mut orig, libc::B38400) }, 0);
            assert_eq!(
                unsafe { libc::tcsetattr(raw.as_raw_fd(), libc::TCSANOW, &orig) },
                0
            );
        }

        // Linux PTYs silently force CS8 and clear PARENB; read-back verification must reject 5N1
        // and 8E1 rather than opening with silently mismatched line settings.
        let five_bits = SerialSettings {
            data_bits: DataBits::Five,
            ..config_for(&slave)
        };
        assert!(matches!(
            open_serial(&five_bits),
            Err(SerialError::Unsupported(_))
        ));

        let even_parity = SerialSettings {
            parity: Parity::Even,
            ..config_for(&slave)
        };
        assert!(matches!(
            open_serial(&even_parity),
            Err(SerialError::Unsupported(_))
        ));

        // Failed configure must restore original termios AND release TIOCEXCL/flock.
        {
            let raw = open_device(&slave, Path::new(&slave)).unwrap();
            let mut after: libc::termios = unsafe { std::mem::zeroed() };
            assert_eq!(unsafe { libc::tcgetattr(raw.as_raw_fd(), &mut after) }, 0);
            assert_ne!(after.c_lflag & libc::ECHO, 0);
            assert_eq!(unsafe { libc::cfgetospeed(&after) }, libc::B38400);
        }
        let wire = open_serial(&config_for(&slave)).expect("reopen after rejected settings");
        drop(wire);
    }

    #[test]
    fn xon_xoff_sets_standard_vstart_and_vstop() {
        let (_master, slave) = open_pty();
        // Start with non-standard / disabled VSTART & VSTOP.
        {
            let raw = open_device(&slave, Path::new(&slave)).unwrap();
            let mut t: libc::termios = unsafe { std::mem::zeroed() };
            assert_eq!(unsafe { libc::tcgetattr(raw.as_raw_fd(), &mut t) }, 0);
            t.c_cc[libc::VSTART] = 0;
            t.c_cc[libc::VSTOP] = 0x7f;
            assert_eq!(
                unsafe { libc::tcsetattr(raw.as_raw_fd(), libc::TCSANOW, &t) },
                0
            );
        }
        let config = SerialSettings {
            flow_control: FlowControl::XonXoff,
            ..config_for(&slave)
        };
        let wire = open_serial(&config).expect("open with Xon/Xoff");
        drop(wire);

        // Wait for the background threads to finish closing before using the raw `open_device`
        // helper directly (normal `open_serial` does this automatically).
        let meta = fs::metadata(&slave).unwrap();
        gate::wait_until_idle(
            &device_gate_key(meta.dev(), meta.rdev() as libc::dev_t),
            &slave,
        )
        .unwrap();
        let raw = open_device(&slave, Path::new(&slave)).unwrap();
        let mut actual: libc::termios = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { libc::tcgetattr(raw.as_raw_fd(), &mut actual) }, 0);
        assert_eq!(
            actual.c_iflag & (libc::IXON | libc::IXOFF),
            libc::IXON | libc::IXOFF
        );
        assert_eq!(actual.c_cc[libc::VSTART], XON);
        assert_eq!(actual.c_cc[libc::VSTOP], XOFF);
    }

    #[test]
    fn uucp_lockfile_detection_distinguishes_live_and_stale_pids() {
        assert_eq!(parse_uucp_pid(b"     12345\n"), Some(12345));
        assert_eq!(parse_uucp_pid(b"42\nminicom\n"), Some(42));
        assert_eq!(parse_uucp_pid(&1234i32.to_ne_bytes()), Some(1234));
        assert_eq!(parse_uucp_pid(b"not-a-pid"), None);
        assert_eq!(parse_uucp_pid(b"0\n"), None);

        let dir = tempfile::tempdir().unwrap();
        let live_pid = match unsafe { libc::getppid() } {
            pid if pid > 0 && pid as u32 != std::process::id() => pid,
            _ => 1,
        };
        let live_lock = dir.path().join("LCK..ttyUSB0");
        fs::write(&live_lock, format!("{live_pid:>10}\n")).unwrap();
        assert!(uucp_lock_is_live(&live_lock));

        let dev_path = Path::new("/dev/ttyUSB0");
        assert!(matches!(
            check_uucp_locks(&[dir.path()], dev_path, dev_path, "/dev/ttyUSB0"),
            Err(SerialError::Busy(port)) if port == "/dev/ttyUSB0"
        ));

        // Our own PID is not treated as another process (flock guards same-process opens).
        let self_lock = dir.path().join("LCK..ttyUSB1");
        fs::write(&self_lock, format!("{:>10}\n", std::process::id())).unwrap();
        assert!(!uucp_lock_is_live(&self_lock));

        // A dead PID lockfile is reported conservatively (path + PID) and never silently
        // overwritten or unlinked, avoiding cross-tool races against third-party HDB tools.
        let dead_pid = i32::MAX - 1;
        let stale_lock = dir.path().join("LCK..ttyUSB2");
        let stale_contents = format!("{dead_pid:>10}\n");
        fs::write(&stale_lock, &stale_contents).unwrap();
        assert!(!uucp_lock_is_live(&stale_lock));
        assert!(matches!(
            check_uucp_locks(
                &[dir.path()],
                Path::new("/dev/ttyUSB2"),
                Path::new("/dev/ttyUSB2"),
                "/dev/ttyUSB2"
            ),
            Err(SerialError::Io(msg))
                if msg.contains("LCK..ttyUSB2") && msg.contains(&dead_pid.to_string())
        ));
        assert!(matches!(
            acquire_uucp_lock(
                &[dir.path()],
                Path::new("/dev/ttyUSB2"),
                Path::new("/dev/ttyUSB2"),
                "/dev/ttyUSB2",
            ),
            Err(SerialError::Io(msg))
                if msg.contains("LCK..ttyUSB2") && msg.contains(&dead_pid.to_string())
        ));
        assert_eq!(fs::read_to_string(&stale_lock).unwrap(), stale_contents);
        fs::remove_file(&stale_lock).unwrap();

        // Atomic creation writes our PID and cleans up on drop.
        let created = acquire_uucp_lock(
            &[dir.path()],
            Path::new("/dev/ttyACM0"),
            Path::new("/dev/ttyACM0"),
            "/dev/ttyACM0",
        )
        .unwrap()
        .expect("lockfile created");
        let created_path = dir.path().join("LCK..ttyACM0");
        assert!(created_path.is_file());
        let text = fs::read_to_string(&created_path).unwrap();
        assert_eq!(text.trim(), std::process::id().to_string());
        drop(created);
        assert!(!created_path.exists());

        // Repeat unlink+recreate replacement 50 times in a tight loop to prove pinning `file`
        // makes ext4 inode reuse impossible to fool `UucpLock::drop` (exact C-P1-01 repro).
        for _ in 0..50 {
            let _ = fs::remove_file(&stale_lock);
            let acquired = acquire_uucp_lock(
                &[dir.path()],
                Path::new("/dev/ttyUSB2"),
                Path::new("/dev/ttyUSB2"),
                "/dev/ttyUSB2",
            )
            .unwrap()
            .expect("lockfile created");
            let text = fs::read_to_string(&stale_lock).unwrap();
            assert_eq!(text.trim(), std::process::id().to_string());
            fs::remove_file(&stale_lock).unwrap();
            fs::write(&stale_lock, format!("{live_pid:>10}\n")).unwrap();
            drop(acquired);
            assert!(stale_lock.is_file());
            assert!(uucp_lock_is_live(&stale_lock));
        }

        // An unreadable / malformed (unknown) lockfile is conservatively treated as Busy rather
        // than silently ignored.
        let unknown_lock = dir.path().join("LCK..ttyUSB3");
        fs::write(&unknown_lock, b"").unwrap();
        assert!(matches!(
            acquire_uucp_lock(
                &[dir.path()],
                Path::new("/dev/ttyUSB3"),
                Path::new("/dev/ttyUSB3"),
                "/dev/ttyUSB3",
            ),
            Err(SerialError::Busy(port)) if port == "/dev/ttyUSB3"
        ));

        // A non-regular node (e.g. a FIFO) at the lock path must never block `open(2)` and is
        // conservatively rejected as Busy.
        let fifo_lock = dir.path().join("LCK..ttyUSB4");
        let c_fifo = CString::new(fifo_lock.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);
        let started = std::time::Instant::now();
        assert!(matches!(
            acquire_uucp_lock(
                &[dir.path()],
                Path::new("/dev/ttyUSB4"),
                Path::new("/dev/ttyUSB4"),
                "/dev/ttyUSB4",
            ),
            Err(SerialError::Busy(port)) if port == "/dev/ttyUSB4"
        ));
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "FIFO lockfile should not block open: {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn rx_full_passive_peer_disconnect_releases_fd_promptly() {
        let (master, slave) = open_pty();
        let config = config_for(&slave);
        let mut wire = open_serial(&config).unwrap();
        let meta = fs::metadata(&slave).unwrap();
        let gate_key = device_gate_key(meta.dev(), meta.rdev() as libc::dev_t);

        // Fill all 32 RX slots without reading `wire.output`, leaving TX completely idle.
        let payload = [b'P'; 64];
        for _ in 0..(OUTPUT_QUEUE + 8) {
            let written =
                unsafe { libc::write(master.as_raw_fd(), payload.as_ptr().cast(), payload.len()) };
            assert_eq!(written as usize, payload.len());
            std::thread::sleep(Duration::from_millis(5));
        }

        // Peer disconnects while RX queue is full and unread, with NO close_guard or TX write.
        let started = std::time::Instant::now();
        drop(master);

        // The port gate & slave fd must release promptly while `wire.output` is still unread.
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        loop {
            if gate::wait_until_idle(&gate_key, &slave).is_ok() {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "passive disconnect under full RX did not release port in {:?}",
                started.elapsed()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "passive disconnect took {:?}",
            started.elapsed()
        );

        // Draining the buffered RX chunks yields the final `End::Lost` notification.
        let end = loop {
            match wire.output.blocking_recv() {
                Some(FromProgram::Output(_)) => continue,
                Some(FromProgram::Ended(end)) => break end,
                None => panic!("wire ended without End::Lost"),
            }
        };
        assert_eq!(end, End::Lost("Serial port disconnected".into()));
    }

    #[test]
    fn try_list_ports_reports_unreadable_sysfs_when_sysfs_only() {
        let root = tempfile::tempdir().unwrap();
        let missing_sysfs = root.path().join("no-sysfs");
        let dev = root.path().join("dev");
        let by_id = dev.join("serial/by-id");
        mkdir(&dev);
        mkdir(&by_id);

        assert!(matches!(
            try_list_ports_in(&missing_sysfs, &dev, &by_id, true),
            Err(SerialError::Io(_))
        ));
        assert!(try_list_ports_in(&missing_sysfs, &dev, &by_id, false).is_ok());
    }

    #[test]
    fn rx_full_close_guard_releases_port_immediately_while_receiver_is_retained() {
        let (master, slave) = open_pty();
        let config = config_for(&slave);
        let mut wire = open_serial(&config).unwrap();

        // Fill all 32 RX slots without reading `wire.output`, plus extra chunks so `read_loop`
        // blocks waiting to reserve a slot on `output`.
        let payload = [b'R'; 64];
        for _ in 0..(OUTPUT_QUEUE + 8) {
            let written =
                unsafe { libc::write(master.as_raw_fd(), payload.as_ptr().cast(), payload.len()) };
            assert_eq!(written as usize, payload.len());
            std::thread::sleep(Duration::from_millis(5));
        }

        // Fire only `close_guard` (exact B-P1-01 repro: `wire.output` receiver stays alive!).
        let started = std::time::Instant::now();
        drop(wire.close_guard.take());
        let reopened = open_serial(&config).expect("reopen while old RX receiver is retained");
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "reopen after close_guard under full RX took {:?}",
            started.elapsed()
        );
        drop(reopened);
        drop(wire);
        drop(master);
    }

    #[test]
    fn failed_configure_restores_previous_custom_and_standard_termios2_speeds() {
        let (_master, slave) = open_pty();
        let read_t2 = |path: &str| -> libc::termios2 {
            let raw = open_device(path, Path::new(path)).unwrap();
            let mut t2: libc::termios2 = unsafe { std::mem::zeroed() };
            assert_eq!(
                unsafe {
                    libc::ioctl(
                        raw.as_raw_fd(),
                        libc::TCGETS2,
                        &mut t2 as *mut libc::termios2 as *mut libc::c_void,
                    )
                },
                0
            );
            t2
        };
        let set_custom = |path: &str, speed: u32| {
            let raw = open_device(path, Path::new(path)).unwrap();
            let mut t2: libc::termios2 = unsafe { std::mem::zeroed() };
            assert_eq!(
                unsafe {
                    libc::ioctl(
                        raw.as_raw_fd(),
                        libc::TCGETS2,
                        &mut t2 as *mut libc::termios2 as *mut libc::c_void,
                    )
                },
                0
            );
            t2.c_cflag &= !(libc::CBAUD | libc::CBAUDEX | libc::CIBAUD);
            t2.c_cflag |= libc::CBAUDEX | libc::BOTHER;
            t2.c_ispeed = speed;
            t2.c_ospeed = speed;
            assert_eq!(
                unsafe {
                    libc::ioctl(
                        raw.as_raw_fd(),
                        libc::TCSETS2,
                        &t2 as *const libc::termios2 as *mut libc::c_void,
                    )
                },
                0
            );
        };

        // 1. Custom 250_000 -> failed standard 115_200 5N1 must restore 250_000 (exact B-P1-02).
        set_custom(&slave, 250_000);
        assert!(matches!(
            open_serial(&SerialSettings {
                speed: 115_200,
                data_bits: DataBits::Five,
                ..config_for(&slave)
            }),
            Err(SerialError::Unsupported(_))
        ));
        let after = read_t2(&slave);
        assert_eq!((after.c_ispeed, after.c_ospeed), (250_000, 250_000));

        // 2. Custom 250_000 -> failed custom 500_000 8E1 must restore 250_000.
        assert!(matches!(
            open_serial(&SerialSettings {
                speed: 500_000,
                parity: Parity::Even,
                ..config_for(&slave)
            }),
            Err(SerialError::Unsupported(_))
        ));
        let after = read_t2(&slave);
        assert_eq!((after.c_ispeed, after.c_ospeed), (250_000, 250_000));

        // 3. Standard 38_400 -> failed custom 250_000 5N1 must restore 38_400.
        let ok_std = open_serial(&SerialSettings {
            speed: 38_400,
            ..config_for(&slave)
        })
        .unwrap();
        drop(ok_std);
        assert!(matches!(
            open_serial(&SerialSettings {
                speed: 250_000,
                data_bits: DataBits::Five,
                ..config_for(&slave)
            }),
            Err(SerialError::Unsupported(_))
        ));
        let after = read_t2(&slave);
        assert_eq!((after.c_ispeed, after.c_ospeed), (38_400, 38_400));
    }

    #[test]
    fn verify_open_fd_rejects_mismatched_device_identity() {
        let (_m1, slave1) = open_pty();
        let (_m2, slave2) = open_pty();
        let fd1 = open_device(&slave1, Path::new(&slave1)).unwrap();
        let rdev2 = fs::metadata(&slave2).unwrap().rdev() as libc::dev_t;
        assert!(matches!(
            verify_open_fd(fd1.as_raw_fd(), rdev2, &slave1),
            Err(SerialError::Io(msg)) if msg.contains("changed while opening")
        ));
    }

    #[test]
    fn tx_backpressure_and_fast_close_when_peer_stops_reading() {
        let (_master, slave) = open_pty();
        let config = config_for(&slave);
        let wire = open_serial(&config).unwrap();
        let budget = wire
            .input
            .tx_budget()
            .expect("serial wire has TX budget")
            .clone();

        // Direct public WireInput cannot bypass the byte budget (exact B-P2-01 repro).
        assert_eq!(
            wire.input.send_input(vec![b'X'; 1_048_576], false),
            Err(tty_session::SendError::Full)
        );
        assert_eq!(budget.queued(), 0);

        // Never read from `master`, so the kernel PTY buffer fills and `write_all` blocks on
        // EAGAIN + POLLOUT. Saturate the byte budget through `WireInput::send_input`.
        let chunk = vec![b'A'; 4096];
        let mut rejected = false;
        for _ in 0..256 {
            match wire.input.send_input(chunk.clone(), false) {
                Ok(()) => {}
                Err(tty_session::SendError::Full) => {
                    rejected = true;
                    break;
                }
                Err(tty_session::SendError::Closed) => panic!("wire unexpectedly closed"),
            }
        }
        assert!(
            rejected,
            "expected TX budget to saturate when peer stops reading"
        );
        // Urgent 1-byte control (Ctrl+C / XON) still fits in the reserved FIFO headroom.
        assert_eq!(wire.input.send_input(vec![0x03], true), Ok(()));

        // Dropping the wire must wake the stalled writer immediately and release the port cleanly.
        let started = std::time::Instant::now();
        drop(wire);
        let reopened = open_serial(&config).expect("reopen after stalled TX");
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "closing stalled serial TX took {:?}",
            started.elapsed()
        );
        assert_eq!(budget.queued(), 0);
        drop(reopened);
    }

    #[test]
    fn a_second_open_is_busy_even_as_root() {
        let (_master, slave) = open_pty();
        let config = config_for(&slave);
        let first = open_serial(&config).unwrap();
        // flock enforces exclusivity even when running as root (where TIOCEXCL is bypassed).
        match open_serial(&config) {
            Err(SerialError::Busy(port)) => assert_eq!(port, slave),
            Ok(second) => {
                drop(second);
                panic!("second open should have been refused as busy");
            }
            Err(other) => panic!("unexpected error: {other}"),
        }
        drop(first);
    }
}
