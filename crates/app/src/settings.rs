//! The settings dialog, one function for each page.

use tty_lang::{t, t_in, tf};

use rune::{Cursor, El, Tx, col, el, icon, row, text};
use rune_kit::{SegmentedControl, Switch};
use tty_core::{Appearance, EditorKeys, Glass, Grays};

use crate::actions::Action;
use crate::dialogs::setting;
use crate::icons;
use crate::keys::MAC;
use crate::look::{BODY, Look, SMALL, STRONG, Under};
use crate::state::Window;
use crate::view::icon_button;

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
}

impl Page {
    pub const ALL: [Page; 6] = [
        Page::Look,
        Page::Terminal,
        Page::Sessions,
        Page::Hosts,
        Page::Files,
        Page::App,
    ];

    fn name(self) -> &'static str {
        match self {
            Page::Look => t("Display"),
            Page::Terminal => t("Terminal"),
            Page::Sessions => t("Sessions"),
            Page::Hosts => t("Hosts"),
            Page::Files => t("Files"),
            Page::App => t("General"),
        }
    }
}

/// Room for the longest page.
const PAGE_HEIGHT: f32 = 354.0;

pub fn view(s: &Window, l: &'static Look, layer: &mut Vec<El>) {
    let rows = match s.settings_page {
        Page::Look => look_page(s, l),
        Page::Terminal => terminal_page(s, l),
        Page::Sessions => sessions_page(s, l),
        Page::Hosts => hosts_page(s, l),
        Page::Files => files_page(s, l),
        Page::App => app_page(s, l),
    };
    let at = Page::ALL.iter().position(|p| *p == s.settings_page);
    let pages = SegmentedControl::new(&Page::ALL.map(Page::name), at)
        .key("settings-pages")
        .label(t("Kinds of settings"))
        .as_tabs()
        .width(None)
        .on_pick(|s: &mut Window, at, _| s.settings_page = Page::ALL[at])
        .build(&l.kit);
    // A fine line between them, as in the hosts list.
    let rows = rows.into_iter().enumerate().flat_map(|(at, row)| {
        let line = (at > 0).then(|| el().w_full().h(1.0).fill(l.line));
        [line, Some(row)]
    });
    let body = col()
        .w_full()
        .gap(14.0)
        .child(pages)
        // As tall for every page, so that nothing moves when turning to another.
        .child(
            col()
                .w_full()
                .min_h(PAGE_HEIGHT)
                .gap(8.0)
                .children(rows.flatten()),
        );
    s.frame(t("Settings"), 540.0, Window::close_dialog)
        .body_scrollable(true)
        .child(body)
        .build(&l.kit, layer);
}

/// Colours and the background.
fn look_page(s: &Window, l: &'static Look) -> Vec<El> {
    let line = |label: &str, about: &str, control: El| setting(l, label, about, control);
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
    let mut rows: Vec<El> = vec![
        line(t("Mode"), "", appearance),
        line(t("Interface size"), "", interface_size(s, l)),
        line(t("Theme"), "", theme),
        line(t("Accent colour"), "", crate::themes::accents(s, l)),
    ];
    rows.extend(grays.map(|grays| line(t("Tone"), "", grays)));
    rows.push(line(t("Transparency"), glass_needs, glass));
    rows.push(line(t("Coloured system icons"), "", colors));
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
fn terminal_page(s: &Window, l: &'static Look) -> Vec<El> {
    let line = |label: &str, about: &str, control: El| setting(l, label, about, control);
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
    let zmodem = switch(
        l,
        s.settings.zmodem_enabled,
        t("ZMODEM/XMODEM/YMODEM file transfer"),
        |s| {
            s.settings.zmodem_enabled = !s.settings.zmodem_enabled;
            s.update_zmodem_options();
        },
    );
    let timeouts = [30u64, 60, 120, 300];
    let timeout_at = timeouts
        .iter()
        .position(|t| *t == s.settings.zmodem_idle_timeout_secs);
    let timeout = SegmentedControl::new(&["30 s", "1 min", "2 min", "5 min"], timeout_at)
        .label(t("Transfer idle timeout"))
        .fit()
        .on_pick(move |s: &mut Window, at, _| {
            s.settings.zmodem_idle_timeout_secs = timeouts[at];
            s.update_zmodem_options();
            s.save_settings();
        })
        .build(&l.kit);
    let mut rows: Vec<El> = vec![
        line(t("Font"), "", font),
        line(t("Font size"), "", size),
        line(t("Scrollback"), t("Memory per new terminal"), scrollback),
        line(t("Select to copy"), "", copies),
        line(t("Confirm multi-line paste"), "", asks),
        line(
            t("Right click to copy and paste"),
            t("Overrides program mouse input. Shift+right click opens the menu"),
            right,
        ),
        line(t("ZMODEM/XMODEM/YMODEM file transfer"), "", zmodem),
        setting(l, t("Transfer idle timeout"), "", timeout)
            .help(t("Stop waiting after this long without protocol progress")),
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
fn sessions_page(s: &Window, l: &'static Look) -> Vec<El> {
    let line = |label: &str, about: &str, control: El| setting(l, label, about, control);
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
    vec![
        line(t("Reconnect automatically"), "", again),
        line(t("Restore tabs at start"), "", reopen),
        line(t("Session logging"), &logs_go, logs),
        col()
            .w_full()
            .pt(6.0)
            .gap(4.0)
            .child(text(t("Default shell")).font(STRONG).color(l.text))
            .child(shells),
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
fn hosts_page(s: &Window, l: &'static Look) -> Vec<El> {
    let line = |label: &str, about: &str, control: El| setting(l, label, about, control);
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
        line(t("Production frame"), "", frames),
        line(t("Confirm closing on production hosts"), "", sure),
        line(t("Tags"), "", tags),
        line(t("Monitoring"), "", usage),
        line(t("Reachability check"), t("Open folders, at start"), checks),
        line(t("Detect containers and VMs"), "", looks),
    ];
    if s.settings.look_for_guests {
        rows.push(line(t("Detect when a host is added"), "", new_hosts));
    }
    rows
}

/// Files and the editor.
fn files_page(s: &Window, l: &'static Look) -> Vec<El> {
    let line = |label: &str, about: &str, control: El| setting(l, label, about, control);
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
    vec![
        line(t("Show files on connect"), "", after),
        line(t("Files follow terminal folder"), "", follow),
        line(
            t("Files follow sudo"),
            t("Opens files as root while the shell is root"),
            sudo,
        ),
        line(t("Editor keys"), "", keys),
        line(t("Keep .bak on save"), "", old_files),
    ]
}

/// Language, the safe, hotkeys, backups and updates.
fn app_page(s: &Window, l: &'static Look) -> Vec<El> {
    let line = |label: &str, about: &str, control: El| setting(l, label, about, control);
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
        let news = line(
            t("Look for updates every day"),
            t("Asks GitHub. Nothing is installed until you say so."),
            news,
        );
        [line(t("Updates"), &crate::update::about(), button), news]
    });
    let mut rows: Vec<El> = Vec::new();
    rows.extend(crate::language::rows(s, l).into_iter().flatten());
    rows.push(line(t("Master password at every start"), "", ask_master));
    if s.settings.ask_master {
        rows.push(line(t("Auto-lock password safe"), "", locks));
    }
    rows.push(line(t("Hotkeys"), "", hotkeys));
    rows.push(line(t("Backup"), "", setup));
    rows.extend(updates.into_iter().flatten());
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
