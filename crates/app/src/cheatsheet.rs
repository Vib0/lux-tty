//! The window with all hotkeys, where each can be changed by pressing the new one.

use rune::{El, Key, KeyEvent, TextEdit, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Kit, TextInput};
use tty_lang::{later, t, tf};

use crate::actions::Action;
use crate::dialogs::{Dialog, primary};
use crate::hotkeys::{self, Chord, GROUPS};
use crate::keys::MAC;
use crate::layout::Side;
use crate::look::{BODY, Look, SMALL, STRONG, Through};
use crate::state::Window;

#[derive(Default)]
pub struct Sheet {
    search: TextEdit,
    /// The one that waits for its new key.
    changing: Option<Action>,
    /// A key that was pressed for it, which another one has.
    taken: Option<(Chord, Action)>,
    refused: Option<String>,
}

/// Three of these side by side.
const COLUMN: f32 = 284.0;

fn name(action: Action) -> &'static str {
    let own = own_name(action).map(t);
    own.unwrap_or_else(|| action.name().trim_end_matches('…'))
}

fn english(action: Action) -> &'static str {
    let own = own_name(action);
    own.unwrap_or_else(|| action.english().trim_end_matches('…'))
}

/// What an action is called here, if not as in other places.
fn own_name(action: Action) -> Option<&'static str> {
    Some(match action {
        Action::Go(Side::Left) => later("Pane to the left"),
        Action::Go(Side::Right) => later("Pane to the right"),
        Action::Go(Side::Up) => later("Pane above"),
        Action::Go(Side::Down) => later("Pane below"),
        Action::Log => later("Session log"),
        _ => return None,
    })
}

impl Window {
    pub fn show_hotkeys(&mut self, tx: &mut Tx) {
        self.show(Dialog::Hotkeys(Box::default()), tx);
    }

    fn sheet(&mut self) -> Option<&mut Sheet> {
        match &mut self.dialog {
            Some(Dialog::Hotkeys(sheet)) => Some(sheet),
            _ => None,
        }
    }

    /// Whether the next key press is a new hotkey.
    pub fn takes_hotkey(&self) -> bool {
        matches!(&self.dialog, Some(Dialog::Hotkeys(sheet)) if sheet.changing.is_some())
            && self.questions.is_empty()
    }

    pub fn press_hotkey(&mut self, event: &KeyEvent, tx: &mut Tx) {
        let Some(action) = self.sheet().and_then(|s| s.changing) else {
            return;
        };
        if event.mods.is_empty() {
            match event.key {
                Key::Escape => return self.stop_hotkey(),
                Key::Backspace | Key::Delete => return self.give_hotkey(action, None, tx),
                _ => {}
            }
        }
        let Some(chord) = Chord::of(event, MAC) else {
            return;
        };
        let refused = chord.refusal(action, MAC);
        let holder = hotkeys::holder(&self.settings.hotkeys, chord, MAC);
        match (refused, holder.filter(|other| *other != action)) {
            (None, None) => self.give_hotkey(action, Some(chord), tx),
            (refused, holder) => {
                if let Some(sheet) = self.sheet() {
                    sheet.refused = refused.map(|why| format!("{}: {why}", chord.shown(MAC)));
                    sheet.taken = holder.filter(|_| refused.is_none()).map(|h| (chord, h));
                }
            }
        }
    }

    fn change_hotkey(&mut self, action: Action) {
        if let Some(sheet) = self.sheet() {
            sheet.changing = Some(action);
            sheet.taken = None;
            sheet.refused = None;
        }
    }

    fn stop_hotkey(&mut self) {
        if let Some(sheet) = self.sheet() {
            sheet.changing = None;
            sheet.taken = None;
            sheet.refused = None;
        }
    }

    fn give_hotkey(&mut self, action: Action, chord: Option<Chord>, tx: &mut Tx) {
        hotkeys::set(&mut self.settings.hotkeys, action, chord, MAC);
        self.stop_hotkey();
        self.keep_hotkeys(tx);
    }

    /// Back to the usual key, unless something else was given it since.
    fn reset_hotkey(&mut self, action: Action, tx: &mut Tx) {
        let usual = hotkeys::usual(action, MAC);
        let holder = usual.and_then(|c| hotkeys::holder(&self.settings.hotkeys, c, MAC));
        match (usual, holder.filter(|other| *other != action)) {
            (Some(chord), Some(other)) => {
                if let Some(sheet) = self.sheet() {
                    sheet.refused = None;
                    sheet.taken = Some((chord, other));
                }
            }
            _ => self.give_hotkey(action, usual, tx),
        }
    }

    fn reset_hotkeys(&mut self, tx: &mut Tx) {
        self.settings.hotkeys.clear();
        self.stop_hotkey();
        self.keep_hotkeys(tx);
    }

    fn keep_hotkeys(&mut self, tx: &mut Tx) {
        self.save_settings();
        self.hotkeys_changed(tx);
    }
}

pub fn view(s: &Window, l: &'static Look, sheet: &Sheet, layer: &mut Vec<El>) {
    let search = TextInput::new(&sheet.search)
        .label(t("Search hotkeys"))
        .placeholder(t("Search"))
        .on_edit_opt(|s: &mut Window| s.sheet().map(|sheet| &mut sheet.search))
        .build(&l.kit)
        .key(s.first())
        .w_full();
    let wanted = sheet.search.text.trim().to_lowercase();
    let fits = |name: &str, keys: &str| {
        let words = format!("{name} {keys}").to_lowercase();
        wanted.split_whitespace().all(|part| words.contains(part))
    };
    let mut columns: Vec<El> = Vec::new();
    let mut short = col().w(COLUMN).gap(18.0);
    let mut any_short = false;
    for (title, lines) in GROUPS {
        let mut shown: Vec<El> = Vec::new();
        for line_of in lines.iter() {
            let action = line_of.0;
            let keys = hotkeys::shown(&s.settings.hotkeys, action, MAC);
            if fits(name(action), &keys) || fits(english(action), &keys) {
                shown.push(line(s, l, sheet, action));
            }
        }
        // The tabs of a Mac by their number can't be changed.
        if MAC
            && *title == "Tabs and panes"
            && (fits("Tab 1 to 9", "⌘1") || fits(t("Tab 1 to 9"), "⌘1"))
        {
            shown.push(fixed(l, t("Tab 1 to 9"), &["⌘", "1–9"]));
        }
        if shown.is_empty() {
            continue;
        }
        let group = col()
            .w_full()
            .gap(1.0)
            .child(text(t(title)).font(STRONG).color(l.accent).px(8.0).pb(4.0))
            .children(shown);
        // The short ones share a column.
        match *title {
            "Hosts and files" | "Remote desktops" | "General" => {
                short = short.child(group);
                any_short = true;
            }
            _ => columns.push(col().w(COLUMN).child(group)),
        }
    }
    columns.extend(any_short.then_some(short));
    let none = columns.is_empty().then(|| {
        text(t("No matching hotkey"))
            .font(BODY)
            .color(l.muted)
            .px(8.0)
    });
    let list = row()
        .w_full()
        .min_h(400.0)
        .items_start()
        .gap(18.0)
        .flex_wrap()
        .children(columns)
        .children(none);
    let changed = !s.settings.hotkeys.is_empty();
    let reset = changed.then(|| {
        Button::new(t("Reset all"))
            .variant(ButtonVariant::Ghost)
            .on_press(Window::reset_hotkeys)
            .build(&l.kit)
    });
    let footer = row()
        .w_full()
        .gap(8.0)
        .items_center()
        .children(reset)
        .child(el().grow(1.0))
        .child(primary(l, t("Close"), false, Window::close_dialog));
    s.frame(t("Hotkeys"), 940.0, Window::close_dialog)
        .body_scrollable(true)
        .child(
            col()
                .w_full()
                .gap(14.0)
                .child(search)
                .child(list)
                .child(status(s, l, sheet)),
        )
        .footer(footer)
        .build(&see_through(s, l, layer), layer);
}

/// What is behind the window shows through a little, unless transparency is off.
/// Blurred, so the words there don't run into the ones here.
fn see_through(s: &Window, l: &Look, layer: &mut Vec<El>) -> Kit {
    let mut kit = l.kit.clone();
    let solid = match crate::themes::through(&s.settings) {
        Through::Off => return kit,
        Through::Light => 0.76,
        Through::Strong => 0.64,
    };
    kit.c.layer_01 = kit.c.layer_01.alpha(solid);
    kit.c.scrim = kit.c.scrim.alpha(kit.c.scrim.a * 0.4);
    let blur = el()
        .key("behind-hotkeys")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .inert()
        .backdrop_blur(8.0);
    layer.push(blur);
    kit
}

fn cap(l: &Look, label: &str, lit: bool) -> El {
    row()
        .h(20.0)
        .min_w(20.0)
        .px(5.0)
        .center()
        .radius(5.0)
        .fill(l.hover)
        .border(1.0, if lit { l.accent.alpha(0.6) } else { l.line })
        .child(
            text(label)
                .font(SMALL)
                .color(if lit { l.accent } else { l.text }),
        )
}

fn entry(l: &Look, label: &str) -> El {
    row()
        .w_full()
        .h(28.0)
        .px(8.0)
        .gap(8.0)
        .items_center()
        .radius(6.0)
        .child(
            text(label)
                .font(BODY)
                .color(l.text)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
}

fn fixed(l: &Look, label: &str, caps: &[&str]) -> El {
    let caps = caps.iter().map(|c| cap(l, c, false));
    entry(l, label).child(row().gap(3.0).children(caps))
}

fn line(s: &Window, l: &'static Look, sheet: &Sheet, action: Action) -> El {
    let changing = sheet.changing == Some(action);
    let own = &s.settings.hotkeys;
    let chord = hotkeys::chord(own, action, MAC);
    let lit = chord != hotkeys::usual(action, MAC);
    let keys = match chord {
        _ if changing => vec![text(t("Press keys")).font(SMALL).color(l.accent)],
        Some(chord) => chord.caps(MAC).iter().map(|c| cap(l, c, lit)).collect(),
        None => vec![
            text(t("None"))
                .font(SMALL)
                .color(if lit { l.accent } else { l.faint }),
        ],
    };
    let shown = hotkeys::shown(own, action, MAC);
    let line = entry(l, name(action))
        .key(format!("hotkey-{}", name(action)))
        .role("button")
        .label(format!("{}: {}", name(action), shown))
        .child(row().gap(3.0).children(keys))
        .on_press(move |s: &mut Window| s.change_hotkey(action));
    match changing {
        true => line.fill(l.active),
        false => line.hover_fill(l.hover),
    }
}

/// What to do, and what can be done with the one that is being changed. As tall either way.
fn status(s: &Window, l: &'static Look, sheet: &Sheet) -> El {
    let status = row().w_full().h(30.0).px(8.0).gap(8.0).items_center();
    let words = |words: String, color| text(words).font(SMALL).color(color).grow(1.0).min_w(0.0);
    let button = |label: &str| Button::new(label).variant(ButtonVariant::Ghost);
    let Some(action) = sheet.changing else {
        return status.child(words(t("Click a hotkey to change it").into(), l.muted));
    };
    if let Some((chord, other)) = sheet.taken {
        let taken = tf!(
            "{keys} is used by {action}",
            keys = chord.shown(MAC),
            action = name(other)
        );
        return status
            .child(words(taken, l.prod))
            .child(
                button(t("Cancel"))
                    .on_press(|s: &mut Window, _: &mut Tx| s.stop_hotkey())
                    .build(&l.kit),
            )
            .child(
                Button::new(t("Replace"))
                    .variant(ButtonVariant::Contrast)
                    .on_press(move |s: &mut Window, tx: &mut Tx| {
                        s.give_hotkey(action, Some(chord), tx)
                    })
                    .build(&l.kit),
            );
    }
    let (said, color) = match &sheet.refused {
        Some(refused) => (refused.clone(), l.prod),
        None => {
            let ask = tf!(
                "{action}: press the new keys. Esc cancels.",
                action = name(action)
            );
            (ask, l.muted)
        }
    };
    let changed = hotkeys::chord(&s.settings.hotkeys, action, MAC) != hotkeys::usual(action, MAC);
    let reset = changed.then(|| {
        button(t("Reset"))
            .on_press(move |s: &mut Window, tx: &mut Tx| s.reset_hotkey(action, tx))
            .build(&l.kit)
    });
    status.child(words(said, color)).children(reset).child(
        button(t("Remove"))
            .on_press(move |s: &mut Window, tx: &mut Tx| s.give_hotkey(action, None, tx))
            .build(&l.kit),
    )
}
