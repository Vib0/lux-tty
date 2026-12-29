//! What a terminal shows, in the form a renderer wants: text runs, fills and pinned glyphs.

use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    /// `0xRRGGBB`.
    pub const fn hex(v: u32) -> Rgb {
        Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
    }

    /// `self` moved `t` (0 to 1) of the way to `other`.
    pub fn mix(self, other: Rgb, t: f32) -> Rgb {
        let m = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8;
        Rgb(m(self.0, other.0), m(self.1, other.1), m(self.2, other.2))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Attrs {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
}

/// Columns `start..end` in one colour and style.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    pub start: u16,
    pub end: u16,
    pub fg: Rgb,
    pub attrs: Attrs,
}

/// Columns `start..end` with a background of their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fill {
    pub start: u16,
    pub end: u16,
    pub color: Rgb,
}

/// A glyph that a renderer must place on its own column: a wide character, an emoji, or one a
/// monospace font may draw at another width.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pinned {
    pub col: u16,
    pub width: u16,
    pub text: String,
    pub fg: Rgb,
    pub attrs: Attrs,
}

/// Columns `start..end` of text that was looked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mark {
    pub start: u16,
    pub end: u16,
    /// The one that was gone to.
    pub current: bool,
}

/// Columns `start..end` with an address behind them, as the program gave it (OSC 8). It can be
/// anything, and the text over it can say something else.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub start: u16,
    pub end: u16,
    pub url: String,
}

/// How a search goes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// How many matches there are, as far as was searched.
    pub total: usize,
    /// The one that was gone to, counted from 0 at the top.
    pub at: Option<usize>,
    /// There were more matches than anyone would go through, so the search was given up.
    pub too_many: bool,
}

/// One line. `text` has exactly one character per column, with a space under each pinned glyph.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    pub text: String,
    pub runs: Vec<Run>,
    pub fills: Vec<Fill>,
    pub pinned: Vec<Pinned>,
    pub links: Vec<Link>,
    pub marks: Vec<Mark>,
    /// Selected columns, `start..end`.
    pub selection: Option<(u16, u16)>,
    /// The line continues on the next row.
    pub wraps: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorShape {
    #[default]
    Block,
    Hollow,
    Bar,
    Underline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub col: u16,
    pub row: u16,
    pub shape: CursorShape,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Scrollbar {
    pub total: u64,
    pub offset: u64,
    pub len: u64,
}

impl Scrollbar {
    pub fn at_bottom(&self) -> bool {
        self.offset + self.len >= self.total
    }
}

/// The visible screen. A row that did not change keeps its `Arc`, so a renderer can cache by
/// pointer.
#[derive(Clone, Debug, Default)]
pub struct Screen {
    pub cols: u16,
    pub rows: Vec<Arc<Row>>,
    /// `None` while the program hides the cursor or the view is scrolled away from it.
    pub cursor: Option<Cursor>,
    /// Column and row where the program writes, also while it hides the cursor. `None` while the
    /// view is scrolled away from it.
    pub writes_at: Option<(u16, u16)>,
    pub scrollbar: Scrollbar,
    /// `None` while nothing is looked for.
    pub found: Option<Found>,
    pub fg: Rgb,
    pub bg: Rgb,
    pub cursor_color: Rgb,
    /// The program asked for mouse events.
    pub mouse: bool,
    pub alternate: bool,
}
