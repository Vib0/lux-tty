//! One field that finds hosts and commands, a font for the terminal, or a folder to move to.

use rune::{
    El, Icon, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, el, icon, row, text, text_input,
};
use rune_kit::ScrollBar as _;
use tty_core::{Host, HostId, Theme};
use tty_lang::{later, t, tf};

use crate::actions::Action;
use crate::guests::GuestId;
use crate::icons;
use crate::look::{BODY, Look, SMALL, TINY, Under};
use crate::picks::Batch;
use crate::state::{Pane, Tab, Window, field};

pub const FIELD: &str = "palette-field";
const ROW: f32 = 34.0;
const MOST_HOSTS: usize = 40;
const TOP: &str = later("Top level");

#[derive(Clone, Debug, PartialEq)]
enum Lists {
    Everything,
    Fonts,
    Themes,
    /// Commands that were kept, to type one again.
    Commands,
    /// Folders to move these to.
    Folders(Batch),
}

pub struct Palette {
    lists: Lists,
    pub query: TextEdit,
    at: usize,
}

impl Default for Palette {
    fn default() -> Self {
        Palette {
            lists: Lists::Everything,
            query: field(""),
            at: 0,
        }
    }
}

impl Palette {
    pub fn folders(batch: Batch) -> Palette {
        Palette {
            lists: Lists::Folders(batch),
            ..Palette::default()
        }
    }

    pub fn commands() -> Palette {
        Palette {
            lists: Lists::Commands,
            ..Palette::default()
        }
    }

    pub fn fonts() -> Palette {
        Palette {
            lists: Lists::Fonts,
            ..Palette::default()
        }
    }

    /// The themes, with the one at `at` marked.
    pub fn themes(at: usize) -> Palette {
        Palette {
            lists: Lists::Themes,
            at,
            ..Palette::default()
        }
    }

    /// The marked theme. The window shows it while the list is open.
    pub fn marked_theme<'a>(&self, s: &'a Window) -> Option<&'a Theme> {
        let themes = themes(s, self);
        themes.get(self.at).or(themes.last()).copied()
    }
}

/// Something the palette can do.
#[derive(Clone, Debug, PartialEq)]
enum Item {
    Host(HostId),
    /// A tab that is open, by its number.
    Tab(u64),
    Guest(GuestId),
    /// An address that is not in the list.
    Address(Box<Host>),
    Command(Action),
    Font(String),
    /// A kept command.
    Typed(String),
    /// One to keep.
    Keep(String),
    Folder(String),
    /// One that is not there yet.
    NewFolder(String),
    Theme(String),
}

/// Whether a name has every word of the query.
fn fits(palette: &Palette, name: &str) -> bool {
    let (name, query) = (name.to_lowercase(), palette.query.text.to_lowercase());
    query.split_whitespace().all(|word| name.contains(word))
}

fn tab_name<'a>(s: &'a Window, tab: &Tab) -> &'a str {
    s.panes.get(&tab.focus).map_or("", Pane::name)
}

fn themes<'a>(s: &'a Window, palette: &Palette) -> Vec<&'a Theme> {
    if palette.lists != Lists::Themes {
        return Vec::new();
    }
    let all = s.themes.all.iter();
    all.filter(|t| fits(palette, &t.name)).collect()
}

fn items(s: &Window, palette: &Palette) -> Vec<Item> {
    let query = palette.query.text.as_str();
    let fits = |name: &str| fits(palette, name);
    match &palette.lists {
        Lists::Everything => {}
        Lists::Fonts => {
            let names = s.fonts.iter().filter(|name| fits(name));
            return names.cloned().map(Item::Font).collect();
        }
        Lists::Commands => {
            let kept = s.settings.commands.iter();
            let kept = kept.filter(|c| fits(c)).cloned().map(Item::Typed);
            let mut out: Vec<Item> = kept.collect();
            let new = query.trim();
            if !new.is_empty() && s.settings.commands.iter().all(|c| c != new) {
                out.push(Item::Keep(new.to_owned()));
            }
            return out;
        }
        Lists::Themes => {
            let themes = themes(s, palette).into_iter();
            return themes.map(|t| Item::Theme(t.name.clone())).collect();
        }
        Lists::Folders(_) => {
            let top = (fits(TOP) || fits(t(TOP))).then(|| Item::Folder(String::new()));
            let folders = s.library.folders().filter(|path| fits(path));
            let folders = folders.map(|path| Item::Folder(path.to_owned()));
            let mut out: Vec<Item> = top.into_iter().chain(folders).collect();
            let name = query.trim().trim_matches('/');
            if !name.is_empty() && s.library.folders().all(|path| path != name) {
                out.push(Item::NewFolder(name.to_owned()));
            }
            return out;
        }
    }
    let hosts = s
        .library
        .search(query)
        .into_iter()
        .take(MOST_HOSTS)
        .map(|h| Item::Host(h.id));
    let mut out: Vec<Item> = hosts.collect();
    let guests = s.guests_with(query).into_iter().take(MOST_HOSTS);
    out.extend(guests.map(|(h, g)| Item::Guest(GuestId::new(h.id, g))));
    let known = !out.is_empty();
    let tabs = s.tabs.iter().filter(|t| fits(tab_name(s, t)));
    out.extend(tabs.map(|t| Item::Tab(t.id)));
    let shells = s.shells.iter().enumerate();
    let shells = shells
        .filter(|(_, sh)| fits(&format!("terminal {} {}", t("Terminal"), sh.name)))
        .map(|(i, _)| Action::Shell(i));
    let desktop = s.focused_pane().is_some_and(Pane::is_desktop);
    let listed = Action::LISTED
        .iter()
        .copied()
        .filter(|a| fits(a.name()) || fits(a.english()));
    let listed = listed.filter(|a| desktop || *a != Action::SendDelete);
    out.extend(listed.chain(shells).map(Item::Command));
    let looks_like_address = query.contains(['.', '@', ':']) || out.is_empty();
    if !known
        && looks_like_address
        && let Some(host) = Host::parse_target(query)
    {
        out.insert(0, Item::Address(Box::new(host)));
    }
    out
}

impl Window {
    pub fn close_palette(&mut self, tx: &mut Tx) {
        self.palette = None;
        self.refocus(tx);
    }

    /// Asks for a folder to put what is selected in.
    pub fn ask_move(&mut self, tx: &mut Tx) {
        let batch = self.sidebar.picks.batch();
        if batch.len() > 0 {
            self.palette = Some(Palette::folders(batch));
            tx.focus_when_shown(FIELD, false);
        }
    }

    fn pick(&mut self, item: Item, tx: &mut Tx) {
        let lists = self.palette.as_ref().map(|p| p.lists.clone());
        self.close_palette(tx);
        match item {
            Item::Host(id) => self.open_host(id, tx),
            Item::Guest(id) => self.open_guest(&id, tx),
            Item::Address(host) => self.open(*host, tx),
            Item::Command(action) => self.act(action, tx),
            Item::Tab(id) => {
                if let Some(at) = self.tabs.iter().position(|t| t.id == id) {
                    self.show_tab(at, tx);
                }
            }
            Item::Font(name) => self.set_font(&name, tx),
            Item::Typed(command) => self.type_command(&command),
            Item::Keep(command) => {
                let keys = self.shortcut(Action::Commands);
                self.say(match keys.is_empty() {
                    true => t("Saved").to_owned(),
                    false => tf!("Saved. {keys} inserts it", keys),
                });
                self.settings.commands.push(command);
                self.save_settings();
            }
            Item::Folder(path) | Item::NewFolder(path) => {
                if let Some(Lists::Folders(batch)) = lists {
                    self.move_batch(&batch, &path, tx);
                }
            }
            Item::Theme(name) => self.choose_theme(&name, tx),
        }
    }

    /// Puts a kept command where the typing goes. Enter is left to the user.
    pub fn type_command(&mut self, command: &str) {
        let Some(id) = self.focused() else {
            return self.say(t("No open terminal"));
        };
        for id in self.send_into(id) {
            if let Some(session) = self.panes.get(&id).and_then(|p| p.session.as_ref()) {
                session.paste(command.to_owned(), true);
            }
        }
    }

    fn palette_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        let Some(palette) = &self.palette else {
            return false;
        };
        let items = items(self, palette);
        let last = items.len().saturating_sub(1);
        let at = palette.at.min(last);
        let to = match event.key {
            Key::Down => (at + 1).min(last),
            Key::Up => at.saturating_sub(1),
            Key::PageDown => (at + 8).min(last),
            Key::PageUp => at.saturating_sub(8),
            Key::Enter => {
                if let Some(item) = items.get(at) {
                    self.pick(item.clone(), tx);
                }
                return true;
            }
            Key::Escape => {
                self.close_palette(tx);
                return true;
            }
            Key::Delete if palette.query.text.is_empty() => {
                if let Some(Item::Typed(command)) = items.get(at) {
                    self.settings.commands.retain(|c| c != command);
                    self.save_settings();
                }
                return true;
            }
            _ => {
                // The best match for what is about to be typed is the first.
                if matches!(event.key, Key::Text(_) | Key::Backspace)
                    && let Some(palette) = &mut self.palette
                {
                    palette.at = 0;
                }
                return false;
            }
        };
        if let Some(palette) = &mut self.palette {
            palette.at = to;
        }
        tx.scroll_into_view(format!("item-{to}"));
        true
    }
}

pub fn view(s: &Window, layer: &mut Vec<El>) {
    let Some(palette) = &s.palette else { return };
    let l = s.look();
    let items = items(s, palette);
    let at = palette.at.min(items.len().saturating_sub(1));
    let rows = items
        .iter()
        .enumerate()
        .map(|(i, item)| line(s, l, i, item, i == at));
    let (label, hint) = match &palette.lists {
        Lists::Fonts => (t("Search fonts"), t("Search terminal fonts").into()),
        Lists::Themes => (t("Search themes"), t("Search themes").into()),
        Lists::Commands => (t("Saved commands"), t("Search or add a command").into()),
        Lists::Folders(batch) => {
            let hint = tf!(
                "Move {what} to folder (new or existing)",
                what = batch.describe()
            );
            (t("Search folders"), hint)
        }
        Lists::Everything => {
            let hint = t("Host, tab, command or address");
            (t("Search hosts and commands"), hint.into())
        }
    };
    let none = if palette.lists == Lists::Fonts && s.fonts.is_empty() {
        t("Loading fonts…")
    } else if palette.lists == Lists::Commands {
        t("No saved commands. Type one and press Enter.")
    } else {
        t("No results")
    };
    let list = if items.is_empty() {
        col()
            .w_full()
            .px(16.0)
            .py(14.0)
            .child(text(none).font(BODY).color(l.muted))
    } else {
        col().w_full().padding(6.0).children(rows)
    };
    let input = row()
        .w_full()
        .h(46.0)
        .px(15.0)
        .gap(11.0)
        .items_center()
        .border_sides([0.0, 0.0, 1.0, 0.0], l.line)
        .child(icon(&icons::SEARCH, 16.0).color(l.faint))
        .child(
            text_input(&palette.query, rune::TextStyle::new(15.0, 400.0))
                .key(FIELD)
                .label(label)
                .placeholder(hint, l.faint)
                .color(l.text)
                .caret_color(l.accent)
                .grow(1.0)
                .min_w(0.0)
                .on_edit_opt(|s: &mut Window| s.palette.as_mut().map(|p| &mut p.query))
                .on_key_preview(Window::palette_key),
        );
    let tall = (items.len().max(1) as f32 * ROW + 12.0).min(380.0);
    let card = col()
        .key("palette")
        .w(560.0)
        .max_w_frac(0.92)
        .radius(12.0)
        .fill(l.kit.c.layer_01)
        .border(1.0, l.text.alpha(0.12))
        .shadow(14.0, 44.0, rune::Color::BLACK.alpha(0.35))
        .clip_rounded(12.0)
        .role("dialog")
        .label(t("Search"))
        // A press in the card is not one beside it.
        .on_press(|_: &mut Window| {})
        .child(input)
        .child(
            col()
                .key("found")
                .w_full()
                .h(tall)
                .child(list)
                .scroll(ScrollSpec::default())
                .scroll_bar(&l.kit),
        );
    layer.push(
        col()
            .key("palette-back")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .items_center()
            .pt(88.0)
            .on_press(|s: &mut Window, tx: &mut Tx| s.close_palette(tx))
            .child(card),
    );
}

fn line(s: &Window, l: &'static Look, i: usize, item: &Item, on: bool) -> El {
    let (symbol, name, about, tag): (&'static Icon, String, String, _) = match item {
        Item::Host(id) => {
            let Some(host) = s.library.host(*id) else {
                return el();
            };
            let symbol = crate::sidebar::symbol(s, host);
            let about = match host.folder.as_str() {
                "" if host.protocol == tty_core::Protocol::Serial => crate::serial::about(host),
                "" => host.target(),
                folder => folder.replace('/', " / "),
            };
            (
                symbol,
                host.title().to_owned(),
                about,
                s.library.tag_of(host),
            )
        }
        Item::Guest(id) => {
            let (Some(host), Some(guest)) = (s.library.host(id.host), s.guest(id)) else {
                return el();
            };
            let symbol = crate::guests::symbol(guest);
            let about = tf!("on {host}", host = host.title());
            (symbol, guest.name.clone(), about, s.library.tag_of(host))
        }
        Item::Tab(id) => {
            let at = s.tabs.iter().position(|t| t.id == *id);
            let name = at.map_or("", |at| tab_name(s, &s.tabs[at]));
            let about = tf!("Open tab {at}", at = at.map_or(0, |at| at + 1));
            (&icons::TERMINAL, name.to_owned(), about, None)
        }
        Item::Address(host) => (
            &icons::TERMINAL,
            tf!("Connect to {target}", target = host.target()),
            String::new(),
            None,
        ),
        Item::Command(Action::Shell(at)) => {
            let shell = s.shells.get(*at);
            let name = shell.map_or("", |shell| &shell.name);
            (
                shell.map_or(&icons::TERMINAL, crate::shells::symbol),
                tf!("New terminal: {name}", name),
                String::new(),
                None,
            )
        }
        Item::Font(name) => {
            let about = match name.as_str() {
                used if used == s.font() => t("In use"),
                name if crate::fonts::is_nerd(name) => "Nerd Font",
                crate::fonts::BUILT_IN => t("Built in"),
                _ => "",
            };
            (&icons::TERMINAL, name.clone(), about.to_owned(), None)
        }
        Item::Typed(command) => {
            let about = if on {
                t("Enter: insert, Delete: remove")
            } else {
                ""
            };
            (&icons::KEYBOARD, command.clone(), about.to_owned(), None)
        }
        Item::Keep(command) => (
            &icons::ADD,
            tf!("Save: {command}", command),
            String::new(),
            None,
        ),
        Item::Folder(path) => {
            let (above, name) = path.rsplit_once('/').unwrap_or(("", path));
            let name = if name.is_empty() { t(TOP) } else { name };
            let above = above.replace('/', " / ");
            (&icons::FOLDER, name.to_owned(), above, None)
        }
        Item::NewFolder(path) => {
            let name = tf!("New folder: {path}", path = path.replace('/', " / "));
            (&icons::FOLDER_PLUS, name, String::new(), None)
        }
        Item::Theme(name) => {
            let about = if *name == s.chosen_theme().name {
                t("In use")
            } else if s.is_own_theme(name) {
                t("Yours")
            } else {
                ""
            };
            (&icons::TERMINAL, name.clone(), about.to_owned(), None)
        }
        Item::Command(action) => (
            &icons::CHEVRON_RIGHT,
            action.name().to_owned(),
            s.shortcut(*action),
            None,
        ),
    };
    let theme = match item {
        Item::Theme(name) => s.themes.all.iter().find(|t| t.name == *name),
        _ => None,
    };
    let mark = match theme {
        Some(theme) => crate::themes::sample(l, theme),
        None => icon(symbol, 15.0).color(crate::logos::ink(s, symbol, Under::Card, l.faint)),
    };
    let picked = item.clone();
    let base = row()
        .key(format!("item-{i}"))
        .w_full()
        .h(ROW)
        .px(10.0)
        .gap(11.0)
        .items_center()
        .radius(7.0)
        .role("option")
        .a11y_selected(on)
        .child(mark)
        .child(text(name).font(BODY).color(l.text).truncate())
        .children(tag.map(|t| {
            let ink = l.of_tag(&t);
            text(t.label())
                .font(TINY)
                .color(ink)
                .truncate()
                .max_w(160.0)
        }))
        .child(el().grow(1.0))
        .child(text(about).font(SMALL).color(l.faint).truncate())
        .on_press(move |s: &mut Window, tx: &mut Tx| s.pick(picked.clone(), tx));
    if on {
        base.fill(l.active)
    } else {
        base.hover_fill(l.hover)
    }
}

/// The names of the actions that are listed for a search.
#[cfg(test)]
pub fn commands_for(s: &Window, typed: &str) -> Vec<&'static str> {
    let palette = Palette {
        query: field(typed),
        ..Palette::default()
    };
    let found = items(s, &palette).into_iter();
    let found = found.filter_map(|item| match item {
        Item::Command(action) => Some(action.name()),
        _ => None,
    });
    found.collect()
}
