//! When to ask a host again what runs on it. Reasons to look come in bunches, as someone types, and
//! are collected here, so that a host is asked rarely, about one thing at a time, and left alone
//! for a while when it doesn't answer.

use std::sync::Arc;
use std::time::{Duration, Instant};

use tty_ssh::Connection;

/// Between two looks for sessions.
const SESSIONS: Duration = Duration::from_secs(5);
/// The same in a Proxmox container, where the host starts a program of its own for each.
const INSIDE: Duration = Duration::from_secs(15);
/// The same where no program is installed that keeps some.
const NO_SESSIONS: Duration = Duration::from_secs(60);
/// Between two looks at everything, which costs the host more.
const ALL: Duration = Duration::from_secs(20);
/// Until a program is asked again that refused its list.
const REFUSED: Duration = Duration::from_secs(300);
/// After a look that failed, and twice as long after each one that follows.
const ALONE: Duration = Duration::from_secs(60);
const MOST_DOUBLED: u32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Sessions,
    /// Containers and virtual machines too.
    All,
}

/// Whether there is a list of containers or virtual machines to look at again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lists {
    #[default]
    None,
    Refused,
    Some,
}

#[derive(Default)]
struct Turn {
    /// From when on there is a reason to look, and the last of these reasons.
    wanted: Option<[Instant; 2]>,
    last: Option<Instant>,
}

impl Turn {
    fn want(&mut self, at: Instant) {
        let first = self.wanted.map_or(at, |[first, _]| first);
        self.wanted = Some([first, at]);
    }

    fn due(&self, gap: Duration) -> Option<Instant> {
        let [first, _] = self.wanted?;
        Some(self.last.map_or(first, |last| first.max(last + gap)))
    }

    /// What was typed just now may only show later, and gets a look of its own.
    fn begin(&mut self, now: Instant) {
        let later = self.wanted.map(|[_, last]| last).filter(|at| *at > now);
        self.wanted = later.map(|at| [at, at]);
        self.last = Some(now);
    }
}

#[derive(Default)]
pub struct Pace {
    /// It is for a Proxmox container.
    inside: bool,
    sessions: Turn,
    all: Turn,
    /// Someone signed in or asked, which does not wait.
    asked: Option<Instant>,
    busy: bool,
    alone_until: Option<Instant>,
    fails: u32,
    no_sessions: bool,
    lists: Lists,
    /// The last look that also asked the programs that refuse.
    whole: Option<Instant>,
    /// When the timer that is set goes off.
    pub timer: Option<Instant>,
    /// The connection of a tab that was closed, for one last look.
    pub kept: Option<Arc<Connection>>,
}

impl Pace {
    pub fn new(inside: bool) -> Pace {
        Pace {
            inside,
            ..Pace::default()
        }
    }

    pub fn want(&mut self, at: Instant) {
        self.sessions.want(at);
        if self.lists != Lists::None {
            self.all.want(at);
        }
    }

    /// Looks at everything as soon as the look under way is over.
    pub fn ask(&mut self, now: Instant) {
        self.asked = Some(now);
    }

    pub fn is_wanted(&self) -> bool {
        self.sessions.wanted.is_some()
    }

    /// When the next look is due. Nothing while one is under way.
    pub fn next(&self) -> Option<(Instant, Look)> {
        if self.busy {
            return None;
        }
        if let Some(asked) = self.asked {
            return Some((asked, Look::All));
        }
        let sessions = if self.no_sessions {
            NO_SESSIONS
        } else if self.inside {
            INSIDE
        } else {
            SESSIONS
        };
        let all = match self.lists {
            Lists::Some => ALL,
            _ => REFUSED,
        };
        let all = self.all.due(all).map(|at| (at, Look::All));
        let sessions = self.sessions.due(sessions).map(|at| (at, Look::Sessions));
        let (at, look) = all.into_iter().chain(sessions).min_by_key(|(at, _)| *at)?;
        Some((self.alone_until.map_or(at, |until| at.max(until)), look))
    }

    /// The look to begin now, if one is due, and whether programs that refuse are left out.
    pub fn begin(&mut self, now: Instant) -> Option<(Look, bool)> {
        let (_, look) = self.next().filter(|(at, _)| *at <= now)?;
        self.busy = true;
        self.sessions.begin(now);
        let mut skips = false;
        if look == Look::All {
            self.all.begin(now);
            let asked = self.asked.take().is_some();
            skips = !asked && self.whole.is_some_and(|at| now < at + REFUSED);
            if !skips {
                self.whole = Some(now);
            }
        }
        Some((look, skips))
    }

    /// There is no connection to look through.
    pub fn give_up(&mut self) {
        (self.busy, self.asked) = (false, None);
        (self.sessions.wanted, self.all.wanted) = (None, None);
    }

    pub fn failed(&mut self, now: Instant) {
        self.busy = false;
        self.alone_until = Some(now + ALONE * 2_u32.pow(self.fails.min(MOST_DOUBLED)));
        self.fails += 1;
    }

    pub fn saw_sessions(&mut self, has_program: bool) {
        self.worked();
        self.no_sessions = !has_program;
    }

    pub fn saw_all(&mut self, lists: Lists) {
        self.worked();
        self.no_sessions = false;
        self.lists = lists;
    }

    /// Root has a list, beside the user's.
    pub fn saw_root(&mut self) {
        self.lists = Lists::Some;
    }

    fn worked(&mut self) {
        (self.busy, self.alone_until, self.fails) = (false, None, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(n: f32) -> Duration {
        Duration::from_secs_f32(n)
    }

    /// Someone types a line every `every` seconds for a minute. When it was looked, and at what.
    fn typing(pace: &mut Pace, every: f32) -> Vec<(f32, Look)> {
        let begin = Instant::now();
        let mut looks = Vec::new();
        let mut line = 0.0;
        for tenth in 0..700 {
            let at = tenth as f32 / 10.0;
            let now = begin + secs(at);
            if at >= line && at < 60.0 {
                pace.want(now + secs(1.5));
                line += every;
            }
            if let Some((look, _)) = pace.begin(now) {
                looks.push((at, look));
                match look {
                    Look::Sessions => pace.saw_sessions(true),
                    Look::All => pace.saw_all(pace.lists),
                }
            }
        }
        looks
    }

    fn gaps(looks: &[(f32, Look)], of: Option<Look>) -> f32 {
        let at: Vec<f32> = looks
            .iter()
            .filter(|(_, look)| of.is_none_or(|of| of == *look))
            .map(|(at, _)| *at)
            .collect();
        let gaps = at.windows(2).map(|two| two[1] - two[0]);
        gaps.fold(f32::MAX, f32::min)
    }

    #[test]
    fn typing_many_lines_asks_rarely_and_the_last_line_counts() {
        let looks = typing(&mut Pace::default(), 0.3);
        assert!((10..=14).contains(&looks.len()), "{looks:?}");
        assert!(gaps(&looks, None) > 4.9);
        assert!(looks.iter().all(|(_, look)| *look == Look::Sessions));
        assert!(looks.last().unwrap().0 >= 61.0, "{looks:?}");
        // A single line is looked after soon, and only once.
        let looks = typing(&mut Pace::default(), 100.0);
        assert_eq!(looks.len(), 1);
        assert!(looks[0].0 < 1.7);
    }

    #[test]
    fn everything_is_looked_at_less_often() {
        let mut pace = Pace {
            lists: Lists::Some,
            ..Pace::default()
        };
        let looks = typing(&mut pace, 0.3);
        assert!(gaps(&looks, Some(Look::All)) > 19.9, "{looks:?}");
        let all = looks.iter().filter(|(_, l)| *l == Look::All).count();
        assert!((3..=4).contains(&all), "{looks:?}");
        assert!(gaps(&looks, None) > 0.9);
        let mut refused = Pace {
            lists: Lists::Refused,
            ..Pace::default()
        };
        let looks = typing(&mut refused, 1.0);
        let all = looks.iter().filter(|(_, l)| *l == Look::All).count();
        assert_eq!(all, 1);
    }

    #[test]
    fn a_host_that_fails_is_left_alone_longer_each_time() {
        let mut now = Instant::now();
        let mut pace = Pace::default();
        for minutes in [1, 2, 4, 8, 16, 16] {
            pace.want(now);
            assert!(pace.begin(now).is_some());
            pace.failed(now);
            pace.want(now);
            let (at, _) = pace.next().unwrap();
            assert_eq!(at, now + Duration::from_secs(60 * minutes));
            now = at;
        }
        pace.want(now);
        pace.begin(now).unwrap();
        pace.failed(now);
        // Asked for, it does not wait.
        pace.ask(now);
        assert_eq!(pace.begin(now), Some((Look::All, false)));
    }

    #[test]
    fn one_look_at_a_time_and_programs_that_refuse_are_skipped() {
        let now = Instant::now();
        let mut pace = Pace::default();
        pace.ask(now);
        assert_eq!(pace.begin(now), Some((Look::All, false)));
        pace.want(now + secs(1.0));
        pace.ask(now);
        assert_eq!(pace.begin(now + secs(2.0)), None);
        pace.saw_all(Lists::Some);
        assert_eq!(pace.begin(now + secs(2.0)), Some((Look::All, false)));
        pace.saw_all(Lists::Some);
        pace.want(now + secs(3.0));
        let look = |pace: &mut Pace, at: f32| pace.begin(now + secs(at));
        assert_eq!(look(&mut pace, 3.0), None);
        assert_eq!(look(&mut pace, 7.1), Some((Look::Sessions, false)));
        pace.saw_sessions(true);
        assert_eq!(look(&mut pace, 22.1), Some((Look::All, true)));
        pace.saw_all(Lists::Some);
        pace.want(now + secs(303.0));
        assert_eq!(look(&mut pace, 303.0), Some((Look::All, false)));
    }
}
