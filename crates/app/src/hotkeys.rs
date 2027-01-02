//! Which key does what. The settings only have what was changed, the rest is the table here.

use std::collections::BTreeMap;
use tty_lang::{later, t};

use rune::{Key, KeyEvent};

use crate::actions::Action;
use crate::layout::Side;

/// The user's own keys, by the names of the table. Empty: none.
pub type Own = BTreeMap<String, String>;

/// A key with what is held for it. `cmd` is only that of a Mac.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chord {
    ctrl: bool,
    alt: bool,
    shift: bool,
    cmd: bool,
    key: Name,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Name {
    Char(char),
    Function(u8),
    /// One of [`NAMED`].
    Named(&'static str),
}

/// The keys with a name: how they are stored, shown, and shown on a Mac.
const NAMED: &[(&str, &str, &str)] = &[
    ("tab", "Tab", "⇥"),
    ("left", "Left", "←"),
    ("right", "Right", "→"),
    ("up", "Up", "↑"),
    ("down", "Down", "↓"),
    ("home", "Home", "↖"),
    ("end", "End", "↘"),
    ("pageup", "PageUp", "⇞"),
    ("pagedown", "PageDown", "⇟"),
    ("insert", "Insert", "Insert"),
    ("delete", "Delete", "⌦"),
    ("backspace", "Backspace", "⌫"),
    ("enter", "Enter", "⏎"),
    ("escape", "Esc", "⎋"),
    ("space", "Space", "Space"),
];

impl Chord {
    /// None for a key that can't be part of one.
    pub fn of(event: &KeyEvent, mac: bool) -> Option<Chord> {
        let mods = event.mods;
        let key = match &event.key {
            Key::Command(' ') => Name::Named("space"),
            Key::Command(c) => Name::Char(c.to_ascii_lowercase()),
            // Off a Mac, Ctrl with Alt is AltGr, and what that types is text.
            Key::Text(_) if !mac && mods.ctrl && mods.alt => return None,
            Key::Text(text) if text == " " => Name::Named("space"),
            Key::Text(text) => Name::Char(text.chars().next()?.to_ascii_lowercase()),
            Key::Function(n) => Name::Function(*n),
            Key::Tab => Name::Named("tab"),
            Key::Left => Name::Named("left"),
            Key::Right => Name::Named("right"),
            Key::Up => Name::Named("up"),
            Key::Down => Name::Named("down"),
            Key::Home => Name::Named("home"),
            Key::End => Name::Named("end"),
            Key::PageUp => Name::Named("pageup"),
            Key::PageDown => Name::Named("pagedown"),
            Key::Insert => Name::Named("insert"),
            Key::Delete => Name::Named("delete"),
            Key::Backspace => Name::Named("backspace"),
            Key::Enter => Name::Named("enter"),
            Key::Escape => Name::Named("escape"),
            _ => return None,
        };
        let chord = Chord {
            ctrl: mods.ctrl,
            alt: mods.alt,
            shift: mods.shift,
            cmd: mac && mods.cmd,
            key,
        };
        Some(chord.even())
    }

    /// Plus and equals share a key, and which one needs Shift depends on the layout.
    fn even(mut self) -> Chord {
        if matches!(self.key, Name::Char('+' | '=')) {
            self.key = Name::Char('+');
            self.shift = false;
        }
        self
    }

    fn parse(text: &str) -> Option<Chord> {
        let (mut ctrl, mut alt, mut shift, mut cmd) = (false, false, false, false);
        let mut key = None;
        for part in text.split('+') {
            if key.is_some() {
                return None;
            }
            match part {
                "ctrl" => ctrl = true,
                "alt" => alt = true,
                "shift" => shift = true,
                "cmd" => cmd = true,
                "plus" => key = Some(Name::Char('+')),
                _ => {
                    let named = NAMED.iter().find(|n| n.0 == part);
                    let function = part.strip_prefix('f').and_then(|n| n.parse().ok());
                    let mut chars = part.chars();
                    key = Some(match (named, function, chars.next(), chars.next()) {
                        (Some(named), ..) => Name::Named(named.0),
                        (None, Some(n @ 1..=24), ..) => Name::Function(n),
                        (None, None, Some(c), None) => Name::Char(c.to_ascii_lowercase()),
                        _ => return None,
                    });
                }
            }
        }
        let chord = Chord {
            ctrl,
            alt,
            shift,
            cmd,
            key: key?,
        };
        Some(chord.even())
    }

    /// As it is in the settings, and as the menu of a Mac reads it.
    pub fn stored(self) -> String {
        let held = [
            (self.ctrl, "ctrl"),
            (self.alt, "alt"),
            (self.shift, "shift"),
            (self.cmd, "cmd"),
        ];
        let mut parts: Vec<String> = held
            .iter()
            .filter(|(on, _)| *on)
            .map(|(_, name)| (*name).to_owned())
            .collect();
        parts.push(match self.key {
            Name::Char('+') => "plus".into(),
            Name::Char(c) => c.into(),
            Name::Function(n) => format!("f{n}"),
            Name::Named(name) => name.into(),
        });
        parts.join("+")
    }

    /// One for each key on the keyboard, in the order they are written here.
    pub fn caps(self, mac: bool) -> Vec<String> {
        let held = [
            (self.ctrl, "Ctrl", "⌃"),
            (self.alt, "Alt", "⌥"),
            (self.shift, "Shift", "⇧"),
            (self.cmd, "Cmd", "⌘"),
        ];
        let mut caps: Vec<String> = held
            .iter()
            .filter(|(on, ..)| *on)
            .map(|&(_, other, apple)| if mac { apple } else { other }.to_owned())
            .collect();
        caps.push(match self.key {
            Name::Char(c) => c.to_uppercase().collect(),
            Name::Function(n) => format!("F{n}"),
            Name::Named(name) => {
                let named = NAMED.iter().find(|n| n.0 == name);
                named.map_or(name, |n| if mac { n.2 } else { n.1 }).into()
            }
        });
        caps
    }

    pub fn shown(self, mac: bool) -> String {
        self.caps(mac).join(if mac { "" } else { "+" })
    }

    /// Why this can't be a hotkey of `action`. Its own usual one always can.
    pub fn refusal(self, action: Action, mac: bool) -> Option<&'static str> {
        if usual(action, mac) == Some(self) {
            return None;
        }
        if self.key == Name::Named("escape") {
            return Some(t("Esc is reserved"));
        }
        if action == Action::CaptureKeys {
            if !self.ctrl || self.cmd {
                return Some(t("Requires Ctrl"));
            }
            if capture_key(self.key).is_none() {
                return Some(t("Use letters, digits, function keys or named keys"));
            }
        }
        match mac {
            true => self.refusal_on_mac(),
            false => self.refusal_elsewhere(),
        }
    }

    fn refusal_on_mac(self) -> Option<&'static str> {
        let tab = self.key == Name::Named("tab");
        if tab && self.ctrl && !self.cmd && !self.alt {
            return None;
        }
        if !self.cmd {
            return Some(t("Requires ⌘"));
        }
        let plain = !self.ctrl && !self.alt && !self.shift;
        match self.key {
            _ if tab || self.key == Name::Named("space") => Some(t("Used by macOS")),
            Name::Char('q' | 'h' | 'm' | '`') if !self.ctrl && !self.shift => {
                Some(t("Used by macOS"))
            }
            Name::Char('c' | 'v' | 'x' | 'a' | 'z' | 's') if plain => Some(t("Used for editing")),
            Name::Char('1'..='9') if plain => Some(t("Used by Go to tab")),
            _ => None,
        }
    }

    fn refusal_elsewhere(self) -> Option<&'static str> {
        const TERMINAL: &str = later("Used by terminal programs");
        const SYSTEM: &str = later("Used by the system");
        match self.key {
            Name::Function(4) if self.alt => return Some(t(SYSTEM)),
            Name::Named("tab") if self.alt => return Some(t(SYSTEM)),
            Name::Named("delete") if self.ctrl && self.alt => return Some(t(SYSTEM)),
            _ => {}
        }
        if !self.ctrl {
            return Some(if self.alt {
                t(TERMINAL)
            } else {
                t("Requires Ctrl")
            });
        }
        if self.alt {
            return None;
        }
        // Ctrl+_ is undo in many programs, with Shift or without.
        let undo = self.key == Name::Char('_') || (self.shift && self.key == Name::Char('-'));
        // With Ctrl alone these are control codes, or move by words in a shell.
        let code = !self.shift
            && match self.key {
                Name::Char(c) => c.is_alphabetic() || "[]\\/@^?".contains(c),
                Name::Named(name) => !matches!(name, "tab" | "pageup" | "pagedown"),
                Name::Function(_) => false,
            };
        (undo || code).then(|| t(TERMINAL))
    }
}

/// The sections of the list, and in each what can have a hotkey: under which name it is stored, and
/// what it has unless that was changed, on a Mac after that.
type Line = (Action, &'static str, &'static str, &'static str);

pub const GROUPS: &[(&str, &[Line])] = &[
    (
        later("Tabs and panes"),
        &[
            (Action::NewTerminal, "new-terminal", "ctrl+shift+t", "cmd+t"),
            (Action::CloseTab, "close-tab", "", ""),
            (Action::NextTab, "next-tab", "ctrl+tab", "ctrl+tab"),
            (
                Action::LastTab,
                "previous-tab",
                "ctrl+shift+tab",
                "ctrl+shift+tab",
            ),
            (Action::SplitRight, "split-right", "ctrl+shift+d", "cmd+d"),
            (
                Action::SplitDown,
                "split-down",
                "ctrl+shift+e",
                "shift+cmd+d",
            ),
            (Action::ClosePane, "close-pane", "ctrl+shift+w", "cmd+w"),
            (
                Action::Go(Side::Left),
                "pane-left",
                "ctrl+shift+left",
                "alt+cmd+left",
            ),
            (
                Action::Go(Side::Right),
                "pane-right",
                "ctrl+shift+right",
                "alt+cmd+right",
            ),
            (
                Action::Go(Side::Up),
                "pane-up",
                "ctrl+shift+up",
                "alt+cmd+up",
            ),
            (
                Action::Go(Side::Down),
                "pane-down",
                "ctrl+shift+down",
                "alt+cmd+down",
            ),
            (Action::Gather, "tile-all", "", ""),
            (Action::Scatter, "separate-tabs", "", ""),
        ],
    ),
    (
        later("Terminal"),
        &[
            (Action::Copy, "copy", "ctrl+shift+c", "cmd+c"),
            (Action::Paste, "paste", "ctrl+shift+v", "cmd+v"),
            (Action::SelectAll, "select-all", "ctrl+shift+a", "cmd+a"),
            (Action::Find, "find", "ctrl+shift+f", "cmd+f"),
            (
                Action::Commands,
                "saved-commands",
                "ctrl+shift+s",
                "shift+cmd+s",
            ),
            (
                Action::Reconnect,
                "reconnect",
                "ctrl+shift+r",
                "shift+cmd+r",
            ),
            (Action::Together, "broadcast", "ctrl+shift+m", "shift+cmd+m"),
            (Action::Log, "session-log", "", ""),
            (Action::Bigger, "larger-text", "ctrl+plus", "cmd+plus"),
            (Action::Smaller, "smaller-text", "ctrl+-", "cmd+-"),
            (Action::NormalSize, "reset-text-size", "ctrl+0", "cmd+0"),
        ],
    ),
    (
        later("Hosts and files"),
        &[
            (Action::NewHost, "new-host", "ctrl+shift+n", "cmd+n"),
            (Action::NewFolder, "new-folder", "", ""),
            (Action::Files, "files", "ctrl+shift+o", "shift+cmd+o"),
            (Action::Sidebar, "sidebar", "ctrl+shift+b", "shift+cmd+b"),
            (Action::Ports, "forward-ports", "", ""),
            (Action::Disks, "disks", "", ""),
        ],
    ),
    (
        later("General"),
        &[
            (Action::Palette, "search", "ctrl+shift+p", "shift+cmd+p"),
            (Action::Settings, "settings", "ctrl+,", "cmd+,"),
            (Action::Hotkeys, "hotkeys", "ctrl+shift+k", "shift+cmd+k"),
            (Action::Safe, "password-safe", "", ""),
            (Action::LockSafe, "lock-password-safe", "", ""),
        ],
    ),
    #[cfg(any(windows, target_os = "linux"))]
    (
        later("Remote desktops"),
        &[(Action::CaptureKeys, "capture-keys", "ctrl+alt+t", "")],
    ),
];

/// The key as the low-level hook understands it, for the ones a Windows layout can map without
/// ambiguity.
fn capture_key(key: Name) -> Option<tty_capture::Key> {
    Some(match key {
        Name::Char(c) if c.is_ascii_alphanumeric() => {
            tty_capture::Key::Char(c.to_ascii_lowercase())
        }
        Name::Function(n) if (1..=24).contains(&n) => tty_capture::Key::Function(n),
        Name::Named(name) => tty_capture::Key::Named(match name {
            "tab" => tty_capture::Named::Tab,
            "left" => tty_capture::Named::Left,
            "right" => tty_capture::Named::Right,
            "up" => tty_capture::Named::Up,
            "down" => tty_capture::Named::Down,
            "home" => tty_capture::Named::Home,
            "end" => tty_capture::Named::End,
            "pageup" => tty_capture::Named::PageUp,
            "pagedown" => tty_capture::Named::PageDown,
            "insert" => tty_capture::Named::Insert,
            "delete" => tty_capture::Named::Delete,
            "backspace" => tty_capture::Named::Backspace,
            "enter" => tty_capture::Named::Enter,
            "escape" => tty_capture::Named::Escape,
            "space" => tty_capture::Named::Space,
            _ => return None,
        }),
        _ => return None,
    })
}

/// The hotkey as the low-level hook understands it.
pub fn capture(chord: Chord) -> Option<tty_capture::Hotkey> {
    if !chord.ctrl || chord.cmd {
        return None;
    }
    Some(tty_capture::Hotkey {
        ctrl: chord.ctrl,
        alt: chord.alt,
        shift: chord.shift,
        key: capture_key(chord.key)?,
    })
}

fn table() -> impl Iterator<Item = &'static Line> {
    GROUPS.iter().flat_map(|(_, lines)| lines.iter())
}

fn line(action: Action) -> Option<&'static Line> {
    table().find(|line| line.0 == action)
}

pub fn usual(action: Action, mac: bool) -> Option<Chord> {
    let line = line(action)?;
    Chord::parse(if mac { line.3 } else { line.2 })
}

/// The user's choice for a line, if it can be read and is allowed.
fn chosen(own: &Own, line: &Line, mac: bool) -> Option<Chord> {
    let chord = Chord::parse(own.get(line.1)?)?;
    chord.refusal(line.0, mac).is_none().then_some(chord)
}

/// What an action has now. An entry that makes no sense counts as none at all.
pub fn chord(own: &Own, action: Action, mac: bool) -> Option<Chord> {
    let mine = line(action)?;
    if own.get(mine.1).is_some_and(String::is_empty) {
        return None;
    }
    if let Some(chord) = chosen(own, mine, mac) {
        // Written twice by hand, the first one has it.
        let mut before = table().take_while(|line| line.0 != action);
        let taken = before.any(|line| chosen(own, line, mac) == Some(chord));
        return (!taken).then_some(chord);
    }
    let chord = usual(action, mac)?;
    // A choice goes before what something else would have by itself.
    let mut others = table().filter(|line| line.0 != action);
    let taken = others.any(|line| chosen(own, line, mac) == Some(chord));
    (!taken).then_some(chord)
}

/// Who has this key.
pub fn holder(own: &Own, pressed: Chord, mac: bool) -> Option<Action> {
    let mut actions = table().map(|line| line.0);
    actions.find(|a| chord(own, *a, mac) == Some(pressed))
}

/// What a key press asks of the app.
pub fn action(own: &Own, event: &KeyEvent, mac: bool) -> Option<Action> {
    if !mac && event.mods.logo {
        return None;
    }
    let pressed = Chord::of(event, mac)?;
    if let Some(action) = holder(own, pressed, mac) {
        return Some(action);
    }
    match pressed.key {
        // The tabs of a Mac by their number.
        Name::Char(c @ '1'..='9')
            if mac && pressed.cmd && !pressed.ctrl && !pressed.alt && !pressed.shift =>
        {
            Some(Action::Tab(c as usize - '1' as usize))
        }
        _ => None,
    }
}

/// How an action's key is written here. Empty: it has none.
pub fn shown(own: &Own, action: Action, mac: bool) -> String {
    chord(own, action, mac).map_or_else(String::new, |c| c.shown(mac))
}

/// Gives an action a key, or none. Whoever had it loses it.
pub fn set(own: &mut Own, action: Action, new: Option<Chord>, mac: bool) {
    while let Some(other) = new.and_then(|new| holder(own, new, mac)) {
        if other == action {
            break;
        }
        put(own, other, None, mac);
    }
    put(own, action, new, mac);
}

/// Keeps only what differs from the usual.
fn put(own: &mut Own, action: Action, new: Option<Chord>, mac: bool) {
    let Some(line) = line(action) else { return };
    match new == usual(action, mac) {
        true => own.remove(line.1),
        false => own.insert(line.1.into(), new.map_or_else(String::new, Chord::stored)),
    };
}

#[cfg(test)]
mod tests {
    use rune::Mods;

    use super::*;

    fn key(key: Key, mods: Mods) -> KeyEvent {
        KeyEvent { key, mods }
    }

    /// Ctrl as it arrives off a Mac.
    fn ctrl() -> Mods {
        Mods::CTRL | Mods::CMD
    }

    fn press(own: &Own, k: Key, mods: Mods) -> Option<Action> {
        action(own, &key(k, mods), false)
    }

    #[test]
    fn the_usual_keys() {
        let own = Own::new();
        let t = Key::Command('t');
        assert_eq!(
            press(&own, t.clone(), ctrl() | Mods::SHIFT),
            Some(Action::NewTerminal)
        );
        // Plain Ctrl is the terminal's.
        assert_eq!(press(&own, t, ctrl()), None);
        for plus in ['+', '='] {
            for mods in [ctrl(), ctrl() | Mods::SHIFT] {
                assert_eq!(press(&own, Key::Command(plus), mods), Some(Action::Bigger));
            }
        }
        assert_eq!(press(&own, Key::Command('-'), ctrl() | Mods::SHIFT), None);
        assert_eq!(shown(&own, Action::Bigger, false), "Ctrl++");
        assert_eq!(shown(&own, Action::Palette, true), "⇧⌘P");
        assert_eq!(shown(&own, Action::LastTab, true), "⌃⇧⇥");
        assert_eq!(shown(&own, Action::CloseTab, false), "");
    }

    #[test]
    fn a_mac_has_its_usual_shortcuts_and_leaves_ctrl_alone() {
        let own = Own::new();
        let press = |k, mods| action(&own, &key(k, mods), true);
        let cmd = Mods::CMD | Mods::LOGO;
        assert_eq!(press(Key::Command('t'), cmd), Some(Action::NewTerminal));
        assert_eq!(press(Key::Command('c'), cmd), Some(Action::Copy));
        assert_eq!(
            press(Key::Command('d'), cmd | Mods::SHIFT),
            Some(Action::SplitDown)
        );
        assert_eq!(press(Key::Tab, Mods::CTRL), Some(Action::NextTab));
        assert_eq!(press(Key::Text("c".into()), Mods::CTRL), None);
        assert_eq!(press(Key::Command('2'), cmd), Some(Action::Tab(1)));
        assert_eq!(press(Key::Command('q'), cmd), None);
    }

    #[test]
    fn every_usual_key_can_be_read_and_is_used_once() {
        for mac in [false, true] {
            let mut seen = Vec::new();
            for line in table() {
                let text = if mac { line.3 } else { line.2 };
                if text.is_empty() {
                    continue;
                }
                let chord = Chord::parse(text).expect(text);
                assert!(!seen.contains(&chord), "{text}");
                assert_eq!(Chord::parse(&chord.stored()), Some(chord));
                seen.push(chord);
            }
        }
    }

    #[test]
    fn a_changed_key_is_the_only_one_that_is_kept() {
        let mut own = Own::new();
        let new = Chord::parse("ctrl+shift+q");
        set(&mut own, Action::CloseTab, new, false);
        assert_eq!(own.len(), 1);
        let q = Key::Command('q');
        assert_eq!(press(&own, q, ctrl() | Mods::SHIFT), Some(Action::CloseTab));
        set(&mut own, Action::CloseTab, None, false);
        assert!(own.is_empty());
    }

    #[test]
    fn taking_a_key_leaves_the_other_without() {
        let mut own = Own::new();
        let taken = usual(Action::SplitRight, false);
        set(&mut own, Action::CloseTab, taken, false);
        assert_eq!(chord(&own, Action::SplitRight, false), None);
        assert_eq!(chord(&own, Action::CloseTab, false), taken);
        // And back.
        set(&mut own, Action::SplitRight, taken, false);
        assert!(own.is_empty());
    }

    #[test]
    fn what_makes_no_sense_leaves_the_usual_key() {
        for wrong in ["ctrl+", "hyper+t", "ctrl+c", "t", "f99"] {
            let own = Own::from([("new-terminal".into(), wrong.into())]);
            let now = chord(&own, Action::NewTerminal, false);
            assert_eq!(now, usual(Action::NewTerminal, false), "{wrong}");
        }
        // A choice goes before the usual key of something else.
        let own = Own::from([("close-tab".into(), "ctrl+shift+t".into())]);
        assert_eq!(chord(&own, Action::NewTerminal, false), None);
    }

    #[test]
    fn keys_of_the_terminal_and_the_system_are_refused() {
        let refused = |text: &str, mac| {
            let chord = Chord::parse(text).expect(text);
            chord.refusal(Action::CloseTab, mac).is_some()
        };
        for text in [
            "a",
            "shift+a",
            "alt+b",
            "ctrl+c",
            "ctrl+[",
            "ctrl+left",
            "ctrl+shift+-",
            "f5",
            "alt+f4",
            "ctrl+escape",
            "ctrl+space",
        ] {
            assert!(refused(text, false), "{text}");
        }
        for text in [
            "ctrl+shift+q",
            "ctrl+alt+w",
            "ctrl+1",
            "ctrl+f5",
            "ctrl+pageup",
        ] {
            assert!(!refused(text, false), "{text}");
        }
        for text in ["ctrl+c", "cmd+q", "cmd+c", "cmd+1", "cmd+space"] {
            assert!(refused(text, true), "{text}");
        }
        for text in ["cmd+j", "shift+cmd+w", "alt+cmd+w", "ctrl+tab"] {
            assert!(!refused(text, true), "{text}");
        }
    }

    #[test]
    fn what_altgr_types_is_not_a_hotkey() {
        let at = key(Key::Text("@".into()), ctrl() | Mods::ALT);
        assert_eq!(Chord::of(&at, false), None);
    }

    #[test]
    fn capture_keys_are_on_windows_and_linux_with_the_usual_key_and_only_clear_ones() {
        let own = Own::new();
        let usual = Chord::parse("ctrl+alt+t");
        if cfg!(any(windows, target_os = "linux")) {
            assert_eq!(super::usual(Action::CaptureKeys, false), usual);
            assert_eq!(chord(&own, Action::CaptureKeys, false), usual);
        } else {
            assert_eq!(super::usual(Action::CaptureKeys, false), None);
            assert_eq!(chord(&own, Action::CaptureKeys, false), None);
        }
        assert_eq!(super::usual(Action::CaptureKeys, true), None);

        let t = usual.unwrap();
        assert_eq!(
            capture(t),
            Some(tty_capture::Hotkey {
                ctrl: true,
                alt: true,
                shift: false,
                key: tty_capture::Key::Char('t'),
            })
        );
        for allowed in [
            "ctrl+alt+1",
            "ctrl+f12",
            "ctrl+alt+home",
            "ctrl+shift+space",
            "ctrl+alt+pageup",
        ] {
            let chord = Chord::parse(allowed).expect(allowed);
            assert!(
                chord.refusal(Action::CaptureKeys, false).is_none(),
                "{allowed}"
            );
            assert!(capture(chord).is_some(), "{allowed}");
        }
        for refused in [
            "ctrl+alt+-",
            "ctrl+alt+[",
            "ctrl+alt+plus",
            "alt+t",
            "t",
            "cmd+ctrl+t",
        ] {
            let chord = Chord::parse(refused).expect(refused);
            assert!(
                chord.refusal(Action::CaptureKeys, false).is_some(),
                "{refused}"
            );
            assert!(capture(chord).is_none(), "{refused}");
        }
        for reserved in ["ctrl+escape", "ctrl+alt+tab"] {
            let chord = Chord::parse(reserved).expect(reserved);
            assert!(
                chord.refusal(Action::CaptureKeys, false).is_some(),
                "{reserved}"
            );
        }
    }
}
