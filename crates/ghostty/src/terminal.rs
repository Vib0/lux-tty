use std::collections::HashMap;
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use std::sync::{Arc, Once};

use crate::input::{KeyPress, MouseEvent, MouseKind};
use crate::screen::{
    Attrs, Cursor, CursorShape, Fill, Found, Image, ImageLayer, ImagePixels, Link, Mark, Pinned,
    Rgb, Row, Run, Screen, Scrollbar,
};
use crate::sys::{self, *};

/// Most matches a search may have.
const MATCHES: usize = 200_000;
/// Scrollback budget. The engine compresses nothing here, so this is close to real memory.
const SCROLLBACK_BYTES: usize = 24 << 20;
/// Largest clipboard text a program may offer through OSC 52.
const CLIPBOARD_BYTES: usize = 1 << 20;
/// Kitty image storage limit: the 10 MB default is too small, as a single 1440p screenshot is
/// about 15 MB.
const KITTY_IMAGE_STORAGE: u64 = 64 << 20;
/// Longest address a program may put behind text (OSC 8). Browsers take about as much.
const LINK_BYTES: usize = 2048;

const MODE_BRACKETED_PASTE: GhosttyMode = 2004;
const MODE_FOCUS_EVENTS: GhosttyMode = 1004;

const STYLE_BOLD: u16 = 1 << 0;
const STYLE_ITALIC: u16 = 1 << 1;
const STYLE_FAINT: u16 = 1 << 2;
const STYLE_INVERSE: u16 = 1 << 4;
const STYLE_INVISIBLE: u16 = 1 << 5;
const STYLE_STRIKE: u16 = 1 << 6;
const STYLE_UNDERLINE_MASK: u16 = 0x7 << 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Theme {
    pub fg: Rgb,
    pub bg: Rgb,
    pub cursor: Rgb,
    /// The 16 ANSI colours. The rest of the 256 are xterm's.
    pub ansi: [Rgb; 16],
}

/// Something a program told the terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Bell,
    Title(String),
    /// The working directory, as the program reported it (OSC 7: usually a `file://` URL).
    Directory(String),
    /// The program wants to put text on the clipboard (OSC 52). Nothing is copied until the app
    /// decides to.
    Clipboard(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scroll {
    Lines(isize),
    Top,
    Bottom,
    /// To an absolute row of the scrollback.
    Row(usize),
}

/// A cell in the visible screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Point {
    pub col: u16,
    pub row: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Select {
    Range(Point, Point),
    /// From a cell of an absolute row, which may be scrolled out of sight by now, to one in sight.
    From {
        col: u16,
        row: u32,
        to: Point,
    },
    Word(Point),
    Line(Point),
    All,
    Clear,
}

/// The terminal's current cell and pixel geometry, used to answer XTWINOPS and mode 2048
/// size queries.
#[derive(Clone, Copy, Default)]
struct Geometry {
    rows: u16,
    columns: u16,
    cell_width: u32,
    cell_height: u32,
}

/// Filled by the engine's callbacks during `write`.
#[derive(Default)]
struct Effects {
    replies: Vec<u8>,
    events: Vec<Event>,
    title_changed: bool,
    directory_changed: bool,
    geometry: Geometry,
}

/// A terminal emulator. Not `Send`: keep it on the thread that made it.
pub struct Terminal {
    term: GhosttyTerminal,
    render: GhosttyRenderState,
    rows: GhosttyRenderStateRowIterator,
    cells: GhosttyRenderStateRowCells,
    images: GhosttyRenderStateImageIterator,
    /// The last read placement list and its render-state generation; reuse the whole frame
    /// when the generation is unchanged.
    image_placements: Option<(u64, Arc<[Image]>)>,
    /// Pixels decoded to RGBA and cached by `(image ID, content generation)`, reused across
    /// placements and adjacent frames.
    image_cache: HashMap<(u32, u64), Arc<ImagePixels>>,
    key_encoder: GhosttyKeyEncoder,
    key_event: GhosttyKeyEvent,
    mouse_encoder: GhosttyMouseEncoder,
    mouse_event: GhosttyMouseEvent,
    search: GhosttySearch,
    /// Something is being looked for.
    searching: bool,
    /// The last search was given up.
    too_many: bool,
    /// The newest match is still to be shown, once there is one.
    first_match: bool,
    /// Boxed so its address, which the engine holds, never moves.
    effects: Box<Effects>,
    cache: HashMap<[u64; 2], Arc<Row>>,
    size: (u16, u16),
    cell: (u32, u32),
    has_selection: bool,
}

/// # Safety
/// `userdata` must be the `Effects` that `Terminal::new` registered.
unsafe fn effects<'a>(userdata: *mut c_void) -> &'a mut Effects {
    // SAFETY: the engine passes back the pointer from `Terminal::new`, only while `write` runs,
    // and `Terminal` touches the box only after the engine has returned.
    unsafe { &mut *userdata.cast::<Effects>() }
}

/// # Safety
/// `s` must describe readable memory for the duration of the call.
unsafe fn string(s: GhosttyString) -> String {
    if s.ptr.is_null() || s.len == 0 {
        return String::new();
    }
    // SAFETY: the caller promises `s` is readable.
    String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(s.ptr, s.len) }).into_owned()
}

unsafe extern "C" fn on_reply(_: GhosttyTerminal, user: *mut c_void, data: *const u8, len: usize) {
    if !data.is_null() {
        // SAFETY: the engine lends `len` bytes at `data` for this call.
        unsafe {
            effects(user)
                .replies
                .extend_from_slice(std::slice::from_raw_parts(data, len))
        }
    }
}

unsafe extern "C" fn on_bell(_: GhosttyTerminal, user: *mut c_void) {
    // SAFETY: see `effects`.
    let effects = unsafe { effects(user) };
    if effects.events.last() != Some(&Event::Bell) {
        effects.events.push(Event::Bell);
    }
}

unsafe extern "C" fn on_title(_: GhosttyTerminal, user: *mut c_void) {
    // SAFETY: see `effects`.
    unsafe { effects(user).title_changed = true }
}

unsafe extern "C" fn on_directory(_: GhosttyTerminal, user: *mut c_void) {
    // SAFETY: see `effects`.
    unsafe { effects(user).directory_changed = true }
}

/// Answer XTWINOPS (CSI 14/16/18/19 t) and mode 2048 terminal size queries.
unsafe extern "C" fn on_size(
    _: GhosttyTerminal,
    user: *mut c_void,
    out: *mut GhosttySizeReportSize,
) -> bool {
    if out.is_null() || user.is_null() {
        return false;
    }
    // SAFETY: `user` is the `Effects` registered by `Terminal::new`; geometry is a copied field.
    let g = unsafe { (*user.cast::<Effects>()).geometry };
    if g.rows == 0 || g.columns == 0 || g.cell_width == 0 || g.cell_height == 0 {
        return false;
    }
    // SAFETY: the callback contract guarantees `out` points to a writable GhosttySizeReportSize.
    unsafe {
        *out = GhosttySizeReportSize {
            rows: g.rows,
            columns: g.columns,
            cell_width: g.cell_width,
            cell_height: g.cell_height,
        };
    }
    true
}

unsafe extern "C" fn on_clipboard(
    _: GhosttyTerminal,
    user: *mut c_void,
    write: *const GhosttyClipboardWrite,
) {
    // SAFETY: the engine lends `write` and its contents for this call.
    unsafe {
        let write = &*write;
        if write.contents.is_null() {
            return;
        }
        for item in std::slice::from_raw_parts(write.contents, write.contents_len) {
            if item.data.len <= CLIPBOARD_BYTES && string(item.mime).starts_with("text/plain") {
                effects(user)
                    .events
                    .push(Event::Clipboard(string(item.data)));
                break;
            }
        }
    }
}

fn check(result: GhosttyResult) -> Option<()> {
    (result == GHOSTTY_SUCCESS).then_some(())
}

fn rgb(c: GhosttyColorRgb) -> Rgb {
    Rgb(c.r, c.g, c.b)
}

fn color(c: Rgb) -> GhosttyColorRgb {
    GhosttyColorRgb {
        r: c.0,
        g: c.1,
        b: c.2,
    }
}

/// xterm's 256 colours with the theme's 16 at the start.
fn palette(theme: &Theme) -> [GhosttyColorRgb; 256] {
    std::array::from_fn(|i| {
        color(match i {
            0..16 => theme.ansi[i],
            16..232 => {
                let i = i - 16;
                let level = |v: usize| if v == 0 { 0 } else { (55 + v * 40) as u8 };
                Rgb(level(i / 36), level(i / 6 % 6), level(i % 6))
            }
            _ => {
                let v = (8 + (i - 232) * 10) as u8;
                Rgb(v, v, v)
            }
        })
    })
}

/// Whether every monospace font draws `c` one cell wide, so it can stay in the line's text.
fn stays_in_line(c: char) -> bool {
    matches!(c, ' '..='~' | '\u{a1}'..='\u{ac}' | '\u{ae}'..='\u{17f}')
}

impl Terminal {
    pub fn new(cols: u16, rows: u16, theme: &Theme) -> Option<Terminal> {
        install_png_decoder();
        let (cols, rows) = (cols.max(2), rows.max(1));
        let mut t = Terminal {
            term: ptr::null_mut(),
            render: ptr::null_mut(),
            rows: ptr::null_mut(),
            cells: ptr::null_mut(),
            images: ptr::null_mut(),
            image_placements: None,
            image_cache: HashMap::new(),
            key_encoder: ptr::null_mut(),
            key_event: ptr::null_mut(),
            mouse_encoder: ptr::null_mut(),
            mouse_event: ptr::null_mut(),
            search: ptr::null_mut(),
            searching: false,
            too_many: false,
            first_match: false,
            effects: Box::default(),
            cache: HashMap::new(),
            size: (cols, rows),
            cell: (8, 16),
            has_selection: false,
        };
        t.effects.geometry = Geometry {
            rows,
            columns: cols,
            cell_width: 8,
            cell_height: 16,
        };
        // SAFETY: each call writes one handle on success. On failure `t` drops, and `Drop` frees
        // only the handles that were made (every `free` accepts null).
        unsafe {
            check(ghostty_terminal_new(ptr::null(), &mut t.term, cols, rows))?;
            check(ghostty_render_state_new(ptr::null(), &mut t.render))?;
            check(ghostty_render_state_row_iterator_new(
                ptr::null(),
                &mut t.rows,
            ))?;
            check(ghostty_render_state_row_cells_new(
                ptr::null(),
                &mut t.cells,
            ))?;
            check(ghostty_render_state_image_iterator_new(
                ptr::null(),
                &mut t.images,
            ))?;
            check(ghostty_key_encoder_new(ptr::null(), &mut t.key_encoder))?;
            check(ghostty_key_event_new(ptr::null(), &mut t.key_event))?;
            check(ghostty_mouse_encoder_new(ptr::null(), &mut t.mouse_encoder))?;
            check(ghostty_mouse_event_new(ptr::null(), &mut t.mouse_event))?;
            // A program hears of a move only when the pointer comes to another cell.
            let (option, on) = (GHOSTTY_MOUSE_ENCODER_OPT_TRACK_LAST_CELL, true);
            ghostty_mouse_encoder_set(t.mouse_encoder, option, (&raw const on).cast());
            check(ghostty_search_new(ptr::null(), &mut t.search, t.term))?;

            let user: *mut Effects = &mut *t.effects;
            t.set(GHOSTTY_TERMINAL_OPT_USERDATA, user.cast());
            t.set(GHOSTTY_TERMINAL_OPT_WRITE_PTY, on_reply as *const c_void);
            t.set(GHOSTTY_TERMINAL_OPT_BELL, on_bell as *const c_void);
            t.set(
                GHOSTTY_TERMINAL_OPT_TITLE_CHANGED,
                on_title as *const c_void,
            );
            t.set(
                GHOSTTY_TERMINAL_OPT_PWD_CHANGED,
                on_directory as *const c_void,
            );
            t.set(
                GHOSTTY_TERMINAL_OPT_CLIPBOARD_WRITE,
                on_clipboard as *const c_void,
            );
            t.set(GHOSTTY_TERMINAL_OPT_SIZE, on_size as *const c_void);
        }
        t.set_scrollback(SCROLLBACK_BYTES);
        t.set_theme(theme);
        let limit: u64 = KITTY_IMAGE_STORAGE;
        // SAFETY: the option reads a `uint64_t`, copied by the engine before returning.
        unsafe {
            t.set(
                GHOSTTY_TERMINAL_OPT_KITTY_IMAGE_STORAGE_LIMIT,
                (&raw const limit).cast(),
            );
        }
        // The engine doesn't know the cell pixel size when newly created, so report defaults
        // first; otherwise image placements have a pixel width of 0.
        t.resize(cols, rows, 8, 16);
        Some(t)
    }

    /// How much of what went off the screen is kept. Less than before drops the oldest at once.
    pub fn set_scrollback(&mut self, bytes: usize) {
        // SAFETY: the option takes a `size_t`, which is only read during the call.
        unsafe {
            self.set(
                GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_BYTES,
                (&raw const bytes).cast(),
            );
        }
    }

    /// # Safety
    /// `value` must be what the option's documentation in `terminal.h` asks for.
    unsafe fn set(&self, option: GhosttyTerminalOption, value: *const c_void) {
        // SAFETY: the caller promises `value` fits `option`; `term` is live.
        unsafe { ghostty_terminal_set(self.term, option, value) };
    }

    fn get<T: Default>(&self, data: GhosttyTerminalData) -> T {
        let mut out = T::default();
        // SAFETY: every call site pairs `data` with the output type `terminal.h` documents.
        unsafe { ghostty_terminal_get(self.term, data, (&raw mut out).cast()) };
        out
    }

    fn get_string(&self, data: GhosttyTerminalData) -> String {
        let mut out = GhosttyString {
            ptr: ptr::null(),
            len: 0,
        };
        // SAFETY: TITLE and PWD write a string that stays valid until the next `write`.
        unsafe {
            ghostty_terminal_get(self.term, data, (&raw mut out).cast());
            string(out)
        }
    }

    fn mode(&self, mode: GhosttyMode) -> bool {
        let mut config = GhosttyTerminalModeConfig { mode, value: false };
        // SAFETY: DATA_MODE reads `mode` and writes `value`.
        unsafe {
            ghostty_terminal_get(
                self.term,
                GHOSTTY_TERMINAL_DATA_MODE,
                (&raw mut config).cast(),
            );
        }
        config.value
    }

    pub fn set_theme(&mut self, theme: &Theme) {
        let (fg, bg, cursor) = (color(theme.fg), color(theme.bg), color(theme.cursor));
        let palette = palette(theme);
        // SAFETY: the engine copies each value before `set` returns.
        unsafe {
            self.set(
                GHOSTTY_TERMINAL_OPT_COLOR_FOREGROUND,
                (&raw const fg).cast(),
            );
            self.set(
                GHOSTTY_TERMINAL_OPT_COLOR_BACKGROUND,
                (&raw const bg).cast(),
            );
            self.set(
                GHOSTTY_TERMINAL_OPT_COLOR_CURSOR,
                (&raw const cursor).cast(),
            );
            self.set(GHOSTTY_TERMINAL_OPT_COLOR_PALETTE, palette.as_ptr().cast());
        }
        self.cache.clear();
    }

    /// Feeds output from the program.
    pub fn write(&mut self, bytes: &[u8]) {
        // SAFETY: `bytes` outlives the call. The callbacks reach only `effects`.
        unsafe { ghostty_terminal_vt_write(self.term, bytes.as_ptr(), bytes.len()) };
        if std::mem::take(&mut self.effects.title_changed) {
            let title = self.get_string(GHOSTTY_TERMINAL_DATA_TITLE);
            self.effects.events.push(Event::Title(title));
        }
        if std::mem::take(&mut self.effects.directory_changed) {
            let directory = self.get_string(GHOSTTY_TERMINAL_DATA_PWD);
            self.effects.events.push(Event::Directory(directory));
        }
    }

    /// Bytes the terminal answers with (cursor reports and the like). Send them to the program.
    pub fn take_replies(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.effects.replies)
    }

    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.effects.events)
    }

    /// A full-screen program has its own screen, and what was there before comes back after it.
    pub fn is_alternate(&self) -> bool {
        self.get::<GhosttyTerminalScreen>(GHOSTTY_TERMINAL_DATA_ACTIVE_SCREEN)
            == GHOSTTY_TERMINAL_SCREEN_ALTERNATE
    }

    pub fn size(&self) -> (u16, u16) {
        self.size
    }

    /// Cursor column (0-based), row (0-based), and whether the next print will soft-wrap.
    pub fn cursor_pos(&self) -> (u16, u16, bool) {
        (
            self.get::<u16>(GHOSTTY_TERMINAL_DATA_CURSOR_X),
            self.get::<u16>(GHOSTTY_TERMINAL_DATA_CURSOR_Y),
            self.get::<bool>(GHOSTTY_TERMINAL_DATA_CURSOR_PENDING_WRAP),
        )
    }

    /// Total rows in the active screen including scrollback.
    pub fn total_rows(&self) -> usize {
        self.get::<usize>(GHOSTTY_TERMINAL_DATA_TOTAL_ROWS)
    }

    pub fn resize(&mut self, cols: u16, rows: u16, cell_width: u32, cell_height: u32) {
        self.size = (cols.max(2), rows.max(1));
        self.cell = (cell_width.max(1), cell_height.max(1));
        self.effects.geometry = Geometry {
            rows: self.size.1,
            columns: self.size.0,
            cell_width: self.cell.0,
            cell_height: self.cell.1,
        };
        // SAFETY: plain values on a live terminal.
        unsafe {
            ghostty_terminal_resize(
                self.term,
                self.size.0,
                self.size.1,
                self.cell.0,
                self.cell.1,
            );
        }
        self.cache.clear();
    }

    pub fn scroll(&mut self, scroll: Scroll) {
        let mut value = GhosttyTerminalScrollViewportValue { _padding: [0; 2] };
        let tag = match scroll {
            Scroll::Lines(delta) => {
                value.delta = delta;
                GHOSTTY_TERMINAL_SCROLL_VIEWPORT_DELTA
            }
            Scroll::Top => GHOSTTY_TERMINAL_SCROLL_VIEWPORT_TOP,
            Scroll::Bottom => GHOSTTY_TERMINAL_SCROLL_VIEWPORT_BOTTOM,
            Scroll::Row(row) => {
                value.row = row;
                GHOSTTY_TERMINAL_SCROLL_VIEWPORT_ROW
            }
        };
        // SAFETY: `tag` names the field that was set.
        unsafe {
            ghostty_terminal_scroll_viewport(
                self.term,
                GhosttyTerminalScrollViewport { tag, value },
            );
        }
    }

    /// Looks for `needle` in everything on the screen and in the scrollback, and shows the newest
    /// match. Upper and lower case are the same for A to Z. An empty one ends the search.
    ///
    /// This only begins it. [`Terminal::search_on`] does the work.
    pub fn search(&mut self, needle: &str) {
        self.searching = self.look_for(needle) && !needle.is_empty();
        self.first_match = self.searching;
        self.too_many = false;
    }

    fn look_for(&mut self, needle: &str) -> bool {
        let text = GhosttyString {
            ptr: needle.as_ptr(),
            len: needle.len(),
        };
        // SAFETY: the engine copies the needle.
        let set = unsafe {
            let option = GHOSTTY_SEARCH_OPT_NEEDLE;
            ghostty_search_set(self.search, option, (&raw const text).cast())
        };
        set == GHOSTTY_SUCCESS
    }

    /// Gives a search up that finds too much. The engine keeps every match, and goes through all
    /// of them for each screen.
    fn limit_search(&mut self) {
        if self.searching && self.found().total > MATCHES {
            self.look_for("");
            (self.searching, self.too_many) = (false, true);
        }
    }

    /// Searches a bit further. False when there is nothing left to do until the program writes
    /// something new.
    pub fn search_on(&mut self) -> bool {
        if !self.searching {
            return false;
        }
        let mut status = GHOSTTY_SEARCH_STATUS_COMPLETE;
        // SAFETY: a live search on a live terminal, on the one thread that uses both.
        let went = unsafe {
            check(ghostty_search_tick(self.search, &mut status)).and_then(|()| {
                if status == GHOSTTY_SEARCH_STATUS_RUNNING {
                    return Some(());
                }
                check(ghostty_search_feed(self.search))?;
                let key = GHOSTTY_SEARCH_DATA_STATUS;
                check(ghostty_search_get(
                    self.search,
                    key,
                    (&raw mut status).cast(),
                ))
            })
        };
        if self.first_match && self.found().total > 0 {
            self.search_step(true);
        }
        self.limit_search();
        self.searching && went.is_some() && status != GHOSTTY_SEARCH_STATUS_COMPLETE
    }

    /// Goes to the next match, up or down, and shows it. After the last one it starts over.
    pub fn search_step(&mut self, up: bool) {
        if self.searching {
            self.first_match = false;
            // SAFETY: as in `search_on`.
            unsafe {
                match up {
                    true => ghostty_search_select_next(self.search),
                    false => ghostty_search_select_prev(self.search),
                }
            };
        }
    }

    fn found(&self) -> Found {
        let (mut total, mut newer) = (0usize, 0usize);
        // SAFETY: both keys write a `size_t`.
        let chosen = unsafe {
            let get = |key, out: *mut usize| ghostty_search_get(self.search, key, out.cast());
            get(GHOSTTY_SEARCH_DATA_TOTAL_MATCHES, &mut total);
            get(GHOSTTY_SEARCH_DATA_SELECTED_INDEX, &mut newer) == GHOSTTY_SUCCESS
        };
        Found {
            total,
            // The engine counts from the newest. On the screen the oldest is the first.
            at: (chosen && newer < total).then(|| total - 1 - newer),
            too_many: self.too_many,
        }
    }

    /// The matches on the screen, by row. The one that was gone to comes last.
    fn marks(&mut self, offset: u64) -> Vec<(usize, Mark)> {
        // SAFETY: feeding makes the matches fit the terminal as it is, and nothing changes it
        // before they are read. The buffer has room for as many as it says.
        let (mut matches, chosen) = unsafe {
            if ghostty_search_feed(self.search) != GHOSTTY_SUCCESS {
                return Vec::new();
            }
            let mut buffer = GhosttySelectionBuffer {
                ptr: ptr::null_mut(),
                cap: 0,
                len: 0,
            };
            let key = GHOSTTY_SEARCH_DATA_VIEWPORT_MATCHES;
            ghostty_search_get(self.search, key, (&raw mut buffer).cast());
            let mut matches = vec![no_selection(); buffer.len];
            buffer.ptr = matches.as_mut_ptr();
            buffer.cap = matches.len();
            let got = ghostty_search_get(self.search, key, (&raw mut buffer).cast());
            matches.truncate(if got == GHOSTTY_SUCCESS {
                buffer.len
            } else {
                0
            });
            let mut chosen = no_selection();
            let key = GHOSTTY_SEARCH_DATA_SELECTED_MATCH;
            let got = ghostty_search_get(self.search, key, (&raw mut chosen).cast());
            (matches, (got == GHOSTTY_SUCCESS).then_some(chosen))
        };
        let count = matches.len();
        matches.extend(chosen);
        let mut marks = Vec::new();
        for (at, found) in matches.iter().enumerate() {
            let (Some(start), Some(end)) = (self.place(&found.start), self.place(&found.end))
            else {
                continue;
            };
            // A match can go on in the next row, and begin or end outside of the screen.
            let first = u64::from(start.y).max(offset);
            let last = u64::from(end.y).min(offset + u64::from(self.size.1) - 1);
            for y in first..=last {
                let mark = Mark {
                    start: if y == start.y.into() { start.x } else { 0 },
                    end: if y == end.y.into() {
                        end.x + 1
                    } else {
                        self.size.0
                    },
                    current: at == count,
                };
                marks.push(((y - offset) as usize, mark));
            }
        }
        marks
    }

    /// Where a cell is, counted from the top of the scrollback.
    fn place(&self, cell: &GhosttyGridRef) -> Option<GhosttyPointCoordinate> {
        let mut out = GhosttyPointCoordinate { x: 0, y: 0 };
        let tag = GHOSTTY_POINT_TAG_SCREEN;
        // SAFETY: `cell` was read since the terminal last changed; `out` is written on success.
        check(unsafe { ghostty_terminal_point_from_grid_ref(self.term, cell, tag, &mut out) })?;
        Some(out)
    }

    fn scrollbar(&self) -> Scrollbar {
        let mut bar = GhosttyTerminalScrollbar {
            total: 0,
            offset: 0,
            len: 0,
        };
        // SAFETY: SCROLLBAR writes this struct.
        unsafe {
            let key = GHOSTTY_TERMINAL_DATA_SCROLLBAR;
            ghostty_terminal_get(self.term, key, (&raw mut bar).cast());
        }
        Scrollbar {
            total: bar.total,
            offset: bar.offset,
            len: bar.len,
        }
    }

    /// The address behind a cell (OSC 8), if it is short enough to be a real one.
    fn link_at(&self, col: u16, row: u16) -> Option<String> {
        let cell = self.grid_ref(Point { col, row })?;
        let mut buf = [0u8; LINK_BYTES];
        let mut len = 0;
        // SAFETY: a fresh reference, and a buffer of the length given.
        check(unsafe {
            ghostty_grid_ref_hyperlink_uri(&cell, buf.as_mut_ptr(), buf.len(), &mut len)
        })?;
        let link = std::str::from_utf8(&buf[..len]).ok()?;
        (!link.is_empty()).then(|| link.to_owned())
    }

    /// The screen as it is now.
    pub fn screen(&mut self) -> Screen {
        let scrollbar = self.scrollbar();
        self.limit_search();
        let marks = match self.searching {
            true => self.marks(scrollbar.offset),
            false => Vec::new(),
        };
        // SAFETY: both handles are live and used on this thread only.
        unsafe { ghostty_render_state_update(self.render, self.term) };

        // SAFETY: sized structs with their `size` set, as `render.h` asks.
        let (colors, cursor) = unsafe {
            let mut colors: GhosttyRenderStateColors = std::mem::zeroed();
            colors.size = size_of::<GhosttyRenderStateColors>();
            let key = GHOSTTY_RENDER_STATE_DATA_COLORS;
            ghostty_render_state_get(self.render, key, (&raw mut colors).cast());
            let mut cursor: GhosttyRenderStateCursor = std::mem::zeroed();
            cursor.size = size_of::<GhosttyRenderStateCursor>();
            let key = GHOSTTY_RENDER_STATE_DATA_CURSOR;
            ghostty_render_state_get(self.render, key, (&raw mut cursor).cast());
            (colors, cursor)
        };
        let (fg, bg) = (rgb(colors.foreground), rgb(colors.background));

        let mut rows = Vec::with_capacity(self.size.1.into());
        let mut cache = HashMap::with_capacity(rows.capacity());
        // SAFETY: the iterator and the cell cursor stay on `render`, which nothing changes until
        // the loop ends.
        unsafe {
            let key = GHOSTTY_RENDER_STATE_DATA_ROW_ITERATOR;
            ghostty_render_state_get(self.render, key, (&raw mut self.rows).cast());
            while ghostty_render_state_row_iterator_next(self.rows) {
                let mut id = GhosttyRenderStateRowId { bits: [0; 2] };
                let key = GHOSTTY_RENDER_STATE_ROW_DATA_ID;
                ghostty_render_state_row_get(self.rows, key, (&raw mut id).cast());
                let at = rows.len();
                let mut row = self.read_row(at as u16, fg, bg);
                let marks = marks.iter().filter(|(row, _)| *row == at);
                row.marks = marks.map(|(_, mark)| *mark).collect();
                let row = match self.cache.remove(&id.bits) {
                    Some(old) if *old == row => old,
                    _ => Arc::new(row),
                };
                cache.insert(id.bits, row.clone());
                rows.push(row);
            }
        }
        self.cache = cache;
        let images = self.read_images();

        Screen {
            cols: self.size.0,
            rows,
            cursor: (cursor.visible && cursor.viewport_has_value).then_some(Cursor {
                col: cursor.viewport_x,
                row: cursor.viewport_y,
                shape: match cursor.visual_style {
                    GHOSTTY_CURSOR_STYLE_BAR => CursorShape::Bar,
                    GHOSTTY_CURSOR_STYLE_UNDERLINE => CursorShape::Underline,
                    GHOSTTY_CURSOR_STYLE_BLOCK_HOLLOW => CursorShape::Hollow,
                    _ => CursorShape::Block,
                },
            }),
            writes_at: cursor
                .viewport_has_value
                .then_some((cursor.viewport_x, cursor.viewport_y)),
            scrollbar,
            found: (self.searching || self.too_many).then(|| self.found()),
            fg,
            bg,
            cursor_color: if colors.cursor_has_value {
                rgb(colors.cursor)
            } else {
                fg
            },
            mouse: self.get(GHOSTTY_TERMINAL_DATA_MOUSE_TRACKING),
            alternate: self.is_alternate(),
            images,
            cell: self.cell,
        }
    }

    /// Read the Kitty image placements from the current render state and their decoded pixels.
    ///
    /// Pixels are cached by `(image ID, content generation)`; placements sharing the same image
    /// reuse the same `Arc` instead of copying every frame. The whole placement list is cached by
    /// render-state generation; when unchanged, the previous frame's result is reused directly
    /// without iterating or querying FFI again.
    fn read_images(&mut self) -> Arc<[Image]> {
        let mut generation = 0u64;
        // SAFETY: the render state was just updated; `generation` is the matching `uint64_t`.
        let listed = unsafe {
            ghostty_render_state_get(
                self.render,
                GHOSTTY_RENDER_STATE_DATA_IMAGE_PLACEMENTS_GENERATION,
                (&raw mut generation).cast(),
            )
        } == GHOSTTY_SUCCESS;
        if !listed {
            return Arc::from([]);
        }
        if let Some((last, images)) = &self.image_placements
            && *last == generation
        {
            return Arc::clone(images);
        }

        let mut graphics: GhosttyKittyGraphics = ptr::null_mut();
        // SAFETY: the terminal is valid; unsupported Kitty graphics returns an error and leaves
        // the pointer null.
        unsafe {
            ghostty_terminal_get(
                self.term,
                GHOSTTY_TERMINAL_DATA_KITTY_GRAPHICS,
                (&raw mut graphics).cast(),
            );
        }
        if graphics.is_null() {
            self.image_cache.clear();
            let images: Arc<[Image]> = Arc::from([]);
            self.image_placements = Some((generation, Arc::clone(&images)));
            return images;
        }

        let iterator = self.images;
        let image_get = |key: GhosttyRenderStateImageData, out: *mut c_void| -> GhosttyResult {
            // SAFETY: the iterator is currently on a placement, and `out` matches the key's type.
            unsafe { ghostty_render_state_image_get(iterator, key, out) }
        };
        let mut images = Vec::new();
        let mut cache: HashMap<(u32, u64), Arc<ImagePixels>> = HashMap::new();
        // SAFETY: the render state was just updated; the image iterator was created by
        // `Terminal::new` and stays valid until the next terminal mutation.
        let iterated = unsafe {
            ghostty_render_state_get(
                self.render,
                GHOSTTY_RENDER_STATE_DATA_IMAGE_ITERATOR,
                (&raw mut self.images).cast(),
            )
        } == GHOSTTY_SUCCESS;
        if iterated {
            // SAFETY: the iterator was bound to the current render state by the call above.
            while unsafe { ghostty_render_state_image_iterator_next(self.images) } {
                let mut protocol: GhosttyImageProtocol = 0;
                let mut id = 0u32;
                let mut generation = 0u64;
                let mut layer: GhosttyImageLayer = 0;
                let mut z = 0i32;
                let mut col = 0i32;
                let mut row = 0i32;
                let mut grid_cols = 0u32;
                let mut grid_rows = 0u32;
                let mut offset_x = 0u32;
                let mut offset_y = 0u32;
                let mut pixel_width = 0u32;
                let mut pixel_height = 0u32;
                let mut source_x = 0u32;
                let mut source_y = 0u32;
                let mut source_width = 0u32;
                let mut source_height = 0u32;
                let mut placement = 0u32;
                let required = image_get(
                    GHOSTTY_RENDER_STATE_IMAGE_DATA_PROTOCOL,
                    (&raw mut protocol).cast(),
                ) == GHOSTTY_SUCCESS
                    && protocol == GHOSTTY_IMAGE_PROTOCOL_KITTY
                    && image_get(
                        GHOSTTY_RENDER_STATE_IMAGE_DATA_IMAGE_ID,
                        (&raw mut id).cast(),
                    ) == GHOSTTY_SUCCESS
                    && image_get(
                        GHOSTTY_RENDER_STATE_IMAGE_DATA_IMAGE_GENERATION,
                        (&raw mut generation).cast(),
                    ) == GHOSTTY_SUCCESS
                    && image_get(
                        GHOSTTY_RENDER_STATE_IMAGE_DATA_LAYER,
                        (&raw mut layer).cast(),
                    ) == GHOSTTY_SUCCESS
                    && image_get(GHOSTTY_RENDER_STATE_IMAGE_DATA_Z, (&raw mut z).cast())
                        == GHOSTTY_SUCCESS
                    && image_get(
                        GHOSTTY_RENDER_STATE_IMAGE_DATA_VIEWPORT_COL,
                        (&raw mut col).cast(),
                    ) == GHOSTTY_SUCCESS
                    && image_get(
                        GHOSTTY_RENDER_STATE_IMAGE_DATA_VIEWPORT_ROW,
                        (&raw mut row).cast(),
                    ) == GHOSTTY_SUCCESS
                    && image_get(
                        GHOSTTY_RENDER_STATE_IMAGE_DATA_PIXEL_WIDTH,
                        (&raw mut pixel_width).cast(),
                    ) == GHOSTTY_SUCCESS
                    && image_get(
                        GHOSTTY_RENDER_STATE_IMAGE_DATA_PIXEL_HEIGHT,
                        (&raw mut pixel_height).cast(),
                    ) == GHOSTTY_SUCCESS;
                if !required || pixel_width == 0 || pixel_height == 0 {
                    continue;
                }
                // Optional fields: use 0 when missing in older versions; the app treats that as
                // the full image.
                let _ = image_get(
                    GHOSTTY_RENDER_STATE_IMAGE_DATA_GRID_COLS,
                    (&raw mut grid_cols).cast(),
                );
                let _ = image_get(
                    GHOSTTY_RENDER_STATE_IMAGE_DATA_GRID_ROWS,
                    (&raw mut grid_rows).cast(),
                );
                let _ = image_get(
                    GHOSTTY_RENDER_STATE_IMAGE_DATA_CELL_OFFSET_X,
                    (&raw mut offset_x).cast(),
                );
                let _ = image_get(
                    GHOSTTY_RENDER_STATE_IMAGE_DATA_CELL_OFFSET_Y,
                    (&raw mut offset_y).cast(),
                );
                let _ = image_get(
                    GHOSTTY_RENDER_STATE_IMAGE_DATA_SOURCE_X,
                    (&raw mut source_x).cast(),
                );
                let _ = image_get(
                    GHOSTTY_RENDER_STATE_IMAGE_DATA_SOURCE_Y,
                    (&raw mut source_y).cast(),
                );
                let _ = image_get(
                    GHOSTTY_RENDER_STATE_IMAGE_DATA_SOURCE_WIDTH,
                    (&raw mut source_width).cast(),
                );
                let _ = image_get(
                    GHOSTTY_RENDER_STATE_IMAGE_DATA_SOURCE_HEIGHT,
                    (&raw mut source_height).cast(),
                );
                let _ = image_get(
                    GHOSTTY_RENDER_STATE_IMAGE_DATA_KITTY_PLACEMENT_ID,
                    (&raw mut placement).cast(),
                );
                let key = (id, generation);
                let pixels = match cache
                    .get(&key)
                    .cloned()
                    .or_else(|| self.image_cache.get(&key).cloned())
                    .or_else(|| read_image_pixels(graphics, id))
                {
                    Some(pixels) => pixels,
                    None => continue,
                };
                cache.insert(key, pixels.clone());
                images.push(Image {
                    id,
                    placement,
                    generation,
                    layer: ImageLayer::from_raw(layer),
                    z,
                    col,
                    row,
                    grid_cols,
                    grid_rows,
                    offset_x,
                    offset_y,
                    pixel_width,
                    pixel_height,
                    source_x,
                    source_y,
                    source_width,
                    source_height,
                    pixels,
                });
            }
        }
        let images: Arc<[Image]> = images.into();
        self.image_cache = cache;
        self.image_placements = Some((generation, Arc::clone(&images)));
        images
    }

    /// Reads the row the iterator is on.
    ///
    /// # Safety
    /// `self.rows` must be on a row of an up to date `self.render`.
    unsafe fn read_row(&mut self, at: u16, default_fg: Rgb, default_bg: Rgb) -> Row {
        let mut row = Row {
            text: String::with_capacity(self.size.0.into()),
            ..Row::default()
        };
        // SAFETY: the caller promises the iterator is on a row. Every output matches the type
        // `render.h` and `screen.h` document for its key.
        unsafe {
            let mut selection = GhosttyRenderStateRowSelection {
                size: size_of::<GhosttyRenderStateRowSelection>(),
                start_x: 0,
                end_x: 0,
            };
            let key = GHOSTTY_RENDER_STATE_ROW_DATA_SELECTION;
            if ghostty_render_state_row_get(self.rows, key, (&raw mut selection).cast())
                == GHOSTTY_SUCCESS
            {
                row.selection = Some((selection.start_x, selection.end_x + 1));
            }
            let mut raw: GhosttyRow = 0;
            let key = GHOSTTY_RENDER_STATE_ROW_DATA_RAW;
            ghostty_render_state_row_get(self.rows, key, (&raw mut raw).cast());
            ghostty_row_get(raw, GHOSTTY_ROW_DATA_WRAP, (&raw mut row.wraps).cast());
            let mut linked = false;
            ghostty_row_get(raw, GHOSTTY_ROW_DATA_HYPERLINK, (&raw mut linked).cast());

            let key = GHOSTTY_RENDER_STATE_ROW_DATA_CELLS;
            ghostty_render_state_row_get(self.rows, key, (&raw mut self.cells).cast());
            let mut col = 0u16;
            while ghostty_render_state_row_cells_next(self.cells) {
                let cell = self.read_cell(&mut row, col, default_fg, default_bg);
                if linked && self.has_link(cell) {
                    self.read_link(&mut row, at, col);
                }
                col += 1;
            }
        }
        row
    }

    fn has_link(&self, cell: GhosttyCell) -> bool {
        let mut has = false;
        // SAFETY: HAS_HYPERLINK writes a bool.
        unsafe { ghostty_cell_get(cell, GHOSTTY_CELL_DATA_HAS_HYPERLINK, (&raw mut has).cast()) };
        has
    }

    fn read_link(&self, row: &mut Row, at: u16, col: u16) {
        let Some(url) = self.link_at(col, at) else {
            return;
        };
        match row.links.last_mut() {
            Some(last) if last.end == col && last.url == url => last.end += 1,
            _ => row.links.push(Link {
                start: col,
                end: col + 1,
                url,
            }),
        }
    }

    /// # Safety
    /// `self.cells` must be on a cell.
    unsafe fn read_cell(
        &self,
        row: &mut Row,
        col: u16,
        default_fg: Rgb,
        default_bg: Rgb,
    ) -> GhosttyCell {
        let mut raw: GhosttyCell = 0;
        let mut style: GhosttyStyle = Default::default();
        let mut wide: GhosttyCellWide = GHOSTTY_CELL_WIDE_NARROW;
        let (mut fg, mut bg) = (GhosttyColorRgb::default(), GhosttyColorRgb::default());
        let mut buf = [0u8; 64];
        let mut text = GhosttyBuffer {
            ptr: buf.as_mut_ptr(),
            cap: buf.len(),
            len: 0,
        };
        let mut styled = false;
        // SAFETY: the caller promises a current cell; outputs match their keys.
        let (own_fg, own_bg) = unsafe {
            let get = |key, out| ghostty_render_state_row_cells_get(self.cells, key, out);
            get(
                GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_RAW,
                (&raw mut raw).cast(),
            );
            ghostty_cell_get(raw, GHOSTTY_CELL_DATA_WIDE, (&raw mut wide).cast());
            let key = GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_HAS_STYLING;
            get(key, (&raw mut styled).cast());
            if styled {
                get(
                    GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_STYLE,
                    (&raw mut style).cast(),
                );
            }
            // A cluster that does not fit is not text anyone reads: it shows as a blank.
            get(
                GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_GRAPHEMES_UTF8,
                (&raw mut text).cast(),
            );
            let key = GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_FG_COLOR;
            let own_fg = styled && get(key, (&raw mut fg).cast()) == GHOSTTY_SUCCESS;
            let key = GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_BG_COLOR;
            (own_fg, get(key, (&raw mut bg).cast()) == GHOSTTY_SUCCESS)
        };

        let mut fg = if own_fg { rgb(fg) } else { default_fg };
        let mut bg = own_bg.then(|| rgb(bg));
        if style.flags & STYLE_INVERSE != 0 {
            let old = bg.unwrap_or(default_bg);
            bg = Some(fg);
            fg = old;
        }
        if style.flags & STYLE_FAINT != 0 {
            fg = fg.mix(bg.unwrap_or(default_bg), 0.45);
        }
        if let Some(color) = bg {
            match row.fills.last_mut() {
                Some(last) if last.end == col && last.color == color => last.end += 1,
                _ => row.fills.push(Fill {
                    start: col,
                    end: col + 1,
                    color,
                }),
            }
        }

        let len = if text.len <= buf.len() { text.len } else { 0 };
        let raw_text = std::str::from_utf8(&buf[..len]).unwrap_or("");
        // Kitty's Unicode placeholder U+10EEEE only positions virtual images; it must not be
        // drawn as tofu text, nor leave text decorations such as underline/strikethrough over
        // the image.
        let placeholder = raw_text.starts_with('\u{10EEEE}');
        let attrs = Attrs {
            bold: style.flags & STYLE_BOLD != 0,
            italic: style.flags & STYLE_ITALIC != 0,
            underline: !placeholder && style.flags & STYLE_UNDERLINE_MASK != 0,
            strike: !placeholder && style.flags & STYLE_STRIKE != 0,
        };
        let text = if !placeholder && style.flags & STYLE_INVISIBLE == 0 {
            raw_text
        } else {
            ""
        };
        let mut chars = text.chars();
        match (chars.next(), chars.next()) {
            (None, _) => row.text.push(' '),
            (Some(c), None) if stays_in_line(c) => row.text.push(c),
            _ => {
                row.text.push(' ');
                let width = if wide == GHOSTTY_CELL_WIDE_WIDE { 2 } else { 1 };
                row.pinned.push(Pinned {
                    col,
                    width,
                    text: text.to_owned(),
                    fg,
                    attrs,
                });
            }
        }
        match row.runs.last_mut() {
            Some(last) if last.end == col && last.fg == fg && last.attrs == attrs => last.end += 1,
            _ => row.runs.push(Run {
                start: col,
                end: col + 1,
                fg,
                attrs,
            }),
        }
        raw
    }

    /// What to send the program for a key press.
    pub fn encode_key(&mut self, press: &KeyPress) -> Vec<u8> {
        let text = press.text.as_deref().unwrap_or("");
        let printable = !text.is_empty() && !text.chars().any(char::is_control);
        // Shift is used up when it typed a character, so Kitty mode sends the character.
        let consumed = if press.mods.shift && printable { 1 } else { 0 };
        let unshifted = match press.key {
            crate::Key::Char(c) => u32::from(c),
            _ => 0,
        };
        // SAFETY: live handles; `text` outlives the encode call that reads it.
        unsafe {
            let event = self.key_event;
            ghostty_key_event_set_action(event, GHOSTTY_KEY_ACTION_PRESS);
            ghostty_key_event_set_key(event, press.key.code());
            ghostty_key_event_set_mods(event, press.mods.bits());
            ghostty_key_event_set_consumed_mods(event, consumed);
            ghostty_key_event_set_unshifted_codepoint(event, unshifted);
            let text = if printable { text } else { "" };
            ghostty_key_event_set_utf8(
                event,
                GhosttyString {
                    ptr: text.as_ptr(),
                    len: text.len(),
                },
            );
            ghostty_key_encoder_set_from_terminal(self.key_encoder, self.term);
            encoded(|buf, cap, len| {
                ghostty_key_encoder_encode(self.key_encoder, event, buf, cap, len)
            })
        }
    }

    /// What to send the program for a mouse event. Empty unless it asked for this kind of event.
    pub fn encode_mouse(&mut self, mouse: MouseEvent) -> Vec<u8> {
        let size = GhosttyMouseEncoderSize {
            size: size_of::<GhosttyMouseEncoderSize>(),
            screen_width: u32::from(self.size.0) * self.cell.0,
            screen_height: u32::from(self.size.1) * self.cell.1,
            cell_width: self.cell.0,
            cell_height: self.cell.1,
            padding_top: 0,
            padding_bottom: 0,
            padding_right: 0,
            padding_left: 0,
        };
        let pressed = mouse.button.is_some() && mouse.kind != MouseKind::Release;
        // SAFETY: live handles, and options with the value types `mouse/encoder.h` documents.
        unsafe {
            let (encoder, event) = (self.mouse_encoder, self.mouse_event);
            ghostty_mouse_encoder_set_from_terminal(encoder, self.term);
            let option = GHOSTTY_MOUSE_ENCODER_OPT_SIZE;
            ghostty_mouse_encoder_set(encoder, option, (&raw const size).cast());
            let option = GHOSTTY_MOUSE_ENCODER_OPT_ANY_BUTTON_PRESSED;
            ghostty_mouse_encoder_set(encoder, option, (&raw const pressed).cast());
            let action = match mouse.kind {
                MouseKind::Press => GHOSTTY_MOUSE_ACTION_PRESS,
                MouseKind::Release => GHOSTTY_MOUSE_ACTION_RELEASE,
                MouseKind::Move => GHOSTTY_MOUSE_ACTION_MOTION,
            };
            ghostty_mouse_event_set_action(event, action);
            match mouse.button {
                Some(button) => ghostty_mouse_event_set_button(event, button.code()),
                None => ghostty_mouse_event_clear_button(event),
            };
            ghostty_mouse_event_set_mods(event, mouse.mods.bits());
            let position = GhosttyMousePosition {
                x: mouse.x,
                y: mouse.y,
            };
            ghostty_mouse_event_set_position(event, position);
            encoded(|buf, cap, len| ghostty_mouse_encoder_encode(encoder, event, buf, cap, len))
        }
    }

    /// What to send the program for pasted text: line ends as Enter, framed when the program
    /// asked for bracketed paste, and with control characters that could break out removed.
    pub fn encode_paste(&self, text: &str) -> Vec<u8> {
        let mut data = text.replace("\r\n", "\n").into_bytes();
        let bracketed = self.mode(MODE_BRACKETED_PASTE);
        let mut out = vec![0u8; data.len() + 16];
        let mut len = 0;
        // SAFETY: both buffers are live with the lengths given; the engine edits `data` in place.
        let result = unsafe {
            ghostty_paste_encode(
                data.as_mut_ptr().cast(),
                data.len(),
                bracketed,
                out.as_mut_ptr(),
                out.len(),
                &mut len,
            )
        };
        // Never fall back to the raw text: it is what this call exists to clean.
        if result != GHOSTTY_SUCCESS {
            return Vec::new();
        }
        out.truncate(len);
        out
    }

    /// Whether the program frames pastes itself, so a line break in one can't run a command.
    pub fn brackets_paste(&self) -> bool {
        self.mode(MODE_BRACKETED_PASTE)
    }

    /// What to send when the terminal gains or loses focus. Empty unless the program asked.
    pub fn encode_focus(&self, focused: bool) -> Vec<u8> {
        if !self.mode(MODE_FOCUS_EVENTS) {
            return Vec::new();
        }
        if focused {
            b"\x1b[I".to_vec()
        } else {
            b"\x1b[O".to_vec()
        }
    }

    fn grid_ref(&self, point: Point) -> Option<GhosttyGridRef> {
        let row = u32::from(point.row.min(self.size.1 - 1));
        self.cell_ref(GHOSTTY_POINT_TAG_VIEWPORT, point.col, row)
    }

    fn cell_ref(&self, tag: GhosttyPointTag, col: u16, row: u32) -> Option<GhosttyGridRef> {
        let coordinate = GhosttyPointCoordinate {
            x: col.min(self.size.0 - 1),
            y: row,
        };
        let point = GhosttyPoint {
            tag,
            value: GhosttyPointValue { coordinate },
        };
        let mut out = GhosttyGridRef {
            node: ptr::null_mut(),
            x: 0,
            y: 0,
        };
        // SAFETY: writes `out` on success.
        check(unsafe { ghostty_terminal_grid_ref(self.term, point, &mut out) })?;
        Some(out)
    }

    pub fn select(&mut self, select: Select) {
        let selection = self.selection(select);
        self.has_selection = selection.is_some();
        let value = selection.as_ref().map_or(ptr::null(), ptr::from_ref);
        // SAFETY: the grid references are fresh, and the engine copies the selection.
        unsafe { self.set(GHOSTTY_TERMINAL_OPT_SELECTION, value.cast()) };
    }

    fn selection(&self, select: Select) -> Option<GhosttySelection> {
        const BOUNDARIES: &[char] = &[
            ' ', '\t', '\'', '"', '`', '|', ',', ';', '(', ')', '[', ']', '{', '}', '<', '>', '$',
        ];
        let mut out = no_selection();
        // SAFETY: fresh grid references and sized option structs; `out` is written on success.
        let result = unsafe {
            match select {
                Select::Clear => return None,
                Select::Range(a, b) => {
                    out.start = self.grid_ref(a)?;
                    out.end = self.grid_ref(b)?;
                    GHOSTTY_SUCCESS
                }
                Select::From { col, row, to } => {
                    out.start = self.cell_ref(GHOSTTY_POINT_TAG_SCREEN, col, row)?;
                    out.end = self.grid_ref(to)?;
                    GHOSTTY_SUCCESS
                }
                Select::Word(at) => {
                    let boundaries: Vec<u32> = BOUNDARIES.iter().map(|&c| c.into()).collect();
                    let options = GhosttyTerminalSelectWordOptions {
                        size: size_of::<GhosttyTerminalSelectWordOptions>(),
                        ref_: self.grid_ref(at)?,
                        boundary_codepoints: boundaries.as_ptr(),
                        boundary_codepoints_len: boundaries.len(),
                    };
                    ghostty_terminal_select_word(self.term, &options, &mut out)
                }
                Select::Line(at) => {
                    let options = GhosttyTerminalSelectLineOptions {
                        size: size_of::<GhosttyTerminalSelectLineOptions>(),
                        ref_: self.grid_ref(at)?,
                        whitespace: ptr::null(),
                        whitespace_len: 0,
                        semantic_prompt_boundary: false,
                    };
                    ghostty_terminal_select_line(self.term, &options, &mut out)
                }
                Select::All => ghostty_terminal_select_all(self.term, &mut out),
            }
        };
        check(result).map(|()| out)
    }

    /// The selected text, with lines the terminal wrapped joined again.
    pub fn selected_text(&self) -> Option<String> {
        if !self.has_selection {
            return None;
        }
        let mut selection = no_selection();
        // SAFETY: SELECTION writes this struct; the formatter is freed before returning.
        unsafe {
            let key = GHOSTTY_TERMINAL_DATA_SELECTION;
            check(ghostty_terminal_get(
                self.term,
                key,
                (&raw mut selection).cast(),
            ))?;
            let mut formatter = ptr::null_mut();
            check(ghostty_formatter_terminal_new(
                ptr::null(),
                &mut formatter,
                self.term,
            ))?;
            let (format, yes) = (GHOSTTY_FORMATTER_FORMAT_PLAIN, true);
            let set = |option, value| ghostty_formatter_set(formatter, option, value);
            set(GHOSTTY_FORMATTER_OPT_EMIT, (&raw const format).cast());
            set(GHOSTTY_FORMATTER_OPT_UNWRAP, (&raw const yes).cast());
            set(GHOSTTY_FORMATTER_OPT_TRIM, (&raw const yes).cast());
            set(
                GHOSTTY_FORMATTER_OPT_SELECTION,
                (&raw const selection).cast(),
            );
            let bytes =
                encoded(|buf, cap, len| ghostty_formatter_format_buf(formatter, buf, cap, len));
            ghostty_formatter_free(formatter);
            String::from_utf8(bytes)
                .ok()
                .filter(|text| !text.is_empty())
        }
    }
}

/// Register the PNG decoder callback with the engine. The engine's PNG support is injected at
/// runtime and must be installed before any thread uses the engine; all terminals are created
/// through `Terminal::new`, and `Once` ensures this happens only once.
fn install_png_decoder() {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        // This option takes the function pointer value itself (writing `&func` in C also yields
        // the function address), not the variable's address.
        let decoder: *const c_void = decode_png as *const c_void;
        // SAFETY: no thread has used the engine yet; the callback address passed in is valid.
        let _ = unsafe { ghostty_sys_set(GHOSTTY_SYS_OPT_DECODE_PNG, decoder) };
    });
}

/// Decode the PNG received by the engine to RGBA8, allocating the pixel buffer directly with
/// the allocator provided by the engine.
unsafe extern "C" fn decode_png(
    _userdata: *mut c_void,
    allocator: *const GhosttyAllocator,
    data: *const u8,
    data_len: usize,
    out: *mut GhosttySysImage,
) -> bool {
    if data.is_null() || data_len == 0 || out.is_null() {
        return false;
    }
    // SAFETY: during the callback the engine guarantees `data` points to `data_len` bytes of PNG
    // data.
    let bytes = unsafe { std::slice::from_raw_parts(data, data_len) };
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    // The decoder panics on some broken pictures, and a panic must not leave this callback.
    let Ok(Ok(mut reader)) = catch_unwind(AssertUnwindSafe(|| decoder.read_info())) else {
        return false;
    };
    let (width, height) = {
        let info = reader.info();
        (info.width, info.height)
    };
    let Some(count) = u64::from(width).checked_mul(u64::from(height)) else {
        return false;
    };
    let Some(len) = count.checked_mul(4).and_then(|n| usize::try_from(n).ok()) else {
        return false;
    };
    if width == 0 || height == 0 || len == 0 || len > isize::MAX as usize {
        return false;
    }
    // SAFETY: allocated with the engine-provided allocator; the size matches the final
    // `data_len`; return null on failure.
    let buf = unsafe { ghostty_alloc(allocator, len) };
    if buf.is_null() {
        return false;
    }
    // SAFETY: `ghostty_alloc` returns uninitialized memory; zero the whole buffer before creating
    // `&mut [u8]`, satisfying the slice's initialization precondition and ensuring the buffer is
    // initialized when RGB/grayscale data is written at the front and expanded backward.
    let pixels = unsafe {
        std::ptr::write_bytes(buf, 0, len);
        std::slice::from_raw_parts_mut(buf, len)
    };
    let frame = match catch_unwind(AssertUnwindSafe(|| reader.next_frame(pixels))) {
        Ok(Ok(frame)) => frame,
        _ => {
            // SAFETY: `buf` was allocated by the same allocator and has not been handed to the
            // engine.
            unsafe { ghostty_free(allocator, buf, len) };
            return false;
        }
    };
    let count = count as usize;
    let written = frame.buffer_size();
    let fits =
        frame.bit_depth == png::BitDepth::Eight && frame.width == width && frame.height == height;
    if !fits {
        // SAFETY: same as above.
        unsafe { ghostty_free(allocator, buf, len) };
        return false;
    }
    let converted = match frame.color_type {
        png::ColorType::Rgba => written == len,
        png::ColorType::Rgb if written == count * 3 => {
            for i in (0..count).rev() {
                let (s, d) = (i * 3, i * 4);
                let (r, g, b) = (pixels[s], pixels[s + 1], pixels[s + 2]);
                pixels[d..d + 4].copy_from_slice(&[r, g, b, 0xff]);
            }
            true
        }
        png::ColorType::GrayscaleAlpha if written == count * 2 => {
            for i in (0..count).rev() {
                let (s, d) = (i * 2, i * 4);
                let (v, a) = (pixels[s], pixels[s + 1]);
                pixels[d..d + 4].copy_from_slice(&[v, v, v, a]);
            }
            true
        }
        png::ColorType::Grayscale if written == count => {
            for i in (0..count).rev() {
                let v = pixels[i];
                let d = i * 4;
                pixels[d..d + 4].copy_from_slice(&[v, v, v, 0xff]);
            }
            true
        }
        _ => false,
    };
    if !converted {
        // SAFETY: same as above.
        unsafe { ghostty_free(allocator, buf, len) };
        return false;
    }
    // SAFETY: `out` is provided by the engine and writable during the call; hand the buffer to
    // the engine.
    unsafe {
        *out = GhosttySysImage {
            width,
            height,
            data: buf,
            data_len: len,
        };
    }
    true
}

/// Read one image's pixels from Kitty graphics storage and convert them to RGBA with straight
/// alpha.
fn read_image_pixels(graphics: GhosttyKittyGraphics, id: u32) -> Option<Arc<ImagePixels>> {
    // SAFETY: `graphics` is the terminal's current image storage handle; the returned image
    // handle stays valid until the next terminal mutation.
    let image = unsafe { ghostty_kitty_graphics_image(graphics, id) };
    if image.is_null() {
        return None;
    }
    let get = |key: GhosttyKittyGraphicsImageData, out: *mut c_void| -> GhosttyResult {
        // SAFETY: the image handle is valid, and `out` matches the key's type.
        unsafe { ghostty_kitty_graphics_image_get(image, key, out) }
    };
    let mut width = 0u32;
    let mut height = 0u32;
    let mut format: GhosttyKittyImageFormat = GHOSTTY_KITTY_IMAGE_FORMAT_RGBA;
    let mut pixels = GhosttyString::default();
    if get(
        GHOSTTY_KITTY_GRAPHICS_IMAGE_DATA_WIDTH,
        (&raw mut width).cast(),
    ) != GHOSTTY_SUCCESS
        || get(
            GHOSTTY_KITTY_GRAPHICS_IMAGE_DATA_HEIGHT,
            (&raw mut height).cast(),
        ) != GHOSTTY_SUCCESS
        || get(
            GHOSTTY_KITTY_GRAPHICS_IMAGE_DATA_FORMAT,
            (&raw mut format).cast(),
        ) != GHOSTTY_SUCCESS
        || get(
            GHOSTTY_KITTY_GRAPHICS_IMAGE_DATA_PIXELS,
            (&raw mut pixels).cast(),
        ) != GHOSTTY_SUCCESS
    {
        return None;
    }
    if width == 0 || height == 0 || pixels.ptr.is_null() || pixels.len == 0 {
        return None;
    }
    // SAFETY: PIXELS returns a library-owned buffer readable until the next terminal mutation.
    let bytes = unsafe { std::slice::from_raw_parts(pixels.ptr, pixels.len) };
    let rgba = to_rgba(format, bytes, width, height)?;
    Some(Arc::new(ImagePixels {
        width,
        height,
        rgba,
    }))
}

/// Convert the decoded pixel formats supported by Kitty into RGBA.
fn to_rgba(
    format: GhosttyKittyImageFormat,
    bytes: &[u8],
    width: u32,
    height: u32,
) -> Option<Arc<[u8]>> {
    let count = usize::try_from(u64::from(width) * u64::from(height)).ok()?;
    let fits = |per: usize| count.checked_mul(per) == Some(bytes.len());
    match format {
        GHOSTTY_KITTY_IMAGE_FORMAT_RGBA if fits(4) => Some(Arc::from(bytes)),
        GHOSTTY_KITTY_IMAGE_FORMAT_RGB if fits(3) => {
            let mut out = Vec::with_capacity(count.checked_mul(4)?);
            for px in bytes.as_chunks::<3>().0 {
                out.extend_from_slice(&[px[0], px[1], px[2], 0xff]);
            }
            Some(out.into())
        }
        GHOSTTY_KITTY_IMAGE_FORMAT_GRAY_ALPHA if fits(2) => {
            let mut out = Vec::with_capacity(count.checked_mul(4)?);
            for px in bytes.as_chunks::<2>().0 {
                out.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
            }
            Some(out.into())
        }
        GHOSTTY_KITTY_IMAGE_FORMAT_GRAY if fits(1) => {
            let mut out = Vec::with_capacity(count.checked_mul(4)?);
            for &value in bytes {
                out.extend_from_slice(&[value, value, value, 0xff]);
            }
            Some(out.into())
        }
        _ => None,
    }
}

fn no_selection() -> GhosttySelection {
    let none = GhosttyGridRef {
        node: ptr::null_mut(),
        x: 0,
        y: 0,
    };
    GhosttySelection {
        start: none,
        end: none,
        rectangle: false,
    }
}

/// Runs an engine call that fills a buffer, growing the buffer once if it was too small.
fn encoded(mut call: impl FnMut(*mut u8, usize, *mut usize) -> GhosttyResult) -> Vec<u8> {
    let mut buf = vec![0u8; 128];
    let mut len = 0;
    let mut result = call(buf.as_mut_ptr(), buf.len(), &mut len);
    if result == GHOSTTY_OUT_OF_SPACE && len > buf.len() {
        buf.resize(len, 0);
        result = call(buf.as_mut_ptr(), buf.len(), &mut len);
    }
    buf.truncate(if result == GHOSTTY_SUCCESS { len } else { 0 });
    buf
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // SAFETY: each handle is freed once, users before the terminal they read.
        unsafe {
            sys::ghostty_search_free(self.search);
            sys::ghostty_mouse_event_free(self.mouse_event);
            sys::ghostty_mouse_encoder_free(self.mouse_encoder);
            sys::ghostty_key_event_free(self.key_event);
            sys::ghostty_key_encoder_free(self.key_encoder);
            sys::ghostty_render_state_row_cells_free(self.cells);
            sys::ghostty_render_state_row_iterator_free(self.rows);
            sys::ghostty_render_state_image_iterator_free(self.images);
            sys::ghostty_render_state_free(self.render);
            sys::ghostty_terminal_free(self.term);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixel_formats_become_rgba() {
        assert_eq!(
            to_rgba(GHOSTTY_KITTY_IMAGE_FORMAT_RGBA, &[1, 2, 3, 4], 1, 1).as_deref(),
            Some(&[1, 2, 3, 4][..])
        );
        assert_eq!(
            to_rgba(GHOSTTY_KITTY_IMAGE_FORMAT_RGB, &[1, 2, 3], 1, 1).as_deref(),
            Some(&[1, 2, 3, 255][..])
        );
        assert_eq!(
            to_rgba(GHOSTTY_KITTY_IMAGE_FORMAT_GRAY_ALPHA, &[9, 8], 1, 1).as_deref(),
            Some(&[9, 9, 9, 8][..])
        );
        assert_eq!(
            to_rgba(GHOSTTY_KITTY_IMAGE_FORMAT_GRAY, &[7], 1, 1).as_deref(),
            Some(&[7, 7, 7, 255][..])
        );
        assert_eq!(to_rgba(GHOSTTY_KITTY_IMAGE_FORMAT_RGB, &[1, 2], 1, 1), None);
    }
}
