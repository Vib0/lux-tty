use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use tty_lang::t;

/// What a program prints, as plain text in a file.
///
/// Colours and other commands to the terminal are left out. A program that draws the whole
/// screen, such as an editor, leaves only pieces.
#[derive(Debug)]
pub struct Log {
    file: File,
    path: PathBuf,
    state: State,
    plain: Vec<u8>,
}

/// Where in a command to the terminal the output is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum State {
    #[default]
    Text,
    /// After ESC.
    Escape,
    /// ESC and a character that says one more follows.
    One,
    /// `ESC [`, up to a letter.
    Control,
    /// A title or the like, up to BEL or `ESC \`.
    Words,
    WordsEscape,
    /// After the first byte of a letter that may be a hidden command, U+0080 to U+009F.
    Lead,
}

impl Log {
    /// Starts a new file in `folder`, called `name` with a number if that is taken.
    pub fn create(folder: &Path, name: &str) -> io::Result<Log> {
        std::fs::create_dir_all(folder)?;
        let fits = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ' ');
        let name: String = name
            .chars()
            .map(|c| if fits(c) { c } else { '_' })
            .collect();
        for number in 1..10_000 {
            let path = folder.join(match number {
                1 => format!("{name}.log"),
                _ => format!("{name} ({number}).log"),
            });
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            // What a server shows is not for the others on this computer.
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            match options.open(&path) {
                Ok(file) => {
                    return Ok(Log {
                        file,
                        path,
                        state: State::Text,
                        plain: Vec::new(),
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::other(t(
            "there are too many logs with this name",
        )))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.plain.clear();
        self.state = strip(self.state, bytes, &mut self.plain);
        self.file.write_all(&self.plain)
    }

    /// A readable line for something that is not terminal output, such as a ZMODEM transfer.
    pub(crate) fn note(&mut self, line: &str) -> io::Result<()> {
        self.plain.clear();
        self.plain.extend_from_slice(line.as_bytes());
        if !line.ends_with('\n') {
            self.plain.push(b'\n');
        }
        self.file.write_all(&self.plain)
    }
}

/// Text without the colours and other commands to a terminal in it.
#[cfg(test)]
fn plain(text: &str) -> String {
    let mut out = Vec::new();
    strip(State::Text, text.as_bytes(), &mut out);
    String::from_utf8_lossy(&out).into_owned()
}

fn strip(mut state: State, bytes: &[u8], out: &mut Vec<u8>) -> State {
    for &byte in bytes {
        // Any ESC ends a title, whatever follows, as in the terminal. If this were laxer, a server
        // could show something and keep it out of the log.
        if state == State::WordsEscape {
            state = State::Escape;
        }
        if state == State::Lead {
            state = State::Text;
            if let 0x80..=0x9f = byte {
                continue;
            }
            out.push(0xc2);
        }
        state = match (state, byte) {
            // These two break off any command.
            (_, 0x18 | 0x1a) => State::Text,
            (State::Words, 0x1b) => State::WordsEscape,
            (_, 0x1b) => State::Escape,
            (State::Text, 0xc2) => State::Lead,
            (State::Text, b'\n' | b'\t' | b' '..=b'~' | 0x80..) => {
                out.push(byte);
                State::Text
            }
            (State::Text, _) => State::Text,
            (State::Escape, b'[') => State::Control,
            (State::Escape, b']' | b'P' | b'X' | b'^' | b'_') => State::Words,
            (State::Escape, b' '..=b'/') => State::One,
            (State::Control, b'@'..=b'~') => State::Text,
            (State::Control, _) => State::Control,
            (State::Words, 0x07) => State::Text,
            (State::Words, _) => State::Words,
            (State::Escape | State::One | State::WordsEscape | State::Lead, _) => State::Text,
        };
    }
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_cannot_hide_what_it_shows() {
        assert_eq!(plain("\x1b]0;a\x1b[0m shown"), " shown");
        assert_eq!(plain("\x1b]0;a\x18 shown"), " shown");
        assert_eq!(plain("\x1b[3\x1a shown"), " shown");
        assert_eq!(plain("a\u{9b}31m §\u{a0}b"), "a31m §\u{a0}b");
    }

    #[test]
    fn a_log_is_plain_text_and_replaces_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("logs");
        let mut log = Log::create(&folder, "../web:01").unwrap();
        let all = "\x1b]0;a title\x07\x1b[1;32mgrün\x1b[0m ok\r\n\x1b(Bnext\x1bPx\x1b\\ line\x08\n";
        // Cut anywhere, it is the same.
        for byte in all.as_bytes() {
            log.write(&[*byte]).unwrap();
        }
        assert_eq!(log.path(), folder.join(".._web_01.log"));
        let text = std::fs::read_to_string(log.path()).unwrap();
        assert_eq!(text, "grün ok\nnext line\n");
        let other = Log::create(&folder, "../web:01").unwrap();
        assert_eq!(other.path(), folder.join(".._web_01 (2).log"));
    }
}
