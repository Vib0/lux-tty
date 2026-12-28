//! Nano's keys for the editor. Typing works as always; these are the ones with Ctrl and Alt.

use rune::TextEdit;
use tty_lang::{later, tf};

use crate::vim::{Effect, Stroke};

/// What the bar at the bottom reminds of.
pub const HELP: [(&str, &str); 8] = [
    ("^O", later("Save")),
    ("^X", later("Close")),
    ("^W", later("Find")),
    ("M-R", later("Replace")),
    ("^K", later("Cut line")),
    ("^U", later("Paste")),
    ("^_", later("Go to line")),
    ("M-U", later("Undo")),
];

#[derive(Default)]
pub struct Nano {
    cut: String,
    /// The last key cut a line, so the next one adds to it.
    cutting: bool,
    /// Where a selection began.
    mark: Option<usize>,
    /// The line number being typed.
    pub line: Option<String>,
}

fn start_of(t: &str, at: usize) -> usize {
    t[..at].rfind('\n').map_or(0, |n| n + 1)
}

fn end_of(t: &str, at: usize) -> usize {
    t[at..].find('\n').map_or(t.len(), |n| at + n)
}

fn go(e: &mut TextEdit, mark: Option<usize>, to: usize) {
    match mark {
        Some(mark) => e.set_selection(mark, to),
        None => e.set_caret(to),
    }
}

/// `count` lines further down, or up, in the same column as far as there is one.
fn vertical(t: &str, at: usize, count: usize, down: bool) -> usize {
    let mut line = start_of(t, at);
    let column = t[line..at].chars().count();
    for _ in 0..count {
        let end = end_of(t, line);
        match down {
            true if end < t.len() => line = end + 1,
            false if line > 0 => line = start_of(t, line - 1),
            _ => break,
        }
    }
    let mut chars = t[line..end_of(t, line)].char_indices();
    let place = chars.nth(column).map(|(n, _)| line + n);
    place.unwrap_or(end_of(t, line))
}

impl Nano {
    /// The text is another one now, so the mark means nothing.
    pub fn text_replaced(&mut self) {
        self.mark = None;
    }

    pub fn stroke(&mut self, stroke: Stroke, e: &mut TextEdit, page: usize) -> Effect {
        if self.line.is_some() {
            return self.line_key(stroke, e);
        }
        let cutting = std::mem::take(&mut self.cutting);
        let at = e.focus;
        let mark = self.mark;
        match stroke {
            Stroke::Ctrl('o') => return Effect::Save,
            Stroke::Ctrl('x') => return Effect::Close,
            Stroke::Ctrl('w' | 'q') => return Effect::Find,
            Stroke::Ctrl('\\') | Stroke::Alt('r') => return Effect::Replace,
            Stroke::Alt('w') => return Effect::FindNext,
            Stroke::Ctrl('_' | '/' | '-') | Stroke::Alt('g') => self.line = Some(String::new()),
            Stroke::Ctrl('k') => {
                let (mut a, mut b) = e.range();
                if a == b {
                    a = start_of(&e.text, at);
                    b = (end_of(&e.text, at) + 1).min(e.text.len());
                }
                if !cutting {
                    self.cut.clear();
                }
                self.cut.push_str(&e.text[a..b]);
                e.set_selection(a, b);
                e.insert("");
                self.cutting = true;
                self.mark = None;
                return Effect::Copy(self.cut.clone());
            }
            Stroke::Alt('6') => {
                let (mut a, mut b) = e.range();
                if a == b {
                    a = start_of(&e.text, at);
                    b = (end_of(&e.text, at) + 1).min(e.text.len());
                }
                self.cut = e.text[a..b].to_owned();
                self.mark = None;
                e.set_caret(at);
                return Effect::Copy(self.cut.clone());
            }
            Stroke::Ctrl('u') => return Effect::Paste { after: false },
            Stroke::Alt('u') => e.undo(),
            Stroke::Alt('e') => e.redo(),
            Stroke::Ctrl('6' | '^') | Stroke::Alt('a') => {
                self.mark = match mark {
                    Some(_) => None,
                    None => Some(at),
                };
                if self.mark.is_none() {
                    e.set_caret(at);
                }
            }
            Stroke::Ctrl('a') | Stroke::Home => go(e, mark, start_of(&e.text, at)),
            Stroke::Ctrl('e') | Stroke::End => go(e, mark, end_of(&e.text, at)),
            Stroke::Ctrl('y') | Stroke::PageUp => {
                go(
                    e,
                    mark,
                    vertical(&e.text, at, page.saturating_sub(2).max(1), false),
                );
            }
            Stroke::Ctrl('v') | Stroke::PageDown => {
                go(
                    e,
                    mark,
                    vertical(&e.text, at, page.saturating_sub(2).max(1), true),
                );
            }
            Stroke::Ctrl('p') => go(e, mark, vertical(&e.text, at, 1, false)),
            Stroke::Ctrl('n') => go(e, mark, vertical(&e.text, at, 1, true)),
            Stroke::Up if mark.is_some() => go(e, mark, vertical(&e.text, at, 1, false)),
            Stroke::Down if mark.is_some() => go(e, mark, vertical(&e.text, at, 1, true)),
            Stroke::Ctrl('b') => go(e, mark, before(&e.text, at)),
            Stroke::Ctrl('f') => go(e, mark, after(&e.text, at)),
            Stroke::Left if mark.is_some() => go(e, mark, before(&e.text, at)),
            Stroke::Right if mark.is_some() => go(e, mark, after(&e.text, at)),
            Stroke::Alt('\\' | '|') => go(e, mark, 0),
            Stroke::Alt('/' | '?') => go(e, mark, e.text.len()),
            Stroke::Ctrl(c @ ('d' | 'h')) => {
                let (a, b) = match e.range() {
                    (a, b) if a < b => (a, b),
                    _ if c == 'd' => (at, after(&e.text, at)),
                    _ => (before(&e.text, at), at),
                };
                e.set_selection(a, b);
                e.insert("");
            }
            Stroke::Ctrl('c') => {
                let line = e.text[..at].matches('\n').count() + 1;
                let lines = e.text.matches('\n').count() + 1;
                let column = e.text[start_of(&e.text, at)..at].chars().count() + 1;
                return Effect::Say(tf!(
                    "Line {line} of {lines}, column {column}",
                    line,
                    lines,
                    column
                ));
            }
            _ => {
                // Typing over a marked text ends the mark.
                self.mark = None;
                return Effect::Other;
            }
        }
        Effect::Done
    }

    fn line_key(&mut self, stroke: Stroke, e: &mut TextEdit) -> Effect {
        let Some(line) = &mut self.line else {
            return Effect::Done;
        };
        match stroke {
            Stroke::Char(c) if c.is_ascii_digit() => line.push(c),
            Stroke::Backspace => drop(line.pop()),
            Stroke::Escape | Stroke::Ctrl('c') => self.line = None,
            Stroke::Enter => {
                if let Ok(number) = line.parse::<usize>() {
                    go(e, self.mark, vertical(&e.text, 0, number.max(1) - 1, true));
                }
                self.line = None;
            }
            _ => {}
        }
        Effect::Done
    }
}

fn before(t: &str, at: usize) -> usize {
    t[..at]
        .chars()
        .next_back()
        .map_or(at, |c| at - c.len_utf8())
}

fn after(t: &str, at: usize) -> usize {
    t[at..].chars().next().map_or(at, |c| at + c.len_utf8())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_cut_together_and_found_by_number() {
        let mut e = TextEdit::new("a\nb\nc\nd");
        e.set_caret(2);
        let mut nano = Nano::default();
        let mut press = |stroke, e: &mut TextEdit| nano.stroke(stroke, e, 10);
        assert_eq!(press(Stroke::Ctrl('k'), &mut e), Effect::Copy("b\n".into()));
        assert_eq!(
            press(Stroke::Ctrl('k'), &mut e),
            Effect::Copy("b\nc\n".into())
        );
        assert_eq!(e.text, "a\nd");
        press(Stroke::Alt('u'), &mut e);
        assert_eq!(e.text, "a\nc\nd");
        assert_eq!(press(Stroke::Ctrl('_'), &mut e), Effect::Done);
        for stroke in [Stroke::Char('3'), Stroke::Enter] {
            press(stroke, &mut e);
        }
        assert_eq!(e.focus, 4);
        press(Stroke::Ctrl('6'), &mut e);
        press(Stroke::Ctrl('p'), &mut e);
        assert_eq!(e.range(), (2, 4));
        assert_eq!(press(Stroke::Ctrl('k'), &mut e), Effect::Copy("c\n".into()));
        assert_eq!(press(Stroke::Char('x'), &mut e), Effect::Other);
        press(Stroke::Ctrl('v'), &mut e);
        assert_eq!(e.focus, 2);
        assert_eq!(press(Stroke::Alt('r'), &mut e), Effect::Replace);
    }
}
