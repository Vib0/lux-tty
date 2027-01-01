//! Which folder a terminal is in, for shells that don't say so themselves.
//!
//! Nothing is set up on the server for it. The system knows the folder of every program, so a
//! look into `/proc` from the same connection is enough: first which programs hang on this
//! terminal, then where the one in front is.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::way::ShellWay;
use crate::{Connection, Error, RemotePath};

/// The programs this one was started by, then every program on a terminal, a line each. With an
/// argument, also those that have it in their environment.
///
/// The numbers are those of `/proc/<pid>/stat`: program, parent, group, terminal, the group in
/// front on it, start, and then the name. A program can put anything in its name, also a line that
/// looks like another program's. So each line begins with whose file it is from. In the C locale, sed
/// also reads names that are not UTF-8, such as those cut off in a letter.
const LOOK: &str = r#"export LC_ALL=C; p=$PPID
while [ "${p:-0}" -gt 1 ] && read -r l < "/proc/$p/stat"; do
  n=${l#*(}; printf 'up %s %s\n' "$p" "${n%)*}"
  l=${l##*) }; l=${l#* }; p=${l%% *}
done 2>/dev/null
n='([-0-9]+) '
grep -aH '' /proc/[0-9]*/stat 2>/dev/null |
  sed -nE "s/^\/proc\/([0-9]+)\/stat:([0-9]+) \((.*)\) [A-Za-z] $n$n[-0-9]+ $n$n([-0-9]+ ){13}$n.*/on \1 \2 \4 \5 \6 \7 \9 \3/p" |
  grep -av '^on [0-9]* [0-9]* [0-9]* [0-9]* 0 '
[ -n "$1" ] && grep -lF -- "${1#/}" /proc/[0-9]*/environ 2>/dev/null | sed 's|[^0-9]||g; s/^/marked /'
exit 0"#;
/// Programs on terminals that are looked at. No server that is in use has more.
const MOST: usize = 20_000;
/// Terminals inside each other.
const DEEPEST: usize = 16;
/// How many numbers a program has, one more for each container it is in, and its folder.
const WHERE: &str = r#"n=0
while read -r k v; do
  [ "$k" = NSpid: ] && for x in $v; do n=$((n+1)); done
done < "/proc$1/status" 2>/dev/null
echo "$n"
readlink "/proc$1/cwd"
exit 0"#;
/// Who is asking, then a line for each program: its number, whose it is, whose rights it has, its
/// number in a container if it is in one, the signals it ignores, and what it was started with. `printf`, as
/// some shells' `echo` makes line breaks of what is in there.
const WHOSE: &str = r#"printf 'me %s\n' "$(id -u)"
for p; do
  r= e= n= s=
  [ -r "/proc$p/status" ] && while read -r k a b _; do
    case $k in SigIgn:) s=$a ;; Uid:) r=$a e=$b ;; NSpid:) n=$b ;; esac
  done < "/proc$p/status"
  a=$(tr '\0\n' '\t ' < "/proc$p/cmdline" | head -c 500)
  printf 'is %s %s %s %s %s %s\n' "$p" "$r" "$e" "${n:-0}" "${s:-0}" "$a"
done 2>/dev/null
exit 0"#;

/// The bit of that signal in a list of them.
const SIGTTOU: u64 = 1 << 21;

/// The program in front in a terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InFront {
    /// Its name, such as `bash` or `vim`.
    pub program: String,
    /// Under this link, whoever may see it finds the folder.
    pub link: RemotePath,
    /// `None` when the program belongs to someone else, as after `sudo -i`.
    pub folder: Option<RemotePath>,
}

impl InFront {
    pub fn is_shell(&self) -> bool {
        is_shell(&self.program)
    }
}

/// The shell that the user is in: what is in front, or what that was started from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shell {
    /// It is root's, and whoever signed in is someone else.
    pub root: bool,
    /// The user started it with sudo, and types into it as far as can be told.
    pub by_sudo: bool,
}

/// Finds the folder of one terminal, as often as asked.
pub struct Finder {
    shell: ShellWay,
    terminal: Terminal,
    /// The files are those of a container that is seen from outside, and only its folders are the
    /// right ones: not its host's, and not those of a container in it.
    through: bool,
}

/// How to tell a terminal from others.
pub(crate) enum Terminal {
    /// Its number on the connection.
    Of(Arc<Connection>, u64),
    /// What the programs in it have in their environment.
    Marked(RemotePath),
}

#[derive(Clone, Debug, PartialEq)]
struct Program {
    id: u32,
    parent: u32,
    group: u32,
    /// The terminal and the group in front on it. Two terminals can have the same number, one in
    /// a container and one outside, but not both.
    on: (i64, i64),
    start: u64,
    name: String,
}

impl Finder {
    pub(crate) fn new(shell: ShellWay, terminal: Terminal, through: bool) -> Finder {
        Finder {
            shell,
            terminal,
            through,
        }
    }

    /// Looks again. `None` when this can't be told.
    pub async fn find(&self) -> Result<Option<InFront>, Error> {
        Ok(self.look(false).await?.map(|(front, _)| front))
    }

    /// The same, and which shell the user is in, if that can be told.
    ///
    /// Only what the system says about its programs counts, never what they print or call
    /// themselves in a title.
    pub async fn find_shell(&self) -> Result<Option<(InFront, Option<Shell>)>, Error> {
        self.look(true).await
    }

    async fn look(&self, shell: bool) -> Result<Option<(InFront, Option<Shell>)>, Error> {
        let mark = match &self.terminal {
            Terminal::Of(..) => None,
            Terminal::Marked(mark) => Some(mark),
        };
        let paths: Vec<&RemotePath> = mark.into_iter().collect();
        let said = self.shell.ask(LOOK, &paths).await?;
        let said = String::from_utf8_lossy(&said);
        let first = match &self.terminal {
            Terminal::Of(connection, number) => {
                let Some((at, count)) = connection.place_of(*number) else {
                    return Ok(None);
                };
                shell_of(&said, at, count)
            }
            Terminal::Marked(_) => marked(&said),
        };
        let programs = programs(&said);
        let Some(first) = first else { return Ok(None) };
        let Some(front) = in_front(&programs, first) else {
            return Ok(None);
        };
        // Windows of these are on terminals of their own, below a server that is not below us.
        if ["tmux", "screen", "zellij", "herdr"]
            .iter()
            .any(|m| front.name.starts_with(m))
        {
            return Ok(None);
        }
        let program = RemotePath(format!("/{}", front.id).into_bytes());
        let said = self.shell.ask(WHERE, &[&program]).await?;
        let (inner, path) = match said.iter().position(|b| *b == b'\n') {
            Some(end) => (&said[..end], &said[end + 1..]),
            None => return Ok(None),
        };
        // Elsewhere, its folder has the same name as another one here.
        let is_here = match self.through {
            true => inner == b"2",
            // Old systems say nothing of containers.
            false => inner == b"1" || inner == b"0",
        };
        if !is_here {
            return Ok(None);
        }
        let folder = RemotePath(path.strip_suffix(b"\n").unwrap_or(path).to_vec());
        let shell = match shell {
            true => self.shell(&programs, front, first).await?,
            false => None,
        };
        let front = InFront {
            program: front.name.clone(),
            link: RemotePath(format!("/proc/{}/cwd", front.id).into_bytes()),
            folder: Some(folder).filter(|f| f.0.starts_with(b"/")),
        };
        Ok(Some((front, shell)))
    }

    async fn shell(
        &self,
        programs: &[Program],
        front: &Program,
        first: u32,
    ) -> Result<Option<Shell>, Error> {
        let up = up_from(programs, front, first);
        let paths = up.iter().map(|p| format!("/{}", p.id).into_bytes());
        let paths: Vec<_> = paths.map(RemotePath).collect();
        let said = self
            .shell
            .ask(WHOSE, &paths.iter().collect::<Vec<_>>())
            .await?;
        Ok(whose(&String::from_utf8_lossy(&said), &up))
    }
}

fn is_shell(program: &str) -> bool {
    let name = program.trim_start_matches('-');
    [
        "bash", "sh", "zsh", "ash", "dash", "ksh", "mksh", "fish", "busybox",
    ]
    .contains(&name)
}

/// A program and those it was started by, up to the first one of the terminal.
fn up_from<'a>(programs: &'a [Program], front: &'a Program, first: u32) -> Vec<&'a Program> {
    let by_id: HashMap<u32, &Program> = programs.iter().map(|p| (p.id, p)).collect();
    let mut up = vec![front];
    while let Some(last) = up
        .last()
        .filter(|p| p.id != first && up.len() < 4 * DEEPEST)
    {
        let Some(parent) = by_id.get(&last.parent) else {
            break;
        };
        up.push(parent);
    }
    up
}

/// What [`WHOSE`] says of a program.
struct Known {
    real: u32,
    effective: u32,
    contained: bool,
    /// It ignores [`SIGTTOU`].
    in_control: bool,
    /// It was started with options only.
    waits: bool,
    /// One of them says that it is for typing, whatever it reads from.
    forced: bool,
}

/// The shell among `up` that waits for commands, and whether it is root's. One that runs a script
/// does not count, or `sudo ./install.sh` would.
///
/// Nobody else may see what root's shell reads from. But every shell that takes its commands from
/// a terminal ignores one signal, to be in control of that, and those in `curl … | sudo bash` or
/// `sudo bash < file` don't.
fn whose(said: &str, up: &[&Program]) -> Option<Shell> {
    let me = said.lines().find_map(|l| l.strip_prefix("me "))?;
    let me: u32 = me.parse().ok()?;
    let read = |line: &str| {
        let mut parts = line.strip_prefix("is /")?.splitn(6, ' ');
        let id: u32 = parts.next()?.parse().ok()?;
        let mut number = || parts.next()?.parse::<u32>().ok();
        let (real, effective, inner) = (number()?, number()?, number()?);
        let ignored = u64::from_str_radix(parts.next()?, 16).ok()?;
        let mut args = parts.next()?.split('\t').filter(|a| !a.is_empty());
        let named = args.next().is_some();
        let args: Vec<_> = args.collect();
        let short = |a: &str| a.starts_with('-') && !a.starts_with("--");
        let known = Known {
            real,
            effective,
            contained: inner != 0,
            in_control: ignored & SIGTTOU != 0,
            waits: named
                && args
                    .iter()
                    .all(|a| a.starts_with('-') && !(short(a) && a.contains('c'))),
            forced: args.iter().any(|a| short(a) && a.contains('i')),
        };
        Some((id, known))
    };
    let known: HashMap<u32, Known> = said.lines().filter_map(read).collect();
    let is_root = |k: &Known| k.real == 0 && k.effective == 0 && me != 0;
    let mut shells = up.iter().enumerate().filter(|(_, p)| is_shell(&p.name));
    let (at, k) = shells.find_map(|(at, p)| {
        let k = known.get(&p.id)?;
        (k.waits && (k.in_control || !is_root(k))).then_some((at, k))
    })?;
    // Root in a container is not root of this server.
    if k.contained {
        return None;
    }
    let root = is_root(k);
    Some(Shell {
        root,
        by_sudo: root && !k.forced && is_by_sudo(&up[at + 1..], &known, me),
    })
}

/// Whether the way up from a root shell leads through sudo to a program of the user `me`. Another
/// user's sudo wants another password.
fn is_by_sudo(up: &[&Program], known: &HashMap<u32, Known>, me: u32) -> bool {
    let mut last = None;
    for program in up {
        match known.get(&program.id) {
            // Run by root, or by the user with root's rights, as `sudo` and `su` are.
            Some(k) if k.effective == 0 && [0, me].contains(&k.real) => last = Some(program),
            Some(k) if k.effective == me && k.real == me => {
                return last.is_some_and(|p| p.name == "sudo");
            }
            _ => return false,
        }
    }
    false
}

/// Reads the list. It is the server's word, so it may be endless, or make no sense. A line that
/// is not about the program it is from was made up by that one.
fn programs(said: &str) -> Vec<Program> {
    let read = |line: &str| {
        let mut parts = line.strip_prefix("on ")?.splitn(8, ' ');
        let mut next = || parts.next();
        let from: u32 = next()?.parse().ok()?;
        Some(Program {
            id: next()?.parse().ok().filter(|id| *id == from)?,
            parent: next()?.parse().ok()?,
            group: next()?.parse().ok()?,
            on: (next()?.parse().ok()?, next()?.parse().ok()?),
            start: next()?.parse().ok()?,
            name: next()?.to_owned(),
        })
    };
    let mut ids = HashSet::new();
    let once = said.lines().filter_map(read).filter(|p| ids.insert(p.id));
    once.take(MOST).collect()
}

/// The first program of the terminal at place `at` of `count` on this connection.
///
/// The SSH server starts one for each terminal, in the order they were asked for.
fn shell_of(said: &str, at: usize, count: usize) -> Option<u32> {
    let server = said.lines().find_map(|line| {
        let (id, name) = line.strip_prefix("up ")?.split_once(' ')?;
        let is_server = name.starts_with("sshd") || name.starts_with("dropbear");
        is_server.then(|| id.parse::<u32>().ok())?
    })?;
    let mut shells = programs(said);
    shells.retain(|p| p.parent == server);
    shells.sort_by_key(|p| (p.start, p.id));
    // One too many or too few, and it could be the wrong one.
    (shells.len() == count).then(|| shells.get(at).map(|p| p.id))?
}

fn marked(said: &str) -> Option<u32> {
    let ids = said.lines().filter_map(|l| l.strip_prefix("marked "));
    let ids: HashSet<u32> = ids.filter_map(|id| id.parse().ok()).collect();
    let programs = programs(said);
    let marked = programs.iter().filter(|p| ids.contains(&p.id));
    marked.min_by_key(|p| (p.start, p.id)).map(|p| p.id)
}

/// Goes from a terminal's first program to the one in front, also through terminals inside it.
/// `None` when they lead in a circle, or too deep to be true.
fn in_front(programs: &[Program], first: u32) -> Option<&Program> {
    let mut first = programs.iter().find(|p| p.id == first)?;
    let mut seen = HashSet::new();
    while seen.insert(first.on) && seen.len() <= DEEPEST {
        let below = below(programs, first);
        let front = below
            .iter()
            .filter(|(p, _)| p.on == first.on && i64::from(p.group) == p.on.1)
            // Of several in a row, as with `su`, the last one is what the user sees.
            .max_by_key(|(p, depth)| (*depth, p.start, p.id))
            .map_or(first, |(p, _)| *p);
        let of_front: HashSet<u32> = below
            .iter()
            .filter(|(p, _)| p.on == front.on && p.group == front.group)
            .map(|(p, _)| p.id)
            .collect();
        let inside = below
            .iter()
            .filter(|(p, _)| p.on != first.on && of_front.contains(&p.parent));
        match inside.min_by_key(|(p, _)| (p.start, p.id)) {
            Some((next, _)) => first = next,
            None => return Some(front),
        }
    }
    None
}

/// A program and all it started, directly or not, with how far down each is.
fn below<'a>(programs: &'a [Program], first: &'a Program) -> Vec<(&'a Program, usize)> {
    let mut children: HashMap<u32, Vec<&Program>> = HashMap::new();
    for program in programs {
        children.entry(program.parent).or_default().push(program);
    }
    let mut all = vec![(first, 0)];
    let mut at = 0;
    while let Some(&(program, depth)) = all.get(at) {
        // Taken out, so nothing is gone through twice, whoever claims to be whose parent.
        let new = children.remove(&program.id).unwrap_or_default();
        let new = new.into_iter().filter(|p| p.id != first.id);
        all.extend(new.map(|p| (p, depth + 1)));
        at += 1;
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Proxmox host with two terminals: one plain, one in a container that runs `vim`.
    const HOST: &str = "up 90 sh\nup 80 sshd-session: root\nup 1 systemd\n\
        on 100 100 80 100 34817 130 5000 bash\n\
        on 130 130 100 130 34817 130 6000 less\n\
        on 131 131 100 131 34817 130 5500 sleep\n\
        on 200 200 80 200 34818 200 7000 pct\n\
        on 201 201 200 200 34818 200 7001 lxc-attach\n\
        on 202 202 201 202 34817 210 7002 su\n\
        on 203 203 202 203 34817 210 7003 bash\n\
        on 210 210 203 210 34817 210 7004 vim (x) y\n\
        on 300 300 77 300 34820 300 10 bash\n";

    fn name(first: Option<u32>) -> String {
        let programs = programs(HOST);
        in_front(&programs, first.unwrap()).unwrap().name.clone()
    }

    #[test]
    fn the_program_in_front_is_found() {
        assert_eq!(name(shell_of(HOST, 0, 2)), "less");
        // Through the container's own terminal, which has the number of the other one outside.
        assert_eq!(name(shell_of(HOST, 1, 2)), "vim (x) y");
        assert_eq!(shell_of(HOST, 0, 1), None);
        assert_eq!(shell_of("on 1 1 0 1 5 1 1 sh\n", 0, 1), None);
        let said = format!("{HOST}marked 210\nmarked 203\nmarked 9\n");
        assert_eq!(marked(&said), Some(203));
    }

    #[test]
    fn a_shell_from_su_counts_and_not_su() {
        let said = "on 5 5 0 5 9 5 1 su\non 6 6 5 5 9 5 1 sh\n";
        assert_eq!(in_front(&programs(said), 5).unwrap().name, "sh");
        let loops = "on 5 5 6 5 9 5 1 a\non 6 6 5 5 9 5 1 b\n";
        assert!(in_front(&programs(loops), 5).is_some());
    }

    #[test]
    fn a_root_shell_is_told_from_a_script_and_a_container() {
        let said = "on 1 1 0 1 5 3 1 bash\non 2 2 1 2 5 3 1 sudo\non 3 3 2 3 5 3 1 bash\n\
            on 4 4 3 4 5 4 1 vim\n";
        let programs = programs(said);
        let shell = |front: usize, whose_words: &str| {
            let up = up_from(&programs, &programs[front], 1);
            let said = format!("me 1000\nis /1 1000 1000 0 380000 -bash\t\n{whose_words}\n");
            whose(&said, &up).map(|s| (s.root, s.by_sudo))
        };
        let root = "is /2 1000 0 0 380000 sudo\t-i\t\nis /3 0 0 0 380000 -bash\t";
        assert_eq!(shell(2, root), Some((true, true)));
        // An editor that root started, one that the user started with sudo, and sudo itself.
        assert_eq!(shell(3, root), Some((true, true)));
        for front in [1, 0] {
            assert_eq!(shell(front, ""), Some((false, false)));
        }
        let (user, only_root) = (Some((false, false)), Some((true, false)));
        for (other, is) in [
            ("is /3 0 0 0 380000 bash\t./install.sh\t", user),
            ("is /3 0 0 0 380000 bash\t-lc\tls\t", user),
            ("is /3 1001 1001 0 380000 -bash\t", user),
            // A program with root's rights that is still the user's.
            ("is /3 1000 0 0 380000 bash\t", user),
            ("is /3 0 0 7 380000 bash\t", None),
            // It reads a script.
            ("is /3 0 0 0 0 bash\t", user),
            // Who started sudo is not known, or someone else. The last one reads from anything.
            ("is /3 0 0 0 380000 -bash\t", only_root),
            (
                "is /2 1001 0 0 380000 sudo\t\nis /3 0 0 0 380000 -bash\t",
                only_root,
            ),
            (
                "is /2 1001 1001 0 380000 sudo\t\nis /3 0 0 0 380000 -bash\t",
                only_root,
            ),
            (
                "is /2 1000 0 0 380000 sudo\t\nis /3 0 0 0 380000 bash\t-i\t",
                only_root,
            ),
        ] {
            assert_eq!(shell(2, other), is, "{other}");
        }
        // Signed in as root, there is nothing to gain.
        let up = [&programs[2]];
        for me in ["me 0\n", ""] {
            let said = format!("{me}is /3 0 0 0 380000 bash\t\n");
            let is = whose(&said, &up).map(|s| s.root);
            assert_eq!(is, (!me.is_empty()).then_some(false));
        }
    }

    #[test]
    fn the_password_is_for_the_sudo_that_the_user_started() {
        // Each is the parent of the next: number, group, user, rights, name.
        let by_sudo = |line: &[(u32, u32, u32, &str)]| {
            let (mut list, mut said) = (String::new(), "me 7\n".to_owned());
            for (at, (group, real, effective, name)) in line.iter().enumerate() {
                let id = at + 1;
                list += &format!("on {id} {id} {at} {group} 5 9 1 {name}\n");
                said += &format!("is /{id} {real} {effective} 0 380000 {name}\t\n");
            }
            let programs = programs(&list);
            let up = up_from(&programs, programs.last().unwrap(), 1);
            whose(&said, &up).map(|s| (s.root, s.by_sudo))
        };
        let (yes, no) = (Some((true, true)), Some((true, false)));
        let bash = (1, 7, 7, "bash");
        assert_eq!(by_sudo(&[bash, (2, 7, 0, "sudo"), (3, 0, 0, "bash")]), yes);
        // `sudo su`, on a terminal of its own.
        let own = [bash, (2, 7, 0, "sudo"), (3, 7, 0, "sudo"), (4, 0, 0, "su")];
        assert_eq!(by_sudo(&[&own[..], &[(5, 0, 0, "bash")]].concat()), yes);
        // `su`, and then sudo as root.
        let su = [bash, (2, 7, 0, "su"), (3, 0, 0, "bash")];
        assert_eq!(by_sudo(&su), no);
        let twice = [(4, 0, 0, "sudo"), (5, 0, 0, "bash")];
        assert_eq!(by_sudo(&[&su[..], &twice].concat()), no);
        // As someone else, who may call a shell anything.
        for name in ["bash", "tool"] {
            let other = [bash, (2, 7, 0, "su"), (3, 8, 8, name), (4, 8, 0, "sudo")];
            assert_eq!(by_sudo(&[&other[..], &[(5, 0, 0, "bash")]].concat()), no);
        }
    }

    /// Linux shows its name as it is, so with a line break in it there is one more line.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_name_can_not_make_up_a_program() {
        use std::process::{Command, Stdio};
        let dir = tempfile::tempdir().unwrap();
        let named = dir.path().join("x\n9999999 (sh");
        std::fs::write(&named, "#!/bin/sh\necho named; read x\n").unwrap();
        let open = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(&named, open).unwrap();
        let mut other = Command::new("script")
            .args(["-qc", "exec \"$NAMED\"", "/dev/null"])
            .env("NAMED", &named)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut said = [0; 5];
        std::io::Read::read_exact(other.stdout.as_mut().unwrap(), &mut said).unwrap();
        let run = Command::new("/bin/sh").args(["-c", LOOK]).output();
        let _ = (other.kill(), other.wait());
        let said = String::from_utf8_lossy(&run.unwrap().stdout).into_owned();
        let mut made_up = said.lines().filter_map(|l| l.split(' ').nth(2));
        assert!(made_up.any(|id| id == "9999999"), "{said}");
        assert!(programs(&said).iter().all(|p| p.id != 9999999));
    }

    /// Through the real `/bin/sh`, whose `echo` may read `\\n` as a line break.
    #[cfg(target_os = "linux")]
    #[test]
    fn an_argument_can_not_make_up_a_line() {
        use std::os::unix::process::CommandExt;
        use std::process::Command;
        let mut sleep = Command::new("sleep");
        let sleep = sleep.arg0("x\\nis /1 0 0 0 S\nis /1 0 0 0 S").arg("9");
        let mut sleep = sleep.spawn().unwrap();
        let run = Command::new("/bin/sh")
            .args(["-c", WHOSE, "sh", &format!("/{}", sleep.id())])
            .output();
        let _ = (sleep.kill(), sleep.wait());
        let said = String::from_utf8(run.unwrap().stdout).unwrap();
        assert_eq!(said.lines().count(), 2, "{said}");
        assert!(
            said.lines()
                .nth(1)
                .unwrap()
                .starts_with(&format!("is /{} ", sleep.id()))
        );
    }

    #[test]
    fn programs_in_a_circle_end() {
        // Each other's parent.
        let circle = "on 10 10 11 10 1 10 5 a\non 11 11 10 11 2 11 6 b\n";
        let circle = super::programs(circle);
        assert!(up_from(&circle, &circle[0], 1).len() <= 4 * DEEPEST);
    }

    #[test]
    fn a_server_that_lies_gets_no_answer_and_wastes_no_time() {
        // Each other's parent, on different terminals.
        let circle = "on 10 10 11 10 1 10 5 a\non 11 11 10 11 2 11 6 b\nmarked 10\n";
        assert_eq!(in_front(&programs(circle), marked(circle).unwrap()), None);
        // The same number twice.
        let twice = "up 80 sshd\non 10 10 80 10 1 11 5 a\non 11 11 10 11 1 11 6 b\n\
            on 12 12 11 12 2 12 7 c\non 11 11 12 11 1 11 6 b\n";
        let programs_twice = programs(twice);
        assert_eq!(programs_twice.len(), 3);
        let first = shell_of(twice, 0, 1).unwrap();
        assert_eq!(in_front(&programs_twice, first).unwrap().name, "c");

        let begin = std::time::Instant::now();
        // A long chain on one terminal, and one where each has a terminal of its own.
        for own in [0, 1] {
            let line = |i: u32| format!("on {0} {0} {i} {0} {1} 9 {i} x\n", i + 1, 1 + own * i);
            let chain: String = (0..100_000).map(line).collect();
            let programs = programs(&chain);
            assert_eq!(programs.len(), MOST);
            let _ = in_front(&programs, 1);
        }
        assert!(begin.elapsed().as_secs() < 5, "{:?}", begin.elapsed());
    }
}
