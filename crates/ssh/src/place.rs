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
/// front on it, start, and then the name.
const LOOK: &str = r#"p=$PPID
while [ "${p:-0}" -gt 1 ] && read -r l < "/proc/$p/stat"; do
  n=${l#*(}; echo "up $p ${n%)*}"
  l=${l##*) }; l=${l#* }; p=${l%% *}
done 2>/dev/null
n='([-0-9]+) '
cat /proc/[0-9]*/stat 2>/dev/null |
  sed -nE "s/^([0-9]+) \((.*)\) [A-Za-z] $n$n[-0-9]+ $n$n([-0-9]+ ){13}$n.*/on \1 \3 \4 \5 \6 \8 \2/p" |
  grep -v '^on [0-9]* [0-9]* [0-9]* 0 '
[ -n "$1" ] && grep -lF -- "${1#/}" /proc/[0-9]*/environ 2>/dev/null | sed 's|[^0-9]||g; s/^/marked /'
exit 0"#;
/// Programs on terminals that are looked at. No server that is in use has more.
const MOST: usize = 20_000;
/// Terminals inside each other.
const DEEPEST: usize = 16;
const WHERE: &str = "readlink \"/proc${1}/cwd\"";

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

/// Finds the folder of one terminal, as often as asked.
pub struct Finder {
    shell: ShellWay,
    terminal: Terminal,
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
    pub(crate) fn new(shell: ShellWay, terminal: Terminal) -> Finder {
        Finder { shell, terminal }
    }

    /// Looks again. `None` when this can't be told.
    pub async fn find(&self) -> Result<Option<InFront>, Error> {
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
        let Some(front) = first.and_then(|first| in_front(&programs, first)) else {
            return Ok(None);
        };
        // Windows of these are on terminals of their own, below a server that is not below us.
        if ["tmux", "screen", "zellij"]
            .iter()
            .any(|m| front.name.starts_with(m))
        {
            return Ok(None);
        }
        let program = RemotePath(format!("/{}", front.id).into_bytes());
        let folder = self.shell.ask(WHERE, &[&program]).await.ok();
        let folder = folder.map(|mut path| {
            if path.last() == Some(&b'\n') {
                path.pop();
            }
            RemotePath(path)
        });
        Ok(Some(InFront {
            program: front.name.clone(),
            link: RemotePath(format!("/proc/{}/cwd", front.id).into_bytes()),
            folder: folder.filter(|f| f.0.starts_with(b"/")),
        }))
    }
}

/// Reads the list. It is the server's word, so it may be endless, or make no sense.
fn programs(said: &str) -> Vec<Program> {
    let read = |line: &str| {
        let mut parts = line.strip_prefix("on ")?.splitn(7, ' ');
        let mut next = || parts.next();
        Some(Program {
            id: next()?.parse().ok()?,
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
        on 100 80 100 34817 130 5000 bash\n\
        on 130 100 130 34817 130 6000 less\n\
        on 131 100 131 34817 130 5500 sleep\n\
        on 200 80 200 34818 200 7000 pct\n\
        on 201 200 200 34818 200 7001 lxc-attach\n\
        on 202 201 202 34817 210 7002 su\n\
        on 203 202 203 34817 210 7003 bash\n\
        on 210 203 210 34817 210 7004 vim (x) y\n\
        on 300 77 300 34820 300 10 bash\n";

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
        assert_eq!(shell_of("on 1 0 1 5 1 1 sh\n", 0, 1), None);
        let said = format!("{HOST}marked 210\nmarked 203\nmarked 9\n");
        assert_eq!(marked(&said), Some(203));
    }

    #[test]
    fn a_shell_from_su_counts_and_not_su() {
        let said = "on 5 0 5 9 5 1 su\non 6 5 5 9 5 1 sh\n";
        assert_eq!(in_front(&programs(said), 5).unwrap().name, "sh");
        let loops = "on 5 6 5 9 5 1 a\non 6 5 5 9 5 1 b\n";
        assert!(in_front(&programs(loops), 5).is_some());
    }

    #[test]
    fn a_server_that_lies_gets_no_answer_and_wastes_no_time() {
        // Each other's parent, on different terminals.
        let circle = "on 10 11 10 1 10 5 a\non 11 10 11 2 11 6 b\nmarked 10\n";
        assert_eq!(in_front(&programs(circle), marked(circle).unwrap()), None);
        // The same number twice.
        let twice = "up 80 sshd\non 10 80 10 1 11 5 a\non 11 10 11 1 11 6 b\n\
            on 12 11 12 2 12 7 c\non 11 12 11 1 11 6 b\n";
        let programs_twice = programs(twice);
        assert_eq!(programs_twice.len(), 3);
        let first = shell_of(twice, 0, 1).unwrap();
        assert_eq!(in_front(&programs_twice, first).unwrap().name, "c");

        let begin = std::time::Instant::now();
        // A long chain on one terminal, and one where each has a terminal of its own.
        for own in [0, 1] {
            let line = |i: u32| format!("on {} {i} {} {} 9 {i} x\n", i + 1, i + 1, 1 + own * i);
            let chain: String = (0..100_000).map(line).collect();
            let programs = programs(&chain);
            assert_eq!(programs.len(), MOST);
            let _ = in_front(&programs, 1);
        }
        assert!(begin.elapsed().as_secs() < 5, "{:?}", begin.elapsed());
    }
}
