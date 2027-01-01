//! ZMODEM wire constants, encoders and the incremental stream parser.

use crate::crc::{CRC32_RESIDUE, check_crc16, crc16, crc16_raw, crc32, crc32_raw};

pub const ZPAD: u8 = b'*';
pub const ZDLE: u8 = 0x18;
pub const ZHEX: u8 = b'B';
pub const ZBIN: u8 = b'A';
pub const ZBIN32: u8 = b'C';

pub const ZCRCE: u8 = b'h';
pub const ZCRCG: u8 = b'i';
pub const ZCRCQ: u8 = b'j';
pub const ZCRCW: u8 = b'k';
pub const ZRUB0: u8 = b'l';
pub const ZRUB1: u8 = b'm';

pub const ZRQINIT: u8 = 0;
pub const ZRINIT: u8 = 1;
pub const ZSINIT: u8 = 2;
pub const ZACK: u8 = 3;
pub const ZFILE: u8 = 4;
pub const ZSKIP: u8 = 5;
pub const ZNAK: u8 = 6;
pub const ZABORT: u8 = 7;
pub const ZFIN: u8 = 8;
pub const ZRPOS: u8 = 9;
pub const ZDATA: u8 = 10;
pub const ZEOF: u8 = 11;
pub const ZFERR: u8 = 12;
pub const ZCRC: u8 = 13;
pub const ZCHALLENGE: u8 = 14;
pub const ZCOMPL: u8 = 15;
pub const ZCAN: u8 = 16;
pub const ZFREECNT: u8 = 17;
pub const ZCOMMAND: u8 = 18;
pub const ZSTDERR: u8 = 19;

pub const CANFDX: u8 = 0x01;
pub const CANOVIO: u8 = 0x02;
pub const CANFC32: u8 = 0x20;
pub const ESCCTL: u8 = 0x40;

pub const ZCBIN: u8 = 1;

/// Four bytes of a ZMODEM header. `hdr[3]` is ZF0, the first flags byte.
pub type RawHeader = [u8; 4];

pub fn pos_of(hdr: &RawHeader) -> u32 {
    u32::from_le_bytes(*hdr)
}

pub fn with_pos(pos: u32) -> RawHeader {
    pos.to_le_bytes()
}

/// A parsed ZMODEM header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub ty: u8,
    pub hdr: RawHeader,
    /// Whether following data subpackets use CRC-32 (a ZBIN32 header).
    pub crc32: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParseEvent {
    Header(Header),
    Subpacket {
        data: Vec<u8>,
        /// The byte `h`, `i`, `j` or `k` that ended the subpacket.
        end: u8,
        crc_ok: bool,
    },
    /// Bytes that looked like a header or subpacket but failed their checksum or format.
    Corrupt,
    /// The peer sent five or more CAN (`0x18`) bytes.
    Cancelled,
}

/// Escapes bytes as ZMODEM wants: ZDLE and flow control always, and all control
/// characters when the receiver asked for `ESCCTL`.
#[derive(Clone, Copy)]
struct Escaper {
    esc_ctrl: bool,
    last: u8,
}

impl Escaper {
    fn new(esc_ctrl: bool) -> Escaper {
        Escaper { esc_ctrl, last: 0 }
    }

    fn push(&mut self, out: &mut Vec<u8>, b: u8) {
        if self.esc_ctrl && matches!(b, 0x7f | 0xff) {
            out.push(ZDLE);
            let escaped = if b == 0x7f { ZRUB0 } else { ZRUB1 };
            out.push(escaped);
            self.last = escaped;
            return;
        }
        let always = matches!(b, ZDLE | 0x10 | 0x11 | 0x13 | 0x90 | 0x91 | 0x93);
        let control = self.esc_ctrl && b & 0x60 == 0;
        // A CR right after '@' is escaped so a Telenet host does not swallow it.
        let after_at = matches!(b, b'\r' | 0x8d) && self.last & 0x7f == b'@';
        if always || control || after_at {
            out.push(ZDLE);
            let escaped = b ^ 0x40;
            out.push(escaped);
            self.last = escaped;
        } else {
            out.push(b);
            self.last = b;
        }
    }
}

/// A two-ZPAD hexadecimal header, as lrzsz sends for control frames.
pub fn encode_hex_header(ty: u8, hdr: &RawHeader) -> Vec<u8> {
    let ty = ty & 0x7f;
    let mut payload = [0u8; 5];
    payload[0] = ty;
    payload[1..].copy_from_slice(hdr);
    let crc = crc16(&payload);
    let mut out = vec![ZPAD, ZPAD, ZDLE, ZHEX];
    let mut hex = |byte: u8| {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        out.push(DIGITS[usize::from(byte >> 4)]);
        out.push(DIGITS[usize::from(byte & 15)]);
    };
    hex(ty);
    for b in hdr {
        hex(*b);
    }
    hex((crc >> 8) as u8);
    hex(crc as u8);
    out.push(b'\r');
    out.push(b'\n' | 0x80);
    if ty != ZFIN && ty != ZACK {
        out.push(0x11);
    }
    out
}

/// A binary header (one ZPAD), with CRC-16 or CRC-32.
pub fn encode_bin_header(ty: u8, hdr: &RawHeader, use_crc32: bool, esc_ctrl: bool) -> Vec<u8> {
    let mut out = vec![ZPAD, ZDLE, if use_crc32 { ZBIN32 } else { ZBIN }];
    let mut esc = Escaper::new(esc_ctrl);
    esc.push(&mut out, ty);
    for b in hdr {
        esc.push(&mut out, *b);
    }
    let mut bytes = [0u8; 5];
    bytes[0] = ty;
    bytes[1..].copy_from_slice(hdr);
    if use_crc32 {
        let crc = crc32(&bytes);
        for b in crc.to_le_bytes() {
            esc.push(&mut out, b);
        }
    } else {
        let crc = crc16(&bytes);
        esc.push(&mut out, (crc >> 8) as u8);
        esc.push(&mut out, crc as u8);
    }
    out
}

/// A data subpacket: encoded data, ZDLE + end marker, then the checksum.
pub fn encode_subpacket(data: &[u8], end: u8, use_crc32: bool, esc_ctrl: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 16);
    let mut esc = Escaper::new(esc_ctrl);
    for &b in data {
        esc.push(&mut out, b);
    }
    out.push(ZDLE);
    out.push(end);
    let mut message = Vec::with_capacity(data.len() + 1);
    message.extend_from_slice(data);
    message.push(end);
    if use_crc32 {
        let crc = crc32(&message);
        for b in crc.to_le_bytes() {
            esc.push(&mut out, b);
        }
    } else {
        let crc = crc16(&message);
        esc.push(&mut out, (crc >> 8) as u8);
        esc.push(&mut out, crc as u8);
    }
    if end == ZCRCW {
        out.push(0x11);
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum State {
    Hunt,
    Stars,
    AfterZdle,
    Hex {
        digits: [u8; 14],
        len: usize,
    },
    /// After a hex header: swallow its CR LF and XON before the next state.
    HexTail(Box<State>),
    Bin {
        crc32: bool,
        bytes: [u8; 9],
        len: usize,
        after_zdle: bool,
    },
    Sub {
        crc32: bool,
        after_zdle: bool,
        data: Vec<u8>,
        acc16: u16,
        acc32: u32,
        end: u8,
        crc: [u8; 4],
        crc_len: usize,
    },
}

const MAX_SUBPACKET: usize = 65_536;

/// Incrementally parses ZMODEM headers and subpackets from a byte stream.
pub struct Parser {
    state: State,
    cancel_run: u8,
}

impl Default for Parser {
    fn default() -> Parser {
        Parser::new()
    }
}

impl Parser {
    pub fn new() -> Parser {
        Parser {
            state: State::Hunt,
            cancel_run: 0,
        }
    }

    pub fn reset(&mut self) {
        *self = Parser::new();
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Vec<ParseEvent> {
        self.feed_with_offsets(bytes).0
    }

    /// Like `feed`, also returning the index just past the byte that produced each event.
    pub(crate) fn feed_with_offsets(&mut self, bytes: &[u8]) -> (Vec<ParseEvent>, Vec<usize>) {
        let mut events = Vec::new();
        let mut offsets = Vec::new();
        for (at, &b) in bytes.iter().enumerate() {
            let before = events.len();
            if b == ZDLE {
                self.cancel_run = self.cancel_run.saturating_add(1);
                if self.cancel_run >= 5 {
                    events.push(ParseEvent::Cancelled);
                    self.reset();
                    self.cancel_run = 5;
                    offsets.push(at + 1);
                    continue;
                }
            } else {
                self.cancel_run = 0;
            }
            self.byte(b, &mut events);
            for _ in before..events.len() {
                offsets.push(at + 1);
            }
        }
        (events, offsets)
    }

    fn byte(&mut self, b: u8, events: &mut Vec<ParseEvent>) {
        let state = std::mem::replace(&mut self.state, State::Hunt);
        match state {
            State::Hunt => self.hunt(b),
            State::Stars => match b {
                ZPAD => self.state = State::Stars,
                0x11 | 0x13 | 0x91 | 0x93 => self.state = State::Stars,
                ZDLE => self.state = State::AfterZdle,
                _ => self.state = State::Hunt,
            },
            State::AfterZdle => match b {
                ZHEX => {
                    self.state = State::Hex {
                        digits: [0; 14],
                        len: 0,
                    };
                }
                ZBIN => {
                    self.state = State::Bin {
                        crc32: false,
                        bytes: [0; 9],
                        len: 0,
                        after_zdle: false,
                    };
                }
                ZBIN32 => {
                    self.state = State::Bin {
                        crc32: true,
                        bytes: [0; 9],
                        len: 0,
                        after_zdle: false,
                    };
                }
                _ => self.hunt(b),
            },
            State::Hex {
                mut digits,
                mut len,
            } => {
                let value = match b {
                    b'0'..=b'9' => Some(b - b'0'),
                    b'a'..=b'f' => Some(b - b'a' + 10),
                    b'A'..=b'F' => Some(b - b'A' + 10),
                    _ => None,
                };
                let Some(value) = value else {
                    self.hunt(b);
                    return;
                };
                digits[len] = value;
                len += 1;
                if len < 14 {
                    self.state = State::Hex { digits, len };
                    return;
                }
                let mut bytes = [0u8; 7];
                for (at, slot) in bytes.iter_mut().enumerate() {
                    *slot = digits[at * 2] << 4 | digits[at * 2 + 1];
                }
                if check_crc16(&bytes) {
                    let ty = bytes[0];
                    let hdr = [bytes[1], bytes[2], bytes[3], bytes[4]];
                    let header = Header {
                        ty,
                        hdr,
                        crc32: false,
                    };
                    events.push(ParseEvent::Header(header));
                    let next = self.state_after(header);
                    self.state = State::HexTail(Box::new(next));
                } else {
                    events.push(ParseEvent::Corrupt);
                }
            }
            State::HexTail(next) => {
                if matches!(b, b'\r' | 0x8d | b'\n' | 0x8a | 0x11) {
                    self.state = State::HexTail(next);
                } else {
                    self.state = *next;
                    self.byte(b, events);
                }
            }
            State::Bin {
                crc32,
                mut bytes,
                mut len,
                mut after_zdle,
            } => {
                let total = if crc32 { 9 } else { 7 };
                let decoded = if after_zdle {
                    match b {
                        ZRUB0 => {
                            after_zdle = false;
                            Some(0x7f)
                        }
                        ZRUB1 => {
                            after_zdle = false;
                            Some(0xff)
                        }
                        0x11 | 0x13 | 0x91 | 0x93 => {
                            self.state = State::Bin {
                                crc32,
                                bytes,
                                len,
                                after_zdle: true,
                            };
                            return;
                        }
                        b if b & 0x60 == 0x40 => {
                            after_zdle = false;
                            Some(b ^ 0x40)
                        }
                        _ => {
                            events.push(ParseEvent::Corrupt);
                            return;
                        }
                    }
                } else {
                    match b {
                        ZDLE => {
                            self.state = State::Bin {
                                crc32,
                                bytes,
                                len,
                                after_zdle: true,
                            };
                            return;
                        }
                        0x11 | 0x13 | 0x91 | 0x93 => {
                            self.state = State::Bin {
                                crc32,
                                bytes,
                                len,
                                after_zdle,
                            };
                            return;
                        }
                        _ => Some(b),
                    }
                };
                if let Some(decoded) = decoded {
                    bytes[len] = decoded;
                    len += 1;
                }
                if len < total {
                    self.state = State::Bin {
                        crc32,
                        bytes,
                        len,
                        after_zdle,
                    };
                    return;
                }
                let ok = if crc32 {
                    bytes[..total]
                        .iter()
                        .fold(0xffff_ffff, |crc, &b| crc32_raw(crc, b))
                        == CRC32_RESIDUE
                } else {
                    check_crc16(&bytes[..total])
                };
                if ok {
                    let header = Header {
                        ty: bytes[0],
                        hdr: [bytes[1], bytes[2], bytes[3], bytes[4]],
                        crc32,
                    };
                    events.push(ParseEvent::Header(header));
                    self.after_header(header);
                } else {
                    events.push(ParseEvent::Corrupt);
                }
            }
            State::Sub {
                crc32,
                mut after_zdle,
                mut data,
                mut acc16,
                mut acc32,
                end,
                mut crc,
                mut crc_len,
            } => {
                // Reading the trailing checksum bytes.
                if end != 0 {
                    let need = if crc32 { 4 } else { 2 };
                    let decoded = if after_zdle {
                        match b {
                            b @ (ZCRCE | ZCRCG | ZCRCQ | ZCRCW) => {
                                let _ = b;
                                events.push(ParseEvent::Corrupt);
                                return;
                            }
                            ZRUB0 => {
                                after_zdle = false;
                                Some(0x7f)
                            }
                            ZRUB1 => {
                                after_zdle = false;
                                Some(0xff)
                            }
                            0x11 | 0x13 | 0x91 | 0x93 => None,
                            b if b & 0x60 == 0x40 => {
                                after_zdle = false;
                                Some(b ^ 0x40)
                            }
                            _ => {
                                events.push(ParseEvent::Corrupt);
                                return;
                            }
                        }
                    } else {
                        match b {
                            ZDLE => {
                                after_zdle = true;
                                None
                            }
                            0x11 | 0x13 | 0x91 | 0x93 => None,
                            _ => Some(b),
                        }
                    };
                    if let Some(decoded) = decoded {
                        crc[crc_len] = decoded;
                        crc_len += 1;
                        acc16 = crc16_raw(acc16, decoded);
                        acc32 = crc32_raw(acc32, decoded);
                    }
                    if crc_len < need {
                        self.state = State::Sub {
                            crc32,
                            after_zdle,
                            data,
                            acc16,
                            acc32,
                            end,
                            crc,
                            crc_len,
                        };
                        return;
                    }
                    let ok = if crc32 {
                        acc32 == CRC32_RESIDUE
                    } else {
                        acc16 == 0
                    };
                    events.push(ParseEvent::Subpacket {
                        data: std::mem::take(&mut data),
                        end,
                        crc_ok: ok,
                    });
                    if ok && (end == ZCRCG || end == ZCRCQ) {
                        self.state = State::Sub {
                            crc32,
                            after_zdle: false,
                            data: Vec::new(),
                            acc16: 0,
                            acc32: 0xffff_ffff,
                            end: 0,
                            crc: [0; 4],
                            crc_len: 0,
                        };
                    }
                    return;
                }
                // Collecting data until ZDLE + frame end.
                let decoded = if after_zdle {
                    match b {
                        end @ (ZCRCE | ZCRCG | ZCRCQ | ZCRCW) => {
                            acc16 = crc16_raw(acc16, end);
                            acc32 = crc32_raw(acc32, end);
                            self.state = State::Sub {
                                crc32,
                                after_zdle: false,
                                data,
                                acc16,
                                acc32,
                                end,
                                crc: [0; 4],
                                crc_len: 0,
                            };
                            return;
                        }
                        ZRUB0 => {
                            after_zdle = false;
                            Some(0x7f)
                        }
                        ZRUB1 => {
                            after_zdle = false;
                            Some(0xff)
                        }
                        0x11 | 0x13 | 0x91 | 0x93 => None,
                        b if b & 0x60 == 0x40 => {
                            after_zdle = false;
                            Some(b ^ 0x40)
                        }
                        _ => {
                            events.push(ParseEvent::Corrupt);
                            return;
                        }
                    }
                } else {
                    match b {
                        ZDLE => {
                            after_zdle = true;
                            None
                        }
                        0x11 | 0x13 | 0x91 | 0x93 => None,
                        _ => Some(b),
                    }
                };
                if let Some(decoded) = decoded {
                    data.push(decoded);
                    acc16 = crc16_raw(acc16, decoded);
                    acc32 = crc32_raw(acc32, decoded);
                }
                if data.len() > MAX_SUBPACKET {
                    events.push(ParseEvent::Corrupt);
                    return;
                }
                self.state = State::Sub {
                    crc32,
                    after_zdle,
                    data,
                    acc16,
                    acc32,
                    end,
                    crc,
                    crc_len,
                };
            }
        }
    }

    fn hunt(&mut self, b: u8) {
        self.state = match b {
            ZPAD => State::Stars,
            _ => State::Hunt,
        };
    }

    fn state_after(&self, header: Header) -> State {
        match header.ty {
            ZFILE | ZDATA | ZSINIT | ZCOMMAND | ZSTDERR => State::Sub {
                crc32: header.crc32,
                after_zdle: false,
                data: Vec::new(),
                acc16: 0,
                acc32: 0xffff_ffff,
                end: 0,
                crc: [0; 4],
                crc_len: 0,
            },
            _ => State::Hunt,
        }
    }

    fn after_header(&mut self, header: Header) {
        self.state = self.state_after(header);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(bytes: &[u8]) -> Vec<ParseEvent> {
        // Feed in pieces to check streaming.
        let mut parser = Parser::new();
        let mut events = Vec::new();
        for chunk in bytes.chunks(3) {
            events.extend(parser.feed(chunk));
        }
        events
    }

    #[test]
    fn headers_roundtrip_in_hex_binary_and_binary32() {
        let hdr = with_pos(0x0102_0304);
        let hex = encode_hex_header(ZFILE, &hdr);
        assert_eq!(
            roundtrip(&hex),
            [ParseEvent::Header(Header {
                ty: ZFILE,
                hdr,
                crc32: false
            })]
        );
        let bin = encode_bin_header(ZRPOS, &hdr, false, false);
        assert_eq!(
            roundtrip(&bin),
            [ParseEvent::Header(Header {
                ty: ZRPOS,
                hdr,
                crc32: false
            })]
        );
        let bin32 = encode_bin_header(ZDATA, &hdr, true, false);
        assert_eq!(
            roundtrip(&bin32),
            [ParseEvent::Header(Header {
                ty: ZDATA,
                hdr,
                crc32: true
            })]
        );
    }

    #[test]
    fn subpackets_roundtrip_with_both_crcs_and_escape_control() {
        let data: Vec<u8> = (0..=255).cycle().take(300).collect();
        for (crc32, esc_ctrl) in [(false, false), (true, false), (true, true)] {
            for end in [ZCRCE, ZCRCG, ZCRCQ, ZCRCW] {
                let mut wire = encode_bin_header(ZDATA, &with_pos(0), crc32, esc_ctrl);
                wire.extend(encode_subpacket(&data, end, crc32, esc_ctrl));
                let events = roundtrip(&wire);
                assert_eq!(events.len(), 2, "{events:?}");
                assert!(matches!(
                    &events[1],
                    ParseEvent::Subpacket {
                        data: got,
                        end: e,
                        crc_ok: true,
                    } if *got == data && *e == end
                ));
            }
        }
    }

    #[test]
    fn bad_crc_is_reported_and_cancel_is_noticed() {
        let mut wire = encode_hex_header(ZRQINIT, &with_pos(0));
        wire[6] = b'1';
        let events = roundtrip(&wire);
        assert!(events.contains(&ParseEvent::Corrupt), "{events:?}");
        assert!(roundtrip(&[0x18; 5]).contains(&ParseEvent::Cancelled));
    }

    #[test]
    fn esc_ctrl_escapes_del_and_high_del_with_zrub() {
        let packet = encode_subpacket(&[0x7f, 0xff], ZCRCE, true, true);
        assert!(!packet.contains(&0x7f), "{packet:?}");
        assert!(!packet.contains(&0xff), "{packet:?}");
        assert!(packet.windows(2).any(|w| w == [ZDLE, ZRUB0]), "{packet:?}");
        assert!(packet.windows(2).any(|w| w == [ZDLE, ZRUB1]), "{packet:?}");

        let mut wire = encode_bin_header(ZDATA, &with_pos(0), true, true);
        wire.extend(packet);
        let events = roundtrip(&wire);
        assert!(matches!(
            events.get(1),
            Some(ParseEvent::Subpacket {
                data,
                end: ZCRCE,
                crc_ok: true,
            }) if data == &[0x7f, 0xff]
        ));
    }
}
