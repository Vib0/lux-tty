//! What a terminal shows, in the form a renderer wants: text runs, fills and pinned glyphs.

use std::sync::Arc;

use crate::sys::{self, GhosttyImageLayer};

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

/// Decoded pixels of a Kitty image: sRGB RGBA8 with straight alpha, rows from top to bottom.
pub struct ImagePixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<[u8]>,
}

impl std::fmt::Debug for ImagePixels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImagePixels")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("bytes", &self.rgba.len())
            .finish()
    }
}

/// What an image is drawn on top of.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ImageLayer {
    /// Below the cell background (Kitty's very negative z values).
    #[default]
    BelowBackground,
    /// Above the cell background, below text.
    BelowText,
    /// Above text.
    AboveText,
}

impl ImageLayer {
    /// Convert from the layer number reported by libghostty.
    pub(crate) fn from_raw(layer: GhosttyImageLayer) -> Self {
        if layer == sys::GHOSTTY_IMAGE_LAYER_BELOW_BACKGROUND {
            ImageLayer::BelowBackground
        } else if layer == sys::GHOSTTY_IMAGE_LAYER_ABOVE_TEXT {
            ImageLayer::AboveText
        } else {
            ImageLayer::BelowText
        }
    }

    /// Drawing order: smaller values are drawn first.
    pub fn order(self) -> u8 {
        match self {
            ImageLayer::BelowBackground => 0,
            ImageLayer::BelowText => 1,
            ImageLayer::AboveText => 2,
        }
    }
}

/// A Kitty image placement in the current viewport.
///
/// Coordinates and pixel sizes come from Ghostty's render state: `col` / `row` are viewport
/// cell positions (may be negative, meaning partly outside the viewport); `offset_x` /
/// `offset_y` are pixel offsets from the cell's top-left corner; `pixel_width` /
/// `pixel_height` are the pixel size to draw for the whole placement; and `source_*` is the
/// source rectangle to crop from the full image and scale to that size.
///
/// Currently only the current static frame in storage is drawn; Kitty animation does not yet
/// drive `animation_tick`.
#[derive(Clone, Debug)]
pub struct Image {
    /// Image storage ID (Kitty `i=`).
    pub id: u32,
    /// Placement ID (Kitty `p=`), 0 when omitted.
    pub placement: u32,
    /// Image content generation; changes only when the pixels change.
    pub generation: u64,
    pub layer: ImageLayer,
    pub z: i32,
    pub col: i32,
    pub row: i32,
    pub grid_cols: u32,
    pub grid_rows: u32,
    pub offset_x: u32,
    pub offset_y: u32,
    pub pixel_width: u32,
    pub pixel_height: u32,
    pub source_x: u32,
    pub source_y: u32,
    pub source_width: u32,
    pub source_height: u32,
    pub pixels: Arc<ImagePixels>,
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
    /// Inline images (Kitty graphics) in the current viewport. Shared by generation like rows;
    /// reused when unchanged.
    pub images: Arc<[Image]>,
    /// Cell pixel size used by the engine during `resize`, for converting placement geometry
    /// to points.
    pub cell: (u32, u32),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_layers_come_from_engine_values() {
        assert_eq!(
            ImageLayer::from_raw(sys::GHOSTTY_IMAGE_LAYER_BELOW_BACKGROUND),
            ImageLayer::BelowBackground
        );
        assert_eq!(
            ImageLayer::from_raw(sys::GHOSTTY_IMAGE_LAYER_BELOW_TEXT),
            ImageLayer::BelowText
        );
        assert_eq!(
            ImageLayer::from_raw(sys::GHOSTTY_IMAGE_LAYER_ABOVE_TEXT),
            ImageLayer::AboveText
        );
        assert_eq!(ImageLayer::BelowBackground.order(), 0);
        assert_eq!(ImageLayer::BelowText.order(), 1);
        assert_eq!(ImageLayer::AboveText.order(), 2);
    }
}
