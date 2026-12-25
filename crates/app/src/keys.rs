//! What is different about the keyboard of a Mac: shortcuts are with Cmd there, so Ctrl is free for
//! the programs in a terminal, and Option types characters, as AltGr does elsewhere.

use std::borrow::Cow;

use rune::{Key, KeyEvent, Mods};

pub const MAC: bool = cfg!(target_os = "macos");

/// Whether the key for shortcuts is held.
pub fn main(mods: Mods) -> bool {
    match MAC {
        true => mods.cmd,
        false => mods.ctrl,
    }
}

/// How a shortcut is written here.
pub const fn shown(others: &'static str, mac: &'static str) -> &'static str {
    match MAC {
        true => mac,
        false => others,
    }
}

/// The key as a program should get it. None when it is meant for the Mac, as with Cmd.
pub fn for_program(event: &KeyEvent) -> Option<Cow<'_, KeyEvent>> {
    match MAC {
        true => from_mac(event).map(Cow::Owned),
        false => Some(Cow::Borrowed(event)),
    }
}

fn from_mac(event: &KeyEvent) -> Option<KeyEvent> {
    if event.mods.cmd {
        return None;
    }
    let mut event = event.clone();
    if let Key::Text(text) = &event.key {
        let mut chars = text.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) if event.mods.ctrl && c != ' ' => {
                event.key = Key::Command(c.to_ascii_lowercase());
            }
            // It is in the character already: Option and L is @ on a German keyboard.
            _ => event.mods.alt &= event.mods.ctrl,
        }
    }
    Some(event)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str, mods: Mods) -> KeyEvent {
        KeyEvent {
            key: Key::Text(text.into()),
            mods,
        }
    }

    #[test]
    fn programs_get_ctrl_and_what_option_types_but_not_cmd() {
        let stop = from_mac(&text("c", Mods::CTRL)).unwrap();
        assert_eq!((&stop.key, stop.mods), (&Key::Command('c'), Mods::CTRL));
        let at = from_mac(&text("@", Mods::ALT)).unwrap();
        assert_eq!((&at.key, at.mods), (&Key::Text("@".into()), Mods::NONE));
        let word = KeyEvent {
            key: Key::Left,
            mods: Mods::ALT,
        };
        assert_eq!(from_mac(&word), Some(word));
        let copy = KeyEvent {
            key: Key::Command('c'),
            mods: Mods::CMD | Mods::LOGO,
        };
        assert_eq!(from_mac(&copy), None);
    }
}
