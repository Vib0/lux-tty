//! The window: hosts on the left, tabs along the top, the tab's panes below.

use rune::{
    Color, Cursor, Curve, Cx, Easing, El, Icon, PointerButton, PressActivation, TextStyle, Tx, col,
    el, icon, row, text,
};
use rune_kit::{ScrollBar as _, ScrollBarStyle};
use tty_core::{Appearance, NAME};
use tty_lang::{t, tf};

use crate::actions::Action;
use crate::icons;
use crate::keys::MAC;
use crate::layout::Layout;
use crate::look::{BAR, BODY, GAP, HEADING, Look, MEDIUM, SMALL};
use crate::menus::{self, About, menu_under};
use crate::state::{Pane, Run, Tab, Window};
use crate::{arrange, attached, dialogs, mark, palette, pane, sidebar, themes};

/// Room for a name such as `web-staging-01`. Tabs that don't fit go into a second line, and get
/// narrower there before they go out of the window.
const TAB_MIN: f32 = 160.0;
/// Below this, only the tab in use has room for its button.
const TAB_NARROW: f32 = 136.0;
const TAB_LEAST: f32 = 96.0;
/// In a window with hardly any room for tabs.
const TAB_TINY: f32 = 72.0;
const TAB_HEIGHT: f32 = 30.0;
const TAB_GAP: f32 = 3.0;
/// Where a pointer may be on its way to a tab, a file, or the switch in the sidebar.
const FIRST_LINES: f32 = 2.0 * BAR;
pub const TABS: &str = "tabs";
const TAB_MAX: f32 = 260.0;
/// For names that need more than that.
const TAB_LONG: f32 = 440.0;
/// The end of a tab, with its key or the button to close it.
const TAB_END: f32 = 22.0;
/// Between the capsule and the tabs in it.
const INSET: f32 = 2.0;
/// For the button after the tabs, and a place to drag the window by.
const ADD_ROOM: f32 = 28.0 + 24.0 + 2.0 * TAB_GAP;

pub fn view(s: &Window, cx: &mut Cx<Window>) -> El {
    #[cfg(target_os = "linux")]
    s.linux_capture_status(cx.shortcuts_inhibit_status());
    s.sync_capture();
    cx.press_on_return();
    let size = s.settings.interface_scale();
    cx.zoom(size);
    cx.titlebar_height(crate::look::BAR * size);
    let dark = match s.settings.appearance {
        Appearance::System => cx.system_dark(),
        Appearance::Light => false,
        Appearance::Dark => true,
    };
    if dark != s.dark {
        s.link.app.update(move |s, _| s.set_dark(dark));
    }
    // Behind a window that is not in front, Windows paints plain gray in the place of the blur.
    let glass = match MAC {
        true => themes::frame(&s.settings).0 && !cx.system_reduced_transparency(),
        false => cx.window_backdrop().is_active() && cx.window_focused(),
    };
    if glass != s.themes.glass {
        s.link.app.update(move |s, _| s.themes.glass = glass);
    }
    if s.is_background_new() {
        s.link.app.update(|s, _| s.load_background());
    }
    if s.is_theme_new() {
        s.link.app.update(|s, _| s.draw_theme());
    }
    let fonts = rune::text::font_epoch();
    if fonts != s.font_epoch {
        s.link.app.update(move |s, _| s.set_font_epoch(fonts));
    }
    let (l, lists) = (s.look(), s.look_of_lists());
    // A theme can be light while the system is dark.
    cx.caption_color(l.text);
    let caption = cx.chrome_insets();
    // Down at once, but up again only when the pointer has left the first lines: they would slip
    // away from under it.
    let lowered = match caption.top {
        top if top > 0.0 => top,
        _ if cx.is_full_screen() => s.lowered,
        _ => 0.0,
    };
    if lowered != s.lowered {
        s.link.app.update(move |s, _| s.lowered = lowered);
    }
    // Pictures have no window of the system, so room is left for its buttons to be drawn in.
    #[cfg(feature = "demo")]
    let caption = {
        let mut caption = caption;
        if std::env::var_os("LUX_DEMO_BUTTONS").is_some() {
            caption.trailing = 138.0;
        }
        caption
    };
    let waits = s.waits_for_stills();
    let side = (s.settings.sidebar_open).then(|| sidebar::view(s, caption.leading));
    let main = col()
        .key("main")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .child(top_bar(s, lists, caption.leading, caption.trailing))
        .child(
            // Another tab is there at once. Its own panes would fade in and out, one over the other.
            col()
                .key("in-tab")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .instant_changes()
                .children(attached::line(s, lists))
                .child(content(s, l)),
        )
        .children(crate::usage::bar(s, lists));
    // Moved rather than made smaller, or every terminal would change its size.
    let body = row()
        .pin(Some(0.0), Some(lowered), Some(0.0), Some(-lowered))
        .children(side)
        .child(main);
    let mut layer = Vec::new();
    themes::view(s, &mut layer);
    attached::peek(s, &mut layer);
    crate::peek::view(s, &mut layer);
    if !waits {
        menus::view(s, &mut layer);
        palette::view(s, &mut layer);
    }
    layer.extend(crate::visits::card(s, l).or_else(|| crate::outside::card(s, l)));
    if !waits {
        dialogs::view(s, &mut layer);
    }
    layer.extend(s.notice.as_deref().map(|n| notice(l, n)));
    let behind = (MAC && s.themes.glass).then(|| {
        let back = themes::mac_backdrop(l);
        let tint = el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
        [back, tint.fill(l.bg).inert()]
    });
    let window = col().w_full().h_full();
    let window = match behind {
        Some(behind) => window.children(behind),
        None => window.fill(l.bg),
    };
    let window = window.children(crate::background::behind_window(s, l));
    let window = window.child(body);
    let window = match lowered > 0.0 && caption.top <= 0.0 {
        true => window.on_pointer_move_local(move |s: &mut Window, at, _| {
            if at.y > lowered + FIRST_LINES {
                s.lowered = 0.0;
            }
        }),
        false => window,
    };
    // Only the outermost element hears of it.
    rune_kit::root(window, layer)
        .on_window_focus(|s: &mut Window, front, tx| {
            s.note_window_focus(front);
            s.left |= !front;
            if front {
                s.look_at_files(tx);
                s.look_in_sight();
                s.back_to_pane(tx);
            }
        })
        // The click that brings the window back lands after that, and may take the keyboard again.
        .on_any_press(|s: &mut Window, button, _, tx| {
            // The first press since the window was left, unless it is known not to be what brought
            // it back.
            let back = std::mem::take(&mut s.left)
                && tx.press_activation() != Some(PressActivation::Ordinary);
            if button != PointerButton::Primary {
                return;
            }
            // Once the press has moved the keyboard, to see where it went. A press on nothing
            // in particular leaves it nowhere.
            s.link.app.update(move |s: &mut Window, tx| {
                if back || tx.focused().is_none() {
                    s.back_to_pane(tx);
                }
            });
        })
}

pub fn icon_button(l: &Look, key: impl Into<String>, symbol: &'static Icon, help: &str) -> El {
    icon_toggle(l, key, symbol, help, false)
}

/// A button that shows whether it is on.
pub fn icon_toggle(
    l: &Look,
    key: impl Into<String>,
    symbol: &'static Icon,
    help: &str,
    on: bool,
) -> El {
    let over = if on { l.accent } else { l.text };
    let button = icon_inked(
        l,
        key,
        symbol,
        help,
        if on { l.accent } else { l.muted },
        over,
    );
    if on { button.fill(l.active) } else { button }
}

/// How a press shows: it comes and goes over a moment, as long as the switch between hosts and
/// files takes. Only what is seen; the click itself does not wait.
pub fn pressed(line: El, fill: Color) -> El {
    let down = Curve::tween(0.08, Easing::EASE_OUT);
    let up = Curve::tween(0.16, Easing::EASE_OUT);
    line.press_fill(fill).press_motion(down, up)
}

/// A button in a colour of its own, and in another under the pointer.
pub fn icon_inked(
    l: &Look,
    key: impl Into<String>,
    symbol: &'static Icon,
    help: &str,
    ink: rune::Color,
    over: rune::Color,
) -> El {
    let button = el()
        .key(key.into())
        .size(28.0, 28.0)
        .center()
        .radius(7.0)
        .hover_group()
        .hover_fill(l.hover)
        .press_scale(0.94)
        .no_window_drag()
        .role("button")
        .label(help)
        .help(help)
        .child(icon(symbol, 16.0).color(ink).group_color(over));
    pressed(button, l.press)
}

fn top_bar(s: &Window, l: &'static Look, leading: f32, trailing: f32) -> El {
    let show = (!s.settings.sidebar_open).then(|| {
        icon_button(l, "sidebar-show", &icons::PANEL_LEFT, t("Show hosts"))
            .on_press(|s: &mut Window, tx: &mut Tx| s.act(Action::Sidebar, tx))
    });
    let left = if s.settings.sidebar_open {
        GAP
    } else {
        leading + 8.0
    };
    let roots = s.roots();
    let count = roots.len();
    let faces = roots
        .iter()
        .filter_map(|t| Some(tab_need(s, t, s.face(t)?)));
    let longest = faces.fold(0.0, f32::max);
    let (line, width) = tab_line(count, s.tab_room - 2.0 * INSET, longest);
    let shown = s.tab().map(|t| s.root_of(t.id));
    let shown = roots.iter().position(|t| Some(t.id) == shown);
    let make = |(at, tab): (usize, &Tab)| tab_view(s, l, tab, width, at);
    let mut first: Vec<El> = roots.into_iter().enumerate().map(make).collect();
    let rest = first.split_off(line.min(first.len()));
    let mark = shown.map(|at| {
        let (line_at, at) = if at < line { (0, at) } else { (1, at - line) };
        let x = INSET + at as f32 * (width + TAB_GAP);
        let y = INSET + line_at as f32 * (TAB_HEIGHT + TAB_GAP);
        glider(l, "tab-mark", width, TAB_HEIGHT - 2.0 * INSET).absolute(x, y)
    });
    let line_of =
        |tabs: Vec<El>, from: usize| in_capsule(l, tabs, shown.and_then(|at| at.checked_sub(from)));
    let more = match rest.is_empty() {
        true => 0.0,
        false => TAB_HEIGHT + TAB_GAP,
    };
    let second = (more > 0.0).then(|| line_of(rest, line).key("tabs-below"));
    let first = line_of(first, 0).key("tabs-first");
    // What is beside the tabs stays in the first line.
    let bar = |inner: El| row().h(BAR).items_center().child(inner);
    let help = s.hint(t("New terminal…"), Action::NewTerminal);
    let add = icon_button(l, "tab-add", &icons::ADD, &help)
        .on_press(|_: &mut Window, tx: &mut Tx| menu_under(tx, "tab-add", About::New))
        .on_secondary_press(|_: &mut Window, _, tx| menu_under(tx, "tab-add", About::New));
    let add = add.radius(14.0).fill(l.hover).border(1.0, l.line);
    row()
        .key("top")
        .w_full()
        .fill(l.edge)
        .h(BAR + more)
        .pl(left)
        .pr(trailing + 8.0)
        .gap(TAB_GAP)
        .window_drag()
        .children(show.map(bar))
        .child(
            row()
                .key("tab-room")
                .grow(1.0)
                .flex_basis(0.0)
                .min_w(0.0)
                .gap(TAB_GAP)
                .on_layout_tx(|s: &mut Window, [_, _, width, _], tx| {
                    s.tab_room = width - ADD_ROOM;
                    if let Some(tab) = s.tab() {
                        attached::scroll_to(s, tab.id, tx);
                    }
                })
                .child(
                    row()
                        .key(TABS)
                        .role("tablist")
                        .min_w(0.0)
                        .shrink()
                        .h(BAR + more)
                        .child(
                            col().pt((BAR - TAB_HEIGHT) / 2.0).child(
                                col()
                                    .gap(TAB_GAP)
                                    .children(mark)
                                    .child(first)
                                    .children(second),
                            ),
                        )
                        .scroll_x()
                        .scroll_edge_fade(if width < TAB_NARROW { 8.0 } else { 24.0 })
                        // A plain wheel goes along the tabs, as there is nothing above or below them.
                        .on_wheel(|_: &mut Window, event, tx| {
                            if event.dy == 0.0 {
                                return false;
                            }
                            tx.scroll_by_f64(TABS, Some(-f64::from(event.dy)), None);
                            true
                        })
                        // In the room below the tabs, and only if there are more than fit.
                        .scroll_bar_styled(
                            ScrollBarStyle::from_kit(&l.kit)
                                .horizontal()
                                .always_visible()
                                .width(3.0)
                                .hover_width(5.0)
                                .track_inset(TAB_HEIGHT / 2.0)
                                .thumb(l.text.alpha(0.35))
                                .thumb_hover(l.text.alpha(0.6)),
                        ),
                )
                .child(arrange::end_of_tabs(
                    row().grow(1.0).min_w(28.0).h_full().child(bar(add)),
                )),
        )
        // Its room stays free, or the tabs would change their lines with the tab in use.
        .children((s.switch_width() > 0.0).then(|| {
            let switch = row().w_full().justify_end();
            bar(switch.children(crate::together::switch(s, l))).w(s.switch_width())
        }))
        .child(bar(icon_button(
            l,
            "search",
            &icons::SEARCH,
            &s.hint(t("Search hosts and commands"), Action::Palette),
        )
        .on_press(|s: &mut Window, tx: &mut Tx| {
            s.act(Action::Palette, tx)
        })))
        .child(bar(icon_button(
            l,
            "settings",
            &icons::SETTINGS,
            &s.hint(t("Settings"), Action::Settings),
        )
        .on_press(|s: &mut Window, tx: &mut Tx| {
            s.act(Action::Settings, tx)
        })))
}

/// How many tabs go into the first line, and how wide each may be. The first line is filled before
/// there is a second, and both get longer than the window only when both are full. Where not even
/// two fit side by side, there is one line, with room for the tab in use. `longest` is what the
/// longest name needs, which gets more than the usual width if there is room.
fn tab_line(tabs: usize, room: f32, longest: f32) -> (usize, f32) {
    let fit = ((room + TAB_GAP) / (TAB_MIN + TAB_GAP)).floor().max(1.0) as usize;
    // Before the first layout.
    if room <= 0.0 {
        return (tabs.max(1), TAB_MIN);
    }
    if tabs > fit && room < 2.0 * TAB_LEAST + TAB_GAP {
        return (tabs, room.floor().clamp(TAB_TINY, TAB_MIN));
    }
    let line = match tabs {
        _ if tabs <= fit => tabs.max(1),
        _ => fit.max(tabs.div_ceil(2)),
    };
    let width = ((room + TAB_GAP) / line as f32 - TAB_GAP).floor();
    let least = if tabs <= fit { TAB_TINY } else { TAB_LEAST };
    (line, width.clamp(least, longest.clamp(TAB_MAX, TAB_LONG)))
}

/// How wide a tab has to be for its whole name, with the same room on both sides of it.
fn tab_need(s: &Window, tab: &Tab, pane: &Pane) -> f32 {
    let name = rune::text::advance(pane.name(), MEDIUM).ceil();
    let files = match attached::has_badge(s, tab) {
        true => 30.0,
        false => 0.0,
    };
    name + 2.0 * (8.0 + TAB_END + 6.0) + files
}

pub fn tab_key(id: u64) -> String {
    format!("tab-{id}")
}

/// How many sessions share a tab. Files do not count.
fn sessions(s: &Window, tab: &Tab) -> usize {
    let panes = tab.layout.panes();
    let panes = panes.iter().filter_map(|id| s.panes.get(id));
    panes.filter(|p| p.editor.is_none()).count()
}

/// The dot of a tab: news, trouble, or the tag of its host. With several sessions, their number.
fn tab_mark(s: &Window, l: &Look, tab: &Tab, pane: &Pane, on: bool) -> El {
    let count = sessions(s, tab);
    let panes = tab.layout.panes();
    let mut panes = panes.iter().filter_map(|id| s.panes.get(id));
    let lost = panes.any(|p| p.is_lost() || matches!(p.run, Run::Failed { .. }));
    if count > 1 {
        let [quiet, chosen, news, trouble] = l.counts;
        let look = match on {
            _ if tab.bell || pane.is_unsaved() => news,
            _ if lost => trouble,
            true => chosen,
            false => quiet,
        };
        let number = text(count.to_string()).font(TextStyle::new(12.0, 700.0));
        return row()
            .key("sessions")
            .h(18.0)
            .min_w(18.0)
            .px(4.0)
            .center()
            .radius(9.0)
            .fill(look.fill)
            .role("status")
            .label(tf!("{count} sessions", count))
            .child(number.color(look.ink));
    }
    let ink = match (&pane.run, s.tag_of(pane)) {
        _ if tab.bell || pane.is_unsaved() => l.accent,
        (Run::Failed { .. }, _) => l.prod,
        _ if pane.is_lost() => l.prod,
        (Run::Ended(_), _) => l.faint.alpha(0.4),
        (_, Some(tag)) if !tag.production => l.tag(tag.color),
        (Run::Live, _) if tab.news && !on => l.text,
        (Run::Live, _) => l.faint,
        _ => l.faint.alpha(0.4),
    };
    el().size(6.0, 6.0).radius(3.0).fill(ink)
}

fn close_tab(s: &mut Window, id: u64, tx: &mut Tx) {
    if let Some(at) = s.tab_at(id) {
        s.close_tab(at, tx);
    }
}

fn close_button(l: &Look, id: u64, rest: f32) -> El {
    el().key("close")
        .size(18.0, 18.0)
        .center()
        .radius(5.0)
        .hover_fill(l.active)
        .role("button")
        .label(t("Close tab"))
        .group_opacity(rest, 1.0)
        .child(icon(&icons::CLOSE, 12.0).color(l.muted))
        .on_press(move |s: &mut Window, tx: &mut Tx| close_tab(s, id, tx))
}

/// What every tab along the top does.
fn tab_base(id: u64, on: bool, height: f32) -> El {
    row()
        .key(tab_key(id))
        .role("tab")
        .a11y_selected(on)
        .h(height)
        .items_center()
        .no_window_drag()
        .hover_group()
        .on_press(move |s: &mut Window, tx: &mut Tx| s.press_root(id, tx))
        .on_secondary_press(move |s: &mut Window, at, _| s.open_menu(About::Tab(id), at))
        .on_middle_press(move |s: &mut Window, tx: &mut Tx| close_tab(s, id, tx))
}

/// A line of tabs in one rounded frame. `shown` is where the tab in use is in it.
fn in_capsule(l: &Look, tabs: Vec<El>, shown: Option<usize>) -> El {
    if tabs.is_empty() {
        return row();
    }
    // Beside the tab in use there is an edge already.
    let between = |at: usize| {
        let plain = shown.is_none_or(|shown| at != shown && at != shown + 1);
        let line = el().w(1.0).h(14.0);
        if plain { line.fill(l.active) } else { line }
    };
    let tabs = tabs.into_iter().enumerate();
    let parts = tabs.flat_map(|(at, tab)| [(at > 0).then(|| between(at)), Some(tab)]);
    row()
        .h(TAB_HEIGHT)
        .px(INSET)
        .gap((TAB_GAP - 1.0) / 2.0)
        .items_center()
        .radius(TAB_HEIGHT / 2.0)
        .fill(l.hover)
        .border(1.0, l.line)
        .children(parts.flatten())
}

/// What is behind the chosen part of a capsule. It glides to the next one on its own, so that
/// nothing waits for it, and jumps there where the system asks for less motion.
pub fn glider(l: &Look, key: &str, width: f32, height: f32) -> El {
    el().key(key)
        .size(width, height)
        .radius(height / 2.0)
        .fill(l.text.alpha(0.13))
        .border(1.0, l.active)
        .inert()
        .frame_motion(Curve::tween(0.16, Easing::EASE_OUT))
}

/// A tab in a capsule: its name in the middle, and at its end the key for it, which gives way to
/// the button to close it.
fn tab_view(s: &Window, l: &'static Look, tab: &Tab, width: f32, at: usize) -> El {
    let id = tab.id;
    let on = s.tab().is_some_and(|t| s.root_of(t.id) == id);
    let Some(pane) = s.face(tab) else {
        return el();
    };
    let keys = (MAC && at < 9).then(|| {
        let ink = if on { l.muted } else { l.faint };
        el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .center()
            .inert()
            .group_opacity(1.0, 0.0)
            .child(text(format!("⌘{}", at + 1)).font(SMALL).color(ink))
    });
    let rest = if on && !MAC { 0.7 } else { 0.0 };
    // Its room goes to the name. Only the tab in use can be closed with the button then.
    let narrow = width < TAB_NARROW;
    // A long name takes the room that would keep it in the middle.
    let tight = narrow || width < tab_need(s, tab, pane);
    let end = el()
        .size(if tight { 18.0 } else { TAB_END }, 18.0)
        .center()
        .children(keys)
        .child(close_button(l, id, rest));
    let height = TAB_HEIGHT - 2.0 * INSET;
    let base = tab_base(id, on, height)
        .w(width)
        .min_w(width)
        .px(if tight { 6.0 } else { 8.0 })
        .gap(if tight { 4.0 } else { 6.0 })
        .radius(height / 2.0)
        // As wide as the end, so that the name is in the middle.
        .child(
            row()
                .min_w(if tight { 6.0 } else { TAB_END })
                .child(tab_mark(s, l, tab, pane, on)),
        )
        .child(
            row().grow(1.0).min_w(0.0).justify_center().child(
                text(pane.name())
                    .font(MEDIUM)
                    .color(if on || tab.news { l.text } else { l.muted })
                    .truncate()
                    .min_w(0.0),
            ),
        )
        .children(attached::badge(s, l, tab))
        .children((on || !narrow).then_some(end));
    let base = if on { base } else { base.hover_fill(l.hover) };
    let base = attached::with_peek(base, s, id, help(s, tab, pane));
    arrange::by_tab(base, s, l, id)
}

/// The whole name of a tab, or the names of all its sessions.
fn help(s: &Window, tab: &Tab, pane: &Pane) -> String {
    if sessions(s, tab) < 2 {
        return pane.tab_help();
    }
    let panes = tab.layout.panes();
    let names = panes.iter().filter_map(|id| Some(s.panes.get(id)?.name()));
    names.collect::<Vec<_>>().join(" · ")
}

fn content(s: &Window, l: &'static Look) -> El {
    let left = if s.settings.sidebar_open { 0.0 } else { GAP };
    let area = row().w_full().grow(1.0).min_h(0.0).pl(left).pr(GAP).pb(GAP);
    // The room around the panes, as see-through as the bars beside it.
    let fill = s.look_of_lists().edge;
    let strip = || el().fill(fill).inert();
    let all = Some(0.0);
    let area = area
        .child(strip().pin(None, all, all, all).w(GAP))
        .child(strip().pin(all, None, Some(GAP), all).h(GAP))
        .children((left > 0.0).then(|| strip().pin(all, all, None, Some(GAP)).w(GAP)));
    match s.tab() {
        // Keyed by tab, so switching swaps panes instead of moving them.
        Some(tab) => area.child(
            row()
                .key(format!("panes-{}", tab.id))
                .grow(1.0)
                .min_w(0.0)
                .h_full()
                // Ctrl and the wheel, over terminals and the editor alike.
                .on_magnify(|s: &mut Window, event, _| s.zoom(event))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .h_full()
                        .children(crate::together::bar(s, l))
                        .child(arrange::over_panes(
                            crate::background::measured(
                                s,
                                row().w_full().grow(1.0).min_h(0.0).child(panes(
                                    s,
                                    l,
                                    &tab.layout,
                                    Vec::new(),
                                    s.background.room,
                                    [0.0; 4],
                                )),
                            ),
                            s,
                            l,
                        )),
                ),
        ),
        None => area.child(start(s)),
    }
}

/// `room` is the size of these panes, and `beyond` how far the others go on past them.
fn panes(
    s: &Window,
    l: &'static Look,
    layout: &Layout,
    path: Vec<bool>,
    room: [f32; 2],
    beyond: [f32; 4],
) -> El {
    let split = match layout {
        Layout::Pane(id) => return pane::view(s, l, *id, beyond),
        Layout::Split(split) => split,
    };
    let step = |second| path.iter().copied().chain([second]).collect::<Vec<_>>();
    let [first, second] = &split.parts;
    let (rooms, beyonds) = shares(split.across, split.ratio, room, beyond);
    let name: String = path.iter().map(|p| if *p { '1' } else { '0' }).collect();
    let part = |share: f32, inner: El| {
        let part = row()
            .flex_basis(0.0)
            .grow(share)
            .min_w(0.0)
            .min_h(0.0)
            .child(inner);
        if split.across {
            part.h_full()
        } else {
            part.w_full()
        }
    };
    let (across, key) = (split.across, format!("split-{name}"));
    let (whole, at) = (key.clone(), path.clone());
    let edge = el()
        .key("edge")
        .cursor(if across {
            Cursor::ResizeColumn
        } else {
            Cursor::ResizeRow
        })
        .on_drag(move |_: &mut Window, drag, tx| {
            let [x, y] = drag.window_point();
            let path = at.clone();
            tx.read_layout(whole.clone(), move |s: &mut Window, place, tx| {
                let Some([left, top, w, h]) = place else {
                    return;
                };
                let ratio = if across {
                    (x - left) / w
                } else {
                    (y - top) / h
                };
                let active = s.active;
                let split = s
                    .tabs
                    .get_mut(active)
                    .and_then(|t| t.layout.split_at(&path));
                if let Some(split) = split {
                    split.ratio = ratio.clamp(0.1, 0.9);
                    tx.instant();
                }
            });
        });
    let edge = edge.fill(s.look_of_lists().edge);
    let edge = if across {
        edge.w(GAP).h_full()
    } else {
        edge.h(GAP).w_full()
    };
    let base = if across { row() } else { col() };
    base.key(key)
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .w_full()
        .h_full()
        .child(part(
            split.ratio,
            panes(s, l, first, step(false), rooms[0], beyonds[0]),
        ))
        .child(edge)
        .child(part(
            1.0 - split.ratio,
            panes(s, l, second, step(true), rooms[1], beyonds[1]),
        ))
}

/// The sizes of both parts of a split, and how far the panes go on past each.
fn shares(
    across: bool,
    ratio: f32,
    room: [f32; 2],
    beyond: [f32; 4],
) -> ([[f32; 2]; 2], [[f32; 4]; 2]) {
    let axis = usize::from(!across);
    let first = ((room[axis] - GAP) * ratio).max(0.0);
    let second = (room[axis] - GAP - first).max(0.0);
    let (mut rooms, mut beyonds) = ([room; 2], [beyond; 2]);
    (rooms[0][axis], rooms[1][axis]) = (first, second);
    beyonds[0][axis + 2] += GAP + second;
    beyonds[1][axis] += first + GAP;
    (rooms, beyonds)
}

/// What shows while no tab is open.
fn start(s: &Window) -> El {
    let l = s.look_of_terminals();
    let image = crate::background::behind_terminal(s, l, [0.0; 4]);
    let line = |action: Action, symbol: &'static Icon| {
        row()
            .key(action.name())
            .w_full()
            .h(36.0)
            .px(10.0)
            .gap(11.0)
            .items_center()
            .radius(8.0)
            .hover_fill(l.hover)
            .role("button")
            .child(icon(symbol, 16.0).color(l.muted))
            .child(text(action.name()).font(BODY).color(l.text).grow(1.0))
            .child(text(s.shortcut(action)).font(SMALL).color(l.faint))
            .on_press(move |s: &mut Window, tx: &mut Tx| s.act(action, tx))
    };
    col()
        .key("start")
        .w_full()
        .h_full()
        .center()
        .radius(crate::look::RADIUS)
        .fill(if image.is_some() {
            l.pane.alpha(0.0)
        } else {
            l.pane
        })
        .children(image)
        .border(1.0, l.line)
        .children(pane::outside_corners(s))
        .child(
            col()
                .w(320.0)
                .child(
                    row()
                        .pl(10.0)
                        .pb(16.0)
                        .gap(10.0)
                        .items_center()
                        .child(mark::view(l, 26.0, s.is_untouched()))
                        .child(text(NAME).font(HEADING).color(l.text)),
                )
                .child(line(Action::NewTerminal, &icons::TERMINAL))
                .child(line(Action::NewHost, &icons::SERVER))
                .child(line(Action::Import, &icons::IMPORT))
                .child(line(Action::Palette, &icons::SEARCH))
                .child(line(Action::Hotkeys, &icons::KEYBOARD)),
        )
}

fn notice(l: &Look, words: &str) -> El {
    row()
        .key("notice")
        .pin(Some(0.0), None, Some(0.0), Some(22.0))
        .justify_center()
        .child(
            row()
                .max_w(560.0)
                .px(14.0)
                .py(9.0)
                .radius(9.0)
                .fill(l.text)
                .shadow(6.0, 20.0, rune::Color::BLACK.alpha(0.3))
                .role("status")
                .child(text(words).font(BODY).color(l.card).max_w(532.0).wrap())
                .on_press(|s: &mut Window| s.notice = None),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_fill_two_lines_before_they_leave_the_window() {
        let room = 5.0 * TAB_MIN + 4.0 * TAB_GAP + 50.0;
        assert_eq!(tab_line(0, room, 0.0), (1, TAB_MAX));
        assert_eq!(tab_line(4, room, 0.0), (4, 213.0));
        assert_eq!(tab_line(5, room, 0.0), (5, TAB_MIN + 10.0));
        assert_eq!(tab_line(6, room, 0.0), (5, TAB_MIN + 10.0));
        assert_eq!(tab_line(10, room, 0.0), (5, TAB_MIN + 10.0));
        assert_eq!(tab_line(11, room, 0.0), (6, 141.0));
        assert_eq!(tab_line(12, room, 0.0), (6, 141.0));
        // Long names get more, but no more than there is.
        assert_eq!(tab_line(1, room, 300.0), (1, 300.0));
        assert_eq!(tab_line(1, room, 900.0), (1, TAB_LONG));
        assert_eq!(tab_line(4, room, 300.0), (4, 213.0));
        // Before the first layout, and in a window without room.
        assert_eq!(tab_line(3, 0.0, 0.0), (3, TAB_MIN));
        assert_eq!(tab_line(2, 20.0, 0.0), (2, TAB_TINY));
        // Two lines while two fit side by side, and one where the tab in use fills what there is.
        assert_eq!(tab_line(3, 210.0, 0.0), (2, 103.0));
        assert_eq!(tab_line(3, 90.0, 0.0), (3, 90.0));
        assert_eq!(tab_line(1, 90.0, 0.0), (1, 90.0));
    }

    #[test]
    fn an_image_goes_across_all_panes() {
        // One on the left, and two on the right, one over the other.
        let whole = [1000.0, 600.0];
        let (rooms, beyonds) = shares(true, 0.4, whole, [0.0; 4]);
        let (right, below) = shares(false, 0.25, rooms[1], beyonds[1]);
        let panes = [
            (rooms[0], beyonds[0]),
            (right[0], below[0]),
            (right[1], below[1]),
        ];
        for ([w, h], [left, up, on, down]) in panes {
            assert!((left + w + on - whole[0]).abs() < 0.01);
            assert!((up + h + down - whole[1]).abs() < 0.01);
        }
        assert_eq!(beyonds[0][..2], [0.0; 2]);
        assert_eq!(below[1][0], rooms[0][0] + GAP);
        assert_eq!(below[1][1], right[0][1] + GAP);
    }
}
