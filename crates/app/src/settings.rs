//! The settings dialog, one function for each page.

use tty_lang::{t, t_in, tf};

use rune::{
    Cursor, Curve, Easing, El, Icon, Key, KeyEvent, ScrollSpec, Tx, col, el, icon, row, text,
    text_input,
};
use rune_kit::{ScrollBar as _, SegmentedControl, Switch};
use tty_core::{Appearance, EditorKeys, Glass, Grays};

use crate::actions::Action;
use crate::dialogs::Dialog;
use crate::icons;
use crate::keys::MAC;
use crate::look::{BODY, Look, RADIUS, SMALL, STRONG, Under};
use crate::state::{Window, field};
use crate::view::{icon_button, pressed};

/// What the settings are sorted into.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    Look,
    Terminal,
    Sessions,
    Hosts,
    Files,
    App,
    /// Only there in expert mode.
    Expert,
}

impl Page {
    pub const ALL: [Page; 7] = [
        Page::Look,
        Page::Terminal,
        Page::Sessions,
        Page::Hosts,
        Page::Files,
        Page::App,
        Page::Expert,
    ];

    fn shown(expert: bool) -> impl Iterator<Item = Page> {
        let all = Page::ALL.into_iter();
        all.filter(move |page| expert || *page != Page::Expert)
    }

    fn name(self) -> &'static str {
        match self {
            Page::Look => t("Display"),
            Page::Terminal => t("Terminal"),
            Page::Sessions => t("Sessions"),
            Page::Hosts => t("Hosts"),
            Page::Files => t("Files"),
            Page::App => t("General"),
            Page::Expert => t("Expert"),
        }
    }

    fn icon(self) -> &'static Icon {
        match self {
            Page::Look => &icons::MONITOR,
            Page::Terminal => &icons::TERMINAL,
            Page::Sessions => &icons::WINDOW,
            Page::Hosts => &icons::SERVER,
            Page::Files => &icons::FILES,
            Page::App => &icons::SETTINGS,
            Page::Expert => &icons::CIRCLE_ALERT,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Page::Look => "settings-look",
            Page::Terminal => "settings-terminal",
            Page::Sessions => "settings-sessions",
            Page::Hosts => "settings-hosts",
            Page::Files => "settings-files",
            Page::App => "settings-app",
            Page::Expert => "settings-expert",
        }
    }
}

/// One setting, or the start of a card.
pub struct Line {
    /// What the search looks through.
    words: String,
    what: What,
}

enum What {
    Setting(El),
    /// A new card starts, with this over it unless it is empty.
    Head(&'static str),
}

impl Line {
    pub fn new(l: &Look, label: &str, about: &str, control: El) -> Line {
        let line = crate::dialogs::setting(l, label, about, control);
        Line::plain(format!("{label} {about}"), line)
    }

    /// One that looks unlike the others, found by `words`.
    pub fn plain(words: String, line: El) -> Line {
        Line {
            words,
            what: What::Setting(line),
        }
    }

    /// More to find it by, such as what can be chosen.
    pub fn also(mut self, words: &[&str]) -> Line {
        for word in words {
            self.words.push(' ');
            self.words.push_str(word);
        }
        self
    }

    fn head(name: &'static str) -> Line {
        Line {
            words: String::new(),
            what: What::Head(name),
        }
    }
}

/// How wide the content of the dialog is where there is room, and below what the pages lose their names.
pub const WIDTH: f32 = 728.0;
const NARROW: f32 = 600.0;
const HEIGHT: f32 = 556.0;
const SIDE: f32 = 168.0;
const PAGE: f32 = 30.0;
const PAGE_GAP: f32 = 2.0;

fn lines(s: &Window, l: &'static Look, page: Page) -> Vec<Line> {
    match page {
        Page::Look => look_page(s, l),
        Page::Terminal => terminal_page(s, l),
        Page::Sessions => sessions_page(s, l),
        Page::Hosts => hosts_page(s, l),
        Page::Files => files_page(s, l),
        Page::App => app_page(s, l),
        Page::Expert => expert_page(s, l),
    }
}

/// Each run of settings on a card, with a fine line between them, as in the hosts list.
fn cards(l: &'static Look, lines: Vec<Line>) -> Vec<El> {
    let mut groups: Vec<(&str, Vec<El>)> = vec![("", Vec::new())];
    for line in lines {
        match line.what {
            What::Head(name) => groups.push((name, Vec::new())),
            What::Setting(line) => {
                if let Some((_, rows)) = groups.last_mut() {
                    rows.push(line);
                }
            }
        }
    }
    groups.retain(|(_, rows)| !rows.is_empty());
    let card = |(name, rows): (&str, Vec<El>)| {
        let rows = rows.into_iter().enumerate().flat_map(|(at, row)| {
            let line = (at > 0).then(|| el().w_full().h(1.0).fill(l.line));
            [line, Some(col().w_full().py(4.0).child(row))]
        });
        let head =
            (!name.is_empty()).then(|| col().px(4.0).child(text(name).font(SMALL).color(l.muted)));
        let card = col()
            .w_full()
            .px(14.0)
            .py(2.0)
            .radius(RADIUS)
            .fill(l.text.alpha(0.035))
            .border(1.0, l.line)
            .children(rows.flatten());
        col().w_full().gap(6.0).children(head).child(card)
    };
    groups.into_iter().map(card).collect()
}

/// Whether every word of the search is somewhere in `words`.
fn fits(wanted: &str, words: &str) -> bool {
    let words = words.to_lowercase();
    wanted.split_whitespace().all(|part| words.contains(part))
}

/// The settings of all pages that fit the search, under the names of their pages.
fn found(s: &Window, l: &'static Look) -> Vec<Line> {
    let wanted = s.settings_find.text.to_lowercase();
    let mut found = Vec::new();
    for page in Page::shown(s.settings.expert) {
        let mut head = "";
        found.push(Line::head(page.name()));
        for line in lines(s, l, page) {
            match line.what {
                What::Head(name) => head = name,
                What::Setting(_) => {
                    if fits(&wanted, &format!("{} {head} {}", page.name(), line.words)) {
                        found.push(line);
                    }
                }
            }
        }
    }
    found
}

impl Window {
    pub fn open_settings(&mut self, tx: &mut Tx) {
        self.settings_find = field("");
        self.show(Dialog::Settings, tx);
    }

    fn searches_settings(&self) -> bool {
        !self.settings_find.text.trim().is_empty()
    }

    fn show_page(&mut self, page: Page, tx: &mut Tx) {
        self.settings_page = page;
        self.end_settings_search(tx);
    }

    /// A field with a new text has to be given the keyboard again.
    fn end_settings_search(&mut self, tx: &mut Tx) {
        if !self.settings_find.text.is_empty() {
            self.settings_find = field("");
            tx.focus(self.first(), false);
        }
    }

    /// Up and down turn to another page, and Escape ends the search before it closes the dialog.
    fn settings_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        let at = self.settings_page as usize;
        let to = match event.key {
            Key::Escape if !self.settings_find.text.is_empty() => {
                self.end_settings_search(tx);
                return true;
            }
            Key::Down if !self.searches_settings() => at + 1,
            Key::Up if !self.searches_settings() => at.saturating_sub(1),
            _ => return false,
        };
        if let Some(page) = Page::shown(self.settings.expert).nth(to) {
            self.show_page(page, tx);
        }
        true
    }
}

fn search(s: &Window, l: &Look) -> El {
    row()
        .w_full()
        .h(30.0)
        .px(10.0)
        .gap(7.0)
        .items_center()
        .radius(15.0)
        .fill(l.hover)
        .child(icon(&icons::SEARCH, 14.0).color(l.faint))
        .child(
            text_input(&s.settings_find, BODY)
                .key(s.first())
                .label(t("Search settings"))
                .placeholder(t("Search"), l.faint)
                .color(l.text)
                .caret_color(l.accent)
                .grow(1.0)
                .min_w(0.0)
                .on_edit(|s: &mut Window| &mut s.settings_find)
                .on_key_preview(Window::settings_key),
        )
}

/// The pages below each other, only their icons where there is no room for more.
fn pages(s: &Window, l: &Look, narrow: bool) -> El {
    let shown = (!s.searches_settings()).then_some(s.settings_page);
    // With little width there is often little height too.
    let gap = if narrow { 1.0 } else { PAGE_GAP };
    let mark = shown.map(|page| {
        el().key("settings-mark")
            .pin(
                Some(0.0),
                Some(page as usize as f32 * (PAGE + gap)),
                Some(0.0),
                None,
            )
            .h(PAGE)
            .radius(8.0)
            .fill(l.active)
            .inert()
            .frame_motion(Curve::tween(0.16, Easing::EASE_OUT))
    });
    let page = |page: Page| {
        let on = shown == Some(page);
        let ink = if on { l.text } else { l.muted };
        let line = row()
            .key(page.key())
            .w_full()
            .h(PAGE)
            .px(10.0)
            .gap(9.0)
            .items_center()
            .radius(8.0)
            .role("tab")
            .a11y_selected(on)
            .label(page.name())
            .child(icon(page.icon(), 15.0).color(if on { l.accent } else { l.muted }))
            .children((!narrow).then(|| {
                let font = if on { STRONG } else { BODY };
                text(page.name()).font(font).color(ink).truncate()
            }))
            .on_press(move |s: &mut Window, tx: &mut Tx| s.show_page(page, tx));
        let line = if on { line } else { line.hover_fill(l.hover) };
        let line = if narrow { line.help(page.name()) } else { line };
        pressed(line, l.press)
    };
    col()
        .w(if narrow { 35.0 } else { SIDE })
        .gap(gap)
        .role("tablist")
        .label(t("Kinds of settings"))
        .children(mark)
        .children(Page::shown(s.settings.expert).map(page))
        .on_key(Window::settings_key)
}

pub fn view(s: &Window, l: &'static Look, layer: &mut Vec<El>) {
    let searches = s.searches_settings();
    let narrow = s.settings_room < NARROW;
    let shown = match searches {
        true => cards(l, found(s, l)),
        false => cards(l, lines(s, l, s.settings_page)),
    };
    let none = shown.is_empty().then(|| {
        let none = text(t("No matching setting")).font(BODY).color(l.muted);
        col().key("settings-none").px(4.0).pt(6.0).child(none)
    });
    // Each page stays where it was scrolled to.
    let key = match searches {
        true => "settings-found".to_owned(),
        false => format!("{}-list", s.settings_page.key()),
    };
    let list = col()
        .key(key)
        .grow(1.0)
        .shrink()
        .flex_basis(0.0)
        .min_w(0.0)
        .h_full()
        .gap(16.0)
        .children(shown)
        .children(none)
        .scroll(ScrollSpec::default())
        .scroll_bar(&l.kit);
    let side = pages(s, l, narrow);
    let split = |side: El| {
        row()
            .w_full()
            .grow(1.0)
            .shrink()
            .flex_basis(0.0)
            .min_h(0.0)
            .gap(20.0)
            .child(side)
            .child(list)
    };
    let body = col().w_full().grow(1.0).shrink().min_h(0.0).gap(12.0);
    let body = match narrow {
        true => body.child(search(s, l)).child(split(side)),
        false => {
            let side = col().gap(10.0).w(SIDE).child(search(s, l)).child(side);
            body.child(split(side))
        }
    };
    let body = body
        .key("settings-room")
        .on_layout(|s: &mut Window, [_, _, width, _]| s.settings_room = width);
    s.frame(t("Settings"), WIDTH + 32.0, Window::close_dialog)
        .height(HEIGHT)
        .child(body)
        .build(&l.kit, layer);
}

/// Colours and the background.
fn look_page(s: &Window, l: &'static Look) -> Vec<Line> {
    let line = |label: &str, about: &str, control: El| Line::new(l, label, about, control);
    let looks = [Appearance::System, Appearance::Light, Appearance::Dark];
    let look_at = looks.iter().position(|a| *a == s.settings.appearance);
    let appearance = SegmentedControl::new(&[t("System"), t("Light"), t("Dark")], look_at)
        .label(t("Mode"))
        .fit()
        .on_pick(move |s: &mut Window, at, tx| s.set_appearance(looks[at], tx))
        .build(&l.kit);
    let theme = theme_choice(s, l);
    let at = Grays::ALL.iter().position(|g| *g == s.settings.grays);
    let grays = crate::look::is_default(s.theme()).then(|| {
        SegmentedControl::new(&[t("Neutral"), t("Green"), t("Cool"), t("Warm")], at)
            .label(t("Tone"))
            .fit()
            .on_pick(move |s: &mut Window, at, _| s.set_grays(Grays::ALL[at]))
            .build(&l.kit)
    });
    let glass_needs = match crate::themes::can_show_through() {
        true => "",
        false => t("Needs DirectX 12 graphics"),
    };
    let glasses = [Glass::Off, Glass::Light, Glass::Strong];
    let glass_at = glasses.iter().position(|g| *g == s.settings.glass);
    let glass = SegmentedControl::new(
        &[t("Off"), t_in("strength", "Light"), t("Strong")],
        glass_at,
    )
    .label(t("Transparency"))
    .fit()
    .on_pick(move |s: &mut Window, at, tx| s.set_glass(glasses[at], tx))
    .build(&l.kit);
    let colors = switch(
        l,
        s.settings.colored_icons,
        t("Coloured system icons"),
        |s| {
            s.settings.colored_icons = !s.settings.colored_icons;
        },
    );
    let mut rows: Vec<Line> = vec![
        Line::head(t("Theme")),
        line(t("Mode"), "", appearance).also(&[t("Light"), t("Dark")]),
        line(t("Theme"), "", theme),
        line(t("Accent colour"), "", crate::themes::accents(s, l)),
    ];
    rows.extend(grays.map(|grays| line(t("Tone"), "", grays)));
    rows.push(Line::head(t("Window")));
    rows.push(line(t("Interface size"), "", interface_size(s, l)));
    rows.push(line(t("Transparency"), glass_needs, glass));
    rows.push(line(t("Coloured system icons"), "", colors));
    rows.push(Line::head(t("Background")));
    rows.extend(crate::background::settings(s, l));
    rows
}

fn theme_choice(s: &Window, l: &Look) -> El {
    let theme = row()
        .key("theme")
        .h(28.0)
        .px(6.0)
        .gap(8.0)
        .items_center()
        .radius(14.0)
        .fill(l.hover)
        .hover_fill(l.active)
        .role("button")
        .label(t("Choose a theme"))
        .child(crate::themes::sample(l, s.theme()))
        .child(
            text(s.theme().name.as_str())
                .font(BODY)
                .color(l.text)
                .truncate()
                .max_w(180.0),
        )
        .child(icon(&icons::CHEVRON_RIGHT, 13.0).color(l.muted))
        .on_press(|s: &mut Window, tx: &mut Tx| s.act(Action::Theme, tx));
    let edit = icon_button(l, "theme-edit", &icons::PENCIL, t("Edit theme"))
        .on_press(|s: &mut Window, tx: &mut Tx| s.act(Action::EditTheme, tx));
    row().gap(4.0).items_center().child(edit).child(theme)
}

/// The font, what is kept, and copying.
fn terminal_page(s: &Window, l: &'static Look) -> Vec<Line> {
    let line = |label: &str, about: &str, control: El| Line::new(l, label, about, control);
    let size = font_size(s, l);
    let font = font_choice(s, l);
    let sizes = [8, 24, 100, 500];
    let size_at = sizes.iter().position(|m| *m == s.settings.scrollback);
    let scrollback = SegmentedControl::new(&["8 MB", "24 MB", "100 MB", "500 MB"], size_at)
        .label(t("Scrollback"))
        .fit()
        .on_pick(move |s: &mut Window, at, _| {
            s.settings.scrollback = sizes[at];
            s.save_settings();
        })
        .build(&l.kit);
    let copies = switch(l, s.settings.copy_on_select, t("Select to copy"), |s| {
        s.settings.copy_on_select = !s.settings.copy_on_select;
    });
    let asks = switch(
        l,
        s.settings.confirm_multiline_paste,
        t("Confirm multi-line paste"),
        |s| {
            s.settings.confirm_multiline_paste = !s.settings.confirm_multiline_paste;
        },
    );
    let right = switch(
        l,
        s.settings.right_click_pastes,
        t("Right click to copy and paste"),
        |s| s.settings.right_click_pastes = !s.settings.right_click_pastes,
    );
    let plain = switch(l, s.settings.plain_copy, t("Force Ctrl+C copy"), |s| {
        s.settings.plain_copy = !s.settings.plain_copy;
    });
    let mut rows: Vec<Line> = vec![
        Line::head(t("Text")),
        line(t("Font"), "", font),
        line(t("Font size"), "", size),
        line(t("Scrollback"), t("Memory per new terminal"), scrollback),
        Line::head(t("Clipboard")),
        line(t("Select to copy"), "", copies),
        line(t("Confirm multi-line paste"), "", asks),
        line(
            t("Right click to copy and paste"),
            t("Overrides program mouse input. Shift+right click opens the menu"),
            right,
        ),
    ];
    rows.extend((!MAC).then(|| line(t("Force Ctrl+C copy"), t("And Ctrl+V paste"), plain)));
    rows
}

fn font_size(s: &Window, l: &Look) -> El {
    let shown = format!("{:.0}", s.settings.font_size);
    stepper(l, ["smaller", "larger"], shown, |s, by| {
        s.set_font_size(s.settings.font_size + f32::from(by));
    })
}

fn interface_size(s: &Window, l: &Look) -> El {
    let shown = format!("{:.0} %", s.settings.interface_scale() * 100.0);
    stepper(
        l,
        ["interface-smaller", "interface-larger"],
        shown,
        |s, by| {
            let now = (s.settings.interface_scale() * 10.0).round() as i16;
            s.settings.interface_size = (now + i16::from(by)).clamp(8, 15) as u16 * 10;
            s.save_settings();
        },
    )
}

/// Two buttons, for less and more, with what is set between them.
fn stepper(
    l: &Look,
    [less, more]: [&'static str; 2],
    shown: String,
    change: fn(&mut Window, i8),
) -> El {
    let step = |key: &'static str, label: &str, by: i8| {
        el().key(key)
            .size(26.0, 26.0)
            .center()
            .radius(13.0)
            .fill(l.hover)
            .hover_fill(l.active)
            .role("button")
            .label(if by > 0 { t("Larger") } else { t("Smaller") })
            .child(text(label).font(STRONG).color(l.text))
            .on_press(move |s: &mut Window| change(s, by))
    };
    row()
        .gap(8.0)
        .items_center()
        .child(step(less, "−", -1))
        .child(text(shown).font(BODY).color(l.text).min_w(22.0).center())
        .child(step(more, "+", 1))
}

fn font_choice(s: &Window, l: &Look) -> El {
    row()
        .key("font")
        .h(28.0)
        .px(10.0)
        .gap(6.0)
        .items_center()
        .radius(14.0)
        .fill(l.hover)
        .hover_fill(l.active)
        .role("button")
        .label(t("Terminal font"))
        .child(
            text(s.font())
                .font(BODY)
                .color(l.text)
                .truncate()
                .max_w(240.0),
        )
        .child(icon(&icons::CHEVRON_RIGHT, 13.0).color(l.muted))
        .on_press(|s: &mut Window, tx: &mut Tx| s.act(Action::Font, tx))
}

/// Tabs, logs and the local shell.
fn sessions_page(s: &Window, l: &'static Look) -> Vec<Line> {
    let line = |label: &str, about: &str, control: El| Line::new(l, label, about, control);
    let again = switch(l, s.settings.reconnect, t("Reconnect automatically"), |s| {
        s.settings.reconnect = !s.settings.reconnect;
    });
    let reopen = switch(l, s.settings.reopen, t("Restore tabs at start"), |s| {
        s.settings.reopen = !s.settings.reopen;
        s.remember_tabs();
    });
    let logs = switch(l, s.settings.log_sessions, t("Session logging"), |s| {
        s.settings.log_sessions = !s.settings.log_sessions;
    });
    let logs_go = match crate::sessions::logs() {
        Some(folder) => tf!("Plain text, in {folder}", folder = folder.display()),
        None => String::new(),
    };
    let shells = shell_list(s, l);
    let names = s.shells.iter().map(|shell| shell.name.as_str());
    let names = names.collect::<Vec<_>>().join(" ");
    vec![
        line(t("Reconnect automatically"), "", again),
        line(t("Restore tabs at start"), "", reopen),
        line(t("Session logging"), &logs_go, logs),
        Line::head(t("Default shell")),
        Line::plain(names, shells),
    ]
}

/// The shells of this computer, with the one in use.
fn shell_list(s: &Window, l: &'static Look) -> El {
    let used = s.default_shell().map(|shell| shell.name);
    col().w_full().gap(1.0).children(
        s.shells
            .iter()
            .filter(|sh| sh.saved.is_none())
            .map(|shell| {
                let on = used.as_ref() == Some(&shell.name);
                let name = shell.name.clone();
                let mark = crate::shells::symbol(shell);
                let plain = if on { l.accent } else { l.faint };
                row()
                    .key(format!("use-{name}"))
                    .w_full()
                    .h(28.0)
                    .px(8.0)
                    .gap(9.0)
                    .items_center()
                    .radius(6.0)
                    .hover_fill(l.hover)
                    .cursor(Cursor::Default)
                    .role("radio")
                    .checked(on)
                    .child(icon(mark, 14.0).color(crate::logos::ink(s, mark, Under::Card, plain)))
                    .child(
                        text(name.as_str())
                            .font(BODY)
                            .color(if on { l.text } else { l.muted })
                            .grow(1.0),
                    )
                    .children(on.then(|| text(t("In use")).font(SMALL).color(l.accent)))
                    .on_press(move |s: &mut Window| {
                        s.settings.shell.clone_from(&name);
                        s.save_settings();
                    })
            }),
    )
}

/// Production hosts and what is asked of hosts.
fn hosts_page(s: &Window, l: &'static Look) -> Vec<Line> {
    let line = |label: &str, about: &str, control: El| Line::new(l, label, about, control);
    let frames = switch(l, s.settings.frame_prod, t("Production frame"), |s| {
        s.settings.frame_prod = !s.settings.frame_prod
    });
    let sure = switch(
        l,
        s.settings.confirm_prod,
        t("Confirm closing on production hosts"),
        |s| s.settings.confirm_prod = !s.settings.confirm_prod,
    );
    let checks = switch(l, s.settings.check_hosts, t("Reachability check"), |s| {
        s.settings.check_hosts = !s.settings.check_hosts;
        s.check_hosts();
    });
    let looks = switch(
        l,
        s.settings.look_for_guests,
        t("Detect containers and VMs"),
        |s| {
            s.settings.look_for_guests = !s.settings.look_for_guests;
            s.settle_visits();
        },
    );
    let new_hosts = switch(
        l,
        s.settings.look_at_new_hosts,
        t("Detect when a host is added"),
        |s| {
            s.settings.look_at_new_hosts = !s.settings.look_at_new_hosts;
            s.settle_visits();
        },
    );
    let usage = switch(l, s.settings.show_usage, t("Monitoring"), |s| {
        s.toggle_usage();
    });
    let tags = pill(l, t("Edit…")).on_press(Window::show_tags);
    let mut rows = vec![
        Line::head(t("Production")),
        line(t("Production frame"), "", frames),
        line(t("Confirm closing on production hosts"), "", sure),
        Line::head(t("Hosts list")),
        line(t("Tags"), "", tags),
        line(t("Monitoring"), "", usage),
        line(t("Reachability check"), t("Open folders, at start"), checks),
        Line::head(t("Containers and VMs")),
        line(t("Detect containers and VMs"), "", looks),
    ];
    if s.settings.look_for_guests {
        rows.push(line(t("Detect when a host is added"), "", new_hosts));
    }
    rows
}

/// Files and the editor.
fn files_page(s: &Window, l: &'static Look) -> Vec<Line> {
    let line = |label: &str, about: &str, control: El| Line::new(l, label, about, control);
    let after = switch(
        l,
        s.settings.files_after_connect,
        t("Show files on connect"),
        |s| s.settings.files_after_connect = !s.settings.files_after_connect,
    );
    let follow = switch(
        l,
        s.settings.files_follow,
        t("Files follow terminal folder"),
        |s| {
            s.settings.files_follow = !s.settings.files_follow;
        },
    );
    let sudo = switch(
        l,
        s.settings.files_follow_sudo,
        t("Files follow sudo"),
        |s| {
            s.settings.files_follow_sudo = !s.settings.files_follow_sudo;
            s.settle_sudo();
        },
    );
    let old_files = switch(l, s.settings.leave_backups, t("Keep .bak on save"), |s| {
        s.settings.leave_backups = !s.settings.leave_backups;
    });
    let kinds = [EditorKeys::Normal, EditorKeys::Vim, EditorKeys::Nano];
    let kind = kinds.iter().position(|k| *k == s.settings.editor_keys);
    let keys = SegmentedControl::new(&[t("Normal"), "Vim", "nano"], kind)
        .label(t("Editor keys"))
        .fit()
        .on_pick(move |s: &mut Window, at, _| {
            s.settings.editor_keys = kinds[at];
            s.save_settings();
        })
        .build(&l.kit);
    let mut lines = vec![
        line(t("Show files on connect"), "", after),
        line(t("Files follow terminal folder"), "", follow),
        line(
            t("Files follow sudo"),
            t("Opens files as root while the shell is root"),
            sudo,
        ),
        Line::head(t("Editor")),
        crate::outside::setting(s, l),
    ];
    if !s.settings.external_editor.is_empty() {
        let label = t("External editor only in context menu");
        let in_menu = switch(l, s.settings.external_editor_in_menu, label, |s| {
            s.settings.external_editor_in_menu = !s.settings.external_editor_in_menu;
        });
        lines.push(line(label, "", in_menu));
    }
    lines.extend([
        line(t("Editor keys"), "", keys).also(&["Vim", "nano"]),
        line(t("Keep .bak on save"), "", old_files),
    ]);
    lines
}

/// What can do harm. Each of these asks before it is turned on, does nothing outside of expert mode
/// and goes off with it, see `Settings::set_expert`.
fn expert_page(s: &Window, l: &'static Look) -> Vec<Line> {
    let auto = Switch::new(s.settings.auto_upload)
        .label(t("Auto-upload"))
        .hide_label()
        .on_toggle_tx(|s: &mut Window, tx: &mut Tx| {
            if !s.settings.auto_upload {
                // Back to here after the answer.
                s.later.push_front(Dialog::Settings);
                return s.show(Dialog::auto_upload(), tx);
            }
            s.settings.auto_upload = false;
            s.save_settings();
        })
        .build(&l.kit);
    let auto = auto.key("auto-upload");
    let about = t("Uploads every save of the external editor");
    vec![Line::new(l, t("Auto-upload"), about, auto)]
}

/// Language, the safe, hotkeys, backups and updates.
fn app_page(s: &Window, l: &'static Look) -> Vec<Line> {
    let line = |label: &str, about: &str, control: El| Line::new(l, label, about, control);
    let news = switch(
        l,
        s.settings.look_for_updates,
        t("Look for updates every day"),
        |s| s.settings.look_for_updates = !s.settings.look_for_updates,
    );
    let minutes = [5, 15, 60];
    let lock_at = minutes.iter().position(|m| *m == s.settings.lock_after);
    let locks = SegmentedControl::new(&[t("5 min"), t("15 min"), t("1 hour")], lock_at)
        .label(t("Auto-lock password safe"))
        .fit()
        .on_pick(move |s: &mut Window, at, _| {
            s.settings.lock_after = minutes[at];
            s.save_settings();
        })
        .build(&l.kit);
    let ask_master = switch(
        l,
        s.settings.ask_master,
        t("Master password at every start"),
        |s| {
            s.settings.ask_master = !s.settings.ask_master;
            s.settle_memory();
        },
    );
    let act = |label: &str, action: Action| {
        pill(l, label).on_press(move |s: &mut Window, tx: &mut Tx| s.act(action, tx))
    };
    let hotkeys = pill(l, t("Edit…")).on_press(Window::show_hotkeys);
    let setup = row()
        .gap(8.0)
        .child(act(t("Import…"), Action::Import))
        .child(act(t("Export…"), Action::ExportSetup));
    let updates = crate::update::setting(s, l).map(|button| {
        let news = line(t("Look for updates every day"), t("Checks GitHub"), news);
        [line(t("Updates"), &crate::update::about(), button), news]
    });
    let mut rows: Vec<Line> = crate::language::rows(s, l).into_iter().flatten().collect();
    rows.push(Line::head(t("Password safe")));
    rows.push(line(t("Master password at every start"), "", ask_master));
    if s.settings.ask_master {
        rows.push(line(t("Auto-lock password safe"), "", locks));
    }
    rows.push(Line::head(""));
    rows.push(line(t("Hotkeys"), "", hotkeys));
    rows.push(line(t("Backup"), "", setup).also(&[t("Import…"), t("Export…")]));
    rows.push(Line::head(""));
    rows.extend(updates.into_iter().flatten());
    let notes = row()
        .key("release-notes")
        .h(28.0)
        .px(12.0)
        .gap(7.0)
        .items_center()
        .radius(14.0)
        .fill(l.hover)
        .hover_fill(l.active)
        .role("button")
        .label(t("Release notes"))
        .child(icon(&icons::GITHUB, 13.0).color(l.muted))
        .child(text(t("Open")).font(BODY).color(l.text))
        .on_press(Window::show_news);
    let words = [t("What's new"), "GitHub"];
    rows.push(line(t("Release notes"), "", notes).also(&words));
    let expert = switch(l, s.settings.expert, t("Expert mode"), |s| {
        s.settings.set_expert(!s.settings.expert);
        // It may have been found in the search while its page is open.
        s.settings_page = Page::App;
    });
    let about = t(
        "Expert mode settings can break things if you use them wrong. Only enable if you understand what you are doing.",
    );
    rows.push(Line::head(""));
    rows.push(line(t("Expert mode"), about, expert));
    rows
}

fn switch(l: &Look, on: bool, label: &str, set: fn(&mut Window)) -> El {
    Switch::new(on)
        .label(label)
        .hide_label()
        .on_toggle(move |s: &mut Window| {
            set(s);
            s.save_settings();
        })
        .build(&l.kit)
}

fn pill(l: &Look, label: &str) -> El {
    row()
        .key(label)
        .h(28.0)
        .px(12.0)
        .items_center()
        .radius(14.0)
        .fill(l.hover)
        .hover_fill(l.active)
        .role("button")
        .child(text(label).font(BODY).color(l.text))
}
