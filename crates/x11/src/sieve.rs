//! What a server's programs say to the display, and hear from it, goes through here.
//!
//! The display's SECURITY extension keeps them away from the pixels and keys of other programs. It
//! leaves gaps, which are closed here: it lets them read the clipboard, the titles of all windows, and
//! stop the whole display. On an X server of their own only the clipboard matters, which the desktop
//! shares with it while one of their windows has the keyboard. Requests are changed, never left out,
//! because both sides count them.

use std::io;
use std::sync::Mutex;

use tokio::io::{
    AsyncBufRead, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader, BufWriter, copy,
};

use crate::talk::{LONG_EVENT, REPLY, Talk, put_u32, u16_at, u32_at};

const GET_PROPERTY: u8 = 20;
const SET_SELECTION_OWNER: u8 = 22;
const GET_SELECTION_OWNER: u8 = 23;
const CONVERT_SELECTION: u8 = 24;
const SEND_EVENT: u8 = 25;
const GRAB_SERVER: u8 = 36;
const NO_OPERATION: u8 = 127;

const UNMAP_NOTIFY: u8 = 18;
const CONFIGURE_REQUEST: u8 = 23;
const SELECTION_CLEAR: u8 = 29;
const SELECTION_REQUEST: u8 = 30;
const SELECTION_NOTIFY: u8 = 31;
const COLORMAP_NOTIFY: u8 = 32;
const CLIENT_MESSAGE: u8 = 33;

/// Atoms with a fixed number.
const PRIMARY: u32 = 1;
const SECONDARY: u32 = 2;
const CUT_BUFFERS: std::ops::RangeInclusive<u32> = 9..=16;

/// The longest request that is looked at closely.
const LONGEST: usize = 44;
/// Displays take no longer ones, in units of 4 bytes.
const HUGE: u32 = 1 << 22;

/// What all programs of one server have in common.
pub struct Sieve {
    /// Whether other programs of the desktop are on the same display.
    shared: bool,
    /// Begins the request that allows long ones.
    big_requests: Option<u8>,
    /// The clipboard and its kind, and what they are called for these programs. So they share
    /// theirs, and don't get at the desktop's.
    selections: [(u32, u32); 4],
    /// The same for all other selections on a shared display: one that nobody of the desktop has.
    nothing: u32,
    /// Programs find the window manager through this property of a window that is not theirs.
    manager: u32,
    /// Where the numbers of these programs' windows begin.
    own: Mutex<Vec<u32>>,
}

/// One program. Its windows count as gone when this is.
pub struct Member<'a> {
    sieve: &'a Sieve,
    base: u32,
    /// The bits of a window's number that differ within one program.
    mask: u32,
}

impl Drop for Member<'_> {
    fn drop(&mut self) {
        let mut own = self.sieve.own.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(at) = own.iter().position(|base| *base == self.base) {
            own.swap_remove(at);
        }
    }
}

impl Sieve {
    pub async fn new(display: &mut Talk, shared: bool) -> io::Result<Sieve> {
        Ok(Sieve {
            shared,
            big_requests: display.extension("BIG-REQUESTS").await?,
            selections: [
                (PRIMARY, display.atom("_LUX_PRIMARY").await?),
                (SECONDARY, display.atom("_LUX_SECONDARY").await?),
                (
                    display.atom("CLIPBOARD").await?,
                    display.atom("_LUX_CLIPBOARD").await?,
                ),
                (
                    display.atom("XdndSelection").await?,
                    display.atom("_LUX_DRAG").await?,
                ),
            ],
            nothing: display.atom("_LUX_NOTHING").await?,
            manager: display.atom("_NET_SUPPORTING_WM_CHECK").await?,
            own: Mutex::default(),
        })
    }

    /// Lets a program in. `welcome` is what the display answered to its greeting.
    pub fn admit(&self, welcome: &[u8]) -> io::Result<Member<'_>> {
        if welcome.len() < 20 {
            return Err(io::Error::other("not an X server"));
        }
        let (base, mask) = (u32_at(welcome, 12), u32_at(welcome, 16));
        self.own
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(base);
        Ok(Member {
            sieve: self,
            base,
            mask,
        })
    }

    fn inside(&self, selection: u32) -> u32 {
        let known = self.selections.iter().find(|(out, _)| *out == selection);
        let other = if self.shared { self.nothing } else { selection };
        known.map_or(other, |(_, inside)| *inside)
    }

    fn outside(&self, selection: u32) -> u32 {
        let known = self.selections.iter().find(|(_, name)| *name == selection);
        known.map_or(selection, |(outside, _)| *outside)
    }
}

impl Member<'_> {
    /// Whether a window belongs to one of these programs, or to the display itself, as the
    /// background does.
    fn may_touch(&self, window: u32) -> bool {
        let base = window & !self.mask;
        let own = &self.sieve.own;
        base == 0
            || own
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&base)
    }

    /// Changes a request that would reach too far. The display refuses those that are too short.
    fn change(&self, request: &mut [u8]) {
        match (request[0], request.len()) {
            (GET_PROPERTY, 24) => {
                let (window, property) = (u32_at(request, 4), u32_at(request, 8));
                let fine =
                    !self.sieve.shared || self.may_touch(window) || property == self.sieve.manager;
                if !fine || CUT_BUFFERS.contains(&property) {
                    put_u32(request, 8, self.sieve.nothing);
                }
            }
            (SET_SELECTION_OWNER, 16) | (CONVERT_SELECTION, 24) => {
                let inside = self.sieve.inside(u32_at(request, 8));
                put_u32(request, 8, inside);
            }
            (GET_SELECTION_OWNER, 8) => {
                let inside = self.sieve.inside(u32_at(request, 4));
                put_u32(request, 4, inside);
            }
            // Whoever gets an event can't tell that a program made it up. The owner of the desktop's
            // clipboard would hand it out for a made-up request, or fetch it after a made-up notice.
            // And a window manager closes, moves or hides the window that an event names.
            (SEND_EVENT, 44) => {
                let kind = request[12] & 0x7f;
                if kind == SELECTION_NOTIFY {
                    let inside = self.sieve.inside(u32_at(request, 24));
                    put_u32(request, 24, inside);
                }
                let named = match kind {
                    CLIENT_MESSAGE => u32_at(request, 16),
                    UNMAP_NOTIFY | CONFIGURE_REQUEST => u32_at(request, 20),
                    _ => 0,
                };
                // 0 and 1 are the window under the pointer and the one with the keyboard.
                let to = u32_at(request, 4);
                let known = match kind {
                    CLIENT_MESSAGE | UNMAP_NOTIFY | CONFIGURE_REQUEST => true,
                    // Not to the background, where the window manager listens. And none of the
                    // extensions' events, which have higher numbers.
                    ..SELECTION_CLEAR | SELECTION_NOTIFY | COLORMAP_NOTIFY => to & !self.mask != 0,
                    _ => false,
                };
                if to < 2 || !known || !self.may_touch(to) || !self.may_touch(named) {
                    request[0] = NO_OPERATION;
                }
            }
            (GRAB_SERVER, _) => request[0] = NO_OPERATION,
            _ => {}
        }
    }

    /// Carries what a program asks for, after its greeting.
    pub async fn requests(
        &self,
        from: impl AsyncRead + Unpin,
        to: impl AsyncWrite + Unpin,
    ) -> io::Result<()> {
        let (mut from, mut to) = (BufReader::new(from), BufWriter::new(to));
        let mut long_ones = false;
        loop {
            let mut request = [0; LONGEST];
            read(&mut from, &mut to, &mut request[..4]).await?;
            // Where the display could see another beginning of the next request than Lux does, this
            // is the end. No library sends such requests.
            let size = match u32::from(u16_at(&request, 2)) {
                0 if long_ones => {
                    read(&mut from, &mut to, &mut request[4..8]).await?;
                    let size = u32_at(&request, 4);
                    if size <= u16::MAX.into() || size > HUGE {
                        return Err(io::Error::other("a long request that is not one"));
                    }
                    to.write_all(&request[..8]).await?;
                    pass(&mut from, &mut to, u64::from(size) * 4 - 8).await?;
                    continue;
                }
                0 => return Err(io::Error::other("a request without a length")),
                size => size as usize * 4,
            };
            let start = size.min(LONGEST);
            read(&mut from, &mut to, &mut request[4..start]).await?;
            self.change(&mut request[..start]);
            if Some(request[0]) == self.sieve.big_requests && request[1] == 0 && size == 4 {
                long_ones = true;
            }
            to.write_all(&request[..start]).await?;
            pass(&mut from, &mut to, (size - start) as u64).await?;
        }
    }

    /// Carries what the display says, after its greeting.
    pub async fn answers(
        &self,
        from: impl AsyncRead + Unpin,
        to: impl AsyncWrite + Unpin,
    ) -> io::Result<()> {
        let (mut from, mut to) = (BufReader::new(from), BufWriter::new(to));
        loop {
            let mut answer = [0; 32];
            read(&mut from, &mut to, &mut answer).await?;
            let more = match answer[0] & 0x7f {
                REPLY | LONG_EVENT => u64::from(u32_at(&answer, 4)) * 4,
                _ => 0,
            };
            let selection = match answer[0] & 0x7f {
                SELECTION_CLEAR | SELECTION_NOTIFY => Some(12),
                SELECTION_REQUEST => Some(16),
                _ => None,
            };
            if let Some(at) = selection {
                let name = self.sieve.outside(u32_at(&answer, at));
                put_u32(&mut answer, at, name);
            }
            to.write_all(&answer).await?;
            pass(&mut from, &mut to, more).await?;
        }
    }
}

/// Reads all of `part`. What was carried so far goes out before waiting for more.
async fn read(
    from: &mut BufReader<impl AsyncRead + Unpin>,
    to: &mut (impl AsyncWrite + Unpin),
    part: &mut [u8],
) -> io::Result<()> {
    if from.buffer().len() < part.len() {
        to.flush().await?;
    }
    from.read_exact(part).await.map(drop)
}

/// Carries the next `size` bytes as they are.
async fn pass(
    from: &mut (impl AsyncBufRead + Unpin),
    to: &mut (impl AsyncWrite + Unpin),
    size: u64,
) -> io::Result<()> {
    if size > 0 && copy(&mut from.take(size), to).await? < size {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWN: u32 = 0x60_0001;
    const FOREIGN: u32 = 0x20_0001;
    const ROOT: u32 = 0x21f;

    fn sieve() -> Sieve {
        Sieve {
            shared: true,
            big_requests: Some(133),
            selections: [(PRIMARY, 101), (SECONDARY, 102), (103, 104), (105, 106)],
            nothing: 107,
            manager: 108,
            own: Mutex::default(),
        }
    }

    fn welcome() -> Vec<u8> {
        let words: [u32; 5] = [0, 0, 0, 0x60_0000, 0x1f_ffff];
        words.iter().flat_map(|w| w.to_le_bytes()).collect()
    }

    fn request(what: u8, words: &[u32]) -> Vec<u8> {
        let mut out = vec![what, 0, words.len() as u8 + 1, 0];
        out.extend(words.iter().flat_map(|w| w.to_le_bytes()));
        out
    }

    #[test]
    fn window_managers_hear_of_own_windows_only() {
        let sieve = sieve();
        let program = sieve.admit(&welcome()).unwrap();
        let sent = |to: u32, kind: u8, first: u32, second: u32| {
            let event = [to, 1 << 20, kind.into(), first, second, 0, 0, 0, 0, 0];
            let mut request = request(SEND_EVENT, &event);
            program.change(&mut request);
            request[0] == SEND_EVENT
        };
        assert!(sent(ROOT, CLIENT_MESSAGE, OWN, FOREIGN));
        assert!(sent(ROOT, CLIENT_MESSAGE | 0x80, ROOT, 0));
        assert!(sent(ROOT, UNMAP_NOTIFY, ROOT, OWN));
        assert!(sent(OWN, SELECTION_NOTIFY, 0, OWN));
        assert!(!sent(ROOT, CLIENT_MESSAGE, FOREIGN, 0));
        assert!(!sent(ROOT, CLIENT_MESSAGE | 0x80, FOREIGN, 0));
        assert!(!sent(ROOT, UNMAP_NOTIFY, ROOT, FOREIGN));
        assert!(!sent(ROOT, CONFIGURE_REQUEST, ROOT, FOREIGN));
        assert!(!sent(FOREIGN, CLIENT_MESSAGE, OWN, 0));
        assert!(!sent(0, CLIENT_MESSAGE, OWN, 0));
        assert!(!sent(1, CLIENT_MESSAGE, OWN, 0));
    }

    #[test]
    fn made_up_events_do_not_reach_the_clipboard() {
        let sieve = sieve();
        let program = sieve.admit(&welcome()).unwrap();
        // The selection is in another place in each kind.
        let sent = |to: u32, kind: u8| {
            let event = [to, 0, kind.into(), 0, 103, 103, 103, 103, 0, 0];
            let mut request = request(SEND_EVENT, &event);
            program.change(&mut request);
            (request[0] == SEND_EVENT).then_some(request)
        };
        for to in [ROOT, OWN] {
            for kind in [SELECTION_CLEAR, SELECTION_REQUEST, 35, 64, 87, 127] {
                assert!(sent(to, kind).is_none(), "{kind}");
                assert!(sent(to, kind | 0x80).is_none(), "{kind}");
            }
        }
        assert!(sent(ROOT, SELECTION_NOTIFY).is_none());
        // One program's answer to another, which hears of it under the usual name.
        let answer = sent(OWN, SELECTION_NOTIFY).unwrap();
        assert_eq!(u32_at(&answer, 24), 104);
        assert_eq!(sieve.outside(104), 103);
    }

    #[test]
    fn properties_are_those_of_own_windows() {
        let sieve = sieve();
        let one = sieve.admit(&welcome()).unwrap();
        let read = |window: u32, property: u32| {
            let mut request = request(GET_PROPERTY, &[window, property, 0, 0, 1]);
            one.change(&mut request);
            u32_at(&request, 8)
        };
        assert_eq!((read(OWN, 39), read(ROOT, 39)), (39, 39));
        assert_eq!((read(FOREIGN, 39), read(ROOT, 9)), (107, 107));
        assert_eq!(read(FOREIGN, 108), 108);
        // The numbers go to somebody else after a program has ended.
        drop(one);
        assert!(sieve.own.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn selections_have_other_names_inside() {
        let sieve = sieve();
        let program = sieve.admit(&welcome()).unwrap();
        let asked = [
            request(SET_SELECTION_OWNER, &[OWN, 103, 0]),
            request(CONVERT_SELECTION, &[OWN, 500, 1, 1, 0]),
            request(GET_SELECTION_OWNER, &[104]),
        ]
        .concat();
        let mut out = Vec::new();
        assert!(program.requests(&asked[..], &mut out).await.is_err());
        let wanted = [
            request(SET_SELECTION_OWNER, &[OWN, 104, 0]),
            request(CONVERT_SELECTION, &[OWN, 107, 1, 1, 0]),
            request(GET_SELECTION_OWNER, &[107]),
        ]
        .concat();
        assert_eq!(out, wanted);

        // An answer that looks like an event inside, then an event.
        let mut said = vec![0; 32 + 32 + 32];
        (said[0], said[4]) = (REPLY, 8);
        (said[32], said[32 + 12]) = (SELECTION_CLEAR, 104);
        (said[64], said[64 + 12]) = (SELECTION_CLEAR, 104);
        let mut out = Vec::new();
        assert!(program.answers(&said[..], &mut out).await.is_err());
        said[64 + 12] = 103;
        assert_eq!(out, said);
    }
}
