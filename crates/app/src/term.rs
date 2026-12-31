//! Between Rune and the terminal engine: rows to draw, keys to send.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use rune::{Color, GridRow, Key, KeyEvent, Pixels, Shape, Span, TextStyle};
use tty_core::{contrast, luminance, mix};
use tty_ghostty::{self as engine, Attrs, Image, ImageLayer, KeyPress, Pinned, Rgb, Row, Screen};

use crate::boxes;

pub fn color(Rgb(r, g, b): Rgb) -> Color {
    Color::srgb_u8(r, g, b)
}

/// The size of a cell, and the text in it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cell {
    pub w: f32,
    pub h: f32,
    /// One pixel of the screen, in points.
    pub px: f32,
    pub style: TextStyle,
}

impl Cell {
    pub fn new(font_size: f32, scale: f32) -> Cell {
        // No ligatures: a terminal's columns are single characters.
        let style = TextStyle::new(font_size, 400.0)
            .mono()
            .features("\"calt\" 0, \"liga\" 0");
        let advance = rune::text::advance("0", style);
        // Whole pixels, so columns of block characters meet.
        let snap = |v: f32| (v * scale).round().max(1.0) / scale;
        let (w, h) = (snap(advance), snap(font_size * 1.32));
        Cell {
            w,
            h,
            px: 1.0 / scale,
            style: style.lh(h).tracking(w - advance),
        }
    }
}

/// What lies over a terminal's own colours.
#[derive(Clone, Copy)]
pub struct Paint {
    pub selection: Color,
    /// Text that is looked for, and the match that was gone to.
    pub found: Color,
    pub current: Color,
}

#[derive(Clone)]
struct DrawnRow {
    _row: Arc<Row>,
    shown: Rc<GridRow>,
    background: Option<Rc<GridRow>>,
}

/// The drawn rows of a screen. A row that did not change keeps its shaped text.
#[derive(Default)]
pub struct Rows {
    /// Whether cell background fills were separated into `backgrounds` so `BelowText` images
    /// can be composited between cell backgrounds and text glyphs.
    split_backgrounds: bool,
    made: HashMap<*const Row, DrawnRow>,
    pub shown: Vec<Rc<GridRow>>,
    pub backgrounds: Vec<Rc<GridRow>>,
}

impl Rows {
    pub fn update(&mut self, screen: &Screen, cell: Cell, paint: Paint) {
        let light = luminance(number(screen.bg)) > luminance(number(screen.fg));
        let ground = light.then_some(screen.bg);
        let split = screen
            .images
            .iter()
            .any(|image| image.layer == ImageLayer::BelowText);
        if self.split_backgrounds != split {
            self.made.clear();
            self.split_backgrounds = split;
        }
        let mut old = std::mem::take(&mut self.made);
        self.shown.clear();
        self.backgrounds.clear();
        self.shown.reserve(screen.rows.len());
        if split {
            self.backgrounds.reserve(screen.rows.len());
        }
        for row in &screen.rows {
            let key = Arc::as_ptr(row);
            let made = old.remove(&key).or_else(|| self.made.get(&key).cloned());
            let made = made.unwrap_or_else(|| DrawnRow {
                _row: row.clone(),
                shown: Rc::new(draw(row, color(screen.fg), ground, cell, paint, !split)),
                background: split.then(|| Rc::new(draw_backgrounds(row, cell))),
            });
            self.shown.push(made.shown.clone());
            if let Some(bg) = &made.background {
                self.backgrounds.push(bg.clone());
            }
            self.made.insert(key, made);
        }
    }

    /// Forgets the drawn rows, for another font size or other colours.
    pub fn clear(&mut self) {
        self.made.clear();
        self.backgrounds.clear();
        self.split_backgrounds = false;
    }
}

/// A terminal inline image ready to draw: engine placement data plus Rune's pixel handle.
pub struct ShownImage {
    pub image: Image,
    pub pixels: Pixels,
}

/// Inline images (Kitty graphics) to draw on the current screen, in draw order.
#[derive(Default)]
pub struct Images {
    /// The last processed terminal image list; the same `Arc` means the terminal side is unchanged.
    source: Option<Arc<[Image]>>,
    /// Textures cached by `(image ID, content generation)`, reused across adjacent frames and
    /// multiple placements of the same image.
    made: HashMap<(u32, u64), Pixels>,
    pub shown: Vec<ShownImage>,
}

impl Images {
    /// Drop cached textures and the draw list.
    pub fn clear(&mut self) {
        self.source = None;
        self.made.clear();
        self.shown.clear();
    }

    /// Update the cache from the latest screen. Stable sort by layer, then z; within a layer,
    /// preserve the engine's order.
    pub fn update(&mut self, screen: &Screen) {
        if self
            .source
            .as_ref()
            .is_some_and(|last| Arc::ptr_eq(last, &screen.images))
        {
            return;
        }
        self.source = Some(Arc::clone(&screen.images));
        let mut made: HashMap<(u32, u64), Pixels> = HashMap::with_capacity(screen.images.len());
        let mut shown = Vec::with_capacity(screen.images.len());
        for image in screen.images.iter() {
            let (w, h) = (image.pixels.width, image.pixels.height);
            let expected = u64::from(w)
                .checked_mul(u64::from(h))
                .and_then(|n| n.checked_mul(4))
                .and_then(|n| usize::try_from(n).ok());
            if w == 0 || h == 0 || expected != Some(image.pixels.rgba.len()) {
                continue;
            }
            let key = (image.id, image.generation);
            let pixels = match made.get(&key).or_else(|| self.made.get(&key)).cloned() {
                // Share the same RGBA buffer with the terminal side so Rune does not copy the
                // whole image on upload.
                None => Pixels::from_shared(w, h, Arc::clone(&image.pixels.rgba)),
                Some(pixels) => pixels,
            };
            made.insert(key, pixels.clone());
            shown.push(ShownImage {
                image: image.clone(),
                pixels,
            });
        }
        shown.sort_by_key(|placed| (placed.image.layer.order(), placed.image.z));
        self.made = made;
        self.shown = shown;
    }
}

fn number(Rgb(r, g, b): Rgb) -> u32 {
    u32::from_be_bytes([0, r, g, b])
}

/// The least contrast of text on a light background.
const LEAST: f32 = 3.0;

/// Darkens what can hardly be read on the light `ground`. Many programs and prompts choose their
/// colours for a dark window only. Text in the ground's own colour is hidden on purpose.
fn legible(ink: Rgb, ground: Option<Rgb>) -> Rgb {
    let Some(ground) = ground.filter(|g| *g != ink) else {
        return ink;
    };
    let (from, on) = (number(ink), number(ground));
    let mut steps = (0..=20).map(|step| mix(from, 0x000000, step as f32 / 20.0));
    steps
        .find(|c| contrast(*c, on) >= LEAST)
        .map_or(ink, Rgb::hex)
}

/// Draws only the explicit cell background fills of `row`, for compositing beneath `BelowText`
/// images.
fn draw_backgrounds(row: &Row, cell: Cell) -> GridRow {
    let mut out = GridRow::new(String::new(), Vec::new(), cell.style);
    for fill in &row.fills {
        out = out.fill(fill.start, fill.end, color(fill.color));
    }
    out
}

/// `ground` is the background to keep text legible on, where it has no other of its own.
fn draw(
    row: &Row,
    fg: Color,
    ground: Option<Rgb>,
    cell: Cell,
    paint: Paint,
    include_fills: bool,
) -> GridRow {
    let ink_at = |col: u16, ink: Rgb| {
        let filled = row.fills.iter().any(|f| (f.start..f.end).contains(&col));
        color(legible(ink, ground.filter(|_| !filled)))
    };
    let mut lines = Shape::new();
    let mut line = |start: u16, end: u16, ink: Color, attrs: Attrs| {
        let (x0, x1) = (f32::from(start) * cell.w, f32::from(end) * cell.w);
        if attrs.strike {
            let y = (cell.h * 0.52).round();
            let area = vec![[x0, y], [x1, y], [x1, y + 1.0], [x0, y + 1.0]];
            lines = std::mem::take(&mut lines).fill(area, ink);
        }
    };
    // Runs count columns; spans count bytes.
    let line_text = row.text.clone();
    let bytes: Option<Vec<usize>> = (!line_text.is_ascii()).then(|| {
        line_text
            .char_indices()
            .map(|(i, _)| i)
            .chain([line_text.len()])
            .collect()
    });
    let byte = |col: u16| match &bytes {
        Some(at) => at[usize::from(col).min(at.len() - 1)],
        None => usize::from(col).min(line_text.len()),
    };
    let mut spans = Vec::with_capacity(row.runs.len());
    for run in &row.runs {
        // A run goes on where only the background changes, and that decides about its colour.
        let edges = row.fills.iter().flat_map(|f| [f.start, f.end]);
        let mut cuts: Vec<u16> = match ground {
            Some(_) => edges
                .filter(|c| (run.start + 1..run.end).contains(c))
                .collect(),
            None => Vec::new(),
        };
        cuts.extend([run.start, run.end]);
        cuts.sort_unstable();
        cuts.dedup();
        for part in cuts.windows(2) {
            let (start, end) = (part[0], part[1]);
            let ink = ink_at(start, run.fg);
            let mut span = Span::new(byte(start), byte(end)).color(ink);
            if run.attrs.bold {
                span = span.weight(700.0);
            }
            if run.attrs.italic {
                span = span.italic();
            }
            if run.attrs.underline {
                span.underline = Some(ink);
            }
            line(start, end, ink, run.attrs);
            spans.push(span);
        }
    }
    for pinned in &row.pinned {
        line(
            pinned.col,
            pinned.col + pinned.width,
            ink_at(pinned.col, pinned.fg),
            pinned.attrs,
        );
    }
    // The engine pins everything that is not plain text, so these are never in the line itself.
    let boxed = |pinned: &Pinned| {
        let mut chars = pinned.text.chars();
        chars
            .next()
            .filter(|c| boxes::is_box(*c) && chars.next().is_none())
    };
    for pinned in &row.pinned {
        if let Some(c) = boxed(pinned) {
            lines = boxes::draw(lines, c, pinned.col, cell, color(pinned.fg));
        }
    }
    let mut out = GridRow::new(line_text, spans, cell.style)
        .color(fg)
        .byte_order(true)
        .wraps(row.wraps)
        .shape(lines);
    if include_fills {
        for fill in &row.fills {
            out = out.fill(fill.start, fill.end, color(fill.color));
        }
    }
    if let Some((start, end)) = row.selection {
        out = out.fill(start, end, paint.selection);
    }
    for mark in &row.marks {
        let ink = if mark.current {
            paint.current
        } else {
            paint.found
        };
        out = out.fill(mark.start, mark.end, ink);
    }
    for pinned in row.pinned.iter().filter(|p| boxed(p).is_none()) {
        let mut style = fitted(row, pinned, cell);
        style.italic = pinned.attrs.italic;
        if pinned.attrs.bold {
            style.weight = 700.0;
        }
        out = out.cell(
            pinned.col,
            pinned.width,
            pinned.text.clone(),
            style,
            ink_at(pinned.col, pinned.fg),
        );
    }
    out
}

/// The style for a pinned character. The icons of Nerd Fonts may be nearly two columns wide: they
/// spill into an empty column after them, and shrink where there is none.
fn fitted(row: &Row, pinned: &Pinned, cell: Cell) -> TextStyle {
    let mut chars = pinned.text.chars();
    let icon = matches!(
        chars.next(),
        Some('\u{e000}'..='\u{f8ff}' | '\u{f0000}'..='\u{ffffd}')
    );
    if !icon || chars.next().is_some() {
        return cell.style;
    }
    let next = pinned.col + pinned.width;
    let taken = row.pinned.iter().any(|p| p.col == next)
        || row.text.chars().nth(next.into()).is_some_and(|c| c != ' ');
    let room = f32::from(pinned.width + u16::from(!taken)) * cell.w;
    let mut style = cell.style.tracking(0.0);
    // What is drawn, not what the font says: most claim one column for every icon.
    let wide =
        rune::text::ink(&pinned.text, style).map_or(0.0, |ink| ink.bounds[0] + ink.bounds[2]);
    if wide > room {
        style.size *= room / wide;
    }
    style
}

/// What is in a cell, to draw it again under a block cursor.
pub fn text_at(screen: &Screen, col: u16, row: u16) -> String {
    let Some(row) = screen.rows.get(usize::from(row)) else {
        return String::new();
    };
    if let Some(pinned) = row.pinned.iter().find(|p| p.col == col) {
        return pinned.text.clone();
    }
    row.text
        .chars()
        .nth(col.into())
        .filter(|c| *c != ' ')
        .map_or_else(String::new, String::from)
}

pub fn mods(m: rune::Mods) -> engine::Mods {
    engine::Mods {
        shift: m.shift,
        ctrl: m.ctrl,
        alt: m.alt,
        logo: m.logo,
    }
}

/// The key press to send for a key event. `base` is the character the key types on its own.
pub fn key_press(event: &KeyEvent, base: Option<char>) -> Option<KeyPress> {
    use engine::Key as K;
    let mut mods = mods(event.mods);
    let (key, text) = match &event.key {
        Key::Text(text) => {
            // AltGr is reported as Ctrl and Alt, but the text it typed is all there is to it.
            if mods.ctrl && mods.alt {
                (mods.ctrl, mods.alt) = (false, false);
            }
            let key = base.or_else(|| text.chars().next())?;
            (
                K::Char(key.to_lowercase().next().unwrap_or(key)),
                Some(text.clone()),
            )
        }
        Key::Command(c) => {
            let key = base.unwrap_or(*c);
            (K::Char(key.to_lowercase().next().unwrap_or(key)), None)
        }
        Key::Enter => (K::Enter, None),
        Key::Tab => (K::Tab, None),
        Key::Backspace => (K::Backspace, None),
        Key::Escape => (K::Escape, None),
        Key::Delete => (K::Delete, None),
        Key::Insert => (K::Insert, None),
        Key::Home => (K::Home, None),
        Key::End => (K::End, None),
        Key::PageUp => (K::PageUp, None),
        Key::PageDown => (K::PageDown, None),
        Key::Up => (K::Up, None),
        Key::Down => (K::Down, None),
        Key::Left => (K::Left, None),
        Key::Right => (K::Right, None),
        Key::Function(n) => (K::F(*n), None),
        _ => return None,
    };
    Some(KeyPress { key, mods, text })
}

/// Font size, scale and state of the fonts.
type Measured = (f32, f32, u64);

thread_local! {
    static CELL: RefCell<Option<(Measured, Cell)>> = const { RefCell::new(None) };
}

/// [`Cell::new`], measured once per font size, scale and state of the fonts. The state is 0 until the
/// window was drawn once. Before that the toolkit only knows the system's fonts, and would measure
/// one of those.
pub fn cell(font_size: f32, scale: f32, fonts: u64, name: &str) -> Cell {
    let key = (font_size, scale, fonts);
    CELL.with_borrow_mut(|last| match last {
        Some((of, cell)) if *of == key => *cell,
        _ => {
            let _own = (fonts == 0).then(|| {
                let families = (crate::fonts::INTERFACE, &*crate::fonts::terminal(name));
                rune::text::with_fonts(crate::FONTS, families)
            });
            last.insert((key, Cell::new(font_size, scale))).1
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tty_ghostty::ImagePixels;

    fn pictured(id: u32, layer: ImageLayer, z: i32) -> Image {
        Image {
            id,
            placement: 0,
            generation: 1,
            layer,
            z,
            col: 0,
            row: 0,
            grid_cols: 1,
            grid_rows: 1,
            offset_x: 0,
            offset_y: 0,
            pixel_width: 1,
            pixel_height: 1,
            source_x: 0,
            source_y: 0,
            source_width: 1,
            source_height: 1,
            pixels: Arc::new(ImagePixels {
                width: 1,
                height: 1,
                rgba: vec![255, 0, 0, 255].into(),
            }),
        }
    }

    #[test]
    fn images_sort_by_layer_and_z_and_skip_empty_ones() {
        let screen = Screen {
            images: vec![
                pictured(1, ImageLayer::AboveText, 0),
                pictured(2, ImageLayer::BelowText, 5),
                pictured(3, ImageLayer::BelowText, -2),
                pictured(4, ImageLayer::BelowBackground, 0),
                pictured(5, ImageLayer::AboveText, -9),
                Image {
                    pixels: Arc::new(ImagePixels {
                        width: 0,
                        height: 0,
                        rgba: Vec::new().into(),
                    }),
                    ..pictured(6, ImageLayer::AboveText, 0)
                },
            ]
            .into(),
            ..Screen::default()
        };
        let mut images = Images::default();
        images.update(&screen);
        let ids: Vec<u32> = images.shown.iter().map(|s| s.image.id).collect();
        assert_eq!(ids, [4, 3, 2, 5, 1]);
        images.clear();
        assert!(images.shown.is_empty());
        assert!(images.source.is_none());
        images.update(&screen);
        assert_eq!(images.shown.len(), 5);
    }

    #[test]
    fn rows_split_and_merge_backgrounds_when_below_text_toggles() {
        let row = Arc::new(Row {
            text: "ab".into(),
            fills: vec![tty_ghostty::Fill {
                start: 0,
                end: 2,
                color: Rgb(0, 0, 255),
            }],
            ..Row::default()
        });
        let cell = Cell {
            w: 10.0,
            h: 20.0,
            px: 1.0,
            style: TextStyle::new(14.0, 400.0),
        };
        let paint = Paint {
            selection: Color::srgb_u8(0, 128, 255),
            found: Color::srgb_u8(255, 255, 0),
            current: Color::srgb_u8(255, 128, 0),
        };
        let mut screen = Screen {
            cols: 2,
            rows: vec![row.clone()],
            ..Screen::default()
        };
        let mut rows = Rows::default();
        rows.update(&screen, cell, paint);
        assert!(rows.backgrounds.is_empty());
        let first_shown = Rc::clone(&rows.shown[0]);

        screen.images = Arc::from([pictured(1, ImageLayer::BelowText, -1)]);
        rows.update(&screen, cell, paint);
        assert_eq!(rows.backgrounds.len(), 1);
        assert!(
            !Rc::ptr_eq(&first_shown, &rows.shown[0]),
            "cached row with baked fills must be rebuilt when splitting backgrounds"
        );
        let split_shown = Rc::clone(&rows.shown[0]);
        let split_bg = Rc::clone(&rows.backgrounds[0]);
        rows.update(&screen, cell, paint);
        assert!(Rc::ptr_eq(&split_shown, &rows.shown[0]));
        assert!(Rc::ptr_eq(&split_bg, &rows.backgrounds[0]));

        screen.images = Arc::from([]);
        rows.update(&screen, cell, paint);
        assert!(rows.backgrounds.is_empty());
        assert!(
            !Rc::ptr_eq(&split_shown, &rows.shown[0]),
            "cached row without fills must be rebuilt when merging backgrounds back"
        );
    }

    #[test]
    fn columns_are_as_wide_as_the_text_from_the_first_picture() {
        // The font that comes with Lux is 0.6 of its size wide, whatever fonts the system has.
        let cell = cell(14.0, 1.0, 0, "");
        assert_eq!(cell.w, 8.0);
        assert!((cell.style.tracking + 0.4).abs() < 0.01, "{cell:?}");
    }

    #[test]
    fn pale_text_is_darkened_on_a_light_ground_only() {
        let white = Rgb(255, 255, 255);
        for pale in [Rgb(0, 255, 0), Rgb(255, 175, 215), Rgb(240, 240, 240)] {
            assert_eq!(legible(pale, None), pale);
            let ink = legible(pale, Some(white));
            assert!(contrast(number(ink), 0xffffff) >= LEAST, "{ink:?}");
        }
        let blue = Rgb(20, 60, 160);
        assert_eq!(legible(blue, Some(white)), blue, "it was fine");
        assert_eq!(legible(white, Some(white)), white, "it is hidden");
    }
}
