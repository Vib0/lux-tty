//! What Lux is started with: `lux-tty [--dir <folder>] [<host>]`. Other programs may fill these in, so
//! only hosts and shells that are in the list open, and the folder can't end the command it is in.

use std::ffi::OsString;

use rune::Tx;
use tty_core::{Host, HostId, Protocol};
use tty_lang::{t, tf};
use tty_session::Shell;

use crate::dialogs::Dialog;
use crate::state::Window;

const FOLDER: &str = "--dir";
/// A terminal cuts a longer line off, and the closing quote with it. macOS takes the least, 1024.
const LONGEST: usize = 900;

/// The terminal to open at the start.
#[derive(Clone, Debug, PartialEq)]
pub struct Wanted {
    /// A host, as `name` or `folder/name`, or a shell of this computer.
    name: String,
    /// What to type first there, to begin in a folder.
    enter: Option<String>,
}

enum Found {
    Host(HostId),
    Shell(Box<Shell>),
}

/// Reads the arguments behind the program. None when there are none.
pub fn read(args: impl Iterator<Item = OsString>) -> Result<Option<Wanted>, String> {
    let mut args = args.map(|a| a.to_string_lossy().into_owned());
    let (mut name, mut folder) = (None, None);
    let mut options = true;
    while let Some(arg) = args.next() {
        let given = arg.strip_prefix(FOLDER).filter(|_| options);
        let slot = if let Some(rest) = given.filter(|r| r.is_empty() || r.starts_with('=')) {
            let value = match rest.strip_prefix('=') {
                Some(value) => Some(value.to_owned()),
                None => args.next(),
            };
            let value = value.ok_or_else(|| tf!("{option} needs a value", option = FOLDER))?;
            folder.replace(value)
        } else if options && arg == "--" {
            options = false;
            None
        } else if options && arg.starts_with('-') {
            return Err(tf!("Unknown option: {arg}", arg));
        } else {
            name.replace(arg)
        };
        if slot.is_some() {
            return Err(t("Only one host and one folder can be given").into());
        }
    }
    let enter = folder.as_deref().map(enter).transpose()?;
    match name {
        Some(name) => Ok(Some(Wanted { name, enter })),
        None if enter.is_some() => Err(tf!("{option} needs a host", option = FOLDER)),
        None => Ok(None),
    }
}

/// The command that enters a folder. It is typed into a shell that is not known, so what any of them
/// reads as more than a letter between single quotes is refused: `'` everywhere, `\` in fish, `!` in
/// csh, and the rest in Command Prompt. Only ASCII, because bash without a UTF-8 locale takes the
/// bytes of other letters for keys, such as the one that expands the line, and ksh can lose a quote.
pub fn enter(folder: &str) -> Result<String, String> {
    let fits = |c: char| matches!(c, ' '..='~') && !r#"'"\!&|<>^%"#.contains(c);
    if folder.is_empty() || folder.len() > LONGEST || !folder.chars().all(fits) {
        return Err(tf!("Folder can't be used: {folder}", folder));
    }
    Ok(match folder.strip_prefix('~') {
        Some("" | "/") => "cd ~".into(),
        Some(rest) if rest.starts_with('/') => format!("cd ~/'{}'", &rest[1..]),
        // Not an option, nor a folder the shell was in before.
        _ if folder.starts_with(['-', '+']) => format!("cd './{folder}'"),
        _ => format!("cd '{folder}'"),
    })
}

impl Window {
    /// Opens what Lux was started with, or says why not.
    pub fn open_wanted(&mut self, wanted: Result<Option<Wanted>, String>, tx: &mut Tx) {
        let done = wanted.and_then(|w| w.map_or(Ok(()), |w| self.open_one(w, tx)));
        if let Err(reason) = done {
            let dialog = Dialog::message(t("Can't open the terminal"), String::new());
            self.show_in_turn(dialog.with_quote(reason), tx);
        }
    }

    fn open_one(&mut self, wanted: Wanted, tx: &mut Tx) -> Result<(), String> {
        let host = match self.find_wanted(&wanted.name)? {
            Found::Host(host) => host,
            Found::Shell(_) if wanted.enter.is_some() => return Err(only_ssh()),
            Found::Shell(shell) => {
                self.open_shell(Some(*shell), tx);
                return Ok(());
            }
        };
        let is_ssh = |h: &Host| h.protocol == Protocol::Ssh;
        if wanted.enter.is_some() && !self.library.host(host).is_some_and(is_ssh) {
            return Err(only_ssh());
        }
        // One of last time has not connected yet. Else each start would add a tab.
        match self.open_at(host) {
            Some(pane) => self.focus_pane(pane, tx),
            None => self.open_host(host, tx),
        }
        if let Some(id) = self.open_at(host)
            && let Some(pane) = self.panes.get_mut(&id)
        {
            pane.enter = wanted.enter;
        }
        Ok(())
    }

    fn find_wanted(&self, name: &str) -> Result<Found, String> {
        let is_it = |h: &&Host| {
            let inside = name.strip_prefix(h.folder.as_str());
            let inside = inside.and_then(|rest| rest.strip_prefix('/'));
            h.title() == name || !h.folder.is_empty() && inside == Some(h.title())
        };
        let mut hosts = self.library.hosts().iter().filter(is_it);
        match (hosts.next(), hosts.next()) {
            (Some(host), None) => return Ok(Found::Host(host.id)),
            (Some(_), Some(_)) => {
                return Err(tf!(
                    "Several hosts are named {name}. Use folder/name.",
                    name
                ));
            }
            (None, _) => {}
        }
        let shell = self.shells.iter().find(|s| s.name == name);
        let shell = shell.map(|s| Found::Shell(Box::new(s.clone())));
        shell.ok_or_else(|| tf!("{name} was not found", name))
    }
}

fn only_ssh() -> String {
    tf!("{option} is only for SSH hosts", option = FOLDER)
}

#[cfg(test)]
mod tests {
    use rune::{App, AppSpec, Env, Runtime};
    use tty_core::{NAME, Paths};

    use super::*;
    use crate::state::{Link, Source};

    fn wanted(args: &[&str]) -> Result<Option<Wanted>, String> {
        read(args.iter().map(OsString::from))
    }

    fn names(name: &str, enter: Option<&str>) -> Result<Option<Wanted>, String> {
        Ok(Some(Wanted {
            name: name.into(),
            enter: enter.map(str::to_owned),
        }))
    }

    #[test]
    fn a_host_and_a_folder_in_any_order() {
        assert_eq!(wanted(&[]), Ok(None));
        assert_eq!(wanted(&["web 01"]), names("web 01", None));
        let both = names("web", Some("cd '/srv/app'"));
        assert_eq!(wanted(&["web", "--dir", "/srv/app"]), both);
        assert_eq!(wanted(&["--dir=/srv/app", "web"]), both);
        assert_eq!(wanted(&["--", "--dir"]), names("--dir", None));
        for bad in [
            &["--dir"][..],
            &["web", "--dir"],
            &["--dir", "/srv"],
            &["web", "db"],
            &["web", "--dir", "/a", "--dir", "/b"],
            &["--dirs", "/srv", "web"],
            &["-x", "web"],
        ] {
            assert!(wanted(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_folder_stays_a_folder() {
        for (folder, command) in [
            ("/var/www", "cd '/var/www'"),
            ("app", "cd 'app'"),
            ("~", "cd ~"),
            ("~/", "cd ~"),
            ("~/my app", "cd ~/'my app'"),
            ("~kim/x", "cd '~kim/x'"),
            ("-", "cd './-'"),
            ("+1", "cd './+1'"),
            ("/a; b $(c) `d` #e", "cd '/a; b $(c) `d` #e'"),
        ] {
            assert_eq!(enter(folder).as_deref(), Ok(command));
        }
        let bad = "'\"\\!&|<>^%\n\r\t\0\x03\x1b\x7f\u{85}\u{2028}\u{202e}\u{fffd}‘’‚‛“”＇＆ʼǀǃéüÅ日\u{308}";
        for c in bad.chars() {
            assert!(enter(&format!("/srv/{c}x")).is_err(), "{c:?}");
        }
        assert!(enter("").is_err());
        assert!(enter(&"a".repeat(LONGEST)).is_ok());
        assert!(enter(&"a".repeat(LONGEST + 1)).is_err());
    }

    /// In every shell that is here, a folder is entered and nothing in its name runs.
    #[test]
    #[cfg(unix)]
    fn shells_enter_it() {
        use std::process::Command;
        let dir = tempfile::tempdir().unwrap();
        for name in ["a b;touch x", "$(touch x)`touch x`", "-P", "[a]*?{b,c}#~="] {
            let folder = dir.path().join(name);
            std::fs::create_dir(&folder).unwrap();
            let whole = folder.to_str().unwrap();
            for shell in ["sh", "bash", "dash", "zsh", "fish", "tcsh", "ksh"] {
                for path in [whole, name, &format!("~/{name}")] {
                    let line = format!("{}\n/bin/pwd", enter(path).unwrap());
                    let mut command = Command::new(shell);
                    command.args(["-c", &line]).env("HOME", dir.path());
                    let Ok(out) = command.current_dir(dir.path()).output() else {
                        eprintln!("skipped: no {shell}");
                        break;
                    };
                    let said = String::from_utf8_lossy(&out.stdout);
                    let ends = said.trim_end().ends_with(&format!("/{name}"));
                    assert!(ends, "{shell}: {line}: {out:?}");
                }
            }
        }
        assert!(!dir.path().join("x").exists());
    }

    fn window(threads: &tokio::runtime::Runtime, dir: &std::path::Path) -> Runtime<Window> {
        let size = (1180.0, 760.0);
        let app = App::new(AppSpec::without_init(NAME, size, crate::view::view));
        let link = Link {
            app: app.handle(),
            runtime: threads.handle().clone(),
        };
        let mut s = Window::new(link, Some(Paths::in_dir(dir)));
        s.shells = vec![Shell::at("/bin/sh")];
        for (name, folder, protocol) in [
            ("web", "", Protocol::Ssh),
            ("db", "test", Protocol::Ssh),
            ("db", "live", Protocol::Ssh),
            ("desk", "", Protocol::Vnc),
        ] {
            s.library.put(Host {
                name: name.into(),
                folder: folder.into(),
                address: "127.0.0.1".into(),
                port: 1,
                protocol,
                ..Host::default()
            });
        }
        app.with_state(s).headless_runtime(size, Env::default())
    }

    #[test]
    fn it_opens_what_is_in_the_list_and_nothing_else() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let open = |args: &[&str]| {
            let mut run = window(&threads, dir.path());
            let wanted = wanted(args);
            run.update(move |s, tx| s.open_wanted(wanted, tx));
            run
        };
        let run = open(&["web", "--dir", "/srv"]);
        let pane = run.state.focused_pane().unwrap();
        assert_eq!(
            (pane.name(), pane.enter.as_deref()),
            ("web", Some("cd '/srv'"))
        );
        assert!(run.state.dialog.is_none());

        let run = open(&["live/db"]);
        let pane = run.state.focused_pane().unwrap();
        assert_eq!(pane.host().unwrap().folder, "live");
        let run = open(&["sh"]);
        let pane = run.state.focused_pane().unwrap();
        assert!(matches!(pane.source, Source::Local(_)));
        assert!(open(&["desk"]).state.focused_pane().is_some());

        for bad in [
            &["db"][..],
            &["gone"],
            &["kim@127.0.0.1"],
            &["/db"],
            &["desk", "--dir", "/srv"],
            &["sh", "--dir", "/srv"],
            &["web", "--dir", "/srv\nreboot"],
        ] {
            let run = open(bad);
            assert!(
                run.state.dialog.is_some() && run.state.tabs.is_empty(),
                "{bad:?}"
            );
        }
        let run = open(&[]);
        assert!(run.state.dialog.is_none() && run.state.tabs.is_empty());
    }

    #[test]
    fn a_tab_of_last_time_is_used_again() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut run = window(&threads, dir.path());
        for args in [&["web"][..], &["test/db"], &["web", "--dir", "~"]] {
            let wanted = wanted(args);
            run.update(move |s, tx| s.open_wanted(wanted, tx));
        }
        assert_eq!((run.state.tabs.len(), run.state.active), (2, 0));
        let pane = run.state.focused_pane().unwrap();
        assert_eq!(pane.enter.as_deref(), Some("cd ~"));
    }
}
