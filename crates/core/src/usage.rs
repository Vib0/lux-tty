//! How busy a Linux machine is, and how full its disks are.
//!
//! [`WATCH`] stays open on the machine and answers each line it is sent. It only reads, and it
//! ends with its input, so nothing is left behind there. What it says is someone else's text.

use std::collections::VecDeque;
use std::time::Instant;

use crate::clean;

/// Run by `/bin/sh`. It answers [`ASK_USAGE`] and [`ASK_DISKS`], and ends each answer with
/// [`ANSWERED`].
///
/// A network disk whose server is gone keeps `df` waiting for good, so it gets a few seconds.
/// After that only the machine's own disks are looked at.
pub const WATCH: &str = r#"LC_ALL=C; PATH="$PATH:/usr/bin:/bin:/usr/sbin:/sbin"; export LC_ALL PATH
exec 2>/dev/null
far=
command -v timeout >/dev/null && far=1
disks() {
  if [ "$far" ]; then
    timeout -s KILL 4 df -PTk
    [ $? -ge 124 ] || return
    far=
    echo ==disks
  fi
  df -lPTk || df -PTk
}
while read -r ask; do
  echo ==cpu; read -r line </proc/stat && echo "$line"
  echo ==memory; cat /proc/meminfo
  echo ==load; cat /proc/loadavg
  echo ==up; cat /proc/uptime
  echo ==net; cat /proc/net/dev
  if [ "$ask" = disks ]; then
    echo ==cores; grep -c ^processor /proc/cpuinfo
    echo ==disks; disks
    if [ "$far" ]; then echo ==files; timeout -s KILL 4 df -Pi; fi
  fi
  echo ==done
done"#;
pub const ASK_USAGE: &str = "usage\n";
pub const ASK_DISKS: &str = "disks\n";
pub const ANSWERED: &str = "==done\n";

/// How many readings of the processor are kept.
pub const HISTORY: usize = 24;
/// More than anyone reads through.
const MOST_DISKS: usize = 100;

/// From here on something is nearly full, and from here on it is about to be.
pub const HIGH: f32 = 0.8;
pub const FULL: f32 = 0.9;

/// Part of a whole, in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Share {
    pub used: u64,
    pub total: u64,
}

impl Share {
    pub fn part(self) -> f32 {
        if self.total == 0 {
            return 0.0;
        }
        (self.used as f64 / self.total as f64).clamp(0.0, 1.0) as f32
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Disk {
    /// Where it is in the file system.
    pub at: String,
    pub device: String,
    /// `ext4`
    pub kind: String,
    pub size: u64,
    pub used: u64,
    /// What is left for a user who is not root.
    pub free: u64,
    /// How many of the files it can hold are taken, when it has such a limit.
    pub files: Option<f32>,
}

impl Disk {
    /// How full it is, as `df` counts: room kept for root is not free.
    pub fn part(&self) -> f32 {
        let total = self.used.saturating_add(self.free);
        Share {
            used: self.used,
            total,
        }
        .part()
    }

    /// The fuller of its space and its files.
    pub fn worst(&self) -> f32 {
        self.part().max(self.files.unwrap_or(0.0))
    }
}

/// Counters that only grow. What matters is how much they did since the last time.
#[derive(Clone, Copy, Debug)]
struct Counts {
    at: Instant,
    busy: u64,
    ticks: u64,
    down: u64,
    up: u64,
}

/// What is known about one machine, reading by reading.
#[derive(Clone, Debug, Default)]
pub struct Usage {
    last: Option<Counts>,
    /// How busy the processor was, from 0 to 1, the newest last.
    pub cpu: VecDeque<f32>,
    pub cores: u32,
    pub memory: Share,
    pub swap: Share,
    pub load: [f32; 3],
    /// Seconds since it started.
    pub up: u64,
    /// Bytes per second that came in and went out.
    pub net: Option<[f64; 2]>,
    pub disks: Vec<Disk>,
}

impl Usage {
    /// Takes in one answer, which came at `at`. False when it is not from a Linux machine.
    pub fn read(&mut self, answer: &str, at: Instant) -> bool {
        let (mut ticks, mut net) = (None, [0, 0]);
        let mut memory = false;
        for part in answer.split("\n==").map(|p| p.trim_start_matches("==")) {
            let (name, body) = part.split_once('\n').unwrap_or((part, ""));
            match name {
                "cpu" => ticks = processor(body),
                "memory" => memory = self.read_memory(body),
                "load" => {
                    let mut numbers = body.split_whitespace().filter_map(|n| n.parse().ok());
                    self.load = std::array::from_fn(|_| numbers.next().unwrap_or(0.0));
                }
                "up" => {
                    let seconds = body.split(['.', ' ']).next();
                    self.up = seconds.and_then(|s| s.parse().ok()).unwrap_or(0);
                }
                "net" => net = network(body),
                "cores" => self.cores = body.trim().parse().unwrap_or(0),
                // Twice when the first try did not come to an end.
                "disks" => self.disks = disks(body),
                "files" => self.read_files(body),
                _ => {}
            }
        }
        let Some([busy, ticks]) = ticks.filter(|_| memory) else {
            return false;
        };
        let now = Counts {
            at,
            busy,
            ticks,
            down: net[0],
            up: net[1],
        };
        if let Some(last) = self.last.replace(now) {
            self.compare(last, now);
        }
        true
    }

    /// Lets go of the counters after a pause, so that it is not taken for one long moment.
    pub fn pause(&mut self) {
        self.last = None;
    }

    fn compare(&mut self, last: Counts, now: Counts) {
        // In a container that was started again they begin at nothing.
        let grown = |now: u64, last: u64| now.saturating_sub(last) as f64;
        let ticks = grown(now.ticks, last.ticks);
        if ticks > 0.0 {
            let busy = grown(now.busy, last.busy) / ticks;
            self.cpu.push_back(busy.clamp(0.0, 1.0) as f32);
            while self.cpu.len() > HISTORY {
                self.cpu.pop_front();
            }
        }
        let seconds = now.at.duration_since(last.at).as_secs_f64();
        if seconds > 0.0 {
            let rate = |now, last| grown(now, last) / seconds;
            self.net = Some([rate(now.down, last.down), rate(now.up, last.up)]);
        }
    }

    fn read_memory(&mut self, body: &str) -> bool {
        let find = |name: &str| {
            let line = body.lines().find_map(|l| l.strip_prefix(name))?;
            let number = line.strip_prefix(':')?.split_whitespace().next()?;
            number.parse::<u64>().ok()?.checked_mul(1024)
        };
        let Some(total) = find("MemTotal").filter(|t| *t > 0) else {
            return false;
        };
        // Kernels before 3.14 don't say what is available.
        let guess = || {
            let parts = ["MemFree", "Buffers", "Cached"].map(|n| find(n).unwrap_or(0));
            parts.iter().fold(0u64, |sum, n| sum.saturating_add(*n))
        };
        let free = find("MemAvailable").unwrap_or_else(guess);
        self.memory = Share {
            used: total.saturating_sub(free),
            total,
        };
        let swap = find("SwapTotal").unwrap_or(0);
        self.swap = Share {
            used: swap.saturating_sub(find("SwapFree").unwrap_or(0)),
            total: swap,
        };
        true
    }

    fn read_files(&mut self, body: &str) {
        for line in body.lines().skip(1) {
            let Some((parts, at)) = columns::<5>(line) else {
                continue;
            };
            let part = parts[4].strip_suffix('%').and_then(|p| p.parse().ok());
            let at = clean(at);
            if let Some(disk) = self.disks.iter_mut().find(|d| d.at == at) {
                disk.files = part.map(|p: f32| p / 100.0);
            }
        }
    }

    /// The disk to worry about: the fullest one.
    pub fn fullest(&self) -> Option<&Disk> {
        let mut disks = self.disks.iter();
        let first = disks.next()?;
        Some(disks.fold(first, |a, b| if b.worst() > a.worst() { b } else { a }))
    }

    pub fn root(&self) -> Option<&Disk> {
        self.disks.iter().find(|d| d.at == "/")
    }
}

/// Ticks spent working, and all of them: `cpu user nice system idle iowait irq softirq steal …`.
fn processor(line: &str) -> Option<[u64; 2]> {
    let mut parts = line.split_whitespace();
    if parts.next() != Some("cpu") {
        return None;
    }
    // Time of guests, which would follow, is part of user already.
    let ticks: Vec<u64> = parts.take(8).map_while(|t| t.parse().ok()).collect();
    if ticks.len() < 4 {
        return None;
    }
    let sum = |ticks: &[u64]| ticks.iter().fold(0u64, |a, b| a.saturating_add(*b));
    let idle = sum(&ticks[3..ticks.len().min(5)]);
    let all = sum(&ticks);
    Some([all.saturating_sub(idle), all])
}

/// Bytes that came in and went out. A bridge or a container's cable carries what a real card
/// carries too, so those only count where there is no card.
fn network(body: &str) -> [u64; 2] {
    let mut cards = [0u64; 2];
    let mut others = [0u64; 2];
    let mut has_card = false;
    for line in body.lines() {
        let Some((name, numbers)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim();
        let numbers: Vec<u64> = numbers
            .split_whitespace()
            .map_while(|n| n.parse().ok())
            .collect();
        let (Some(down), Some(up)) = (numbers.first(), numbers.get(8)) else {
            continue;
        };
        // `eth0.12` is a part of `eth0`.
        let card = ["en", "eth", "wl", "ww", "ib", "venet"];
        let card = card.iter().any(|c| name.starts_with(c)) && !name.contains('.');
        let sum = match (name, card) {
            ("lo", _) => continue,
            (_, true) => &mut cards,
            _ => &mut others,
        };
        has_card |= card;
        *sum = [sum[0].saturating_add(*down), sum[1].saturating_add(*up)];
    }
    if has_card { cards } else { others }
}

/// The first `N` words of a line, and the rest, which may have spaces.
fn columns<const N: usize>(line: &str) -> Option<([&str; N], &str)> {
    let mut rest = line.trim();
    let mut out = [""; N];
    for word in &mut out {
        let (first, after) = rest.split_once(char::is_whitespace)?;
        (*word, rest) = (first, after.trim_start());
    }
    (!rest.is_empty()).then_some((out, rest))
}

fn disks(body: &str) -> Vec<Disk> {
    let mut out: Vec<Disk> = Vec::new();
    for line in body.lines().skip(1) {
        let Some(([device, kind, size, used, free, _], at)) = columns::<6>(line) else {
            continue;
        };
        let number = |n: &str| n.parse::<u64>().ok()?.checked_mul(1024);
        let (Some(size), Some(used), Some(free)) = (number(size), number(used), number(free))
        else {
            continue;
        };
        // Not on a disk, or a picture of one that is always full.
        let made_up = [
            "tmpfs",
            "devtmpfs",
            "ramfs",
            "squashfs",
            "iso9660",
            "efivarfs",
            "fuse.lxcfs",
            "fuse.snapfuse",
            "fuse.portal",
            "erofs",
        ];
        // Containers live on an overlay, which on their host is one more view of its disk.
        let double = kind == "overlay" && at != "/";
        if size == 0 || made_up.contains(&kind) || double {
            continue;
        }
        let disk = Disk {
            at: clean(at),
            device: clean(device),
            kind: clean(kind),
            size,
            used,
            free,
            files: None,
        };
        // The same disk shown in several places counts once, at the shortest.
        match out.iter().position(|d| d.device == disk.device) {
            Some(known) if disk.at.len() < out[known].at.len() => out[known] = disk,
            Some(_) => {}
            None if out.len() < MOST_DISKS => out.push(disk),
            None => {}
        }
    }
    out.sort_by(|a, b| a.at.cmp(&b.at));
    out
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    const FIRST: &str = "==cpu
cpu  100 0 100 700 100 0 0 0 0 0
==memory
MemTotal:        8000 kB
MemFree:         1000 kB
MemAvailable:    6000 kB
SwapTotal:       2000 kB
SwapFree:        1500 kB
==load
0.52 0.40 0.31 2/512 12345
==up
93784.12 180000.00
==net
Inter-|   Receive                                                |  Transmit
 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs
    lo: 9999 1 0 0 0 0 0 0 9999 1 0 0 0 0 0 0
  eth0: 1000 1 0 0 0 0 0 0 500 1 0 0 0 0 0 0
eth0.7: 1000 1 0 0 0 0 0 0 500 1 0 0 0 0 0 0
 vmbr0: 1000 1 0 0 0 0 0 0 500 1 0 0 0 0 0 0
==cores
4
==disks
Filesystem     Type     1024-blocks   Used Available Capacity Mounted on
udev           devtmpfs     4000000      0   4000000       0% /dev
/dev/sda1      ext4         1000000 450000    450000      50% /
/dev/sda1      ext4         1000000 450000    450000      50% /var/lib/there
/dev/sdb1      xfs          2000000 1900000   100000      95% /srv/my data
overlay        overlay      1000000 450000    450000      50% /var/lib/docker/overlay2/x/merged
==files
Filesystem     Inodes IUsed IFree IUse% Mounted on
/dev/sda1       65536 60000  5536   92% /
/dev/sdb1           0     0     0     - /srv/my data
==done
";

    #[test]
    fn a_machine_is_read() {
        let start = Instant::now();
        let mut usage = Usage::default();
        assert!(usage.read(FIRST, start));
        assert!(usage.cpu.is_empty() && usage.net.is_none());
        assert_eq!(usage.memory.part(), 0.25);
        assert_eq!(usage.swap.part(), 0.25);
        assert_eq!(usage.load, [0.52, 0.40, 0.31]);
        assert_eq!((usage.up, usage.cores), (93784, 4));
        let at: Vec<_> = usage.disks.iter().map(|d| d.at.as_str()).collect();
        assert_eq!(at, ["/", "/srv/my data"]);
        assert_eq!(usage.disks[0].part(), 0.5);
        assert_eq!(usage.disks[0].files, Some(0.92));
        assert_eq!(usage.disks[1].files, None);
        assert_eq!(usage.fullest().unwrap().at, "/srv/my data");

        let second = "==cpu\ncpu  130 0 120 740 110 0 0 0 0 0\n==memory\nMemTotal: 8000 kB\n\
                      ==net\n eth0: 5000 1 0 0 0 0 0 0 1500 1 0 0 0 0 0 0\n==done\n";
        assert!(usage.read(second, start + Duration::from_secs(2)));
        assert_eq!(usage.cpu, [0.5]);
        assert_eq!(usage.net, Some([2000.0, 500.0]));
        assert_eq!(usage.disks.len(), 2, "they stay until the next look");
    }

    #[test]
    fn counters_that_start_over_are_no_news() {
        let start = Instant::now();
        let mut usage = Usage::default();
        usage.read(FIRST, start);
        let less = "==cpu\ncpu 1 0 1 7 0 0 0 0\n==memory\nMemTotal: 8000 kB\n==net\n";
        assert!(usage.read(less, start + Duration::from_secs(1)));
        assert!(usage.cpu.is_empty());
        assert_eq!(usage.net, Some([0.0, 0.0]));
    }

    #[test]
    fn a_try_that_was_cut_off_gives_way_to_the_next() {
        let head = "Filesystem Type 1024-blocks Used Available Capacity Mounted on";
        let text = format!(
            "==cpu\ncpu 1 0 1 7\n==memory\nMemTotal: 8 kB\n==disks\n{head}\n/dev/a ext4 10 1 9 10% /\n\
             /dev/b ext4 10 1\n==disks\n{head}\n/dev/a ext4 10 1 9 10% /\n/dev/b ext4 10 1 9 10% /b\n==done\n"
        );
        let mut usage = Usage::default();
        assert!(usage.read(&text, Instant::now()));
        assert_eq!(usage.disks.len(), 2);
    }

    #[test]
    fn anything_else_is_refused() {
        let now = Instant::now();
        for text in [
            "",
            "==done",
            "'/bin/sh' is not recognized",
            "==cpu\n==memory\n==done\n",
        ] {
            assert!(!Usage::default().read(text, now), "{text}");
        }
        let huge = format!(
            "==cpu\ncpu {0} {0} {0} {0}\n==memory\nMemTotal: {0} kB\n",
            u64::MAX
        );
        assert!(!Usage::default().read(&huge, now));
    }
}
