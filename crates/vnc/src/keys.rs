//! Keys as VNC names them, which is how X11 does.

pub const BACKSPACE: u32 = 0xff08;
pub const TAB: u32 = 0xff09;
pub const ENTER: u32 = 0xff0d;
pub const ESCAPE: u32 = 0xff1b;
pub const PAUSE: u32 = 0xff13;
pub const PRINT: u32 = 0xff61;
pub const MENU: u32 = 0xff67;
pub const HOME: u32 = 0xff50;
pub const LEFT: u32 = 0xff51;
pub const UP: u32 = 0xff52;
pub const RIGHT: u32 = 0xff53;
pub const DOWN: u32 = 0xff54;
pub const PAGE_UP: u32 = 0xff55;
pub const PAGE_DOWN: u32 = 0xff56;
pub const END: u32 = 0xff57;
pub const INSERT: u32 = 0xff63;
pub const DELETE: u32 = 0xffff;
const F1: u32 = 0xffbe;
const SHIFT: u32 = 0xffe1;
const CTRL: u32 = 0xffe3;
const ALT: u32 = 0xffe9;
const LOGO: u32 = 0xffeb;

/// The keys that are held while another one is pressed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub logo: bool,
}

impl Mods {
    pub const SHIFT: Mods = Mods {
        shift: true,
        ..Mods::NONE
    };
    pub const CTRL_ALT: Mods = Mods {
        ctrl: true,
        alt: true,
        ..Mods::NONE
    };
    pub const NONE: Mods = Mods {
        shift: false,
        ctrl: false,
        alt: false,
        logo: false,
    };

    pub(crate) fn keys(self) -> [(u32, bool); 4] {
        [
            (CTRL, self.ctrl),
            (ALT, self.alt),
            (LOGO, self.logo),
            (SHIFT, self.shift),
        ]
    }
}

/// A function key, counted from 1.
pub fn function(n: u8) -> Option<u32> {
    (1..=24).contains(&n).then(|| F1 + u32::from(n) - 1)
}

/// The key that types a character. Control characters other than Tab and Enter have none.
pub fn typing(c: char) -> Option<u32> {
    match c {
        '\n' => Some(ENTER),
        '\t' => Some(TAB),
        ' '..='~' | '\u{a0}'..='\u{ff}' => Some(c.into()),
        c if c.is_control() => None,
        c => Some(0x0100_0000 | u32::from(c)),
    }
}

/// Whether Shift goes with a character, for servers that press the keys of a US keyboard.
pub fn is_shifted(c: char) -> bool {
    c.is_ascii_uppercase() || "~!@#$%^&*()_+{}|:\"<>?".contains(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn characters_have_the_keys_x11_gives_them() {
        assert_eq!(typing('a'), Some(0x61));
        assert_eq!(typing('Ä'), Some(0xc4));
        assert_eq!(typing('€'), Some(0x0100_20ac));
        assert_eq!(typing('🙂'), Some(0x0101_f642));
        assert_eq!(typing('\n'), Some(0xff0d));
        for c in ['\0', '\u{1b}', '\u{7f}', '\u{9b}'] {
            assert_eq!(typing(c), None);
        }
        assert_eq!(function(12), Some(0xffc9));
        assert_eq!((function(0), function(25)), (None, None));
    }
}
