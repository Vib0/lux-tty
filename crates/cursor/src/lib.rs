//! Takes the place of the crate `xcb-util-cursor` for xwayland-satellite. That one needs
//! `libxcb-cursor`, which a standard Ubuntu does not have, only to show an arrow where a program has
//! set no cursor. X servers have that arrow themselves.

#![cfg(target_os = "linux")]
#![forbid(unsafe_code)]

use xcb::{Connection, x};

pub enum Cursor {
    LeftPtr,
}

pub struct CursorContext<'a>(&'a Connection);

impl<'a> CursorContext<'a> {
    pub fn new(connection: &'a Connection, _: &x::Screen) -> Option<CursorContext<'a>> {
        Some(CursorContext(connection))
    }

    pub fn load_cursor(&self, Cursor::LeftPtr: Cursor) -> x::Cursor {
        /// Its place in the font of cursors, where the outline follows each picture.
        const LEFT_PTR: u16 = 68;
        let (font, cursor) = (self.0.generate_id(), self.0.generate_id());
        self.0.send_request(&x::OpenFont {
            fid: font,
            name: b"cursor",
        });
        self.0.send_request(&x::CreateGlyphCursor {
            cid: cursor,
            source_font: font,
            mask_font: font,
            source_char: LEFT_PTR,
            mask_char: LEFT_PTR + 1,
            fore_red: 0,
            fore_green: 0,
            fore_blue: 0,
            back_red: u16::MAX,
            back_green: u16::MAX,
            back_blue: u16::MAX,
        });
        self.0.send_request(&x::CloseFont { font });
        cursor
    }
}
