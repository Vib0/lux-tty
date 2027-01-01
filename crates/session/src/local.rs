//! Shells on this computer.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use tty_lang::{t, tf};

use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use tokio::sync::mpsc;

use crate::{End, FromProgram, OUTPUT_QUEUE, Size, ToProgram, Wire, WireInput};

/// A shell that can be started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shell {
    pub name: String,
    pub program: PathBuf,
    pub args: Vec<String>,
    /// The Linux distribution it is in, such as `ubuntu`. Empty: none, or not known.
    pub system: String,
    /// Set for one the user saved, which goes by its own name.
    pub saved: Option<Saved>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Saved {
    /// Where it starts. Empty: the home folder.
    pub folder: String,
    /// Typed once it has started.
    pub start: String,
}

impl Shell {
    fn new(name: &str, program: impl Into<PathBuf>, args: &[&str]) -> Shell {
        Shell {
            name: name.into(),
            program: program.into(),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
            system: String::new(),
            saved: None,
        }
    }

    /// A shell named by its path, as the settings file may do.
    pub fn at(program: &str) -> Shell {
        let name = Path::new(program).file_stem().unwrap_or_default();
        Shell::new(&name.to_string_lossy(), program, &[])
    }

    /// The Linux distribution under Windows that it opens, by name.
    pub fn linux(&self) -> Option<&str> {
        let program = self.program.to_string_lossy().to_lowercase();
        let at = self.args.iter().position(|a| a == "-d")?;
        let name = self.args.get(at + 1)?;
        program.ends_with("wsl.exe").then_some(name)
    }
}

/// The shells this computer has, the usual one first.
#[cfg(windows)]
pub fn local_shells() -> Vec<Shell> {
    let system = std::env::var_os("SystemRoot").map_or(PathBuf::from(r"C:\Windows"), PathBuf::from);
    let system = system.join("System32");
    let programs = std::env::var_os("ProgramFiles").map(PathBuf::from);
    let mut found = Vec::new();
    let mut add = |name: &str, path: PathBuf, args: &[&str]| {
        if path.exists() {
            found.push(Shell::new(name, path, args));
        }
    };
    if let Some(programs) = &programs {
        add(
            "PowerShell",
            programs.join(r"PowerShell\7\pwsh.exe"),
            &["-NoLogo"],
        );
    }
    let old = system.join(r"WindowsPowerShell\v1.0\powershell.exe");
    add("Windows PowerShell", old, &["-NoLogo"]);
    add("Command Prompt", system.join("cmd.exe"), &[]);
    if let Some(programs) = &programs {
        add("Git Bash", programs.join(r"Git\bin\bash.exe"), &["-l"]);
    }
    let wsl = system.join("wsl.exe");
    if wsl.exists() {
        found.extend(linuxes().into_iter().map(|(name, system)| Shell {
            system,
            ..Shell::new(&name, &wsl, &["~", "-d", &name])
        }));
    }
    found
}

/// The user's Linux distributions, by name and by what they are, the usual one first.
#[cfg(windows)]
fn linuxes() -> Vec<(String, String)> {
    let list = r"Software\Microsoft\Windows\CurrentVersion\Lxss";
    let Ok(list) = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER).open_subkey(list)
    else {
        return Vec::new();
    };
    let usual: String = list.get_value("DefaultDistribution").unwrap_or_default();
    let mut found = Vec::new();
    for key in list.enum_keys().flatten() {
        let Ok(entry) = list.open_subkey(&key) else {
            continue;
        };
        let name: String = entry.get_value("DistributionName").unwrap_or_default();
        // As WSL's source has them: 0 is none, 3 is being installed and 4 removed. Whether it runs
        // makes no difference.
        let state = entry.get_value::<u32, _>("State").unwrap_or_default();
        let ready = !matches!(state, 0 | 3 | 4);
        if ready && is_for_people(&name) {
            // Only newer versions of WSL write it.
            let system = entry.get_value("Flavor").unwrap_or_default();
            found.push((key != usual, name, system));
        }
    }
    found.sort_by_key(|(other, name, _)| (*other, name.to_lowercase()));
    let found = found.into_iter();
    found.map(|(_, name, system)| (name, system)).collect()
}

/// Whether a distribution is one to work in. Docker and Rancher keep some of their own there.
#[cfg_attr(not(windows), allow(dead_code))]
fn is_for_people(name: &str) -> bool {
    let tools = ["docker-desktop", "rancher-desktop"];
    // A name like an option would be taken for one.
    !name.is_empty() && !name.starts_with('-') && !tools.iter().any(|t| name.starts_with(t))
}

/// The shells this computer has, the usual one first.
#[cfg(not(windows))]
pub fn local_shells() -> Vec<Shell> {
    let usual = std::env::var("SHELL").unwrap_or_else(|_| match cfg!(target_os = "macos") {
        true => "/bin/zsh".into(),
        false => "/bin/sh".into(),
    });
    let listed = std::fs::read_to_string("/etc/shells").unwrap_or_default();
    shells_of(&usual, &listed, Path::exists)
}

/// The usual shell, and those of the system's list that people work in, once each.
#[cfg_attr(windows, allow(dead_code))]
fn shells_of(usual: &str, listed: &str, is_there: impl Fn(&Path) -> bool) -> Vec<Shell> {
    const KNOWN: [&str; 5] = ["zsh", "bash", "fish", "nu", "pwsh"];
    let login = |path: &str| Shell {
        args: vec!["-l".into()],
        ..Shell::at(path)
    };
    let mut found = vec![login(usual)];
    for path in listed.lines().map(str::trim).filter(|l| l.starts_with('/')) {
        let shell = login(path);
        let known = KNOWN.contains(&shell.name.as_str());
        if known && found.iter().all(|f| f.name != shell.name) && is_there(&shell.program) {
            found.push(shell);
        }
    }
    found
}

fn pty_size(size: Size) -> PtySize {
    PtySize {
        rows: size.rows,
        cols: size.cols,
        pixel_width: size.cols.saturating_mul(size.cell_width),
        pixel_height: size.rows.saturating_mul(size.cell_height),
    }
}

/// Has PowerShell say its folder (OSC 9;9) before each prompt, whatever the user's own prompt
/// looks like. Windows doesn't know that folder. The own prompt comes first, because it may show
/// how the last command ended.
#[cfg_attr(not(windows), allow(dead_code))]
const POWERSHELL: &str = "$global:LuxPrompt = $function:prompt; function global:prompt { \
    & $global:LuxPrompt; $at = $executionContext.SessionState.Path.CurrentLocation; \
    if ($at.Provider.Name -eq 'FileSystem') { \
    Write-Host -NoNewline ([char]27 + ']9;9;' + $at.ProviderPath + [char]27 + '\\') } }";

/// Lets a shell of Windows say where it is, for the files. Only one that starts as usual.
#[cfg_attr(not(windows), allow(dead_code))]
fn say_folder(shell: &Shell, command: &mut CommandBuilder) {
    let name = shell.program.file_stem().unwrap_or_default();
    let usual = shell.args.is_empty() || shell.args == ["-NoLogo"];
    match name.to_string_lossy().to_lowercase().as_str() {
        "powershell" | "pwsh" if usual => {
            command.args(["-NoExit", "-Command", POWERSHELL]);
        }
        "cmd" if usual => {
            let own = std::env::var("PROMPT").unwrap_or("$P$G".into());
            command.env("PROMPT", format!(r"$E]9;9;$P$E\{own}"));
        }
        _ => {}
    }
}

/// Starts `shell` in its folder, or else in the user's.
pub fn spawn_local(shell: &Shell, size: Size) -> io::Result<Wire> {
    // A saved session whose shell is not on this computer.
    if shell.program.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            t("Shell not found"),
        ));
    }
    let pair = native_pty_system()
        .openpty(pty_size(size))
        .map_err(io::Error::other)?;
    let mut command = CommandBuilder::new(&shell.program);
    let folder = shell.saved.as_ref().map_or("", |saved| &saved.folder);
    match shell.linux() {
        // The folder is one of the distribution's, or one of Windows that WSL translates.
        Some(distribution) if !folder.is_empty() => {
            command.args(["--cd", folder, "-d", distribution]);
        }
        _ => {
            command.args(&shell.args);
        }
    }
    #[cfg(windows)]
    say_folder(shell, &mut command);
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    // Tell programs inside the terminal that Kitty graphics is supported (tools like croft
    // detect it through TERM_PROGRAM). Only direct transfer (with runtime PNG decoding) is
    // enabled; file/temp/shm media and animations are not. Tools that depend on those features
    // and pick their path purely from TERM_PROGRAM may fall back or fail.
    command.env("TERM_PROGRAM", "lux");
    // A Mac tells programs from the Dock nothing about the language, and shells take text for ASCII.
    let says = |name| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    if cfg!(target_os = "macos") && !["LC_ALL", "LC_CTYPE", "LANG"].into_iter().any(says) {
        command.env("LC_CTYPE", "UTF-8");
    }
    // An AppImage sets these for its own program. With ARGV0, zsh starts others under a wrong name.
    if cfg!(target_os = "linux") && says("APPIMAGE") {
        for name in ["APPIMAGE", "APPDIR", "ARGV0", "OWD"] {
            command.env_remove(name);
        }
    }
    if !folder.is_empty() && shell.linux().is_none() {
        // Without this it would start in the home folder, where the command may not belong.
        if !Path::new(folder).is_dir() {
            let gone = tf!("Folder not found: {path}", path = folder);
            return Err(io::Error::new(io::ErrorKind::NotFound, gone));
        }
        command.cwd(folder);
    } else if let Some(home) = std::env::home_dir() {
        command.cwd(home);
    }
    let mut child = pair
        .slave
        .spawn_command(command)
        .map_err(io::Error::other)?;
    // While this end is open, the reader never sees the end of the output.
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader().map_err(io::Error::other)?;
    let mut writer = pair.master.take_writer().map_err(io::Error::other)?;
    let mut killer = child.clone_killer();
    let process = child.process_id();

    let (output, output_rx) = mpsc::channel(OUTPUT_QUEUE);
    let (input, mut input_rx) = mpsc::unbounded_channel();

    let chunks = output.clone();
    let read = thread::Builder::new()
        .name("shell output".into())
        .spawn(move || {
            let mut buf = vec![0; 64 * 1024];
            while let Ok(n @ 1..) = reader.read(&mut buf) {
                if chunks
                    .blocking_send(FromProgram::Output(buf[..n].to_vec()))
                    .is_err()
                {
                    break;
                }
            }
        })?;
    let master = pair.master;
    let ended = Arc::new(AtomicBool::new(false));
    let has_ended = ended.clone();
    thread::Builder::new()
        .name("shell input".into())
        .spawn(move || {
            // Ends when the wire is dropped, and then so does the shell.
            while let Some(message) = input_rx.blocking_recv() {
                let done = match message {
                    ToProgram::Input(bytes) => {
                        writer.write_all(&bytes).and_then(|()| writer.flush())
                    }
                    ToProgram::Resize(size) => {
                        master.resize(pty_size(size)).map_err(io::Error::other)
                    }
                };
                if done.is_err() {
                    break;
                }
            }
            // Once it has ended, its process number may belong to another program.
            if !has_ended.load(Ordering::Acquire) {
                let _ = killer.kill();
            }
        })?;
    thread::Builder::new()
        .name("shell exit".into())
        .spawn(move || {
            let result = child.wait();
            ended.store(true, Ordering::Release);
            let end = match result {
                Ok(status) => match status.signal() {
                    Some(signal) => End::Lost(tf!("Ended by {signal}", signal)),
                    None => End::Exited(status.exit_code()),
                },
                Err(e) => End::Lost(e.to_string()),
            };
            // A Windows pseudoconsole keeps the output open until it is closed, which happens when
            // the writer lets go of it, so the last output can't be waited for there.
            if cfg!(windows) {
                thread::sleep(std::time::Duration::from_millis(100));
            } else {
                let _ = read.join();
            }
            let _ = output.blocking_send(FromProgram::Ended(end));
        })?;
    Ok(Wire {
        output: output_rx,
        input: WireInput::unbounded(input),
        process,
        close_guard: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_session_does_not_start_elsewhere_than_in_its_folder() {
        let saved = Saved {
            folder: "/no/such/folder".into(),
            start: String::new(),
        };
        let shell = Shell {
            saved: Some(saved),
            ..Shell::at("/bin/sh")
        };
        let size = Size {
            rows: 24,
            cols: 80,
            cell_width: 8,
            cell_height: 16,
        };
        let why = spawn_local(&shell, size).err().expect("not started");
        assert_eq!(why.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn shells_are_listed_once_and_only_those_people_work_in() {
        let listed = "# comment\n/bin/sh\n/bin/bash\n/usr/bin/bash\n/bin/zsh\n/usr/bin/tmux\n\
                      /opt/homebrew/bin/fish\n/bin/dash\n";
        let there = |path: &Path| !path.ends_with("fish");
        let shells = shells_of("/bin/zsh", listed, there);
        let programs: Vec<_> = shells.iter().map(|s| s.program.to_str().unwrap()).collect();
        assert_eq!(programs, ["/bin/zsh", "/bin/bash"]);
        assert!(shells.iter().all(|s| s.args == ["-l"]));
    }

    #[test]
    fn distributions_of_tools_are_left_out() {
        assert!(is_for_people("Ubuntu-24.04"));
        assert!(!is_for_people("docker-desktop-data"));
        assert!(!is_for_people("rancher-desktop"));
        assert!(!is_for_people("--exec"));
        assert!(!is_for_people(""));
    }
}
