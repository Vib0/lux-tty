//! Vim's keys for the editor: the ones hands know, not all there are.
//!
//! In insert mode the text field works as always. In every other mode each key comes here.

use std::ops::Range;
use tty_lang::tf;

use regex::RegexBuilder;
use rune::TextEdit;

/// More than this many times nobody wants anything.
const MOST: usize = 100_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Normal,
    Insert,
    Visual,
    /// Whole lines.
    Lines,
}

/// What the editor has to do after a key.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Nothing more.
    Done,
    Save,
    SaveAndClose,
    Close,
    /// Without saving.
    Drop,
    /// Yanked text, for the clipboard.
    Copy(String),
    /// Puts the clipboard after the caret, or before it.
    Paste {
        after: bool,
    },
    Say(String),
    Find,
    FindNext,
    Replace,
    /// Not a key of Vim's.
    Other,
}

/// A key as the editor modes see it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stroke {
    Char(char),
    Ctrl(char),
    Alt(char),
    Escape,
    Enter,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
}

#[derive(Default)]
pub struct Vim {
    pub mode: Mode,
    /// Keys of a command that is not complete.
    pending: Vec<char>,
    /// The line being typed at the bottom, with the `:`, `/` or `?` it began with.
    pub line: Option<String>,
    register: Register,
    /// Where a selection began and where it is now. Both ends belong to it.
    from: usize,
    at: usize,
    /// The column that up and down try to keep.
    want: Option<usize>,
    /// The keys of the last change, and what was typed after them.
    last: (Vec<char>, String),
    /// The change being made, until insert mode ends.
    current: Vec<char>,
    /// Where typing began, how long the text was, and how many steps there were to undo.
    began: (usize, usize, usize),
    /// Steps that undo as one: how many there were after them, and how many they are.
    joined: Vec<(usize, usize)>,
    undone: Vec<(usize, usize)>,
    /// The last `f`, `t`, `F` or `T`.
    find: Option<(char, char)>,
    /// The last search, and whether it went forward.
    search: Option<(String, bool)>,
}

#[derive(Clone, Default)]
struct Register {
    text: String,
    lines: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Reach {
    /// Up to the target, without it.
    Before,
    /// With the target.
    With,
    /// Whole lines.
    Lines,
}

enum Motion {
    /// More keys are needed.
    Wait,
    /// No such motion, or nowhere to go.
    Nowhere,
    To(usize, Reach),
}

enum Step {
    Wait,
    Done(Effect),
}

const NOTHING: Step = Step::Done(Effect::Done);

// Places in the text. All are byte offsets at the start of a character.

fn next(t: &str, i: usize) -> usize {
    t[i..].chars().next().map_or(i, |c| i + c.len_utf8())
}

fn prev(t: &str, i: usize) -> usize {
    t[..i].chars().next_back().map_or(i, |c| i - c.len_utf8())
}

fn char_at(t: &str, i: usize) -> Option<char> {
    t[i..].chars().next()
}

fn line_start(t: &str, i: usize) -> usize {
    t[..i].rfind('\n').map_or(0, |n| n + 1)
}

fn line_end(t: &str, i: usize) -> usize {
    t[i..].find('\n').map_or(t.len(), |n| i + n)
}

fn first_letter(t: &str, i: usize) -> usize {
    let start = line_start(t, i);
    let line = &t[start..line_end(t, i)];
    start + line.len() - line.trim_start_matches([' ', '\t']).len()
}

/// The start of a line by number, counted from 0. Past the end it is the last one.
fn line_at(t: &str, number: usize) -> usize {
    let mut start = 0;
    for _ in 0..number {
        let end = line_end(t, start);
        // The line end of the last line does not begin another one.
        if end + 1 >= t.len() {
            break;
        }
        start = end + 1;
    }
    start
}

fn last_line(t: &str) -> usize {
    line_start(t, t.strip_suffix('\n').unwrap_or(t).len())
}

/// 0 for space, 1 for a word, 2 for signs. With `big`, only space is told apart.
fn class(c: char, big: bool) -> u8 {
    match c {
        c if c.is_whitespace() => 0,
        c if big || c.is_alphanumeric() || c == '_' => 1,
        _ => 2,
    }
}

fn word_forward(t: &str, mut i: usize, big: bool) -> usize {
    let Some(c) = char_at(t, i) else { return i };
    let here = class(c, big);
    while here != 0 && char_at(t, i).is_some_and(|c| class(c, big) == here) {
        i = next(t, i);
    }
    while let Some(c) = char_at(t, i).filter(|c| c.is_whitespace()) {
        // An empty line counts as a word.
        if c == '\n' && t[next(t, i)..].starts_with('\n') {
            return next(t, i);
        }
        i = next(t, i);
    }
    i
}

fn word_back(t: &str, mut i: usize, big: bool) -> usize {
    i = prev(t, i);
    while i > 0 && char_at(t, i).is_some_and(char::is_whitespace) {
        i = prev(t, i);
    }
    let Some(here) = char_at(t, i).map(|c| class(c, big)) else {
        return i;
    };
    while i > 0 && char_at(t, prev(t, i)).is_some_and(|c| class(c, big) == here) {
        i = prev(t, i);
    }
    i
}

fn word_end(t: &str, mut i: usize, big: bool) -> usize {
    i = next(t, i);
    while char_at(t, i).is_some_and(char::is_whitespace) {
        i = next(t, i);
    }
    let Some(here) = char_at(t, i).map(|c| class(c, big)) else {
        return prev(t, t.len());
    };
    while char_at(t, next(t, i)).is_some_and(|c| class(c, big) == here) {
        i = next(t, i);
    }
    i
}

fn bracket_match(t: &str, at: usize) -> Option<usize> {
    let end = line_end(t, at);
    let (from, open) = t[at..end]
        .char_indices()
        .find(|(_, c)| "()[]{}".contains(*c))
        .map(|(n, c)| (at + n, c))?;
    let pair = |c: char| "()[]{}".find(c).map(|n| (n / 2, n % 2 == 0));
    let (kind, forward) = pair(open)?;
    let mut depth = 0;
    let mut check = |(i, c): (usize, char)| {
        let (other, opens) = pair(c)?;
        if other == kind {
            depth += if opens == forward { 1 } else { -1 };
        }
        (depth == 0).then_some(i)
    };
    match forward {
        true => t[from..]
            .char_indices()
            .map(|(n, c)| (from + n, c))
            .find_map(&mut check),
        false => t[..next(t, from)].char_indices().rev().find_map(&mut check),
    }
}

/// What `i` or `a` with a letter stands for around a place.
fn object(t: &str, at: usize, around: bool, what: char) -> Option<Range<usize>> {
    match what {
        'w' | 'W' => {
            let big = what == 'W';
            let (from, to) = (line_start(t, at), line_end(t, at));
            let here = class(char_at(t, at).filter(|c| *c != '\n')?, big);
            let same = |c: char, kind: u8| class(c, big) == kind;
            let back = t[from..at].chars().rev().take_while(|c| same(*c, here));
            let mut start = at - back.map(char::len_utf8).sum::<usize>();
            let run = |i: usize, kind: u8| {
                let run = t[i..to].chars().take_while(|c| same(*c, kind));
                i + run.map(char::len_utf8).sum::<usize>()
            };
            let mut end = run(at, here);
            if around {
                let more = match here {
                    0 => char_at(t, end)
                        .filter(|_| end < to)
                        .map_or(end, |c| run(end, class(c, big))),
                    _ => run(end, 0),
                };
                if more == end {
                    let space = t[from..start].chars().rev().take_while(|c| same(*c, 0));
                    start -= space.map(char::len_utf8).sum::<usize>();
                }
                end = more;
            }
            Some(start..end)
        }
        '"' | '\'' | '`' => {
            let (from, to) = (line_start(t, at), line_end(t, at));
            let marks: Vec<usize> = t[from..to]
                .match_indices(what)
                .map(|(n, _)| from + n)
                .collect();
            let pairs = marks.as_chunks::<2>().0.iter().map(|[a, b]| (*a, *b));
            let (a, b) = pairs.clone().find(|(_, b)| *b >= at)?;
            Some(if around { a..b + 1 } else { a + 1..b })
        }
        '(' | ')' | 'b' | '[' | ']' | '{' | '}' | 'B' | '<' | '>' => {
            let (open, close) = match what {
                '(' | ')' | 'b' => ('(', ')'),
                '[' | ']' => ('[', ']'),
                '<' | '>' => ('<', '>'),
                _ => ('{', '}'),
            };
            let mut depth = 0;
            let start = t[..at].char_indices().rev().find_map(|(i, c)| {
                depth += i32::from(c == close) - i32::from(c == open);
                (depth < 0).then_some(i)
            });
            let start = match char_at(t, at) {
                Some(c) if c == open => at,
                _ => start?,
            };
            depth = 0;
            let end = t[start..].char_indices().find_map(|(n, c)| {
                depth += i32::from(c == open) - i32::from(c == close);
                (depth == 0).then_some(start + n)
            })?;
            Some(if around {
                start..end + 1
            } else {
                start + 1..end
            })
        }
        'p' => {
            let empty = |i: usize| t[line_start(t, i)..line_end(t, i)].trim().is_empty();
            let kind = empty(at);
            let mut start = line_start(t, at);
            while start > 0 && empty(start - 1) == kind {
                start = line_start(t, start - 1);
            }
            let mut end = line_end(t, at);
            let grow = |mut end: usize, kind: bool| {
                while end + 1 < t.len() && empty(end + 1) == kind {
                    end = line_end(t, end + 1);
                }
                end
            };
            end = grow(end, kind);
            if around {
                end = grow(end, !kind);
            }
            Some(start..(end + 1).min(t.len()))
        }
        _ => None,
    }
}

fn swap_case(text: &str) -> String {
    let swap = |c: char| match c.is_uppercase() {
        true => c.to_lowercase().collect::<String>(),
        false => c.to_uppercase().collect(),
    };
    text.chars().map(swap).collect()
}

fn replace(e: &mut TextEdit, range: Range<usize>, with: &str) {
    e.set_selection(range.start, range.end);
    e.insert(with);
}

impl Vim {
    /// What is shown at the bottom on the left.
    pub fn status(&self) -> String {
        if let Some(line) = &self.line {
            return line.clone();
        }
        let mode = match self.mode {
            Mode::Normal => "",
            Mode::Insert => "INSERT",
            Mode::Visual => "VISUAL",
            Mode::Lines => "VISUAL LINE",
        };
        let pending: String = self.pending.iter().collect();
        format!("{mode} {pending}").trim().to_owned()
    }

    /// A key went down. `page` is the height of the view in lines, `indent` one step inwards.
    pub fn stroke(
        &mut self,
        stroke: Stroke,
        e: &mut TextEdit,
        page: usize,
        indent: &str,
    ) -> Effect {
        if self.line.is_some() {
            return self.line_key(stroke, e);
        }
        let stroke = match stroke {
            Stroke::Ctrl('c' | '[') => Stroke::Escape,
            other => other,
        };
        if self.mode == Mode::Insert {
            return self.insert_key(stroke, e);
        }
        // Selected with the mouse, or by a search in the find bar.
        let (a, b) = e.range();
        if self.mode == Mode::Normal && a < b {
            self.mode = Mode::Visual;
            (self.from, self.at) = (a, prev(&e.text, b));
        }
        let c = match stroke {
            Stroke::Escape => {
                self.pending.clear();
                self.end_selection(e);
                return Effect::Done;
            }
            Stroke::Char(c) => c,
            Stroke::Alt(_) => return Effect::Other,
            Stroke::Ctrl('v') => return Effect::Paste { after: false },
            Stroke::Ctrl(c) => {
                self.pending.clear();
                return self.control(c, e, page);
            }
            Stroke::Enter => '\n',
            Stroke::Backspace | Stroke::Left => 'h',
            Stroke::Delete => 'x',
            Stroke::Right => 'l',
            Stroke::Up => 'k',
            Stroke::Down => 'j',
            Stroke::Home => '0',
            Stroke::End => '$',
            Stroke::PageUp => return self.control('b', e, page),
            Stroke::PageDown => return self.control('f', e, page),
        };
        self.pending.push(c);
        let keys = self.pending.clone();
        self.current.clear();
        let step = match self.mode {
            Mode::Normal => e.undo_group(|e| self.normal(&keys, e, indent)),
            _ => e.undo_group(|e| self.visual(&keys, e, indent)),
        };
        // Undoing can't be part of a step.
        let step = match (step, c) {
            (Step::Done(Effect::Other), 'u') => {
                self.undo(e, self.count_of(&keys));
                NOTHING
            }
            (step, _) => step,
        };
        let effect = match step {
            Step::Wait => return Effect::Done,
            Step::Done(effect) => effect,
        };
        self.pending.clear();
        if !self.current.is_empty() && self.mode != Mode::Insert {
            self.last = (std::mem::take(&mut self.current), String::new());
        }
        self.settle(e);
        effect
    }

    fn count_of(&self, keys: &[char]) -> usize {
        let digits: String = keys.iter().take_while(|c| c.is_ascii_digit()).collect();
        digits.parse().unwrap_or(1).clamp(1, 1000)
    }

    /// Puts the caret where this mode may have it.
    fn settle(&mut self, e: &mut TextEdit) {
        let t = &e.text;
        match self.mode {
            Mode::Insert => {}
            Mode::Normal => {
                let at = e.focus.min(t.len());
                let start = line_start(t, at);
                let at = match at > start && at == line_end(t, at) {
                    true => prev(t, at),
                    false => at,
                };
                e.set_caret(at);
            }
            Mode::Visual => {
                let (from, at) = (self.from.min(t.len()), self.at.min(t.len()));
                let (from, at) = match from <= at {
                    true => (from, next(t, at)),
                    false => (next(t, from), at),
                };
                e.set_selection(from, at);
            }
            Mode::Lines => {
                let range = self.chosen(t);
                match self.from <= self.at {
                    true => e.set_selection(range.start, range.end),
                    false => e.set_selection(range.end, range.start),
                }
            }
        }
    }

    /// The bytes that are selected in the visual modes.
    fn chosen(&self, t: &str) -> Range<usize> {
        let (a, b) = (self.from.min(self.at), self.from.max(self.at));
        let (a, b) = (a.min(t.len()), b.min(t.len()));
        match self.mode {
            Mode::Lines => line_start(t, a)..(line_end(t, b) + 1).min(t.len()),
            _ => a..next(t, b),
        }
    }

    fn end_selection(&mut self, e: &mut TextEdit) {
        if matches!(self.mode, Mode::Visual | Mode::Lines) {
            e.set_caret(self.at);
        }
        self.mode = Mode::Normal;
        self.settle(e);
    }

    /// The text is another one now, so places in the old one mean nothing.
    pub fn text_replaced(&mut self) {
        if self.mode != Mode::Insert {
            self.mode = Mode::Normal;
        }
        self.pending.clear();
        (self.from, self.at) = (0, 0);
    }

    fn insert_key(&mut self, stroke: Stroke, e: &mut TextEdit) -> Effect {
        match stroke {
            Stroke::Escape => {
                self.leave_insert(e);
                Effect::Done
            }
            Stroke::Ctrl('w') => {
                let at = e.focus;
                let from = word_back(&e.text, at, false).max(line_start(&e.text, at));
                replace(e, from..at, "");
                Effect::Done
            }
            _ => Effect::Other,
        }
    }

    fn enter_insert(&mut self, e: &TextEdit) {
        self.mode = Mode::Insert;
        self.began = (e.focus, e.text.len(), e.history_len().0);
    }

    fn leave_insert(&mut self, e: &mut TextEdit) {
        e.break_history_group();
        let (at, length, steps) = self.began;
        // Only plain typing in one place can be done again.
        let grown = e.text.len().checked_sub(length);
        let typed = match grown {
            Some(n) if e.focus == at + n => e.text.get(at..at + n).unwrap_or_default().to_owned(),
            _ => String::new(),
        };
        if !self.current.is_empty() {
            self.last = (std::mem::take(&mut self.current), typed);
        }
        let now = e.history_len().0;
        // The change that led here belongs to it, as in `cw`.
        let all = now.saturating_sub(steps);
        if all > 1 {
            self.joined.retain(|(end, _)| *end < now);
            self.joined.push((now, all));
        }
        self.mode = Mode::Normal;
        let caret = e.focus.max(e.anchor);
        if caret > line_start(&e.text, caret) {
            e.set_caret(prev(&e.text, caret));
        }
        self.settle(e);
    }

    fn undo(&mut self, e: &mut TextEdit, count: usize) {
        let mut first = e.text.len();
        for _ in 0..count {
            let now = e.history_len().0;
            let steps = match self.joined.last() {
                Some(&(end, steps)) if end == now => {
                    self.joined.pop();
                    self.undone.push((now - steps, steps));
                    steps
                }
                _ => 1,
            };
            for _ in 0..steps {
                e.undo();
                first = first.min(e.range().0);
            }
        }
        e.set_caret(first);
        self.mode = Mode::Normal;
        self.settle(e);
    }

    fn redo(&mut self, e: &mut TextEdit) {
        let now = e.history_len().0;
        let steps = match self.undone.last() {
            Some(&(start, steps)) if start == now => {
                self.undone.pop();
                self.joined.push((now + steps, steps));
                steps
            }
            _ => 1,
        };
        let mut first = e.text.len();
        for _ in 0..steps {
            e.redo();
            first = first.min(e.range().0);
        }
        e.set_caret(first);
        self.settle(e);
    }

    fn control(&mut self, c: char, e: &mut TextEdit, page: usize) -> Effect {
        let lines = match c {
            'd' | 'u' => page / 2,
            'f' | 'b' => page.saturating_sub(2),
            'e' | 'y' => 1,
            'r' => {
                self.redo(e);
                return Effect::Done;
            }
            _ => return Effect::Other,
        };
        let down = matches!(c, 'd' | 'f' | 'e');
        let from = if self.mode == Mode::Normal {
            e.focus
        } else {
            self.at
        };
        let to = self.vertical(&e.text, from, lines.max(1), down);
        self.go(e, to);
        Effect::Done
    }

    fn go(&mut self, e: &mut TextEdit, to: usize) {
        match self.mode {
            Mode::Visual | Mode::Lines => self.at = to,
            _ => e.set_caret(to),
        }
        self.settle(e);
    }

    fn vertical(&mut self, t: &str, from: usize, count: usize, down: bool) -> usize {
        let start = line_start(t, from);
        let want = *self
            .want
            .get_or_insert_with(|| t[start..from].chars().count());
        let mut line = start;
        for _ in 0..count {
            if down {
                let end = line_end(t, line);
                if end + 1 >= t.len() {
                    break;
                }
                line = end + 1;
            } else if line > 0 {
                line = line_start(t, line - 1);
            } else {
                break;
            }
        }
        let end = line_end(t, line);
        let places = t[line..end].char_indices().map(|(n, _)| line + n);
        places.take(want.saturating_add(1)).last().unwrap_or(line)
    }

    fn motion(&mut self, keys: &[char], t: &str, at: usize, count: Option<usize>) -> Motion {
        use Motion::{Nowhere, To, Wait};
        use Reach::{Before, Lines, With};
        let n = count.unwrap_or(1).min(MOST);
        let Some(&c) = keys.first() else { return Wait };
        let end = line_end(t, at);
        let times = |mut i: usize, step: &dyn Fn(usize) -> usize| {
            for _ in 0..n {
                let to = step(i);
                if to == i {
                    break;
                }
                i = to;
            }
            i
        };
        let kept = matches!(c, 'j' | 'k' | '$');
        if !kept {
            self.want = None;
        }
        let to = match c {
            'h' => To(times(at, &|i| prev(t, i).max(line_start(t, at))), Before),
            'l' | ' ' => To(times(at, &|i| next(t, i).min(end)), Before),
            'j' | 'k' => To(self.vertical(t, at, n, c == 'j'), Lines),
            '\n' | '+' | '-' => {
                self.want = Some(0);
                let line = self.vertical(t, at, n, c != '-');
                self.want = None;
                To(first_letter(t, line), Lines)
            }
            '0' => To(line_start(t, at), Before),
            '^' => To(first_letter(t, at), Before),
            '_' => To(first_letter(t, self.vertical(t, at, n - 1, true)), Lines),
            '$' => {
                self.want = Some(0);
                let line = self.vertical(t, at, n - 1, true);
                self.want = Some(usize::MAX);
                let (start, end) = (line_start(t, line), line_end(t, line));
                match start == end {
                    true => To(start, Before),
                    false => To(prev(t, end), With),
                }
            }
            'w' | 'W' => To(times(at, &|i| word_forward(t, i, c == 'W')), Before),
            'b' | 'B' => To(times(at, &|i| word_back(t, i, c == 'B')), Before),
            'e' | 'E' => To(times(at, &|i| word_end(t, i, c == 'E')), With),
            'G' => {
                let line = count.map_or_else(|| last_line(t), |n| line_at(t, n.max(1) - 1));
                To(first_letter(t, line), Lines)
            }
            'g' => match keys.get(1) {
                None => Wait,
                Some('g') => To(first_letter(t, line_at(t, n - 1)), Lines),
                Some(_) => Nowhere,
            },
            '{' => To(times(at, &|i| paragraph(t, i, false)), Before),
            '}' => To(times(at, &|i| paragraph(t, i, true)), Before),
            '%' => match bracket_match(t, at) {
                Some(to) => To(to, With),
                None => Nowhere,
            },
            'f' | 't' | 'F' | 'T' => match keys.get(1) {
                None => Wait,
                Some(&what) => {
                    self.find = Some((c, what));
                    self.seek(t, at, n, c, what, false)
                }
            },
            ';' | ',' => match self.find {
                None => Nowhere,
                Some((how, what)) => {
                    let how = match (c, how.is_lowercase()) {
                        (';', _) => how,
                        (_, true) => how.to_ascii_uppercase(),
                        (_, false) => how.to_ascii_lowercase(),
                    };
                    self.seek(t, at, n, how, what, true)
                }
            },
            'n' | 'N' => {
                let Some((what, forward)) = self.search.clone() else {
                    return Nowhere;
                };
                match look_for(t, &what, at, forward == (c == 'n')) {
                    Some(to) => To(to, Before),
                    None => Nowhere,
                }
            }
            '*' | '#' => {
                let from = t[at..end].find(|c| class(c, false) == 1).map(|n| at + n);
                let Some(word) = from.and_then(|i| object(t, i, false, 'w')) else {
                    return Nowhere;
                };
                let what = format!(r"\b{}\b", regex::escape(&t[word.clone()]));
                self.search = Some((what.clone(), c == '*'));
                match look_for(t, &what, word.start, c == '*') {
                    Some(to) => To(to, Before),
                    None => Nowhere,
                }
            }
            _ => Nowhere,
        };
        if c == '$' {
            // Up and down stay at the line ends after it.
            return to;
        }
        to
    }

    fn seek(&self, t: &str, at: usize, n: usize, how: char, what: char, again: bool) -> Motion {
        let (start, end) = (line_start(t, at), line_end(t, at));
        // The next one after a `t` is right beside the caret, and would keep it there.
        let skip = again && how.eq_ignore_ascii_case(&'t');
        let found = if how.is_lowercase() {
            let mut from = next(t, at).min(end);
            if skip && char_at(t, from) == Some(what) {
                from = next(t, from).min(end);
            }
            let mut all = t[from..end].match_indices(what).map(|(i, _)| from + i);
            all.nth(n - 1)
                .map(|i| if how == 't' { prev(t, i) } else { i })
        } else {
            let mut to = at;
            if skip && to > start && char_at(t, prev(t, to)) == Some(what) {
                to = prev(t, to);
            }
            let mut all = t[start..to].rmatch_indices(what).map(|(i, _)| start + i);
            all.nth(n - 1)
                .map(|i| if how == 'T' { next(t, i) } else { i })
        };
        match found {
            Some(to) if how.is_lowercase() => Motion::To(to, Reach::With),
            Some(to) => Motion::To(to, Reach::Before),
            None => Motion::Nowhere,
        }
    }

    /// What an operator works on, from a motion that starts at `at`.
    fn span(t: &str, at: usize, to: usize, reach: Reach) -> (Range<usize>, bool) {
        let (a, b) = (at.min(to), at.max(to));
        match reach {
            Reach::Before => (a..b, false),
            Reach::With => (a..next(t, b), false),
            Reach::Lines => (line_start(t, a)..(line_end(t, b) + 1).min(t.len()), true),
        }
    }

    fn normal(&mut self, keys: &[char], e: &mut TextEdit, indent: &str) -> Step {
        let mut rest = keys;
        let mut clipboard = false;
        if rest[0] == '"' {
            match rest.get(1) {
                None => return Step::Wait,
                Some(c) => clipboard = matches!(c, '+' | '*'),
            }
            rest = &rest[2..];
        }
        let count = take_count(&mut rest);
        let Some(&c) = rest.first() else {
            return Step::Wait;
        };
        let n = count.unwrap_or(1).min(MOST);
        let at = e.focus;
        let end = line_end(&e.text, at);
        let is_change = "dcxXsSDCpPJr~oOiaIA><".contains(c);
        if is_change {
            self.current = keys.to_vec();
        }
        match c {
            'd' | 'c' | 'y' | '>' | '<' => {
                let mut rest = &rest[1..];
                let more = take_count(&mut rest);
                let Some(&then) = rest.first() else {
                    return Step::Wait;
                };
                let count = match (count, more) {
                    (None, None) => None,
                    (a, b) => Some((a.unwrap_or(1) * b.unwrap_or(1)).min(MOST)),
                };
                let t = &e.text;
                let (range, lines) = if then == c {
                    self.want = Some(0);
                    let to = self.vertical(t, at, count.unwrap_or(1) - 1, true);
                    self.want = None;
                    Self::span(t, at, to, Reach::Lines)
                } else if matches!(then, 'i' | 'a') {
                    let Some(&what) = rest.get(1) else {
                        return Step::Wait;
                    };
                    match object(t, at, then == 'a', what) {
                        Some(range) => (range, what == 'p'),
                        None => return NOTHING,
                    }
                } else {
                    // `cw` leaves the space after the word, which is what everyone expects.
                    let on_word = char_at(t, at).is_some_and(|c| !c.is_whitespace());
                    let word = matches!(then, 'w' | 'W');
                    let keys: Vec<char> = match (c, word && on_word) {
                        ('c', true) => {
                            let big = then == 'W';
                            // On the last letter, `e` would go to the next word.
                            let last = object(t, at, false, then).map(|r| prev(t, r.end));
                            if count.is_none() && last == Some(at) {
                                let range = at..next(t, at);
                                return self.operate(c, range, false, clipboard, e, indent);
                            }
                            vec![if big { 'E' } else { 'e' }]
                        }
                        _ => rest.to_vec(),
                    };
                    match self.motion(&keys, t, at, count) {
                        Motion::Wait => return Step::Wait,
                        Motion::Nowhere => return NOTHING,
                        Motion::To(mut to, reach) => {
                            // `dw` on the last word of a line stays on the line.
                            if word && to > end {
                                let last = t[..to].trim_end().len();
                                to = line_end(t, last.max(at));
                            }
                            Self::span(t, at, to, reach)
                        }
                    }
                };
                self.operate(c, range, lines, clipboard, e, indent)
            }
            'x' | 'X' => {
                let t = &e.text;
                let range = match c {
                    'x' => at..(0..n).fold(at, |i, _| next(t, i).min(end)),
                    _ => {
                        let start = line_start(t, at);
                        (0..n).fold(at, |i, _| prev(t, i).max(start))..at
                    }
                };
                self.operate('d', range, false, clipboard, e, indent)
            }
            's' => {
                let to = (0..n).fold(at, |i, _| next(&e.text, i).min(end));
                self.operate('c', at..to, false, clipboard, e, indent)
            }
            'D' => self.operate('d', at..end, false, clipboard, e, indent),
            'C' => self.operate('c', at..end, false, clipboard, e, indent),
            'S' | 'Y' => {
                self.want = Some(0);
                let to = self.vertical(&e.text, at, n - 1, true);
                self.want = None;
                let (range, _) = Self::span(&e.text, at, to, Reach::Lines);
                let how = if c == 'S' { 'c' } else { 'y' };
                self.operate(how, range, true, clipboard, e, indent)
            }
            'p' | 'P' if clipboard => Step::Done(Effect::Paste { after: c == 'p' }),
            'p' | 'P' => {
                let register = self.register.clone();
                self.put(e, &register, c == 'p', n.min(1000));
                NOTHING
            }
            'J' => {
                for _ in 0..n.max(2) - 1 {
                    let end = line_end(&e.text, e.focus);
                    if end + 1 >= e.text.len() {
                        break;
                    }
                    let from = end + 1;
                    let letter = first_letter(&e.text, from);
                    let gap = match char_at(&e.text, letter) {
                        None | Some('\n' | ')') => "",
                        _ if end == line_start(&e.text, end) => "",
                        _ => " ",
                    };
                    replace(e, end..letter, gap);
                    e.set_caret(end);
                }
                NOTHING
            }
            'r' => {
                let Some(&with) = rest.get(1) else {
                    return Step::Wait;
                };
                let to = (0..n).fold(at, |i, _| next(&e.text, i).min(end));
                if e.text[at..to].chars().count() == n {
                    replace(e, at..to, &with.to_string().repeat(n));
                    let last = prev(&e.text, e.focus);
                    e.set_caret(last);
                }
                NOTHING
            }
            '~' => {
                let to = (0..n).fold(at, |i, _| next(&e.text, i).min(end));
                let swapped = swap_case(&e.text[at..to]);
                replace(e, at..to, &swapped);
                NOTHING
            }
            'i' | 'a' | 'I' | 'A' => {
                let place = match c {
                    'i' => at,
                    'a' => next(&e.text, at).min(end),
                    'I' => first_letter(&e.text, at),
                    _ => end,
                };
                e.set_caret(place);
                self.enter_insert(e);
                NOTHING
            }
            'o' | 'O' => {
                let steps = e.history_len().0;
                let t = &e.text;
                let start = line_start(t, at);
                let lead = t[start..first_letter(t, at)].to_owned();
                match c {
                    'o' => {
                        e.set_caret(end);
                        e.insert(&format!("\n{lead}"));
                    }
                    _ => {
                        e.set_caret(start);
                        e.insert(&format!("{lead}\n"));
                        e.set_caret(start + lead.len());
                    }
                }
                self.enter_insert(e);
                self.began.2 = steps;
                NOTHING
            }
            'v' | 'V' => {
                self.mode = if c == 'v' { Mode::Visual } else { Mode::Lines };
                (self.from, self.at) = (at, at);
                NOTHING
            }
            // Outside of the step this runs in.
            'u' => Step::Done(Effect::Other),
            '.' => {
                self.again(e, indent);
                NOTHING
            }
            ':' | '/' | '?' => {
                self.line = Some(c.to_string());
                NOTHING
            }
            'Z' => match rest.get(1) {
                None => Step::Wait,
                Some('Z') => Step::Done(Effect::SaveAndClose),
                Some('Q') => Step::Done(Effect::Drop),
                Some(_) => NOTHING,
            },
            _ => match self.motion(rest, &e.text, at, count) {
                Motion::Wait => Step::Wait,
                Motion::Nowhere => NOTHING,
                Motion::To(to, _) => {
                    e.set_caret(to);
                    NOTHING
                }
            },
        }
    }

    /// Does the last change again, where the caret is now.
    fn again(&mut self, e: &mut TextEdit, indent: &str) {
        let (keys, typed) = self.last.clone();
        if keys.is_empty() {
            return;
        }
        let _ = self.normal(&keys, e, indent);
        if self.mode == Mode::Insert {
            e.insert(&typed);
            self.mode = Mode::Normal;
            let caret = e.focus;
            if caret > line_start(&e.text, caret) {
                e.set_caret(prev(&e.text, caret));
            }
        }
        self.current.clear();
        self.last = (keys, typed);
    }

    fn visual(&mut self, keys: &[char], e: &mut TextEdit, indent: &str) -> Step {
        let mut rest = keys;
        let mut clipboard = false;
        if rest[0] == '"' {
            match rest.get(1) {
                None => return Step::Wait,
                Some(c) => clipboard = matches!(c, '+' | '*'),
            }
            rest = &rest[2..];
        }
        let count = take_count(&mut rest);
        let Some(&c) = rest.first() else {
            return Step::Wait;
        };
        let range = self.chosen(&e.text);
        let lines = self.mode == Mode::Lines;
        let how = match c {
            'd' | 'x' => Some('d'),
            'c' | 's' => Some('c'),
            'y' | '>' | '<' => Some(c),
            _ => None,
        };
        if let Some(how) = how {
            self.mode = Mode::Normal;
            return self.operate(how, range, lines, clipboard, e, indent);
        }
        match c {
            'v' | 'V' => {
                let mode = if c == 'v' { Mode::Visual } else { Mode::Lines };
                if self.mode == mode {
                    self.end_selection(e);
                } else {
                    self.mode = mode;
                }
            }
            'o' => std::mem::swap(&mut self.from, &mut self.at),
            '~' | 'u' | 'U' => {
                let text = &e.text[range.clone()];
                let text = match c {
                    '~' => swap_case(text),
                    'u' => text.to_lowercase(),
                    _ => text.to_uppercase(),
                };
                replace(e, range.clone(), &text);
                e.set_caret(range.start);
                self.mode = Mode::Normal;
            }
            'r' => {
                let Some(&with) = rest.get(1) else {
                    return Step::Wait;
                };
                let text = &e.text[range.clone()];
                let text: String = text
                    .chars()
                    .map(|c| if c == '\n' { c } else { with })
                    .collect();
                replace(e, range.clone(), &text);
                e.set_caret(range.start);
                self.mode = Mode::Normal;
            }
            'J' => {
                let count = e.text[range.clone()]
                    .trim_end_matches('\n')
                    .matches('\n')
                    .count();
                e.set_caret(range.start);
                self.mode = Mode::Normal;
                let keys: Vec<char> = format!("{}J", count + 1).chars().collect();
                return self.normal(&keys, e, indent);
            }
            'p' | 'P' if clipboard => {
                replace(e, range.clone(), "");
                self.mode = Mode::Normal;
                return Step::Done(Effect::Paste { after: false });
            }
            'p' | 'P' => {
                let register = self.register.clone();
                let mut text = register.text.clone();
                if lines && !text.ends_with('\n') {
                    text.push('\n');
                }
                self.register = Register {
                    text: e.text[range.clone()].to_owned(),
                    lines,
                };
                replace(e, range.clone(), &text);
                e.set_caret(range.start);
                self.mode = Mode::Normal;
            }
            'i' | 'a' => {
                let Some(&what) = rest.get(1) else {
                    return Step::Wait;
                };
                if let Some(found) = object(&e.text, self.at, c == 'a', what)
                    && !found.is_empty()
                {
                    self.from = found.start;
                    self.at = prev(&e.text, found.end);
                }
            }
            ':' => self.line = Some(":'<,'>".into()),
            '/' | '?' => self.line = Some(c.to_string()),
            _ => match self.motion(rest, &e.text, self.at, count) {
                Motion::Wait => return Step::Wait,
                Motion::Nowhere => {}
                Motion::To(to, _) => self.at = to,
            },
        }
        NOTHING
    }

    fn operate(
        &mut self,
        how: char,
        range: Range<usize>,
        lines: bool,
        _clipboard: bool,
        e: &mut TextEdit,
        indent: &str,
    ) -> Step {
        let text = e.text[range.clone()].to_owned();
        if matches!(how, '>' | '<') {
            let (start, end) = (line_start(&e.text, range.start), range.end);
            // Without the end of the last line, which begins no line of its own.
            let end = end.max(start);
            let end = if e.text[start..end].ends_with('\n') {
                end - 1
            } else {
                end
            };
            let end = line_end(&e.text, end);
            let shift = |line: &str| match how {
                '>' if line.is_empty() => String::new(),
                '>' => format!("{indent}{line}"),
                _ => {
                    let wide = indent.len().max(1);
                    let blank = line.bytes().take(wide).take_while(|b| *b == b' ').count();
                    let cut = if line.starts_with('\t') { 1 } else { blank };
                    line[cut..].to_owned()
                }
            };
            let shifted: Vec<String> = e.text[start..end].split('\n').map(shift).collect();
            replace(e, start..end, &shifted.join("\n"));
            let place = first_letter(&e.text, start);
            e.set_caret(place);
            return NOTHING;
        }
        if text.is_empty() && how != 'c' {
            return NOTHING;
        }
        let mut kept = text;
        if lines && !kept.ends_with('\n') {
            kept.push('\n');
        }
        let copy = kept.clone();
        self.register = Register { text: kept, lines };
        match how {
            'y' => {
                e.set_caret(match lines {
                    // Upwards it goes to the first line, downwards it stays.
                    true if line_start(&e.text, e.focus) == range.start => e.focus,
                    _ => range.start,
                });
                return Step::Done(Effect::Copy(copy));
            }
            'c' => {
                let steps = e.history_len().0;
                let range = match lines {
                    // The line stays, with its indent.
                    true => {
                        let end = match e.text[range.clone()].ends_with('\n') {
                            true => range.end - 1,
                            false => range.end,
                        };
                        first_letter(&e.text, range.start).min(end)..end
                    }
                    false => range,
                };
                replace(e, range, "");
                self.enter_insert(e);
                self.began.2 = steps;
            }
            _ => {
                let mut range = range;
                // The last line takes the line end before it along.
                if lines && range.end == e.text.len() && !e.text.ends_with('\n') && range.start > 0
                {
                    range.start -= 1;
                }
                let start = range.start;
                replace(e, range, "");
                let start = start.min(e.text.len());
                e.set_caret(match lines {
                    true => {
                        let start = match start == e.text.len() {
                            true => last_line(&e.text),
                            false if e.text[start..].starts_with('\n') && start > 0 => {
                                // The line before the one that went last.
                                line_start(&e.text, start)
                            }
                            false => start,
                        };
                        first_letter(&e.text, start)
                    }
                    false => start,
                });
            }
        }
        NOTHING
    }

    fn put(&mut self, e: &mut TextEdit, register: &Register, after: bool, count: usize) {
        if register.text.is_empty() {
            return;
        }
        let text = register.text.repeat(count);
        let (at, t) = (e.focus, &e.text);
        if !register.lines {
            let at = match after {
                true => next(t, at).min(line_end(t, at)),
                false => at,
            };
            e.set_caret(at);
            e.insert(&text);
            let caret = match text.contains('\n') {
                true => at,
                false => prev(&e.text, at + text.len()),
            };
            e.set_caret(caret);
            return;
        }
        let end = line_end(t, at);
        let (place, text) = match after {
            false => (line_start(t, at), text),
            true if end < t.len() => (end + 1, text),
            true => (end, format!("\n{}", text.trim_end_matches('\n'))),
        };
        let skip = usize::from(text.starts_with('\n') && after && end == t.len());
        e.set_caret(place);
        e.insert(&text);
        let caret = first_letter(&e.text, place + skip);
        e.set_caret(caret);
    }

    /// The answer to [`Effect::Paste`].
    pub fn put_text(&mut self, e: &mut TextEdit, text: &str, after: bool) {
        let register = Register {
            text: text.replace("\r\n", "\n"),
            lines: text.ends_with('\n'),
        };
        e.undo_group(|e| self.put(e, &register, after, 1));
        self.settle(e);
    }

    // The line at the bottom

    fn line_key(&mut self, stroke: Stroke, e: &mut TextEdit) -> Effect {
        let Some(line) = &mut self.line else {
            return Effect::Done;
        };
        match stroke {
            Stroke::Char(c) => line.push(c),
            Stroke::Backspace => {
                line.pop();
                if line.is_empty() {
                    self.line = None;
                }
            }
            Stroke::Escape | Stroke::Ctrl('c' | '[') => self.line = None,
            Stroke::Enter => {
                let line = self.line.take().unwrap_or_default();
                let effect = match line.split_at_checked(1) {
                    Some((":", command)) => self.command(command.trim(), e),
                    Some((way, what)) => {
                        if !what.is_empty() {
                            self.search = Some((what.to_owned(), way == "/"));
                        }
                        let at = if self.mode == Mode::Normal {
                            e.focus
                        } else {
                            self.at
                        };
                        match self.motion(&['n'], &e.text.clone(), at, None) {
                            Motion::To(to, _) => {
                                self.go(e, to);
                                Effect::Done
                            }
                            _ => Effect::Say(tf!("{what} was not found", what)),
                        }
                    }
                    None => Effect::Done,
                };
                self.settle(e);
                return effect;
            }
            _ => {}
        }
        Effect::Done
    }

    fn command(&mut self, command: &str, e: &mut TextEdit) -> Effect {
        match command {
            "" | "noh" | "nohlsearch" => return Effect::Done,
            "w" | "w!" => return Effect::Save,
            "wq" | "wq!" | "x" | "xa" | "wqa" => return Effect::SaveAndClose,
            "q" | "qa" => return Effect::Close,
            "q!" | "qa!" => return Effect::Drop,
            "u" => {
                self.undo(e, 1);
                return Effect::Done;
            }
            "$" => {
                let to = first_letter(&e.text, last_line(&e.text));
                self.mode = Mode::Normal;
                self.go(e, to);
                return Effect::Done;
            }
            _ => {}
        }
        if let Ok(number) = command.parse::<usize>() {
            let to = first_letter(&e.text, line_at(&e.text, number.max(1) - 1));
            self.mode = Mode::Normal;
            self.go(e, to);
            return Effect::Done;
        }
        let here = e.focus;
        let (range, rest) = if let Some(rest) = command.strip_prefix('%') {
            (0..e.text.len(), rest)
        } else if let Some(rest) = command.strip_prefix("'<,'>") {
            let chosen = self.chosen(&e.text);
            let last = prev(&e.text, chosen.end).max(chosen.start);
            (
                line_start(&e.text, chosen.start)..line_end(&e.text, last),
                rest,
            )
        } else if let Some((a, b, rest)) = numbers(command) {
            let from = line_at(&e.text, a.max(1) - 1);
            (
                from..line_end(&e.text, line_at(&e.text, b.max(a).max(1) - 1)),
                rest,
            )
        } else {
            (line_start(&e.text, here)..line_end(&e.text, here), command)
        };
        let mode = std::mem::take(&mut self.mode);
        if matches!(mode, Mode::Visual | Mode::Lines) {
            e.set_caret(range.start);
        }
        match rest.strip_prefix('s') {
            Some(rest) if rest.starts_with(|c: char| c.is_ascii_punctuation()) => {
                self.substitute(rest, range, e)
            }
            _ => Effect::Say(tf!(":{command} is not a command here", command)),
        }
    }

    /// `/what/with/flags`, on whole lines.
    fn substitute(&mut self, rest: &str, range: Range<usize>, e: &mut TextEdit) -> Effect {
        let mark = rest.chars().next().unwrap_or('/');
        let mut parts = vec![String::new()];
        let mut chars = rest[mark.len_utf8()..].chars();
        while let Some(c) = chars.next() {
            let more = parts.len() < 3;
            let part = parts.last_mut().expect("starts with one");
            match c {
                '\\' => match chars.next() {
                    Some(c) if c == mark => part.push(c),
                    Some(c) => part.extend(['\\', c]),
                    None => part.push('\\'),
                },
                c if c == mark && more => parts.push(String::new()),
                c => part.push(c),
            }
        }
        parts.resize(3, String::new());
        let (what, with, flags) = (&parts[0], &parts[1], &parts[2]);
        let what = match (what.is_empty(), &self.search) {
            (true, Some((last, _))) => last.clone(),
            _ => what.clone(),
        };
        let Some(pattern) = pattern(&what, flags.contains('i')) else {
            return Effect::Say(tf!("{what} can't be searched for", what));
        };
        // `&` and `\1` stand for what was found, as in Vim.
        let mut new = String::new();
        let mut chars = with.chars();
        while let Some(c) = chars.next() {
            match c {
                '$' => new.push_str("$$"),
                '&' => new.push_str("${0}"),
                '\\' => match chars.next() {
                    Some(d) if d.is_ascii_digit() => new.push_str(&format!("${{{d}}}")),
                    Some('n' | 'r') => new.push('\n'),
                    Some('t') => new.push('\t'),
                    Some('$') => new.push_str("$$"),
                    Some(c) => new.push(c),
                    None => {}
                },
                c => new.push(c),
            }
        }
        let most = if flags.contains('g') { 0 } else { 1 };
        let mut count = 0;
        let mut last = None;
        let mut out: Vec<String> = Vec::new();
        for (at, line) in e.text[range.clone()].split('\n').enumerate() {
            let found = pattern.find_iter(line).count();
            if found > 0 {
                count += if most == 1 { 1 } else { found };
                last = Some(at);
            }
            out.push(pattern.replacen(line, most, new.as_str()).into_owned());
        }
        let Some(last) = last else {
            return Effect::Say(tf!("{what} was not found", what));
        };
        let before: usize = out[..last].iter().map(|l| l.len() + 1).sum();
        e.undo_group(|e| replace(e, range.clone(), &out.join("\n")));
        e.set_caret(range.start + before);
        self.search = Some((what, true));
        match count {
            1 => Effect::Done,
            n => Effect::Say(tf!("{n} replaced", n)),
        }
    }
}

fn take_count(keys: &mut &[char]) -> Option<usize> {
    let digits = keys.iter().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 || keys[0] == '0' {
        return None;
    }
    let number: String = keys[..digits].iter().collect();
    *keys = &keys[digits..];
    Some(number.parse().unwrap_or(MOST).min(MOST))
}

/// Reads `3,7` at the start of a command.
fn numbers(command: &str) -> Option<(usize, usize, &str)> {
    let (a, rest) = command.split_once(',')?;
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let (b, rest) = rest.split_at(digits);
    Some((a.parse().ok()?, b.parse().ok()?, rest))
}

fn paragraph(t: &str, at: usize, down: bool) -> usize {
    let empty = |i: usize| line_start(t, i) == line_end(t, i);
    let mut line = line_start(t, at);
    let mut text = false;
    loop {
        text |= !empty(line);
        let next = match down {
            true => line_end(t, line) + 1,
            false if line == 0 => return 0,
            false => line_start(t, line - 1),
        };
        if next >= t.len() {
            return prev(t, t.len());
        }
        line = next;
        if empty(line) && text {
            return line;
        }
    }
}

/// Small letters find both kinds, a capital one only itself.
fn pattern(what: &str, any_case: bool) -> Option<regex::Regex> {
    let any = any_case || !what.chars().any(char::is_uppercase);
    let build = |what: &str| {
        let mut builder = RegexBuilder::new(what);
        builder
            .case_insensitive(any)
            .multi_line(true)
            .size_limit(1 << 20);
        builder.build().ok()
    };
    // What is no pattern, such as `foo(`, is looked for as it is.
    build(what).or_else(|| build(&regex::escape(what)))
}

/// The next place, going around at the end.
fn look_for(t: &str, what: &str, at: usize, forward: bool) -> Option<usize> {
    let pattern = pattern(what, false)?;
    match forward {
        true => {
            let after = pattern.find_at(t, next(t, at)).filter(|m| m.start() > at);
            Some(after.or_else(|| pattern.find(t))?.start())
        }
        false => {
            let mut last = None;
            let mut before = None;
            for found in pattern.find_iter(t) {
                if found.start() < at {
                    before = Some(found.start());
                }
                last = Some(found.start());
            }
            before.or(last)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Types `keys` into `text`, where `|` marks the caret before and after. `␛` is Escape,
    /// `⏎` Enter and `^r` Ctrl+R.
    fn typed(text: &str, keys: &str) -> (String, Vec<Effect>) {
        let at = text.find('|').expect("a caret");
        let mut e = TextEdit::new(text.replace('|', ""));
        e.set_caret(at);
        let mut vim = Vim::default();
        let mut effects = Vec::new();
        let mut keys = keys.chars();
        while let Some(c) = keys.next() {
            let stroke = match c {
                '␛' => Stroke::Escape,
                '⏎' => Stroke::Enter,
                '¢' => Stroke::Ctrl(keys.next().unwrap()),
                c => Stroke::Char(c),
            };
            match vim.stroke(stroke, &mut e, 20, "  ") {
                Effect::Done => {}
                Effect::Other => match stroke {
                    Stroke::Char(c) => e.insert(&c.to_string()),
                    Stroke::Enter => e.insert("\n"),
                    _ => {}
                },
                effect => effects.push(effect),
            }
        }
        let mut out = e.text.clone();
        out.insert(e.focus, '|');
        (out, effects)
    }

    #[track_caller]
    fn check(before: &str, keys: &str, after: &str) {
        assert_eq!(typed(before, keys).0, after, "{keys} on {before:?}");
    }

    #[test]
    fn it_moves() {
        check("|one two\nthree\n", "w", "one |two\nthree\n");
        check("|one two\nthree\n", "2w", "one two\n|three\n");
        check("one tw|o\nthree\n", "j", "one two\nthre|e\n");
        check(
            "one two|x\na\nlonger line\n",
            "jj",
            "one twox\na\nlonger |line\n",
        );
        check("|one two\nthree\n", "$j", "one two\nthre|e\n");
        check("|one two\nthree\n", "e", "on|e two\nthree\n");
        check("one two\nth|ree\n", "b", "one two\n|three\n");
        check("|a.b, c", "ww", "a.|b, c");
        check("|a.b, c", "W", "a.b, |c");
        check("|a\nb\nc\n", "G", "a\nb\n|c\n");
        check("a\nb\n|c", "gg", "|a\nb\nc");
        check("|a\nb\nc\n", "2G", "a\n|b\nc\n");
        check("  |x y", "0", "|  x y");
        check("  x |y", "^", "  |x y");
        check("|f(a, b)", "fb", "f(a, |b)");
        check("|a,b,c", "t,;", "a,|b,c");
        check("f|(a (b) c) d", "%", "f(a (b) c|) d");
        check("|a\nb\n\nc\n", "}", "a\nb\n|\nc\n");
        check("|ä ö ü", "ww", "ä ö |ü");
    }

    #[test]
    fn it_deletes_and_changes() {
        check("|one two three", "dw", "|two three");
        check("one |two\nthree", "dw", "one| \nthree");
        check("|one two three", "d2w", "|three");
        check("|a\nb\nc\n", "dd", "|b\nc\n");
        check("a\nb\n|c", "dd", "a\n|b");
        check("a\nb\n|c\n", "dd", "a\n|b\n");
        check("|a\nb\nc\nd\n", "2dd", "|c\nd\n");
        check("|a\nb\nc\n", "dj", "|c\n");
        check("|abc", "x", "|bc");
        check("ab|c", "x", "a|b");
        check("a|bc d", "D", "|a");
        check("|one two", "cwnew␛", "ne|w two");
        check("one |a two", "cwb␛", "one |b two");
        check("say \"o|ne two\" x", "ci\"hi␛", "say \"h|i\" x");
        check("f(a, |b)", "di(", "f(|)");
        check("one t|wo three", "daw", "one |three");
        check("one t|wo", "daw", "on|e");
        check("  a|b\nc", "ccx␛", "  |x\nc");
        check("  |ab", "ox␛", "  ab\n  |x");
        check("  |ab", "Ox␛", "  |x\n  ab");
        check("a|b", "Ac␛", "ab|c");
        check("|a\nb\nc", "J", "a| b\nc");
        check("|abc", "rx", "|xbc");
        check("|abc", "~~", "AB|c");
        check("|a\nb\n", ">>", "  |a\nb\n");
        check("    |a\nb\n", "<<", "  |a\nb\n");
        check("|a\nb\n\nc", "dap", "|c");
    }

    #[test]
    fn it_copies_undoes_and_repeats() {
        check("|a\nb\n", "yyp", "a\n|a\nb\n");
        check("a\n|b", "yyp", "a\nb\n|b");
        check("|a\nb\n", "ddp", "b\n|a\n");
        check("|ab", "xp", "b|a");
        check("|one two", "ywP", "one| one two");
        check("|one two three", "dw.", "|three");
        check("|one two", "cwnew␛w.", "new ne|w");
        check("|a\nb\nc\n", "A;␛j.j.", "a;\nb;\nc|;\n");
        check("|one two", "cwnew␛u", "|one two");
        check("|one two", "cwnew␛u¢r", "|new two");
        check("|one two three", "dwdwuu", "|one two three");
        let (_, effects) = typed("|a\nb", "yy");
        assert_eq!(effects, [Effect::Copy("a\n".into())]);
    }

    #[test]
    fn it_selects() {
        check("|one two", "ved", "| two");
        check("|a\nb\nc\n", "Vjd", "|c\n");
        check("one t|wo x", "viwcnew␛", "one ne|w x");
        check("|a\nb\nc\n", "Vj>", "  |a\n  b\nc\n");
        check("|ab cd", "vlU", "|AB cd");
        check("|one two", "yewviwp", "one |one");
        check("ab|c", "vhhd", "|");
    }

    #[test]
    fn it_searches_and_runs_commands() {
        check("|a foo b foo", "/foo⏎", "a |foo b foo");
        check("|a foo b foo", "/foo⏎n", "a foo b |foo");
        check("|a foo b foo", "/foo⏎nN", "a |foo b foo");
        check("|foo x foo", "*", "foo x |foo");
        check("|a a\na\n", ":%s/a/b/g⏎", "b b\n|b\n");
        check("|a a\na\n", ":s/a/b/⏎", "|b a\na\n");
        check("|k=v", ":s/(k)=(v)/\\2=\\1/⏎", "|v=k");
        check("|/usr/x", ":s#/usr#/opt#⏎", "|/opt/x");
        check("|a\nb\nc", ":3⏎", "a\nb\n|c");
        check("|a\na\na", "Vj:s/a/b/⏎", "b\n|b\na");
        assert_eq!(typed("|a", ":wq⏎").1, [Effect::SaveAndClose]);
        assert_eq!(typed("|a", ":q!⏎").1, [Effect::Drop]);
        assert_eq!(typed("|a", "ZZ").1, [Effect::SaveAndClose]);
        assert!(matches!(typed("|a", ":nope⏎").1[..], [Effect::Say(_)]));
    }

    #[test]
    fn a_selection_ends_when_the_text_is_replaced() {
        let mut e = TextEdit::new("a long line");
        let mut vim = Vim::default();
        for c in ['v', '$'] {
            vim.stroke(Stroke::Char(c), &mut e, 5, "  ");
        }
        replace(&mut e, 0..11, "ä");
        e.set_caret(0);
        vim.text_replaced();
        for c in "jkvd".chars() {
            vim.stroke(Stroke::Char(c), &mut e, 5, "  ");
        }
        assert_eq!(e.text, "");
    }

    #[test]
    fn nothing_breaks_it() {
        // Every pair of keys, on texts with awkward ends.
        let keys: Vec<char> = "hjklwWbBeE0^$gG{}%fdcyxXsSDCpPJr~iaIAoOvVuU.:/?nN*#;,><\"3 \n"
            .chars()
            .collect();
        for text in ["", "\n", "a", "ä\n\nb ö", "x (y\n\n", "  \n\t"] {
            for a in &keys {
                for b in &keys {
                    for c in ['d', 'w', '␛'] {
                        let mut e = TextEdit::new(text);
                        let mut vim = Vim::default();
                        for k in [*a, *b, c, *b, *a] {
                            let stroke = match k {
                                '␛' => Stroke::Escape,
                                '\n' => Stroke::Enter,
                                k => Stroke::Char(k),
                            };
                            vim.stroke(stroke, &mut e, 5, "  ");
                        }
                    }
                }
            }
        }
    }
}
