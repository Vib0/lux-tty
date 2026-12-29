//! Where the desktop's display is, and the password it takes.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::{env, fs};

use crate::Cookie;

/// The one kind of password for a display that everything knows.
pub const PROTOCOL: &[u8] = b"MIT-MAGIC-COOKIE-1";

/// Entries in `.Xauthority` for this computer, and for every address.
const LOCAL: u16 = 256;
const ANY: u16 = 0xffff;

/// A display on this computer, reached through its socket.
#[derive(Clone, Debug, PartialEq)]
pub struct Address {
    pub number: u16,
    authority: Option<PathBuf>,
}

impl Address {
    /// The one that `DISPLAY` names. `None` without, or if it is on another computer.
    pub fn from_env() -> Option<Address> {
        let own = || Some(PathBuf::from(env::var_os("HOME")?).join(".Xauthority"));
        let authority = env::var_os("XAUTHORITY").map(PathBuf::from).or_else(own);
        Address::new(&env::var("DISPLAY").ok()?, authority)
    }

    /// Takes `:0`, `:0.0` and `unix:0` only. Anything else can lead over the network.
    pub fn new(display: &str, authority: Option<PathBuf>) -> Option<Address> {
        let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        let rest = display.strip_prefix("unix").unwrap_or(display);
        let rest = rest.strip_prefix(':')?;
        let (number, screen) = rest.split_once('.').unwrap_or((rest, "0"));
        let number = number.parse().ok().filter(|_| digits(number))?;
        digits(screen).then_some(Address { number, authority })
    }

    pub fn socket(&self) -> PathBuf {
        PathBuf::from(format!("/tmp/.X11-unix/X{}", self.number))
    }

    /// The desktop's own password. Some displays need none and look at who connects.
    pub fn cookie(&self) -> Option<Cookie> {
        let name = fs::read_to_string("/proc/sys/kernel/hostname").ok()?;
        find(&read(self.authority.as_ref()?)?, name.trim(), self.number)
    }
}

fn read(authority: &Path) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut file = fs::File::open(authority).ok()?.take(1 << 20);
    file.read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// Looks through an `.Xauthority` file. The first entry that fits counts, as in every X program.
fn find(mut file: &[u8], computer: &str, number: u16) -> Option<Cookie> {
    let number = number.to_string();
    loop {
        let (family, rest) = file.split_first_chunk()?;
        file = rest;
        let mut part = || {
            let (size, rest) = file.split_first_chunk()?;
            let (part, rest) = rest.split_at_checked(u16::from_be_bytes(*size).into())?;
            file = rest;
            Some(part)
        };
        let (address, display, protocol, secret) = (part()?, part()?, part()?, part()?);
        let here = match u16::from_be_bytes(*family) {
            LOCAL => address == computer.as_bytes(),
            family => family == ANY,
        };
        if here && (display.is_empty() || display == number.as_bytes()) && protocol == PROTOCOL {
            return secret.try_into().ok();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_displays_on_this_computer_count() {
        let number = |display| Address::new(display, None).map(|a| a.number);
        assert_eq!(number(":0"), Some(0));
        assert_eq!(number(":12.1"), Some(12));
        assert_eq!(number("unix:3"), Some(3));
        for bad in [
            "",
            ":",
            "0",
            "::0",
            ":+1",
            ":-1",
            ":1.",
            ":1.x",
            ":0.0.0",
            ":70000",
            ": 1",
            "localhost:10.0",
            "127.0.0.1:0",
            "tcp/host:0",
            "unix/host:0",
            "host/unix:0",
            "/tmp/socket:0",
            ":0/../../x",
        ] {
            assert_eq!(number(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_password_is_the_one_of_this_display() {
        let entry = |family: u16, address: &str, number: &str, protocol: &[u8], secret: &[u8]| {
            let mut out = family.to_be_bytes().to_vec();
            for part in [address.as_bytes(), number.as_bytes(), protocol, secret] {
                out.extend_from_slice(&(part.len() as u16).to_be_bytes());
                out.extend_from_slice(part);
            }
            out
        };
        let file = [
            entry(LOCAL, "other", "0", PROTOCOL, &[1; 16]),
            entry(0, "here", "0", PROTOCOL, &[2; 16]),
            entry(LOCAL, "here", "1", PROTOCOL, &[3; 16]),
            entry(LOCAL, "here", "0", b"XDM-AUTHORIZATION-1", &[4; 16]),
            entry(LOCAL, "here", "0", PROTOCOL, &[5; 16]),
            entry(ANY, "", "", PROTOCOL, &[6; 16]),
        ]
        .concat();
        assert_eq!(find(&file, "here", 0), Some([5; 16]));
        assert_eq!(find(&file, "here", 1), Some([3; 16]));
        assert_eq!(find(&file, "here", 2), Some([6; 16]));
        assert_eq!(find(&file[..file.len() - 1], "here", 2), None);
        assert_eq!(
            find(&entry(ANY, "", "", PROTOCOL, b"short"), "here", 2),
            None
        );
        assert_eq!(find(b"", "here", 0), None);
    }
}
