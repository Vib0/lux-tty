//! Finds a valid ZRQINIT or ZRINIT hex header in the terminal's byte stream,
//! even when it arrives in pieces.
//!
//! Ordinary `*` and `**` characters are passed to the terminal immediately so interactive typing
//! never lags; buffering starts only once `ZDLE` (`0x18`) follows two `*` bytes.

use crate::Direction;
use crate::codec::{Header, RawHeader, ZDLE, ZHEX, ZPAD, ZRINIT, ZRQINIT};

/// A trigger frame and everything that followed it.
pub struct Trigger {
    pub direction: Direction,
    pub header: Header,
    /// Bytes from the start of the trigger header onwards, to feed the protocol parser.
    pub bytes: Vec<u8>,
}

#[derive(Default)]
pub struct Detector {
    /// Trailing `*` bytes already passed to the terminal while `buf` is empty (0..=2).
    stars: u8,
    /// Leading `*` bytes of the active candidate that were passed in an earlier chunk (0..=2).
    prefix_stars: u8,
    /// Held bytes starting at the active candidate (`2 - prefix_stars` stars + `ZDLE` + ...).
    buf: Vec<u8>,
}

impl Detector {
    pub fn new() -> Detector {
        Detector::default()
    }

    pub fn clear(&mut self) {
        self.stars = 0;
        self.prefix_stars = 0;
        self.buf.clear();
    }

    pub fn pending(&self) -> bool {
        !self.buf.is_empty()
    }

    /// Gives back bytes held back while they could have been the start of a frame.
    pub fn flush(&mut self, pass: &mut Vec<u8>) {
        pass.append(&mut self.buf);
        self.stars = 0;
        self.prefix_stars = 0;
    }

    /// Feeds bytes. Ordinary bytes go into `pass`; a valid trigger is returned and its
    /// bytes are kept out of `pass`.
    pub fn feed(&mut self, input: &[u8], pass: &mut Vec<u8>) -> Option<Trigger> {
        let mut owned: Vec<u8>;
        let mut rest: &[u8] = input;
        loop {
            if self.buf.is_empty() {
                let Some(zdle_at) = rest.iter().position(|&b| b == ZDLE) else {
                    pass.extend_from_slice(rest);
                    self.stars = trailing_stars(self.stars, rest);
                    return None;
                };
                let local_stars = trailing_stars_at(rest, zdle_at);
                let total_stars = if local_stars == zdle_at {
                    (usize::from(self.stars) + local_stars).min(2)
                } else {
                    local_stars
                };
                if total_stars < 2 {
                    pass.extend_from_slice(&rest[..=zdle_at]);
                    self.stars = 0;
                    rest = &rest[zdle_at + 1..];
                    continue;
                }
                let start = zdle_at - local_stars;
                pass.extend_from_slice(&rest[..start]);
                self.stars = 0;
                self.prefix_stars = (2 - local_stars) as u8;
                self.buf.extend_from_slice(&rest[start..=zdle_at]);
                rest = &rest[zdle_at + 1..];
            }

            let zdle_pos = usize::from(2 - self.prefix_stars);
            let need = 18 - usize::from(self.prefix_stars);
            let mut consumed = 0usize;
            let mut failed = false;

            while self.buf.len() < need && consumed < rest.len() {
                let b = rest[consumed];
                consumed += 1;
                let offset_after_zdle = self.buf.len() - zdle_pos;
                self.buf.push(b);
                let ok = match offset_after_zdle {
                    1 => b == ZHEX,
                    _ => hex(b).is_some(),
                };
                if !ok {
                    failed = true;
                    break;
                }
            }

            if !failed && self.buf.len() < need {
                return None;
            }

            if !failed {
                let digits = &self.buf[zdle_pos + 2..need];
                let mut data = [0u8; 7];
                for (i, pair) in digits.as_chunks::<2>().0.iter().enumerate() {
                    let hi = hex(pair[0]).unwrap();
                    let lo = hex(pair[1]).unwrap();
                    data[i] = hi << 4 | lo;
                }
                let ty = data[0];
                if (ty == ZRQINIT || ty == ZRINIT) && check_header(&data) {
                    let header = Header {
                        ty,
                        hdr: RawHeader::try_from(&data[1..5]).unwrap(),
                        crc32: false,
                    };
                    let mut bytes = Vec::with_capacity(
                        usize::from(self.prefix_stars) + self.buf.len() + (rest.len() - consumed),
                    );
                    bytes.resize(usize::from(self.prefix_stars), ZPAD);
                    bytes.extend_from_slice(&self.buf);
                    bytes.extend_from_slice(&rest[consumed..]);
                    self.clear();
                    return Some(Trigger {
                        direction: match ty {
                            ZRQINIT => Direction::Download,
                            _ => Direction::Upload,
                        },
                        header,
                        bytes,
                    });
                }
            }

            // Not a valid trigger: emit through ZDLE and rescan everything after ZDLE.
            pass.extend_from_slice(&self.buf[..=zdle_pos]);
            let mut next =
                Vec::with_capacity(self.buf.len() - zdle_pos - 1 + rest.len() - consumed);
            next.extend_from_slice(&self.buf[zdle_pos + 1..]);
            next.extend_from_slice(&rest[consumed..]);
            self.clear();
            owned = next;
            rest = &owned;
        }
    }
}

fn trailing_stars(prev: u8, bytes: &[u8]) -> u8 {
    let mut count = 0usize;
    for &b in bytes.iter().rev() {
        if b == ZPAD {
            count += 1;
            if count == 2 {
                return 2;
            }
        } else {
            return count as u8;
        }
    }
    (usize::from(prev) + count).min(2) as u8
}

fn trailing_stars_at(bytes: &[u8], end: usize) -> usize {
    let mut count = 0usize;
    for &b in bytes[..end].iter().rev() {
        if b == ZPAD {
            count += 1;
            if count == 2 {
                return 2;
            }
        } else {
            break;
        }
    }
    count
}

fn check_header(data: &[u8; 7]) -> bool {
    crate::crc::check_crc16(data)
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{encode_hex_header, with_pos};

    #[test]
    fn a_bad_frame_passes_through_before_a_real_trigger() {
        let mut detector = Detector::new();
        let bad = b"**\x18B00000000000001\r\n";
        let good = encode_hex_header(ZRQINIT, &with_pos(0));
        let mut wire = b"before ".to_vec();
        wire.extend_from_slice(bad);
        wire.extend_from_slice(b" between ");
        let trigger_at = wire.len();
        wire.extend_from_slice(&good);
        wire.extend_from_slice(b"tail");

        let mut pass = Vec::new();
        let trigger = detector.feed(&wire, &mut pass).expect("trigger");
        assert_eq!(pass, wire[..trigger_at]);
        assert_eq!(trigger.bytes, wire[trigger_at..]);
        assert_eq!(trigger.direction, Direction::Download);
    }

    #[test]
    fn a_long_plain_prefix_before_a_bad_frame_is_not_rescanned() {
        let mut detector = Detector::new();
        let mut wire = vec![b'a'; 100_000];
        wire.extend_from_slice(b"**\x18B00000000000001\r\n");
        wire.extend_from_slice(b"tail");
        let mut pass = Vec::new();
        assert!(detector.feed(&wire, &mut pass).is_none());
        assert_eq!(pass, wire);
        assert!(!detector.pending());
    }

    #[test]
    fn stars_pass_immediately_without_lag_and_still_detect_split_triggers() {
        let mut detector = Detector::new();
        let mut pass = Vec::new();
        assert!(detector.feed(b"ls *", &mut pass).is_none());
        assert_eq!(pass, b"ls *");
        assert!(!detector.pending());

        pass.clear();
        assert!(detector.feed(b"*", &mut pass).is_none());
        assert_eq!(pass, b"*");
        assert!(!detector.pending());

        // Now ZDLE + valid hex header arrives in the next chunk.
        let good = encode_hex_header(ZRQINIT, &with_pos(0));
        pass.clear();
        let trigger = detector.feed(&good[2..], &mut pass).expect("trigger");
        assert!(pass.is_empty());
        assert_eq!(trigger.direction, Direction::Download);
        assert_eq!(trigger.bytes, good);
    }

    #[test]
    fn false_zdle_followed_by_real_trigger_is_not_missed() {
        let mut detector = Detector::new();
        let good = encode_hex_header(ZRQINIT, &with_pos(0));
        let mut wire = b"**\x18".to_vec();
        wire.extend_from_slice(&good);
        let mut pass = Vec::new();
        let trigger = detector.feed(&wire, &mut pass).expect("trigger");
        assert_eq!(pass, b"**\x18");
        assert_eq!(trigger.bytes, good);
    }
}
