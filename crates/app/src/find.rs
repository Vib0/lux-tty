//! Looking for text in a terminal's output.

use rune::{El, Key, KeyEvent, TextEdit, Tx, el};
use rune_kit::{FindBar, FindBarAppearance};
use tty_lang::t;

use crate::layout::PaneId;
use crate::look::Look;
use crate::state::{Pane, Window, field};

fn key(id: PaneId) -> String {
    format!("search-{}", id.0)
}

impl Window {
    /// Opens the search of a pane, or goes back to it.
    pub fn open_search(&mut self, id: PaneId, tx: &mut Tx) {
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        if pane.editor.is_some() {
            return self.open_find(id, tx);
        }
        if pane.session.is_some() {
            let find = pane.find.get_or_insert_with(|| field(""));
            // Typing replaces what is there.
            (find.anchor, find.focus) = (0, find.text.len());
            tx.focus_when_shown(key(id), false);
        }
    }

    fn close_search(&mut self, id: PaneId, tx: &mut Tx) {
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.find = None;
            if let Some(session) = &pane.session {
                session.search(String::new());
            }
        }
        self.focus_pane(id, tx);
    }

    fn step_search(&mut self, id: PaneId, up: bool) {
        let session = self.panes.get(&id).and_then(|p| p.session.as_ref());
        if let Some(session) = session {
            session.search_step(up);
        }
    }

    fn search_key(&mut self, id: PaneId, event: &KeyEvent) -> bool {
        match event.key {
            Key::Up => self.step_search(id, true),
            Key::Down => self.step_search(id, false),
            _ => return false,
        }
        true
    }
}

/// The bar over a terminal, while something is looked for.
pub fn bar(l: &'static Look, id: PaneId, pane: &Pane) -> Option<El> {
    let find: &TextEdit = pane.find.as_ref()?;
    let found = pane.screen.as_ref().and_then(|s| s.found);
    let found = found.unwrap_or_default();
    let mut bar = FindBar::new(find)
        .appearance(FindBarAppearance::Floating)
        .matches(found.at, found.total)
        .on_edit_opt(move |s: &mut Window| s.panes.get_mut(&id)?.find.as_mut())
        .on_change(move |s: &mut Window, _| {
            if let Some(pane) = s.panes.get(&id)
                && let (Some(find), Some(session)) = (&pane.find, &pane.session)
            {
                session.search(find.text.clone());
            }
        })
        .on_step(move |s: &mut Window, down, _| s.step_search(id, !down))
        // It starts at the newest output, so Enter goes on to older.
        .on_enter(move |s: &mut Window, forward, _| {
            s.step_search(id, forward);
            true
        })
        .on_key(move |s: &mut Window, event, _| s.search_key(id, event))
        .on_close(move |s: &mut Window, tx| s.close_search(id, tx));
    if found.too_many {
        bar = bar.status_text(t("Too many matches"));
    }
    let bar = bar.build(&l.kit).key(key(id));
    let place = el().pin(None, Some(8.0), Some(14.0), None);
    Some(place.cursor(rune::Cursor::Default).child(bar))
}
