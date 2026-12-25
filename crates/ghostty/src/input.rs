//! Keys and mouse events, in the terms libghostty-vt encodes them.

use crate::sys;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub logo: bool,
}

impl Mods {
    pub(crate) fn bits(self) -> sys::GhosttyMods {
        u16::from(self.shift)
            | u16::from(self.ctrl) << 1
            | u16::from(self.alt) << 2
            | u16::from(self.logo) << 3
    }
}

/// A key by what it does. Printable keys are [`Key::Char`] with their unshifted character.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Enter,
    Tab,
    Backspace,
    Escape,
    Delete,
    Insert,
    Home,
    End,
    PageUp,
    PageDown,
    Up,
    Down,
    Left,
    Right,
    /// F1 to F24.
    F(u8),
}

impl Key {
    pub(crate) fn code(self) -> sys::GhosttyKey {
        match self {
            Key::Char(c) => char_code(c),
            Key::Enter => sys::GHOSTTY_KEY_ENTER,
            Key::Tab => sys::GHOSTTY_KEY_TAB,
            Key::Backspace => sys::GHOSTTY_KEY_BACKSPACE,
            Key::Escape => sys::GHOSTTY_KEY_ESCAPE,
            Key::Delete => sys::GHOSTTY_KEY_DELETE,
            Key::Insert => sys::GHOSTTY_KEY_INSERT,
            Key::Home => sys::GHOSTTY_KEY_HOME,
            Key::End => sys::GHOSTTY_KEY_END,
            Key::PageUp => sys::GHOSTTY_KEY_PAGE_UP,
            Key::PageDown => sys::GHOSTTY_KEY_PAGE_DOWN,
            Key::Up => sys::GHOSTTY_KEY_ARROW_UP,
            Key::Down => sys::GHOSTTY_KEY_ARROW_DOWN,
            Key::Left => sys::GHOSTTY_KEY_ARROW_LEFT,
            Key::Right => sys::GHOSTTY_KEY_ARROW_RIGHT,
            Key::F(n @ 1..=24) => sys::GHOSTTY_KEY_F1 + sys::GhosttyKey::from(n - 1),
            Key::F(_) => sys::GHOSTTY_KEY_UNIDENTIFIED,
        }
    }
}

fn char_code(c: char) -> sys::GhosttyKey {
    match c.to_ascii_lowercase() {
        c @ 'a'..='z' => sys::GHOSTTY_KEY_A + (c as u32 - 'a' as u32) as sys::GhosttyKey,
        c @ '0'..='9' => sys::GHOSTTY_KEY_DIGIT_0 + (c as u32 - '0' as u32) as sys::GhosttyKey,
        ' ' => sys::GHOSTTY_KEY_SPACE,
        '`' => sys::GHOSTTY_KEY_BACKQUOTE,
        '\\' => sys::GHOSTTY_KEY_BACKSLASH,
        '[' => sys::GHOSTTY_KEY_BRACKET_LEFT,
        ']' => sys::GHOSTTY_KEY_BRACKET_RIGHT,
        ',' => sys::GHOSTTY_KEY_COMMA,
        '=' => sys::GHOSTTY_KEY_EQUAL,
        '-' => sys::GHOSTTY_KEY_MINUS,
        '.' => sys::GHOSTTY_KEY_PERIOD,
        '\'' => sys::GHOSTTY_KEY_QUOTE,
        ';' => sys::GHOSTTY_KEY_SEMICOLON,
        '/' => sys::GHOSTTY_KEY_SLASH,
        _ => sys::GHOSTTY_KEY_UNIDENTIFIED,
    }
}

/// A key press. `text` is what the keyboard layout typed, if anything.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyPress {
    pub key: Key,
    pub mods: Mods,
    pub text: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseKind {
    Press,
    Release,
    Move,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    WheelUp,
    WheelDown,
}

impl MouseButton {
    pub(crate) fn code(self) -> sys::GhosttyMouseButton {
        match self {
            MouseButton::Left => sys::GHOSTTY_MOUSE_BUTTON_LEFT,
            MouseButton::Right => sys::GHOSTTY_MOUSE_BUTTON_RIGHT,
            MouseButton::Middle => sys::GHOSTTY_MOUSE_BUTTON_MIDDLE,
            MouseButton::WheelUp => sys::GHOSTTY_MOUSE_BUTTON_FOUR,
            MouseButton::WheelDown => sys::GHOSTTY_MOUSE_BUTTON_FIVE,
        }
    }
}

/// A mouse event at a position in pixels from the grid's top left corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MouseEvent {
    pub kind: MouseKind,
    pub button: Option<MouseButton>,
    pub x: f32,
    pub y: f32,
    pub mods: Mods,
}
