//! A safe wrapper around libghostty-vt.
//!
//! [`Terminal`] takes the bytes a program writes and gives back a [`Screen`] to draw, the bytes
//! the terminal must answer with, and encodings for keys, the mouse and pasted text. It does no
//! I/O and starts no threads. All `unsafe` in the app's own code is in this crate.

#[allow(
    non_camel_case_types,
    non_upper_case_globals,
    non_snake_case,
    dead_code,
    clippy::all
)]
mod sys;

mod input;
mod screen;
mod terminal;

pub use input::{Key, KeyPress, Mods, MouseButton, MouseEvent, MouseKind};
pub use screen::{
    Attrs, Cursor, CursorShape, Fill, Found, Image, ImageLayer, ImagePixels, Link, Mark, Pinned,
    Rgb, Row, Run, Screen, Scrollbar,
};
pub use terminal::{Event, Point, Scroll, Select, Terminal, Theme};
