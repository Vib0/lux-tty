//! One pane: its header, and the terminal in it with its keyboard and mouse.

use std::time::Duration;
use tty_lang::{t, tf};

use rune::{
    Color, Cursor, Drag, El, Key, KeyEvent, Phase, PixelsWrap, PointerButton, PointerPress, Tx,
    WheelEvent, col, el, grid, icon, row, text,
};
use rune_kit::{Button, ButtonVariant};
use tty_core::HostId;
use tty_ghostty::{
    CursorShape, ImageLayer, MouseButton, MouseEvent, MouseKind, Point, Screen, Scroll, Select,
};
use tty_session::{Direction, Session, TransferProgress};

use crate::actions::Action;
use crate::arrange;
use crate::dialogs::Dialog;
use crate::icons;
use crate::keys::{MAC, main};
use crate::layout::PaneId;
use crate::links::{self, Target};
use crate::look::{BODY, Look, PANE_HEADER, RADIUS, SMALL, STRONG, TERM_PAD, TINY};
use crate::menus::{About, menu_under};
use crate::state::{Pane, Run, Window};
use crate::term;
use crate::view::icon_button;

/// Lines one notch of the wheel moves.
const WHEEL_LINES: f32 = 3.0;

/// What the pointer is doing in a terminal or a desktop.
#[derive(Default)]
pub struct Pointer {
    /// The space of either, in points.
    pub area: Option<[f32; 2]>,
    /// Where a selection began: the column, and the row counted from the start of the scrollback.
    from: Option<(u16, u32)>,
    /// How many lines to scroll at a time while a selection is dragged past the edge.
    pull: isize,
    /// A button is down.
    held: bool,
    /// The program gets this press, not the selection.
    sent: bool,
    /// Less than a line of scrolling, kept for later.
    wheel: f32,
    last: Option<Point>,
    /// The web address under the pointer, while Ctrl is held.
    link: Option<Target>,
    /// The address that was pressed, and opens when it is let go. Empty if the click opens nothing.
    pressed: Option<String>,
}

pub fn term_key(id: PaneId) -> String {
    format!("term-{}", id.0)
}

/// The button in the header of a desktop.
pub fn keys_button(id: PaneId) -> String {
    format!("keyboard-{}", id.0)
}

/// `beyond` is how far the panes go on past this one: to the left, up, to the right and down.
pub fn view(s: &Window, l: &'static Look, id: PaneId, beyond: [f32; 4]) -> El {
    let Some(pane) = s.panes.get(&id) else {
        return el();
    };
    let terminal_only = pane.editor.is_none() && pane.desktop.is_none() && pane.remote.is_none();
    let l = if terminal_only {
        s.look_of_terminals()
    } else {
        l
    };
    let image = terminal_only
        .then(|| crate::background::behind_terminal(s, l, beyond))
        .flatten();
    let focused = s.focused() == Some(id);
    let alone = s.tab().is_some_and(|t| t.layout.panes().len() == 1);
    let typed = s
        .tab()
        .is_some_and(|t| t.takes_typing(id) && t.takes_typing(t.focus));
    let prod = s.settings.frame_prod && s.is_prod(pane);
    // The keyboard is in the sidebar, so what is typed does not arrive here.
    let away =
        s.sidebar.keyed && pane.editor.is_none() && pane.desktop.is_none() && pane.remote.is_none();
    let edge = if prod {
        l.prod
            .alpha(if focused || alone || typed { 1.0 } else { 0.6 })
    } else if typed {
        l.accent.alpha(if focused { 1.0 } else { 0.7 })
    } else if focused && !alone {
        l.text.alpha(0.2)
    } else {
        l.line
    };
    let (head, body) = match &pane.editor {
        Some(editor) => (
            crate::editor::header(s, l, id, editor),
            crate::editor::view(s, l, id, editor),
        ),
        None => (
            header(s, l, id, pane, focused || alone || typed),
            match (&pane.desktop, &pane.remote) {
                (Some(desktop), _) => over(l, id, pane, crate::desktop::view(id, pane, desktop)),
                (None, Some(remote)) => over(
                    l,
                    id,
                    pane,
                    crate::rdp::view(id, pane, remote, s.carry.is_some() && s.stills.are_shown()),
                ),
                (None, None) => {
                    let caret = (focused && !away, typed && !away);
                    over(l, id, pane, terminal(s, l, id, pane, caret.0, caret.1))
                }
            },
        ),
    };
    let inner = row().w_full().grow(1.0).min_h(0.0).child(body);
    let card = col()
        .key(format!("pane-{}", id.0))
        .w_full()
        .h_full()
        .grow(1.0)
        .min_w(0.0)
        .radius(RADIUS)
        .fill(if image.is_some() {
            l.pane.alpha(0.0)
        } else {
            l.pane
        })
        .clip_rounded(RADIUS)
        .children(image)
        .child(arrange::by_pane(head, l, id))
        .child(inner);
    // While others are typed into, this one is not.
    let left_out = !typed && s.tab().is_some_and(|t| t.takes_typing(t.focus));
    let dimmed = left_out.then(|| {
        el().key("left-out")
            .pin(Some(0.0), Some(PANE_HEADER), Some(0.0), Some(0.0))
            .fill(l.bg.alpha(0.55))
            .inert()
    });
    let faded = (away && !left_out).then(|| {
        let shade = if s.dark { 0.18 } else { 0.05 };
        el().key("away")
            .pin(Some(0.0), Some(PANE_HEADER), Some(0.0), Some(0.0))
            .fill(Color::BLACK.alpha(shade))
            .inert()
    });
    // The border goes over the content, so nothing in the pane covers it.
    let outside = outside_corners(s);
    let card = card.children(dimmed).children(faded);
    row().w_full().h_full().children(outside).child(card).child(
        el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .radius(RADIUS)
            .border(if prod || typed { 2.0 } else { 1.0 }, edge)
            .inert(),
    )
}

/// What the rounded corners of a pane leave free, as see-through as the bars around it.
pub fn outside_corners(s: &Window) -> Vec<El> {
    let fill = s.look_of_lists().edge;
    let corner = |symbol, left, top, right, bottom| {
        el().pin(left, top, right, bottom)
            .size(RADIUS, RADIUS)
            .inert()
            .child(icon(symbol, RADIUS).color(fill))
    };
    let at = Some(0.0);
    vec![
        corner(&icons::CORNERS[0], at, at, None, None),
        corner(&icons::CORNERS[1], None, at, at, None),
        corner(&icons::CORNERS[2], None, None, at, at),
        corner(&icons::CORNERS[3], at, None, None, at),
    ]
}

/// A pane narrower than this shows its buttons only under the pointer.
const ROOMY: f32 = 360.0;

fn header(s: &Window, l: &'static Look, id: PaneId, pane: &Pane, bright: bool) -> El {
    let button = |key: &str, symbol, action: Action| {
        let help = s.hint(action.name(), action);
        icon_button(l, format!("{key}-{}", id.0), symbol, &help)
            .size(26.0, 26.0)
            .on_press(move |s: &mut Window, tx: &mut Tx| {
                s.focus_pane(id, tx);
                s.act(action, tx);
            })
    };
    let narrow = pane.pointer.area.is_some_and(|[w, _]| w < ROOMY);
    let tag = s.tag_of(pane).map(|tag| {
        let ink = l.of_tag(&tag);
        row()
            .h(18.0)
            .px(6.0)
            .items_center()
            .radius(5.0)
            .fill(ink.alpha(0.16))
            // The frame says production, too, but only the name says which host it is.
            .max_w(if narrow { 64.0 } else { 160.0 })
            .child(text(tag.label()).font(TINY).color(ink).truncate())
    });
    let about = pane.about();
    let files = pane
        .gets_files()
        .then(|| button("files", &icons::FOLDER, Action::Files));
    let keyboard = (pane.is_desktop() && pane.is_live()).then(|| {
        let key = keys_button(id);
        icon_button(l, key.clone(), &icons::KEYBOARD, t("Keys and clipboard"))
            .size(26.0, 26.0)
            .on_press(move |s: &mut Window, tx: &mut Tx| {
                s.focus_pane(id, tx);
                menu_under(tx, key.clone(), About::Desktop(id));
            })
    });
    let typed = s
        .tab()
        .is_some_and(|t| t.takes_typing(id) && t.takes_typing(t.focus));
    let fill = match typed {
        true if s.is_prod(pane) => l.prod.alpha(0.18),
        true => l.accent.alpha(0.18),
        false => l.pane.alpha(0.0),
    };
    let header = row()
        .key("header")
        .fill(fill)
        .w_full()
        .h(PANE_HEADER)
        .pl(12.0)
        .pr(5.0)
        .gap(8.0)
        .items_center()
        .children(crate::together::tick(s, l, id))
        .children(tag)
        .child(
            // Names of hosts often differ only in the number at their end.
            text(pane.name())
                .key(format!("pane-name-{}", id.0))
                .help(pane.name())
                .font(STRONG)
                .color(if bright { l.text } else { l.muted })
                .truncate_middle()
                .min_w(0.0),
        )
        .child(
            text(about)
                .key(format!("pane-about-{}", id.0))
                .help(pane.about_help())
                .font(SMALL)
                .color(l.muted)
                .truncate()
                // Only what the name leaves.
                .flex_basis(0.0)
                .grow(1.0)
                .min_w(0.0),
        )
        .children(pane.log.as_ref().map(|path| {
            text(t("log"))
                .font(TINY)
                .color(l.accent)
                .help(tf!("Written to {path}", path = path.display()))
        }));
    let buttons = files
        .into_iter()
        .chain(crate::rdp::buttons(l, id, pane).into_iter().flatten())
        .chain(keyboard)
        .chain([
            button("right", &icons::SPLIT_RIGHT, Action::SplitRight),
            button("down", &icons::SPLIT_DOWN, Action::SplitDown),
            button("close", &icons::CLOSE, Action::ClosePane),
        ]);
    let header = match narrow {
        // The name needs the room. They come over it while the pointer is there.
        true => header.hover_group().child(
            row()
                .key(format!("pane-buttons-{}", id.0))
                .pin(None, Some(0.0), Some(0.0), Some(0.0))
                .pl(6.0)
                .pr(5.0)
                .items_center()
                .fill(l.kit.c.layer_02)
                .group_opacity(0.0, 1.0)
                .children(buttons),
        ),
        false => header.children(buttons),
    };
    header.on_press(move |s: &mut Window, tx: &mut Tx| s.press_header(id, tx))
}

fn terminal(
    s: &Window,
    l: &'static Look,
    id: PaneId,
    pane: &Pane,
    focused: bool,
    typed: bool,
) -> El {
    let cell = s.cell();
    let mut base = el()
        .key(term_key(id))
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .clip_rounded(0.0)
        .focusable(true)
        .no_focus_ring()
        .cursor(match pane.pointer.link {
            Some(_) => Cursor::Pointer,
            None => Cursor::Text,
        })
        .on_layout_tx(move |s: &mut Window, [_, _, w, h], tx| s.fit(id, w, h, tx))
        .on_focus_change(move |s: &mut Window, on, _| s.term_focus(id, on))
        .on_key(move |s: &mut Window, event, tx| s.term_key(id, event, tx))
        .on_wheel(move |s: &mut Window, event, _| s.term_wheel(id, event))
        .on_drag(move |s: &mut Window, drag, tx| s.term_drag(id, drag, tx))
        .on_pointer_move_local(move |s: &mut Window, at, tx| {
            s.term_hover(id, [at.x, at.y], tx.mods());
            let link = main(tx.mods()).then(|| s.link_at(id, at.x, at.y)).flatten();
            s.point_at(id, link, tx);
        })
        .on_hover_change(move |s: &mut Window, on, tx| {
            if !on {
                s.point_at(id, None, tx);
            }
        })
        .pointer_buttons([PointerButton::Middle]);
    // Where the program has the mouse, `term_drag` gets the right button too, unless that
    // button is set to copy and paste.
    base = if has_mouse(pane) && !s.settings.right_click_pastes {
        base.pointer_buttons([PointerButton::Secondary])
    } else {
        base.on_secondary_press(move |s: &mut Window, at, tx| {
            s.focus_pane(id, tx);
            if s.settings.right_click_pastes && !tx.mods().shift {
                s.copy_or_paste(id, tx);
            } else {
                s.open_menu(About::Terminal(id), at);
            }
        })
    };
    if let Some(screen) = &pane.screen {
        let viewport = terminal_viewport(&pane.rows, &pane.images, screen, cell);
        base = base
            .child(viewport)
            .children(caret(screen, pane, cell, focused, typed));
        if s.typing == Some(id) && pane.is_live() {
            base = base.children(input_method(l, screen, pane, cell));
        }
        base = base.children(scroll_bar(l, id, screen));
        if let Some(link) = &pane.pointer.link {
            base = base
                .children(underline(l, link, cell))
                .child(address(l, link));
        }
        base = base.children(crate::find::bar(l, id, pane));
    }
    if let Some(ui) = pane.zmodem.as_ref() {
        base = base.child(match ui.progress.as_ref() {
            Some(progress) => zmodem_bar(l, id, progress, ui.rate),
            None => zmodem_waiting_bar(l, id, ui.direction),
        });
    }
    base
}

/// Shown while a native file or folder dialog is open for a file transfer.
fn zmodem_waiting_bar(l: &'static Look, id: PaneId, direction: Direction) -> El {
    let label = match direction {
        Direction::Download => t("Waiting for save location…"),
        Direction::Upload => t("Waiting for files…"),
    };
    col()
        .key(format!("zmodem-bar-{}", id.0))
        .pin(Some(8.0), None, Some(8.0), Some(8.0))
        .min_w(280.0)
        .max_w(540.0)
        .px(10.0)
        .py(6.0)
        .radius(8.0)
        .fill(l.kit.c.layer_02)
        .border(1.0, l.line)
        .cursor(Cursor::Default)
        .child(
            row()
                .w_full()
                .gap(7.0)
                .items_center()
                .child(
                    icon(
                        match direction {
                            Direction::Download => &icons::DOWNLOAD,
                            Direction::Upload => &icons::UPLOAD,
                        },
                        14.0,
                    )
                    .color(l.accent),
                )
                .child(
                    text(label)
                        .font(SMALL)
                        .color(l.text)
                        .truncate()
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(
                    icon_button(
                        l,
                        format!("zmodem-cancel-{}", id.0),
                        &icons::CLOSE,
                        t("Cancel"),
                    )
                    .size(20.0, 20.0)
                    .on_press(move |s: &mut Window, _: &mut Tx| s.cancel_zmodem(id)),
                ),
        )
}

/// A compact transfer bar floating at the bottom of a terminal.
fn zmodem_bar(l: &'static Look, id: PaneId, progress: &TransferProgress, rate: u64) -> El {
    let verb = match progress.direction {
        Direction::Download => t("Downloading"),
        Direction::Upload => t("Uploading"),
    };
    let (frac, amount) = match progress.total_bytes {
        Some(total) if total > 0 => {
            let frac = (progress.transferred_bytes as f32 / total as f32).clamp(0.0, 1.0);
            (
                frac,
                format!(
                    "{} / {} ({:.0}%)",
                    crate::files::size(progress.transferred_bytes),
                    crate::files::size(total),
                    frac * 100.0
                ),
            )
        }
        Some(total) => (
            0.0,
            format!(
                "{} / {}",
                crate::files::size(progress.transferred_bytes),
                crate::files::size(total)
            ),
        ),
        None => (0.0, crate::files::size(progress.transferred_bytes)),
    };
    let name = match progress.file_name.is_empty() {
        true => t("Preparing…"),
        false => progress.file_name.as_str(),
    };
    let protocol = progress.protocol.label();
    let heading = match progress.total_files {
        Some(total) if total > 1 && progress.file_index > 0 => {
            format!("{protocol} {verb} ({}/{total}) {name}", progress.file_index)
        }
        None if progress.file_index > 1 => {
            format!("{protocol} {verb} (#{}) {name}", progress.file_index)
        }
        _ => format!("{protocol} {verb} {name}"),
    };
    let warning = (progress.idle_secs >= 15).then(|| {
        text(tf!(
            "Waiting for protocol response ({idle}s / {timeout}s)",
            idle = progress.idle_secs,
            timeout = progress.idle_timeout_secs
        ))
        .font(TINY)
        .color(l.prod)
    });
    col()
        .key(format!("zmodem-bar-{}", id.0))
        .pin(Some(8.0), None, Some(8.0), Some(8.0))
        .min_w(280.0)
        .max_w(540.0)
        .px(10.0)
        .py(6.0)
        .gap(5.0)
        .radius(8.0)
        .fill(l.kit.c.layer_02)
        .border(1.0, l.line)
        .cursor(Cursor::Default)
        .child(
            row()
                .w_full()
                .gap(7.0)
                .items_center()
                .child(
                    icon(
                        match progress.direction {
                            Direction::Download => &icons::DOWNLOAD,
                            Direction::Upload => &icons::UPLOAD,
                        },
                        14.0,
                    )
                    .color(l.accent),
                )
                .child(
                    text(heading)
                        .font(SMALL)
                        .color(l.text)
                        .truncate()
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(text(amount).font(SMALL).color(l.faint))
                .children((rate > 0).then(|| {
                    text(format!("{}/s", crate::files::size(rate)))
                        .font(SMALL)
                        .color(l.faint)
                }))
                .child(
                    icon_button(
                        l,
                        format!("zmodem-cancel-{}", id.0),
                        &icons::CLOSE,
                        t("Cancel"),
                    )
                    .size(20.0, 20.0)
                    .on_press(move |s: &mut Window, _: &mut Tx| s.cancel_zmodem(id)),
                ),
        )
        .child(
            el().w_full()
                .h(3.0)
                .radius(1.5)
                .fill(l.active)
                .role("progressbar")
                .label(verb)
                .child(el().h_full().w_frac(frac).radius(1.5).fill(l.accent)),
        )
        .children(warning)
}

/// A single image placement's position (in points) in the terminal viewport and the full
/// source image mapped into element coordinates.
/// `rect` may extend past the element bounds, showing only the region selected by `source_*`.
pub(crate) struct PictureBox {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub rect: [f32; 4],
}

/// Convert the engine's pixel geometry into Rune point layout and a source crop rectangle.
fn picture_box(
    image: &tty_ghostty::Image,
    cell: term::Cell,
    cell_px: (u32, u32),
) -> Option<PictureBox> {
    let (cell_px_w, cell_px_h) = cell_px;
    if cell_px_w == 0 || cell_px_h == 0 {
        return None;
    }
    let sx = cell.w / cell_px_w as f32;
    let sy = cell.h / cell_px_h as f32;
    if !sx.is_finite() || !sy.is_finite() || sx <= 0.0 || sy <= 0.0 {
        return None;
    }
    let w = image.pixel_width as f32 * sx;
    let h = image.pixel_height as f32 * sy;
    if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
        return None;
    }
    let x = image.col as f32 * cell.w + image.offset_x as f32 * sx;
    let y = image.row as f32 * cell.h + image.offset_y as f32 * sy;
    let source = &image.pixels;
    if source.width == 0 || source.height == 0 {
        return None;
    }
    // A width/height of 0 means the full image, clamped to the range remaining after
    // `source_x`/`source_y`, so malformed data with `PixelsWrap::Extend` cannot stretch
    // edge pixels beyond the element.
    let sw = match image.source_width == 0 {
        true => source.width,
        false => image.source_width,
    };
    let sh = match image.source_height == 0 {
        true => source.height,
        false => image.source_height,
    };
    let sw = sw.min(source.width.saturating_sub(image.source_x));
    let sh = sh.min(source.height.saturating_sub(image.source_y));
    if sw == 0 || sh == 0 {
        return None;
    }
    // Map the full source image into the target coordinate system: `source_*` selects the
    // visible part of the element, `pixels_wrap` clips anything outside it, and the GPU
    // handles scaling.
    let kx = w / sw as f32;
    let ky = h / sh as f32;
    let rect = [
        -(image.source_x as f32) * kx,
        -(image.source_y as f32) * ky,
        source.width as f32 * kx,
        source.height as f32 * ky,
    ];
    if !(kx.is_finite() && ky.is_finite() && rect.iter().all(|v| v.is_finite())) {
        return None;
    }
    Some(PictureBox { x, y, w, h, rect })
}

/// Composite the terminal grid and inline images inside a viewport-clipped container in
/// Kitty layer order: `BelowBackground → cell background → BelowText → text → AboveText`.
fn terminal_viewport(
    rows: &term::Rows,
    images: &term::Images,
    screen: &Screen,
    cell: term::Cell,
) -> El {
    let shown = grid(screen.cols, cell.w, cell.h, rows.shown.clone())
        .key("term-text")
        .absolute(0.0, 0.0)
        .color(term::color(screen.fg));
    let shown = match screen.cursor {
        Some(at) => shown.grid_caret(at.col, at.row),
        None => shown,
    };
    // Image placements may partly scroll out of the viewport (negative rows/columns) or
    // extend past the grid, so put the grid contents in a clipping container the same size
    // as the terminal area to avoid drawing over TERM_PAD margins and adjacent UI.
    let mut viewport = el()
        .key("term-viewport")
        .absolute(TERM_PAD, TERM_PAD)
        .size(
            f32::from(screen.cols) * cell.w,
            screen.rows.len() as f32 * cell.h,
        )
        .clip_rounded(0.0)
        .children(pictures(images, screen, cell, ImageLayer::BelowBackground));
    if !rows.backgrounds.is_empty() {
        viewport = viewport.child(
            grid(screen.cols, cell.w, cell.h, rows.backgrounds.clone())
                .key("term-backgrounds")
                .absolute(0.0, 0.0)
                .inert(),
        );
    }
    viewport
        .children(pictures(images, screen, cell, ImageLayer::BelowText))
        .child(shown)
        .children(pictures(images, screen, cell, ImageLayer::AboveText))
}

/// Draw inline images (Kitty graphics) in the terminal, selecting only placements in `layer`.
fn pictures(
    images: &term::Images,
    screen: &Screen,
    cell: term::Cell,
    layer: ImageLayer,
) -> Vec<El> {
    images
        .shown
        .iter()
        .enumerate()
        .filter_map(|(at, placed)| {
            let image = &placed.image;
            if image.layer != layer {
                return None;
            }
            let place = picture_box(image, cell, screen.cell)?;
            Some(
                el().key(format!(
                    "term-image-{at}-{}-{}-{}-{}-{}-{}",
                    image.id,
                    image.placement,
                    image.col,
                    image.row,
                    image.z,
                    image.layer.order()
                ))
                .absolute(place.x, place.y)
                .size(place.w, place.h)
                .inert()
                .pixels_wrap(&placed.pixels, place.rect, PixelsWrap::Extend),
            )
        })
        .collect()
}

/// Says over what a pane shows how its program is doing, when it is not running.
fn over(l: &'static Look, id: PaneId, pane: &Pane, base: El) -> El {
    match &pane.run {
        Run::Live | Run::Waiting => base,
        Run::Connecting => base.child(
            row()
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .center()
                .gap(10.0)
                .child(rune_kit::Spinner::new().build(&l.kit))
                .child(
                    text(tf!("Connecting to {pane}", pane = pane.name()))
                        .font(BODY)
                        .color(l.muted),
                ),
        ),
        Run::Ended(reason) => base.child(
            row()
                .key("ended")
                .pin(Some(8.0), None, Some(8.0), Some(8.0))
                .h(40.0)
                .pl(12.0)
                .pr(6.0)
                .gap(8.0)
                .items_center()
                .radius(8.0)
                .cursor(Cursor::Default)
                .fill(l.kit.c.layer_02)
                .child(
                    text(t(reason))
                        .font(BODY)
                        .color(l.text)
                        .truncate()
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(again(
                    l,
                    id,
                    if pane.host().is_some() {
                        t("Reconnect")
                    } else {
                        t("Restart")
                    },
                )),
        ),
        Run::Failed { title, detail } => base.child(
            col()
                .key("failed")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .center()
                .cursor(Cursor::Default)
                .child(
                    col()
                        .max_w(460.0)
                        .px(24.0)
                        .gap(8.0)
                        .items_start()
                        .child(icon(&icons::CIRCLE_ALERT, 20.0).color(l.prod))
                        .child(
                            text(title.as_str())
                                .font(rune::TextStyle::new(15.0, 600.0))
                                .color(l.text)
                                .wrap(),
                        )
                        .child(
                            text(detail.as_str())
                                .font(BODY)
                                .color(l.muted)
                                .wrap()
                                .selectable(true),
                        )
                        .child(
                            row()
                                .pt(8.0)
                                .gap(8.0)
                                .child(again(l, id, t("Retry")))
                                .children(pane.host().filter(|h| h.id != HostId(0)).map(|host| {
                                    let host = host.id;
                                    Button::new(t("Edit host…"))
                                        .variant(ButtonVariant::Ghost)
                                        .on_press(move |s: &mut Window, tx: &mut Tx| {
                                            s.edit_host(host, tx);
                                        })
                                        .build(&l.kit)
                                }))
                                .children(pane.stranger.as_ref().map(|stranger| {
                                    let host = stranger.host.clone();
                                    Button::new(t("Replace the old key…"))
                                        .variant(ButtonVariant::Ghost)
                                        .on_press(move |s: &mut Window, tx: &mut Tx| {
                                            s.show(Dialog::forget_key(id, &host), tx);
                                        })
                                        .build(&l.kit)
                                })),
                        ),
                ),
        ),
    }
}

fn again(l: &Look, id: PaneId, label: &str) -> El {
    Button::new(label)
        .variant(ButtonVariant::Neutral)
        .on_press(move |s: &mut Window, tx: &mut Tx| s.start(id, tx))
        .build(&l.kit)
}

fn caret(screen: &Screen, pane: &Pane, cell: term::Cell, focused: bool, typed: bool) -> Option<El> {
    let at = screen.cursor?;
    let x = TERM_PAD + f32::from(at.col) * cell.w;
    let y = TERM_PAD + f32::from(at.row) * cell.h;
    let ink = term::color(screen.cursor_color);
    let block = el().absolute(x, y).inert();
    Some(if !(focused || typed) || !pane.is_live() {
        block.size(cell.w, cell.h).border(1.0, ink.alpha(0.5))
    } else {
        match at.shape {
            CursorShape::Bar => block.size(2.0, cell.h).fill(ink),
            CursorShape::Underline => el()
                .absolute(x, y + cell.h - 2.0)
                .inert()
                .size(cell.w, 2.0)
                .fill(ink),
            _ => block.size(cell.w, cell.h).fill(ink).child(
                text(term::text_at(screen, at.col, at.row))
                    .font(cell.style)
                    .color(term::color(screen.bg))
                    .absolute(0.0, 0.0),
            ),
        }
    })
}

/// Turns the input method on, and shows what it is composing. Not part of the cursor: programs
/// hide that, and Rune leaves the input method off for anything `inert`. Nothing wide, so that
/// it takes no clicks.
fn input_method(l: &Look, screen: &Screen, pane: &Pane, cell: term::Cell) -> Vec<El> {
    let last = screen.rows.len().saturating_sub(1) as u16;
    let (col, row) = screen.writes_at.unwrap_or((0, last));
    let x = TERM_PAD + f32::from(col) * cell.w;
    let y = TERM_PAD + f32::from(row) * cell.h;
    let place = el()
        .key("input-method")
        .absolute(x, y)
        .size(0.0, cell.h)
        .ime_cursor()
        .ime_purpose(rune::ImePurpose::Terminal);
    let mut out = vec![place];
    if !pane.composing.is_empty() {
        out.push(
            text(pane.composing.as_str())
                .font(cell.style)
                .color(l.text)
                .absolute(x, y)
                .fill(l.kit.c.layer_02)
                .border_sides([0.0, 0.0, 1.0, 0.0], l.accent),
        );
    }
    out
}

fn underline(l: &Look, link: &Target, cell: term::Cell) -> impl Iterator<Item = El> {
    let ink = l.accent;
    link.at.clone().into_iter().map(move |(row, start, end)| {
        let x = TERM_PAD + f32::from(start) * cell.w;
        let y = TERM_PAD + f32::from(row + 1) * cell.h - 1.0;
        el().absolute(x, y)
            .size(f32::from(end - start) * cell.w, 1.0)
            .fill(ink)
            .inert()
    })
}

/// Where a link really goes, as browsers show it.
fn address(l: &Look, link: &Target) -> El {
    let label = col()
        .max_w(560.0)
        .min_w(0.0)
        .shrink()
        .px(8.0)
        .py(4.0)
        .radius(6.0)
        .fill(l.kit.c.layer_02)
        .border(1.0, l.line)
        // In full: what is cut off could be the part that matters.
        .child(
            text(link.url.as_str())
                .font(SMALL)
                .color(l.text)
                .wrap_anywhere(),
        );
    // Between both sides, so that it wraps in a narrow pane too.
    row()
        .pin(Some(6.0), None, Some(6.0), Some(6.0))
        .inert()
        .child(label)
}

/// How far back in the scrollback the screen is.
fn scroll_bar(l: &Look, id: PaneId, screen: &Screen) -> Option<El> {
    let bar = screen.scrollbar;
    if bar.total <= bar.len || screen.alternate {
        return None;
    }
    // Rows above, in and below the thumb. It has a least height, which these give room to.
    let part = |rows: u64| el().w_full().flex_basis(0.0).min_h(0.0).grow(rows as f32);
    let below = bar.total.saturating_sub(bar.offset + bar.len);
    let ink = if bar.at_bottom() {
        l.text.alpha(0.0)
    } else {
        l.text.alpha(0.22)
    };
    let (total, len) = (bar.total as f32, bar.len as f32);
    Some(
        el().key("scroll")
            .pin(None, Some(4.0), Some(2.0), Some(4.0))
            .w(8.0)
            .hover_group()
            .cursor(Cursor::Default)
            .on_drag(move |s: &mut Window, drag: &mut Drag, _| {
                let at = (drag.y / drag.h * total - len / 2.0).clamp(0.0, total - len);
                if let Some(session) = s.session(id) {
                    session.scroll(Scroll::Row(at as usize));
                }
            })
            .child(
                col()
                    .w_full()
                    .h_full()
                    .child(part(bar.offset))
                    .child(
                        part(bar.len)
                            .key(format!("scroll-thumb-{}", id.0))
                            .min_h(20.0)
                            .radius(4.0)
                            .fill(ink)
                            .group_fill(l.text.alpha(0.35)),
                    )
                    .child(part(below)),
            ),
    )
}

/// Whether a program is running that asked for the mouse. Shift keeps the mouse from it.
fn has_mouse(pane: &Pane) -> bool {
    pane.run == Run::Live && pane.screen.as_ref().is_some_and(|s| s.mouse)
}

/// `x` and `y` in the terminal's space, in points.
fn mouse_event(
    kind: MouseKind,
    button: Option<MouseButton>,
    [x, y]: [f32; 2],
    mods: rune::Mods,
    scale: f32,
) -> MouseEvent {
    let place = |v: f32| (v - TERM_PAD).max(0.0) * scale;
    MouseEvent {
        kind,
        button,
        x: place(x),
        y: place(y),
        mods: term::mods(mods),
    }
}

impl Window {
    pub fn session(&self, id: PaneId) -> Option<&Session> {
        self.panes.get(&id)?.session.as_ref()
    }

    pub fn term_focus(&mut self, id: PaneId, on: bool) {
        if on
            && let Some(tab) = self.tabs.get_mut(self.active)
            && tab.layout.panes().contains(&id)
        {
            tab.focus = id;
            self.watch_usage();
        }
        if on {
            self.sidebar.keyed = false;
        }
        match on {
            true => self.typing = Some(id),
            false if self.typing == Some(id) => self.typing = None,
            false => {}
        }
        if !on && let Some(pane) = self.panes.get_mut(&id) {
            pane.composing.clear();
        }
        if let Some(session) = self.session(id) {
            session.focus(on);
        }
    }

    pub fn term_key(&mut self, id: PaneId, event: &KeyEvent, tx: &mut Tx) -> bool {
        let Some(pane) = self.panes.get(&id) else {
            return false;
        };
        if !pane.is_live() {
            let again =
                event.key == Key::Enter && !matches!(pane.run, Run::Connecting | Run::Waiting);
            if again {
                self.start(id, tx);
            }
            return again;
        }
        if pane.is_desktop() {
            return self.desktop_key(id, event, tx.key_base());
        }
        let Some(session) = &pane.session else {
            return false;
        };
        let Some(event) = &crate::keys::for_program(event) else {
            return false;
        };
        let mods = event.mods;
        let shift = mods.shift && !mods.ctrl && !mods.alt;
        let plain = !MAC && self.settings.plain_copy && mods.ctrl && !mods.shift && !mods.alt;
        let page = pane.size.map_or(1, |s| s.rows.saturating_sub(1).max(1)) as isize;
        // Shift with these keys is the terminal's own, as elsewhere.
        match event.key {
            Key::Insert if shift => self.paste(id, tx),
            Key::Insert if mods.ctrl && !mods.shift && !mods.alt => session.copy(),
            Key::PageUp if shift => session.scroll(Scroll::Lines(-page)),
            Key::PageDown if shift => session.scroll(Scroll::Lines(page)),
            Key::Home if shift => session.scroll(Scroll::Top),
            Key::End if shift => session.scroll(Scroll::Bottom),
            Key::Command('c') if plain => {
                // With several sessions it is the key, which stops them all.
                let press = term::key_press(event, tx.key_base());
                if let (Some(press), [_]) = (press, &self.typed_into(id)[..]) {
                    session.copy_or_key(press);
                    return true;
                }
                return self.type_key(id, event, tx);
            }
            Key::Command('v') if plain => self.paste(id, tx),
            _ => return self.type_key(id, event, tx),
        }
        true
    }

    /// Sends a key to the program in a pane, and to those typed into with it.
    fn type_key(&mut self, id: PaneId, event: &KeyEvent, tx: &mut Tx) -> bool {
        match term::key_press(event, tx.key_base()) {
            Some(press) => {
                if self.before_key(id, &press) {
                    return true;
                }
                let panes = self.typed_into(id);
                // Each turns the key into what its own program asked for.
                for id in &panes {
                    if let Some(session) = self.session(*id) {
                        session.key(press.clone());
                    }
                }
                let ends = press.mods.ctrl && press.key == tty_ghostty::Key::Char('d');
                if ends || press.key == tty_ghostty::Key::Enter {
                    self.look_after_line(&panes);
                }
            }
            None => return false,
        }
        true
    }

    /// Ends what is selected in all terminals but `id`, so that only what was selected last can
    /// be copied.
    pub fn select_only_in(&self, id: PaneId) {
        let others = self.panes.iter().filter(|(other, _)| **other != id);
        for session in others.filter_map(|(_, p)| p.session.as_ref()) {
            session.select(Select::Clear);
        }
    }

    /// What a right click does, if it is not for the menu.
    fn copy_or_paste(&mut self, id: PaneId, tx: &mut Tx) {
        if self.settings.copy_on_select {
            // It was copied as it was selected, maybe long ago.
            return self.paste(id, tx);
        }
        let sure = !self.settings.confirm_multiline_paste;
        tx.read_clipboard(move |s: &mut Window, content, _| {
            let panes = s.typed_into(id);
            if panes.len() > 1 {
                return s.paste_into(&panes, content.text(), false);
            }
            if let Some(session) = s.session(id) {
                session.copy_or_paste(content.text().to_owned(), sure);
            }
        });
    }

    /// Text from an input method, or what it is composing.
    pub fn ime(&mut self, ime: &rune::Ime) -> bool {
        // Not for a terminal behind a dialog, or beside the list that has the keyboard.
        let busy = self.dialog.is_some() || !self.questions.is_empty() || self.palette.is_some();
        let Some(id) = self.typing.filter(|_| !busy) else {
            return false;
        };
        let Some(pane) = self.panes.get_mut(&id) else {
            return false;
        };
        match ime {
            rune::Ime::Preedit(text, ..) => pane.composing.clone_from(text),
            rune::Ime::Commit(text) => {
                pane.composing.clear();
                for id in self.send_into(id) {
                    self.type_into_desktop(id, text);
                    if let Some(session) = self.session(id) {
                        session.text(text.clone());
                    }
                }
            }
            _ => pane.composing.clear(),
        }
        true
    }

    fn point(&self, id: PaneId, x: f32, y: f32) -> Option<Point> {
        let screen = self.panes.get(&id)?.screen.as_ref()?;
        let cell = self.cell();
        let place = |v: f32, one: f32, count: usize| {
            ((v - TERM_PAD) / one)
                .floor()
                .clamp(0.0, count.saturating_sub(1) as f32) as u16
        };
        Some(Point {
            col: place(x, cell.w, screen.cols.into()),
            row: place(y, cell.h, screen.rows.len()),
        })
    }

    fn link_at(&self, id: PaneId, x: f32, y: f32) -> Option<Target> {
        let point = self.point(id, x, y)?;
        links::under(self.panes.get(&id)?.screen.as_ref()?, point)
    }

    /// Shows the link at a cell as under the pointer.
    #[cfg(feature = "demo")]
    pub fn picture_link(&mut self, id: PaneId, at: Point) {
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.pointer.link = pane.screen.as_ref().and_then(|s| links::under(s, at));
        }
    }

    /// Shows which link is under the pointer.
    fn point_at(&mut self, id: PaneId, link: Option<Target>, tx: &mut Tx) {
        match self.panes.get_mut(&id) {
            Some(pane) if pane.pointer.link != link => pane.pointer.link = link,
            _ => tx.live_only(),
        }
    }

    /// Ctrl and a click on a link. True when the click was for it.
    fn link_drag(&mut self, id: PaneId, drag: &Drag, tx: &mut Tx) -> bool {
        let under = match drag.phase {
            Phase::Down if main(tx.mods()) => self.link_at(id, drag.x, drag.y),
            Phase::Up => self.link_at(id, drag.x, drag.y),
            _ => None,
        };
        let Some(pane) = self.panes.get_mut(&id) else {
            return false;
        };
        match drag.phase {
            Phase::Down => {
                // The screen may have changed since the address was shown. Then the click only
                // shows the new one.
                let shown = pane.pointer.link.as_ref().map(|link| &link.url);
                let known = under.as_ref().map(|link| &link.url) == shown;
                let pressed = |link: &Target| {
                    if known {
                        link.url.clone()
                    } else {
                        String::new()
                    }
                };
                pane.pointer.pressed = under.as_ref().map(pressed);
                if !known {
                    pane.pointer.link = under;
                }
                pane.pointer.pressed.is_some()
            }
            Phase::Move => pane.pointer.pressed.is_some(),
            Phase::Up => {
                let Some(url) = pane.pointer.pressed.take() else {
                    return false;
                };
                match under.filter(|link| link.url == url) {
                    Some(link) if link.hidden => self.show(Dialog::hidden_link(&link.url), tx),
                    Some(link) => self.visit(&link.url, tx),
                    None => {}
                }
                true
            }
        }
    }

    /// Opens a web address in the browser.
    pub fn visit(&mut self, url: &str, tx: &mut Tx) {
        let opened = tx.open_url_then(url, |s: &mut Window, opened, _| {
            if let Err(e) = opened {
                s.say(tf!("The link did not open: {e}", e));
            }
        });
        if let Err(e) = opened {
            self.say(tf!("The link did not open: {e}", e));
        }
    }

    fn term_wheel(&mut self, id: PaneId, event: WheelEvent) -> bool {
        let (cell, scale) = (self.cell(), self.scale);
        let Some(pane) = self.panes.get_mut(&id) else {
            return false;
        };
        let Some(screen) = &pane.screen else {
            return false;
        };
        let (mouse, alternate) = (has_mouse(pane), screen.alternate);
        // A notch counts in lines; a trackpad moves with the fingers. Rune gives how far the
        // content moves, so down is back in time.
        let lines = if event.precise {
            -event.dy / cell.h
        } else if event.dy == 0.0 {
            0.0
        } else {
            -event.dy.signum() * WHEEL_LINES
        };
        pane.pointer.wheel += lines;
        let whole = pane.pointer.wheel.trunc();
        pane.pointer.wheel -= whole;
        let Some(session) = &pane.session else {
            return false;
        };
        let up = whole < 0.0;
        let count = whole.abs() as usize;
        if mouse && !event.mods.shift {
            let button = if up {
                MouseButton::WheelUp
            } else {
                MouseButton::WheelDown
            };
            let one = mouse_event(
                MouseKind::Press,
                Some(button),
                [event.x, event.y],
                event.mods,
                scale,
            );
            // Programs move several lines per wheel event themselves.
            for _ in 0..count.div_ceil(WHEEL_LINES as usize) {
                session.mouse(one);
            }
        } else if alternate {
            let key = if up {
                tty_ghostty::Key::Up
            } else {
                tty_ghostty::Key::Down
            };
            for _ in 0..count {
                let press = tty_ghostty::KeyPress {
                    key,
                    mods: Default::default(),
                    text: None,
                };
                session.key(press);
            }
        } else if count > 0 {
            session.scroll(Scroll::Lines(whole as isize));
        }
        true
    }

    /// Tells the program where the pointer is while no button is down, if it asked for that.
    fn term_hover(&self, id: PaneId, at: [f32; 2], mods: rune::Mods) {
        if let Some(pane) = self.panes.get(&id)
            && has_mouse(pane)
            && !pane.pointer.held
            && !mods.shift
            && let Some(session) = &pane.session
        {
            session.mouse(mouse_event(MouseKind::Move, None, at, mods, self.scale));
        }
    }

    fn term_drag(&mut self, id: PaneId, drag: &mut Drag, tx: &mut Tx) {
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.pointer.held = drag.phase != Phase::Up;
        }
        let Some(at) = self.point(id, drag.x, drag.y) else {
            return;
        };
        let mods = tx.mods();
        let copy = self.settings.copy_on_select;
        let cell = self.cell().h;
        let kind = match drag.phase {
            Phase::Down => MouseKind::Press,
            Phase::Move => MouseKind::Move,
            Phase::Up => MouseKind::Release,
        };
        let button = match tx.button() {
            PointerButton::Secondary => MouseButton::Right,
            PointerButton::Middle => MouseButton::Middle,
            _ => MouseButton::Left,
        };
        let left = button == MouseButton::Left;
        let event = mouse_event(kind, Some(button), [drag.x, drag.y], mods, self.scale);
        if drag.phase == Phase::Down {
            self.focus_pane(id, tx);
        }
        if left && self.link_drag(id, drag, tx) {
            return;
        }
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        let Some(session) = &pane.session else { return };
        let sends = has_mouse(pane) && !mods.shift;
        let first = pane.screen.as_ref().map_or(0, |s| s.scrollbar.offset);
        let first = u32::try_from(first).unwrap_or(0);
        let pointer = &mut pane.pointer;
        if drag.phase == Phase::Down {
            pointer.sent = sends;
            if sends {
                // What was selected with Shift ends as anywhere else.
                session.select(Select::Clear);
            }
        }
        if pointer.sent {
            // The engine leaves out moves within a cell.
            session.mouse(event);
            return;
        }
        match (button, drag.phase) {
            (MouseButton::Middle, Phase::Down) => return self.paste(id, tx),
            (MouseButton::Right, Phase::Up) if !drag.cancelled() => {
                let [x, y] = drag.window;
                return self.open_menu(About::Terminal(id), PointerPress { x, y });
            }
            _ if !left => return,
            _ => {}
        }
        let mut begins = false;
        match drag.phase {
            Phase::Down => {
                begins = drag.clicks > 1;
                pointer.from = None;
                match drag.clicks {
                    2 => session.select(Select::Word(at)),
                    3.. => session.select(Select::Line(at)),
                    _ => {
                        pointer.from = Some((at.col, first + u32::from(at.row)));
                        session.select(Select::Clear);
                    }
                }
            }
            Phase::Move => {
                let here = (at.col, first + u32::from(at.row));
                if let Some((col, row)) = pointer.from
                    && (pointer.last != Some(at) && (here != (col, row) || pointer.last.is_some()))
                {
                    session.select(Select::From { col, row, to: at });
                    begins = pointer.last.is_none();
                    pointer.last = Some(at);
                }
                // Faster the farther it is out.
                let past = if drag.y < 0.0 {
                    (drag.y / cell).floor()
                } else {
                    ((drag.y - drag.h) / cell).ceil().max(0.0)
                };
                let was = std::mem::replace(&mut pointer.pull, past.clamp(-8.0, 8.0) as isize);
                if was == 0 && pointer.pull != 0 && pointer.from.is_some() {
                    self.pull_on(id);
                }
            }
            Phase::Up => {
                if copy && (drag.clicks > 1 || pointer.last.is_some()) {
                    session.copy();
                }
                pointer.last = None;
                pointer.pull = 0;
            }
        }
        if begins {
            self.select_only_in(id);
        }
    }

    /// Scrolls on while a selection is held past the edge, and selects what comes into view.
    fn pull_on(&mut self, id: PaneId) {
        let pause = async { tokio::time::sleep(Duration::from_millis(40)).await };
        self.link.run(pause, move |s, (), _| {
            let Some(pane) = s.panes.get(&id) else { return };
            let pointer = &pane.pointer;
            let (Some((col, row)), Some(to), Some(session)) =
                (pointer.from, pointer.last, &pane.session)
            else {
                return;
            };
            if pointer.pull != 0 {
                session.scroll(Scroll::Lines(pointer.pull));
                session.select(Select::From { col, row, to });
                s.pull_on(id);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tty_ghostty::{Image, ImagePixels};

    fn cell() -> term::Cell {
        term::Cell {
            w: 10.0,
            h: 20.0,
            px: 1.0,
            style: rune::TextStyle::new(14.0, 400.0),
        }
    }

    fn image() -> Image {
        Image {
            id: 1,
            placement: 1,
            generation: 1,
            layer: ImageLayer::AboveText,
            z: 0,
            col: 0,
            row: 0,
            grid_cols: 1,
            grid_rows: 1,
            offset_x: 0,
            offset_y: 0,
            pixel_width: 44,
            pixel_height: 40,
            source_x: 0,
            source_y: 0,
            source_width: 2,
            source_height: 2,
            pixels: Arc::new(ImagePixels {
                width: 2,
                height: 2,
                rgba: vec![0; 16].into(),
            }),
        }
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn picture_box_maps_cells_offsets_and_pixels() {
        let mut img = image();
        (img.col, img.row) = (3, 2);
        img.offset_x = 11;
        let place = picture_box(&img, cell(), (11, 20)).expect("has geometry");
        assert!(near(place.x, 40.0), "x={}", place.x);
        assert!(near(place.y, 40.0), "y={}", place.y);
        assert!(near(place.w, 40.0), "w={}", place.w);
        assert!(near(place.h, 40.0), "h={}", place.h);
        assert!(
            place
                .rect
                .iter()
                .zip([0.0, 0.0, 40.0, 40.0])
                .all(|(&a, b)| near(a, b)),
            "{:?}",
            place.rect
        );
    }

    #[test]
    fn picture_box_crops_the_source_rectangle() {
        let mut img = image();
        (img.source_x, img.source_y) = (1, 1);
        (img.source_width, img.source_height) = (1, 1);
        img.pixel_width = 40;
        img.pixel_height = 40;
        let place = picture_box(&img, cell(), (10, 20)).expect("has geometry");
        assert!(near(place.w, 40.0) && near(place.h, 40.0));
        assert!(
            place
                .rect
                .iter()
                .zip([-40.0, -40.0, 80.0, 80.0])
                .all(|(&a, b)| near(a, b)),
            "{:?}",
            place.rect
        );
    }

    #[test]
    fn picture_box_falls_back_to_the_whole_source() {
        let mut img = image();
        (img.source_width, img.source_height) = (0, 0);
        img.pixel_width = 40;
        img.pixel_height = 40;
        let place = picture_box(&img, cell(), (10, 20)).expect("has geometry");
        assert!(
            place
                .rect
                .iter()
                .zip([0.0, 0.0, 40.0, 40.0])
                .all(|(&a, b)| near(a, b)),
            "{:?}",
            place.rect
        );
    }

    #[test]
    fn picture_box_rejects_missing_geometry() {
        let img = image();
        assert!(picture_box(&img, cell(), (0, 0)).is_none());
        let mut no_pixels = img.clone();
        no_pixels.pixel_width = 0;
        assert!(picture_box(&no_pixels, cell(), (11, 20)).is_none());
        let mut empty = img;
        empty.pixels = Arc::new(ImagePixels {
            width: 0,
            height: 0,
            rgba: Vec::new().into(),
        });
        assert!(picture_box(&empty, cell(), (11, 20)).is_none());
    }

    #[test]
    fn picture_box_zero_source_size_starts_after_source_offset() {
        let mut img = image();
        (img.source_x, img.source_y) = (1, 1);
        (img.source_width, img.source_height) = (0, 0);
        img.pixel_width = 40;
        img.pixel_height = 40;
        let place = picture_box(&img, cell(), (10, 20)).expect("has geometry");
        assert!(
            place
                .rect
                .iter()
                .zip([-40.0, -40.0, 80.0, 80.0])
                .all(|(&a, b)| near(a, b)),
            "{:?}",
            place.rect
        );
    }

    #[test]
    fn picture_box_clamps_the_source_rectangle() {
        let mut img = image();
        (img.source_x, img.source_width) = (1, 9);
        (img.source_y, img.source_height) = (1, 9);
        img.pixel_width = 40;
        img.pixel_height = 40;
        let place = picture_box(&img, cell(), (10, 20)).expect("has geometry");
        assert!(
            place
                .rect
                .iter()
                .zip([-40.0, -40.0, 80.0, 80.0])
                .all(|(&a, b)| near(a, b)),
            "{:?}",
            place.rect
        );
        let mut outside = img;
        outside.source_x = 2;
        assert!(picture_box(&outside, cell(), (10, 20)).is_none());
    }

    #[test]
    fn layers_composite_below_background_fills_below_text_text_and_above_text() {
        use rune::render::cpu_boot::{CpuPainter, Scene, Target};
        use rune::{App, AppSpec, Env};
        use tty_ghostty::{Rgb, Terminal, Theme};

        let theme = Theme {
            fg: Rgb(255, 255, 255),
            bg: Rgb(0, 0, 0),
            cursor: Rgb(255, 255, 255),
            ansi: [
                Rgb(0, 0, 0),
                Rgb(200, 0, 0),
                Rgb(0, 200, 0),
                Rgb(200, 200, 0),
                Rgb(0, 0, 255), // SGR 44 blue background
                Rgb(200, 0, 200),
                Rgb(0, 200, 200),
                Rgb(255, 255, 255),
                Rgb(128, 128, 128),
                Rgb(255, 0, 0),
                Rgb(0, 255, 0),
                Rgb(255, 255, 0),
                Rgb(0, 0, 255),
                Rgb(255, 0, 255),
                Rgb(0, 255, 255),
                Rgb(255, 255, 255),
            ],
        };
        let mut t = Terminal::new(5, 1, &theme).expect("terminal");
        t.resize(5, 1, 10, 20);
        // Set all 5 columns to an explicit blue cell background (SGR 44).
        // Col 0: space (BelowBackground red under blue cell bg -> stays blue)
        // Col 1: Kitty virtual placement U+10EEEE (BelowText green over blue cell bg -> green)
        // Col 2: space (BelowText semi-transparent red over blue cell bg -> blended purple)
        // Col 3: white solid block '█' (BelowText green under white glyph -> white)
        // Col 4: white solid block '█' (AboveText yellow over white glyph -> yellow)
        let write_rgba = |t: &mut Terminal, id: u32, extra: &str, rgba: [u8; 4]| {
            // 4 raw RGBA bytes -> 8 base64 bytes via simple encoder.
            const LUT: &[u8; 64] =
                b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            let [a, b, c, d] = rgba;
            let b64 = [
                LUT[(a >> 2) as usize],
                LUT[(((a & 3) << 4) | (b >> 4)) as usize],
                LUT[(((b & 15) << 2) | (c >> 6)) as usize],
                LUT[(c & 63) as usize],
                LUT[(d >> 2) as usize],
                LUT[((d & 3) << 4) as usize],
                b'=',
                b'=',
            ];
            let b64 = std::str::from_utf8(&b64).unwrap();
            let seq = format!("\x1b_Gf=32,s=1,v=1,q=2,i={id},{extra};{b64}\x1b\\");
            t.write(seq.as_bytes());
        };
        // Col 0: BelowBackground (z = -2_000_000_000), opaque red.
        t.write(b"\x1b[1;1H");
        write_rgba(&mut t, 1, "a=T,c=1,r=1,C=1,z=-2000000000", [255, 0, 0, 255]);
        // Col 1: Virtual placement (U=1 => BelowText, z=-1), opaque green.
        write_rgba(&mut t, 42, "a=T,U=1,c=1,r=1", [0, 255, 0, 255]);
        // Col 2: BelowText (z=-1), semi-transparent red (alpha=128) over blue bg.
        t.write(b"\x1b[1;3H");
        write_rgba(&mut t, 3, "a=T,c=1,r=1,C=1,z=-1", [255, 0, 0, 128]);
        // Col 3: BelowText (z=-1), opaque green under white text.
        t.write(b"\x1b[1;4H");
        write_rgba(&mut t, 4, "a=T,c=1,r=1,C=1,z=-1", [0, 255, 0, 255]);
        // Col 4: AboveText (z=1), opaque yellow over white text.
        t.write(b"\x1b[1;5H");
        write_rgba(&mut t, 5, "a=T,c=1,r=1,C=1,z=1", [255, 255, 0, 255]);
        // Paint row 0 with SGR 44 blue background across all 5 cells + virtual placeholder at col 1
        // + white full-block glyphs at cols 3 and 4. Hide cursor so it doesn't paint over col 4.
        t.write(b"\x1b[?25l\x1b[1;1H\x1b[44;97m ");
        t.write("\x1b[38;5;42m\u{10EEEE}\u{0305}\u{0305}".as_bytes());
        t.write("\x1b[97m \u{2588}\u{2588}\x1b[0m".as_bytes());

        let screen = t.screen();
        let cell = cell();
        let paint = term::Paint {
            selection: Color::srgb_u8(0, 128, 255).alpha(0.32),
            found: Color::srgb_u8(255, 255, 0).alpha(0.3),
            current: Color::srgb_u8(255, 128, 0).alpha(0.5),
        };
        let mut rows = term::Rows::default();
        rows.update(&screen, cell, paint);
        let mut images = term::Images::default();
        images.update(&screen);
        assert!(
            !rows.backgrounds.is_empty(),
            "BelowText images must activate the split background layer"
        );

        struct Fixture {
            screen: Screen,
            rows: term::Rows,
            images: term::Images,
            cell: term::Cell,
        }
        let width = (TERM_PAD * 2.0 + 5.0 * cell.w) as u32;
        let height = (TERM_PAD * 2.0 + cell.h) as u32;
        let app = App::new(AppSpec {
            fonts: crate::FONTS,
            families: (crate::fonts::INTERFACE, crate::fonts::BUILT_IN),
            ..AppSpec::without_init(
                "layer-test",
                (width as f32, height as f32),
                |s: &Fixture, _| {
                    el().w_full()
                        .h_full()
                        .fill(Color::BLACK)
                        .child(terminal_viewport(&s.rows, &s.images, &s.screen, s.cell))
                },
            )
        });
        let mut rt = app
            .with_state(Fixture {
                screen,
                rows,
                images,
                cell,
            })
            .headless_runtime((width as f32, height as f32), Env::default());
        rt.frame(0.016);
        let mut buf = vec![0u8; (width * height * 4) as usize];
        let core = rt.core();
        let scene = Scene::new(
            &core.instances,
            &core.text.atlas,
            &core.images,
            (width, height),
            core.clear_color(),
        )
        .srgb_blend(core.srgb_blend());
        CpuPainter::new(1)
            .paint(&scene, &mut Target::new(&mut buf, width, height))
            .expect("CPU paint");

        // `CpuPainter` writes BGRA8; sample the center of each column inside `TERM_PAD`.
        let sample_rgb = |col: usize| {
            let x = (TERM_PAD + col as f32 * cell.w + cell.w * 0.5) as usize;
            let y = (TERM_PAD + cell.h * 0.5) as usize;
            let off = (y * width as usize + x) * 4;
            (buf[off + 2], buf[off + 1], buf[off])
        };

        let (r0, g0, b0) = sample_rgb(0);
        assert!(
            r0 < 20 && g0 < 20 && b0 > 230,
            "col 0 BelowBackground must stay beneath blue cell fill, got ({r0},{g0},{b0})"
        );
        let (r1, g1, b1) = sample_rgb(1);
        assert!(
            r1 < 20 && g1 > 230 && b1 < 20,
            "col 1 virtual placement (BelowText) must draw over blue cell fill, got ({r1},{g1},{b1})"
        );
        let (r2, g2, b2) = sample_rgb(2);
        assert!(
            r2 > 90 && g2 < 20 && b2 > 90,
            "col 2 translucent BelowText red must blend over blue cell fill, got ({r2},{g2},{b2})"
        );
        let (r3, g3, b3) = sample_rgb(3);
        assert!(
            r3 > 220 && g3 > 220 && b3 > 220,
            "col 3 white glyph must draw over BelowText green, got ({r3},{g3},{b3})"
        );
        let (r4, g4, b4) = sample_rgb(4);
        assert!(
            r4 > 230 && g4 > 230 && b4 < 20,
            "col 4 AboveText yellow must draw over white glyph, got ({r4},{g4},{b4})"
        );
    }
}
