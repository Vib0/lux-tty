//! The folder a shell on this computer is in, as the system knows it.

use std::path::PathBuf;

/// The folder of the program in front in the terminal of `shell`, which is the shell itself while
/// it waits for a command. `None` where the system does not say, as for programs of other users
/// and on Windows, and in tmux and the like: the shells in there are not below it.
#[cfg(target_os = "linux")]
pub fn folder_of(shell: u32) -> Option<PathBuf> {
    let folder = |program: u32| std::fs::read_link(format!("/proc/{program}/cwd"));
    let stat = std::fs::read(format!("/proc/{shell}/stat")).ok()?;
    let front = in_front(&String::from_utf8_lossy(&stat));
    let name = front.and_then(|front| std::fs::read(format!("/proc/{front}/comm")).ok());
    if name.is_some_and(|name| holds_shells(&name)) {
        return None;
    }
    match front.map(folder) {
        // The one in front can have ended just now.
        Some(Err(e)) if e.kind() != std::io::ErrorKind::NotFound => None,
        Some(Ok(found)) => Some(found),
        _ => folder(shell).ok(),
    }
}

/// Whether a program of that name shows shells that it did not start itself.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn holds_shells(name: &[u8]) -> bool {
    let names: [&[u8]; 4] = [b"tmux", b"screen", b"zellij", b"herdr"];
    names.iter().any(|n| name.starts_with(n))
}

/// The program in front, from what `/proc/…/stat` says of one in the same terminal.
#[cfg(target_os = "linux")]
fn in_front(stat: &str) -> Option<u32> {
    // The name comes before, in brackets, and may have anything in it.
    let (_, rest) = stat.rsplit_once(") ")?;
    rest.split(' ').nth(5)?.parse().ok()
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
pub fn folder_of(shell: u32) -> Option<PathBuf> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    /// What the system knows of a program under `flavor`, which has to fit `T`.
    ///
    /// # Safety
    /// `T` is the plain C struct that belongs to `flavor`, for which all zeros are a value.
    unsafe fn ask<T>(program: u32, flavor: libc::c_int) -> Option<T> {
        let mut answer = std::mem::MaybeUninit::<T>::zeroed();
        let size = std::mem::size_of::<T>() as libc::c_int;
        let program = libc::c_int::try_from(program).ok()?;
        // SAFETY: it writes at most `size` bytes, which `answer` has.
        let wrote =
            unsafe { libc::proc_pidinfo(program, flavor, 0, answer.as_mut_ptr().cast(), size) };
        // SAFETY: zeros or what the system wrote, both of which are a `T`.
        (wrote == size).then(|| unsafe { answer.assume_init() })
    }
    let folder = |program| {
        // SAFETY: this struct belongs to this flavor.
        let paths: libc::proc_vnodepathinfo = unsafe { ask(program, libc::PROC_PIDVNODEPATHINFO) }?;
        let path = paths.pvi_cdir.vip_path.as_flattened();
        let path: Vec<u8> = path
            .iter()
            .map(|c| *c as u8)
            .take_while(|c| *c != 0)
            .collect();
        (!path.is_empty()).then(|| PathBuf::from(OsStr::from_bytes(&path)))
    };
    // SAFETY: this struct belongs to this flavor.
    let known: Option<libc::proc_bsdinfo> = unsafe { ask(shell, libc::PROC_PIDTBSDINFO) };
    let front = known.map(|k| k.e_tpgid).filter(|front| *front != 0);
    let front = front.unwrap_or(shell);
    // SAFETY: as above.
    let known: Option<libc::proc_bsdinfo> = unsafe { ask(front, libc::PROC_PIDTBSDINFO) };
    let name = known.map(|k| k.pbi_comm.map(|c| c as u8));
    if name.is_some_and(|name| holds_shells(&name)) {
        return None;
    }
    folder(front)
}

#[cfg(windows)]
pub fn folder_of(_shell: u32) -> Option<PathBuf> {
    None
}

/// Whether a program that `shell` started shows another computer, or Linux, in its terminal. What
/// looks like a folder of Windows can then be one over there.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn is_elsewhere(shell: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };

    // SAFETY: it takes numbers, and what it opens is closed below.
    let all = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if all == INVALID_HANDLE_VALUE {
        return true;
    }
    // SAFETY: a plain C struct for which all zeros are a value.
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    let mut programs = Vec::new();
    // SAFETY: `all` is open, and `entry` says how large it is.
    let mut more = unsafe { Process32FirstW(all, &mut entry) } != 0;
    while more {
        let name = entry
            .szExeFile
            .split(|c| *c == 0)
            .next()
            .unwrap_or_default();
        let name = String::from_utf16_lossy(name);
        programs.push((entry.th32ProcessID, entry.th32ParentProcessID, name));
        // SAFETY: as above.
        more = unsafe { Process32NextW(all, &mut entry) } != 0;
    }
    // SAFETY: it was opened above and is not used after this.
    unsafe { CloseHandle(all) };
    leads_away(&programs, shell)
}

#[cfg(not(windows))]
pub fn is_elsewhere(_shell: u32) -> bool {
    false
}

/// Whether one of `programs`, as number, parent and name, leads away from here below `shell`.
#[cfg_attr(not(windows), allow(dead_code))]
fn leads_away(programs: &[(u32, u32, String)], shell: u32) -> bool {
    const AWAY: [&str; 12] = [
        "ssh",
        "plink",
        "klink",
        "mosh-client",
        "tsh",
        "telnet",
        "wsl",
        "wslhost",
        "docker",
        "podman",
        "kubectl",
        "winrs",
    ];
    let mut below = vec![shell];
    let mut at = 0;
    while let Some(&parent) = below.get(at) {
        at += 1;
        for (number, above, name) in programs {
            // Numbers are used again, so there can be circles.
            if *above != parent || below.contains(number) {
                continue;
            }
            let name = name.to_lowercase();
            if AWAY.contains(&name.strip_suffix(".exe").unwrap_or(&name)) {
                return true;
            }
            below.push(*number);
        }
    }
    false
}

/// The home folder of the user of a Linux distribution on this computer, as a path in it.
#[cfg(windows)]
pub fn linux_home(name: &str) -> Option<String> {
    let list = r"Software\Microsoft\Windows\CurrentVersion\Lxss";
    let list = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .open_subkey(list)
        .ok()?;
    let entries = list
        .enum_keys()
        .flatten()
        .filter_map(|k| list.open_subkey(k).ok());
    let is_it = |entry: &winreg::RegKey| {
        let named = entry.get_value::<String, _>("DistributionName");
        named.is_ok_and(|named| named == name)
    };
    let user = entries
        .into_iter()
        .find(is_it)?
        .get_value("DefaultUid")
        .ok()?;
    let read = |file| std::fs::read(format!(r"\\wsl.localhost\{name}\etc\{file}"));
    let users = String::from_utf8_lossy(&read("passwd").ok()?).into_owned();
    let settings = String::from_utf8_lossy(&read("wsl.conf").unwrap_or_default()).into_owned();
    home_in(&users, &settings, user)
}

#[cfg(not(windows))]
pub fn linux_home(_name: &str) -> Option<String> {
    None
}

/// The home folder in `/etc/passwd` of the user that `/etc/wsl.conf` names, or else of `user`.
#[cfg_attr(not(windows), allow(dead_code))]
fn home_in(users: &str, settings: &str, user: u32) -> Option<String> {
    let mut lines = settings.lines().map(str::trim);
    let own = lines.by_ref().skip_while(|l| *l != "[user]").skip(1);
    let own = own.take_while(|l| !l.starts_with('['));
    let named = own
        .filter_map(|l| l.split_once('='))
        .find(|(key, _)| key.trim() == "default");
    let named = named.map(|(_, name)| name.trim().trim_matches('"'));
    let mut users = users.lines().map(|l| l.split(':').collect::<Vec<_>>());
    let user = user.to_string();
    let home = users.find(|u| match named {
        Some(name) => u[0] == name,
        None => u.get(2) == Some(&user.as_str()),
    });
    home?
        .get(5)
        .filter(|h| h.starts_with('/'))
        .map(|h| (*h).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn the_program_in_front_is_found_behind_any_name() {
        assert_eq!(in_front("7 (a) b (c)) S 1 7 7 34816 9 4194304 1"), Some(9));
        // Without a terminal.
        assert_eq!(in_front("7 (sh) S 1 7 7 0 -1 4194304 1"), None);
        assert_eq!(folder_of(std::process::id()), std::env::current_dir().ok());
    }

    #[test]
    fn a_program_that_leads_away_is_found_below_the_shell() {
        let run = |all: &[(u32, u32, &str)]| {
            let all: Vec<_> = all
                .iter()
                .map(|(n, p, s)| (*n, *p, (*s).to_owned()))
                .collect();
            leads_away(&all, 5)
        };
        let shell = (5, 1, "powershell.exe");
        assert!(run(&[shell, (7, 6, "SSH.exe"), (6, 5, "cmd.exe")]));
        assert!(!run(&[
            shell,
            (7, 1, "ssh.exe"),
            (6, 5, "code.exe"),
            (5, 6, "x.exe")
        ]));
    }

    #[test]
    fn a_linux_user_has_the_home_that_is_written_there() {
        let users = "root:x:0:0:root:/root:/bin/bash\nme:x:1000:1000:,,,:/home/me:/bin/bash\n\
                     ops:x:1001:1001::/srv/ops:/bin/sh\nbroken\n";
        assert_eq!(home_in(users, "", 1000).as_deref(), Some("/home/me"));
        let settings =
            "[boot]\nsystemd=true\n[user]\n# mine\ndefault = ops\n[network]\ndefault=x\n";
        assert_eq!(home_in(users, settings, 1000).as_deref(), Some("/srv/ops"));
        assert_eq!(
            home_in(users, "[network]\ndefault=ops", 0).as_deref(),
            Some("/root")
        );
        assert_eq!(home_in(users, "", 5), None);
    }
}
