//! What the app can do, with names and shortcuts, for the keyboard, the menus and the palette.

use rune::{Key, KeyEvent, Tx};
use tty_core::Appearance;

use crate::dialogs::Dialog;
use crate::keys::MAC;
use crate::layout::Side;
use crate::palette::Palette;
use crate::state::{Pane, Run, Window};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Palette,
    NewTerminal,
    Shell(usize),
    NewHost,
    NewFolder,
    Import,
    ImportPutty,
    ImportSshConfig,
    Export,
    ExportSetup,
    Beside,
    Commands,
    Versions,
    Log,
    SplitRight,
    SplitDown,
    ClosePane,
    Reconnect,
    Together,
    Gather,
    Scatter,
    Find,
    Files,
    Disks,
    Ports,
    Sidebar,
    NextTab,
    LastTab,
    /// The first is 0.
    Tab(usize),
    Go(Side),
    Copy,
    Paste,
    SelectAll,
    SendDelete,
    Bigger,
    Smaller,
    NormalSize,
    Font,
    Settings,
    Updates,
    Safe,
    LockSafe,
    Look(Appearance),
    Theme,
    EditTheme,
    ImportTheme,
}

impl Action {
    /// What the palette lists, besides hosts and shells.
    pub const LISTED: &[Action] = &[
        Action::NewTerminal,
        Action::NewHost,
        Action::NewFolder,
        Action::Import,
        #[cfg(windows)]
        Action::ImportPutty,
        Action::ImportSshConfig,
        Action::Export,
        Action::ExportSetup,
        Action::Beside,
        Action::Commands,
        Action::Versions,
        Action::Log,
        Action::SplitRight,
        Action::SplitDown,
        Action::Together,
        Action::Gather,
        Action::Scatter,
        Action::Find,
        Action::Files,
        Action::Disks,
        Action::Ports,
        Action::Reconnect,
        Action::SendDelete,
        Action::ClosePane,
        Action::Sidebar,
        Action::Bigger,
        Action::Smaller,
        Action::NormalSize,
        Action::Font,
        Action::Look(Appearance::Light),
        Action::Look(Appearance::Dark),
        Action::Theme,
        Action::EditTheme,
        Action::ImportTheme,
        Action::Safe,
        Action::LockSafe,
        Action::Settings,
        Action::Updates,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Action::Palette => "Search",
            Action::NewTerminal => "New terminal",
            Action::Shell(_) => "Open shell",
            Action::NewHost => "New host…",
            Action::NewFolder => "New folder…",
            Action::Import => "Import file…",
            Action::ImportPutty => "Import from PuTTY",
            Action::Export => "Export hosts as a table…",
            Action::ExportSetup => "Export backup…",
            Action::Beside => "Connect selected hosts side by side",
            Action::Commands => "Saved commands…",
            Action::Versions => "Earlier file versions…",
            Action::Log => "Start or stop session log",
            Action::ImportSshConfig => "Import SSH config",
            Action::SplitRight => "Split right",
            Action::SplitDown => "Split down",
            Action::ClosePane => "Close pane",
            Action::Reconnect => "Reconnect",
            Action::Together => "Broadcast input",
            Action::Gather => "Tile all sessions",
            Action::Scatter => "Sessions to separate tabs",
            Action::Find => "Find in output…",
            Action::Files => "Toggle files/hosts",
            Action::Disks => "Disks",
            Action::Ports => "Forward ports…",
            Action::Sidebar => "Toggle sidebar",
            Action::NextTab => "Next tab",
            Action::LastTab => "Previous tab",
            Action::Tab(_) => "Go to tab",
            Action::Go(_) => "Go to pane",
            Action::Copy => "Copy",
            Action::Paste => "Paste",
            Action::SelectAll => "Select all",
            Action::SendDelete => "Send Ctrl+Alt+Del",
            Action::Bigger => "Larger text",
            Action::Smaller => "Smaller text",
            Action::NormalSize => "Reset text size",
            Action::Font => "Terminal font…",
            Action::Settings => "Settings…",
            Action::Updates => "Updates…",
            Action::Safe => "Password safe…",
            Action::LockSafe => "Lock password safe",
            Action::Look(Appearance::System) => "System appearance",
            Action::Look(Appearance::Light) => "Light appearance",
            Action::Look(Appearance::Dark) => "Dark appearance",
            Action::Theme => "Theme…",
            Action::EditTheme => "Edit theme…",
            Action::ImportTheme => "Import a Ghostty theme…",
        }
    }

    pub fn shortcut(self) -> &'static str {
        if MAC {
            return self.mac_shortcut();
        }
        match self {
            Action::Palette => "Ctrl+Shift+P",
            Action::NewTerminal => "Ctrl+Shift+T",
            Action::NewHost => "Ctrl+Shift+N",
            Action::SplitRight => "Ctrl+Shift+D",
            Action::SplitDown => "Ctrl+Shift+E",
            Action::ClosePane => "Ctrl+Shift+W",
            Action::Reconnect => "Ctrl+Shift+R",
            Action::Together => "Ctrl+Shift+M",
            Action::Find => "Ctrl+Shift+F",
            Action::Files => "Ctrl+Shift+O",
            Action::Commands => "Ctrl+Shift+S",
            Action::Sidebar => "Ctrl+Shift+B",
            Action::NextTab => "Ctrl+Tab",
            Action::LastTab => "Ctrl+Shift+Tab",
            Action::Go(_) => "Ctrl+Shift+Arrow",
            Action::Copy => "Ctrl+Shift+C",
            Action::Paste => "Ctrl+Shift+V",
            Action::SelectAll => "Ctrl+Shift+A",
            Action::Bigger => "Ctrl++",
            Action::Smaller => "Ctrl+-",
            Action::NormalSize => "Ctrl+0",
            Action::Settings => "Ctrl+,",
            _ => "",
        }
    }

    fn mac_shortcut(self) -> &'static str {
        match self {
            Action::Palette => "⇧⌘P",
            Action::NewTerminal => "⌘T",
            Action::NewHost => "⌘N",
            Action::SplitRight => "⌘D",
            Action::SplitDown => "⇧⌘D",
            Action::ClosePane => "⌘W",
            Action::Reconnect => "⇧⌘R",
            Action::Together => "⇧⌘M",
            Action::Find => "⌘F",
            Action::Files => "⇧⌘O",
            Action::Commands => "⇧⌘S",
            Action::Sidebar => "⇧⌘B",
            Action::NextTab => "⌃⇥",
            Action::LastTab => "⌃⇧⇥",
            Action::Go(_) => "⌥⌘ and an arrow",
            Action::Copy => "⌘C",
            Action::Paste => "⌘V",
            Action::SelectAll => "⌘A",
            Action::Bigger => "⌘+",
            Action::Smaller => "⌘-",
            Action::NormalSize => "⌘0",
            Action::Settings => "⌘,",
            _ => "",
        }
    }

    /// The app's shortcuts leave plain Ctrl to the terminal, where Ctrl+C and the like have a
    /// meaning of their own.
    pub fn from_key(event: &KeyEvent) -> Option<Action> {
        if MAC {
            return Action::from_mac_key(event);
        }
        let mods = event.mods;
        if !mods.ctrl || mods.alt || mods.logo {
            return None;
        }
        let letter = match &event.key {
            Key::Command(c) => Some(c.to_ascii_lowercase()),
            Key::Text(text) => text.chars().next().map(|c| c.to_ascii_lowercase()),
            _ => None,
        };
        if let Some(letter) = letter {
            return Some(match (letter, mods.shift) {
                ('+' | '=', _) => Action::Bigger,
                // Ctrl+_ is undo in many programs, and goes to a line in nano.
                ('-', false) => Action::Smaller,
                ('0', false) => Action::NormalSize,
                (',', false) => Action::Settings,
                ('p', true) => Action::Palette,
                ('t', true) => Action::NewTerminal,
                ('n', true) => Action::NewHost,
                ('d', true) => Action::SplitRight,
                ('e', true) => Action::SplitDown,
                ('w', true) => Action::ClosePane,
                ('r', true) => Action::Reconnect,
                ('m', true) => Action::Together,
                ('f', true) => Action::Find,
                ('o', true) => Action::Files,
                ('s', true) => Action::Commands,
                ('b', true) => Action::Sidebar,
                ('c', true) => Action::Copy,
                ('v', true) => Action::Paste,
                ('a', true) => Action::SelectAll,
                _ => return None,
            });
        }
        Some(match (&event.key, mods.shift) {
            (Key::Tab, false) => Action::NextTab,
            (Key::Tab, true) => Action::LastTab,
            (Key::Left, true) => Action::Go(Side::Left),
            (Key::Right, true) => Action::Go(Side::Right),
            (Key::Up, true) => Action::Go(Side::Up),
            (Key::Down, true) => Action::Go(Side::Down),
            _ => return None,
        })
    }

    /// With Cmd, which no program in a terminal gets.
    fn from_mac_key(event: &KeyEvent) -> Option<Action> {
        let mods = event.mods;
        if event.key == Key::Tab && mods.ctrl && !mods.cmd && !mods.alt {
            return Some(match mods.shift {
                true => Action::LastTab,
                false => Action::NextTab,
            });
        }
        if !mods.cmd || mods.ctrl {
            return None;
        }
        if mods.alt {
            return Some(Action::Go(match event.key {
                Key::Left => Side::Left,
                Key::Right => Side::Right,
                Key::Up => Side::Up,
                Key::Down => Side::Down,
                _ => return None,
            }));
        }
        let Key::Command(letter) = event.key else {
            return None;
        };
        Some(match (letter, mods.shift) {
            ('+' | '=', _) => Action::Bigger,
            ('-', false) => Action::Smaller,
            ('1'..='9', false) => Action::Tab(letter as usize - '1' as usize),
            ('0', false) => Action::NormalSize,
            (',', false) => Action::Settings,
            ('p', true) => Action::Palette,
            ('t', false) => Action::NewTerminal,
            ('n', false) => Action::NewHost,
            ('d', false) => Action::SplitRight,
            ('d', true) => Action::SplitDown,
            ('w', false) => Action::ClosePane,
            ('r', true) => Action::Reconnect,
            ('m', true) => Action::Together,
            ('f', false) => Action::Find,
            ('o', true) => Action::Files,
            ('s', true) => Action::Commands,
            ('b', true) => Action::Sidebar,
            ('c', false) => Action::Copy,
            ('v', false) => Action::Paste,
            ('a', false) => Action::SelectAll,
            _ => return None,
        })
    }
}

impl Window {
    /// On a Mac these are also the keys of every field, list and window. So they are the terminal's
    /// only while it has the keyboard, and Cmd+W closes the window when there is nothing else to close.
    pub fn takes_on_mac(&self, action: Action) -> bool {
        match action {
            Action::Copy | Action::Paste | Action::SelectAll | Action::Find => {
                self.typing.is_some()
            }
            Action::ClosePane => self.focused_pane().is_some(),
            _ => true,
        }
    }

    pub fn act(&mut self, action: Action, tx: &mut Tx) {
        self.menu = None;
        let focused = self.focused();
        let session = |s: &Window| s.focused_pane().and_then(|p| p.session.as_ref()).is_some();
        let desktop = |s: &Window| s.focused_pane().is_some_and(Pane::is_desktop);
        let remote = |s: &Window| s.focused_pane().is_some_and(|p| p.remote_link().is_some());
        match action {
            Action::Palette => {
                self.palette = match self.palette {
                    Some(_) => None,
                    None => Some(Palette::default()),
                };
                if self.palette.is_some() {
                    tx.focus_when_shown(crate::palette::FIELD, false);
                } else {
                    self.refocus(tx);
                }
            }
            Action::NewTerminal => self.open_shell(None, tx),
            Action::Shell(at) => self.open_shell(self.shells.get(at).cloned(), tx),
            Action::NewHost => {
                let folder = self.sidebar.folder();
                self.show(Dialog::new_host(folder), tx);
            }
            Action::NewFolder => {
                let folder = self.sidebar.folder();
                self.show(Dialog::new_folder(folder), tx);
            }
            Action::Import => self.pick_import(tx),
            Action::ImportPutty => self.import_putty(tx),
            Action::Export => self.export_hosts(tx),
            Action::ExportSetup => self.show(Dialog::export_setup(), tx),
            Action::Beside => self.open_picks_beside(tx),
            Action::Commands => {
                self.dialog = None;
                self.palette = Some(Palette::commands());
                tx.focus_when_shown(crate::palette::FIELD, false);
            }
            Action::Log if session(self) => {
                if let Some(id) = focused {
                    self.toggle_log(id);
                }
            }
            Action::Log => self.say("No open terminal"),
            Action::ImportSshConfig => self.import_ssh_config(tx),
            Action::SplitRight => self.split(true, tx),
            Action::SplitDown => self.split(false, tx),
            Action::ClosePane => {
                if let Some(id) = focused {
                    self.close_pane(id, tx);
                }
            }
            Action::Reconnect => {
                let over = |run: &Run| matches!(run, Run::Ended(_) | Run::Failed { .. });
                if let Some(id) = focused
                    && self.focused_pane().is_some_and(|p| over(&p.run))
                {
                    self.start(id, tx);
                }
            }
            Action::Together => {
                self.toggle_together();
                self.refocus(tx);
            }
            Action::Gather => self.gather(tx),
            Action::Scatter => self.scatter(tx),
            Action::Find => {
                if let Some(id) = focused {
                    self.open_search(id, tx);
                }
            }
            Action::Files => {
                self.toggle_files(tx);
            }
            Action::Versions => self.show_versions(None, tx),
            Action::Disks => self.show_disks(tx),
            Action::Ports => self.show_ports(tx),
            Action::Sidebar => {
                self.settings.sidebar_open = !self.settings.sidebar_open;
                self.save_settings();
            }
            Action::NextTab if !self.tabs.is_empty() => {
                self.next_tab(false, tx);
            }
            Action::LastTab if !self.tabs.is_empty() => {
                self.next_tab(true, tx);
            }
            Action::NextTab | Action::LastTab => {}
            Action::Tab(at) => {
                if let Some(root) = self.roots().get(at).map(|t| t.id) {
                    self.press_root(root, tx);
                }
            }
            Action::Go(side) => {
                let next = self.tab().and_then(|t| t.layout.neighbour(t.focus, side));
                if let Some(id) = next {
                    self.focus_pane(id, tx);
                }
            }
            Action::Copy if session(self) => {
                self.focused_pane()
                    .and_then(|p| p.session.as_ref())
                    .inspect(|s| s.copy());
            }
            Action::Paste if session(self) => {
                if let Some(id) = focused {
                    self.paste(id, tx);
                }
            }
            Action::SelectAll if session(self) => {
                let session = self.focused_pane().and_then(|p| p.session.as_ref());
                session.inspect(|s| s.select(tty_ghostty::Select::All));
            }
            Action::Copy | Action::Paste if remote(self) => self.say_clipboard(),
            Action::Copy if desktop(self) => self.copy_from_desktop(tx),
            Action::Paste if desktop(self) => {
                if let Some(id) = focused {
                    self.paste(id, tx);
                }
            }
            Action::Copy | Action::Paste | Action::SelectAll => {}
            Action::SendDelete => self.send_delete(),
            Action::Bigger => self.set_font_size(self.settings.font_size + 1.0),
            Action::Smaller => self.set_font_size(self.settings.font_size - 1.0),
            Action::NormalSize => {
                self.set_font_size(tty_core::Settings::default().font_size);
            }
            Action::Font => {
                self.dialog = None;
                self.find_fonts();
                self.palette = Some(Palette::fonts());
                tx.focus_when_shown(crate::palette::FIELD, false);
            }
            Action::Settings => self.show(Dialog::Settings, tx),
            Action::Updates => self.show_updates(tx),
            Action::Safe => self.show_safe(Vec::new(), tx),
            Action::LockSafe => self.lock_safe(tx),
            Action::Look(appearance) => self.set_appearance(appearance, tx),
            Action::Theme => self.list_themes(tx),
            Action::EditTheme => self.edit_theme(tx),
            Action::ImportTheme => self.import_theme(tx),
        }
    }

    pub fn paste(&mut self, id: crate::layout::PaneId, tx: &mut Tx) {
        let sure = !self.settings.confirm_multiline_paste;
        tx.read_clipboard(move |s: &mut Window, content, _| {
            let panes = s.typed_into(id);
            let desktop = s.panes.get(&id).is_some_and(Pane::is_desktop);
            if panes.len() > 1 || desktop {
                return s.paste_into(&panes, content.text(), false);
            }
            let session = s.panes.get(&id).and_then(|p| p.session.as_ref());
            if let Some(session) = session
                && !content.text().is_empty()
            {
                session.paste(content.text().to_owned(), sure);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use rune::Mods;

    use super::*;

    #[test]
    fn a_mac_has_its_usual_shortcuts_and_leaves_ctrl_alone() {
        let press = |key, mods| Action::from_mac_key(&KeyEvent { key, mods });
        let cmd = Mods::CMD | Mods::LOGO;
        assert_eq!(press(Key::Command('t'), cmd), Some(Action::NewTerminal));
        assert_eq!(press(Key::Command('c'), cmd), Some(Action::Copy));
        assert_eq!(
            press(Key::Command('d'), cmd | Mods::SHIFT),
            Some(Action::SplitDown)
        );
        assert_eq!(press(Key::Tab, Mods::CTRL), Some(Action::NextTab));
        assert_eq!(press(Key::Text("c".into()), Mods::CTRL), None);
        assert_eq!(press(Key::Command('2'), cmd), Some(Action::Tab(1)));
        assert_eq!(press(Key::Command('q'), cmd), None);
    }
}
