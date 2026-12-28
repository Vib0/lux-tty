//! Looking for text in the editor, and replacing it.

use std::ops::Range;
use tty_lang::{t, tf};

use regex::RegexBuilder;
use rune::{Color, El, Icon, Key, KeyEvent, Mods, TextEdit, TextHighlight, Tx, col, row};
use rune_kit::{Button, ButtonVariant, FindBar, FindBarAppearance, TextInput};

use crate::editor::LARGEST;
use crate::icons;
use crate::keys::{MAC, main, shown};
use crate::layout::PaneId;
use crate::look::Look;
use crate::state::{Window, field};
use crate::view::icon_button;

/// Beyond this many finds nobody counts.
const MOST: usize = 5000;

pub struct Find {
    query: TextEdit,
    /// What takes the place of what is found.
    with: TextEdit,
    /// The line for replacing is shown.
    replacing: bool,
    /// Capital and small letters are different.
    exact: bool,
    found: Vec<Range<usize>>,
    at: Option<usize>,
}

impl Find {
    pub fn new(query: &str) -> Find {
        Find {
            query: field(query),
            with: field(""),
            replacing: false,
            exact: false,
            found: Vec::new(),
            at: None,
        }
    }

    /// Looks again, and goes on from where the caret is.
    pub fn search(&mut self, e: &TextEdit) {
        self.found = find(&e.text, &self.query.text, self.exact, MOST);
        let caret = e.range().0;
        let next = self.found.iter().position(|r| r.start >= caret);
        self.at = next.or((!self.found.is_empty()).then_some(0));
    }

    /// What to mark in the text.
    pub fn highlights(&self, l: &Look) -> impl Iterator<Item = TextHighlight> {
        let found = self.found.iter().enumerate();
        found.map(|(at, r)| l.kit.find_highlight(r.clone(), self.at == Some(at)))
    }

    /// The next place, or the one before.
    pub fn step(&mut self, e: &TextEdit, forward: bool) -> Option<Range<usize>> {
        let count = self.found.len();
        let at = self.at?.min(count.checked_sub(1)?);
        let to = match forward {
            // The first step goes to the one that is shown already.
            true if !is_picked(e, &self.found[at]) => at,
            true => (at + 1) % count,
            false => (at + count - 1) % count,
        };
        self.at = Some(to);
        Some(self.found[to].clone())
    }

    /// Replaces what is selected if it was found. True when it did.
    fn replace(&mut self, e: &mut TextEdit) -> bool {
        self.search(e);
        let here = self.at.map(|at| self.found[at].clone());
        let Some(here) = here.filter(|r| is_picked(e, r)) else {
            return false;
        };
        put(e, here.clone(), &self.with.text);
        e.set_caret(here.start + self.with.text.len());
        self.search(e);
        true
    }

    /// Replaces everything that is found and says how much that was. `None` when the text would
    /// be longer than `most` bytes then.
    fn replace_all(&mut self, e: &mut TextEdit, most: usize) -> Option<usize> {
        let found = find(&e.text, &self.query.text, self.exact, usize::MAX);
        let (Some(first), Some(last)) = (found.first(), found.last()) else {
            return Some(0);
        };
        let with = &self.with.text;
        let gone: usize = found.iter().map(Range::len).sum();
        let kept = e.text.len() - gone;
        let length = with.len().saturating_mul(found.len()).saturating_add(kept);
        if length > most.max(e.text.len()) {
            return None;
        }
        let whole = first.start..last.end;
        let mut new = String::new();
        let mut from = whole.start;
        // The caret stays at the text it is at.
        let caret = e.range().0;
        let mut to = caret;
        for r in &found {
            new.push_str(&e.text[from..r.start]);
            if r.start < caret {
                let over = r.end.min(caret) - r.start;
                to = to - over + with.len();
            }
            new.push_str(with);
            from = r.end;
        }
        put(e, whole, &new);
        e.set_caret(to);
        self.search(e);
        Some(found.len())
    }
}

fn is_picked(e: &TextEdit, found: &Range<usize>) -> bool {
    e.range() == (found.start, found.end)
}

/// As one step to undo.
fn put(e: &mut TextEdit, range: Range<usize>, text: &str) {
    e.undo_group(|e| {
        e.set_selection(range.start, range.end);
        e.insert(text);
    });
}

/// Accents always count: what is found may be replaced.
fn find(text: &str, what: &str, exact: bool, most: usize) -> Vec<Range<usize>> {
    if what.is_empty() {
        return Vec::new();
    }
    let mut pattern = RegexBuilder::new(&regex::escape(what));
    match pattern.case_insensitive(!exact).build() {
        Ok(pattern) => {
            let found = pattern.find_iter(text).take(most);
            found.map(|m| m.range()).collect()
        }
        // Too long for a pattern.
        Err(_) => {
            let found = text.match_indices(what).take(most);
            found.map(|(at, _)| at..at + what.len()).collect()
        }
    }
}

fn find_key(id: PaneId) -> String {
    format!("find-{}", id.0)
}

fn with_key(id: PaneId) -> String {
    format!("replace-{}", id.0)
}

impl Window {
    fn find(&mut self, id: PaneId) -> Option<&mut Find> {
        self.editor(id)?.find.as_mut()
    }

    /// Opens the search of an editor, or goes back to it. What is selected is looked for.
    pub fn open_find(&mut self, id: PaneId, tx: &mut Tx) {
        let Some(editor) = self.editor(id) else {
            return;
        };
        let picked = editor.text.selected();
        let one_line = !picked.is_empty() && !picked.contains('\n');
        let picked = one_line.then(|| picked.to_owned());
        let find = editor.find.get_or_insert_with(|| Find::new(""));
        if let Some(picked) = picked {
            find.query = field(&picked);
        }
        find.search(&editor.text);
        tx.focus_when_shown(find_key(id), false);
    }

    pub fn open_replace(&mut self, id: PaneId, tx: &mut Tx) {
        self.open_find(id, tx);
        self.show_replace(id, true, tx);
    }

    fn show_replace(&mut self, id: PaneId, show: bool, tx: &mut Tx) {
        let Some(find) = self.find(id) else { return };
        find.replacing = show;
        let key = match show && !find.query.text.is_empty() {
            true => with_key(id),
            false => find_key(id),
        };
        tx.focus_when_shown(key, false);
    }

    pub fn close_find(&mut self, id: PaneId, tx: &mut Tx) {
        if let Some(editor) = self.editor(id) {
            editor.find = None;
        }
        tx.focus_when_shown(crate::editor::key(id), false);
    }

    pub fn step_find(&mut self, id: PaneId, forward: bool, tx: &mut Tx) {
        let Some(editor) = self.editor(id) else {
            return;
        };
        let find = editor.find.as_mut();
        let Some(range) = find.and_then(|f| f.step(&editor.text, forward)) else {
            return;
        };
        editor.text.set_selection(range.start, range.end);
        editor.show_caret(id, range.start, tx);
    }

    /// Replaces the one that is selected and goes to the next. When none is, it only goes there.
    fn replace_one(&mut self, id: PaneId, tx: &mut Tx) {
        let Some(editor) = self.editor(id) else {
            return;
        };
        let Some(find) = &mut editor.find else { return };
        if find.replace(&mut editor.text) {
            editor.text_replaced();
        }
        self.step_find(id, true, tx);
    }

    fn replace_all(&mut self, id: PaneId) {
        let Some(editor) = self.editor(id) else {
            return;
        };
        let Some(find) = &mut editor.find else { return };
        let count = find.replace_all(&mut editor.text, LARGEST as usize);
        editor.text_replaced();
        self.say(match count {
            Some(count) => tf!("{count} replaced", count),
            None => t("Not replaced: result exceeds the 2 MB limit").to_owned(),
        });
    }

    fn match_case(&mut self, id: PaneId) {
        let Some(editor) = self.editor(id) else {
            return;
        };
        if let Some(find) = &mut editor.find {
            find.exact = !find.exact;
            find.search(&editor.text);
        }
    }

    /// A key in the field for what is looked for.
    fn query_key(&mut self, id: PaneId, event: &KeyEvent, tx: &mut Tx) -> bool {
        let replacing = self.find(id).is_some_and(|f| f.replacing);
        if replacing && event.key == Key::Tab && event.mods == Mods::default() {
            tx.focus_when_shown(with_key(id), false);
            return true;
        }
        self.find_bar_key(id, event, tx)
    }

    /// A key in the field for what comes instead.
    fn with_key(&mut self, id: PaneId, event: &KeyEvent, tx: &mut Tx) -> bool {
        let mods = event.mods;
        if event.key == Key::Tab && mods.shift && !mods.ctrl && !mods.alt {
            tx.focus_when_shown(find_key(id), false);
            return true;
        }
        self.find_bar_key(id, event, tx)
    }

    /// A key anywhere in the bar.
    fn find_bar_key(&mut self, id: PaneId, event: &KeyEvent, tx: &mut Tx) -> bool {
        let mods = event.mods;
        let ctrl = main(mods) && !mods.shift && !mods.alt;
        let alt = mods.alt && !mods.shift && !mods.ctrl;
        let letter = match &event.key {
            Key::Command(c) => Some(c.to_ascii_lowercase()),
            Key::Text(text) => text.chars().next().map(|c| c.to_ascii_lowercase()),
            _ => None,
        };
        match (&event.key, letter) {
            (_, Some('f')) if ctrl => tx.focus_when_shown(find_key(id), false),
            (_, Some('f')) if MAC && mods.cmd && mods.shift => self.show_replace(id, true, tx),
            (_, Some('h')) if ctrl => self.show_replace(id, true, tx),
            (_, Some('s')) if ctrl => self.save_file(id, None),
            (_, Some('c')) if alt => self.match_case(id),
            (Key::Function(3), _) => self.step_find(id, !mods.shift, tx),
            (Key::Escape, _) => self.close_find(id, tx),
            _ => return false,
        }
        true
    }
}

/// A button that stays on.
fn switch(l: &'static Look, key: &str, symbol: &'static Icon, help: &str, on: bool) -> El {
    let button = icon_button(l, key, symbol, help)
        .size(26.0, 26.0)
        .focusable(true)
        .press_on_return()
        .keeps_text_selection();
    match on {
        true => button.fill(l.active),
        false => button,
    }
}

/// The bar over the text, while something is looked for.
pub fn bar(l: &'static Look, id: PaneId, find: &Find) -> El {
    let (replacing, any) = (find.replacing, !find.found.is_empty());
    let case = switch(
        l,
        "case",
        &icons::CASE,
        shown(t("Match case (Alt+C)"), t("Match case")),
        find.exact,
    );
    let more = switch(
        l,
        "more",
        &icons::REPLACE,
        shown(t("Replace (Ctrl+H)"), t("Replace (⇧⌘F)")),
        replacing,
    );
    let search = FindBar::new(&find.query)
        .appearance(FindBarAppearance::Inline)
        .matches(find.at, find.found.len())
        .option(case.on_press(move |s: &mut Window| s.match_case(id)))
        .option(more.on_press(move |s: &mut Window, tx: &mut Tx| {
            s.show_replace(id, !replacing, tx);
        }))
        .on_edit_opt(move |s: &mut Window| Some(&mut s.find(id)?.query))
        .on_change(move |s: &mut Window, _| {
            if let Some(editor) = s.editor(id) {
                editor.search();
            }
        })
        .on_key(move |s: &mut Window, event, tx| s.query_key(id, event, tx))
        .on_step(move |s: &mut Window, forward, tx| s.step_find(id, forward, tx))
        .on_close(move |s: &mut Window, tx| s.close_find(id, tx))
        .build(&l.kit)
        .key(find_key(id))
        // The card around it has these.
        .padding(0.0)
        .fill(Color::TRANSPARENT)
        .border_sides([0.0; 4], Color::TRANSPARENT);
    let replace = replacing.then(|| {
        let with = TextInput::new(&find.with)
            .plain()
            .label(t("Replace with"))
            .placeholder(t("Replace with"))
            .leading_icon(&icons::REPLACE)
            .on_edit_opt(move |s: &mut Window| Some(&mut s.find(id)?.with))
            .on_key(move |s: &mut Window, event, tx| s.with_key(id, event, tx))
            .on_submit(move |s: &mut Window, tx: &mut Tx| s.replace_one(id, tx))
            .build(&l.kit)
            .key(with_key(id));
        let button = |name: &str| {
            Button::new(name)
                .variant(ButtonVariant::Ghost)
                .disabled(!any)
        };
        let one = button(t("Replace")).on_press(move |s: &mut Window, tx: &mut Tx| {
            s.replace_one(id, tx);
        });
        let all = button(t("All")).on_press(move |s: &mut Window| s.replace_all(id));
        row()
            .w_full()
            .gap(2.0)
            .items_center()
            .child(col().grow(1.0).min_w(0.0).child(with.w_full()))
            .child(one.build(&l.kit).keeps_text_selection())
            .child(all.build(&l.kit).keeps_text_selection())
    });
    let (kit, c) = (&l.kit, &l.kit.c);
    let card = col()
        .key(format!("find-card-{}", id.0))
        .w(400.0)
        .gap(2.0)
        .padding(4.0)
        .radius(kit.radius.md)
        .fill(c.surface_raised)
        .border(0.5, c.border_base)
        .on_key(move |s: &mut Window, event, tx| s.find_bar_key(id, event, tx))
        .child(search)
        .children(replace);
    kit.elevate(card, &kit.elevation.floating)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn looking(query: &str, with: &str, text: &str, caret: usize) -> (Find, TextEdit) {
        let mut e = TextEdit::new(text);
        e.set_caret(caret);
        let mut find = Find::new(query);
        find.with = field(with);
        find.search(&e);
        (find, e)
    }

    #[test]
    fn it_finds_what_is_written() {
        let found = |what, exact| find("Port port PORT", what, exact, MOST).len();
        let places = |text, what| -> Vec<(usize, usize)> {
            let found = find(text, what, false, MOST);
            found.iter().map(|r| (r.start, r.end)).collect()
        };
        assert_eq!(found("port", false), 3);
        assert_eq!(found("port", true), 1);
        assert_eq!(found("", false), 0);
        assert_eq!(places("a.b axb (", "."), [(1, 2)]);
        assert_eq!(places("a.b axb (", "("), [(8, 9)]);
        // Replacing one of these must not touch the other.
        assert_eq!(places("Straße STRASSE", "strasse"), [(8, 15)]);
        assert_eq!(places("Ä a", "a"), [(3, 4)]);
        assert_eq!(places("Ä a", "ä"), [(0, 2)]);
    }

    #[test]
    fn one_after_the_other_is_replaced() {
        let (mut find, mut e) = looking("a", "aa", "a b a", 0);
        assert!(!find.replace(&mut e), "none is selected yet");
        for after in ["aa b a", "aa b aa"] {
            let next = find.step(&e, true).unwrap();
            e.set_selection(next.start, next.end);
            assert!(find.replace(&mut e));
            assert_eq!(e.text, after);
        }
        e.undo();
        assert_eq!(e.text, "aa b a");
    }

    #[test]
    fn all_are_replaced_in_one_step() {
        let text = "ä foo\nFoo $1 foo end";
        let (mut find, mut e) = looking("foo", "$1é", text, text.len() - 3);
        assert_eq!(find.replace_all(&mut e, 100), Some(3));
        assert_eq!(e.text, "ä $1é\n$1é $1 $1é end");
        assert_eq!(&e.text[e.focus..], "end");
        assert!(find.found.is_empty());
        e.undo();
        assert_eq!(e.text, text);
        // More than are shown, a caret inside of one, and nothing in their place.
        let text = "ab".repeat(MOST + 7);
        let (mut find, mut e) = looking("AB", "", &text, 3);
        assert_eq!(find.found.len(), MOST);
        assert_eq!(find.replace_all(&mut e, 0), Some(MOST + 7));
        assert_eq!((e.text.as_str(), e.focus), ("", 0));
    }

    #[test]
    fn a_text_does_not_grow_without_end() {
        let (mut find, mut e) = looking("a", "bbb", "aaaa", 0);
        assert_eq!(find.replace_all(&mut e, 11), None);
        assert_eq!(e.text, "aaaa");
        assert_eq!(find.replace_all(&mut e, 12), Some(4));
    }
}
