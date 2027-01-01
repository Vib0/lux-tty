//! What the app can do, with names, for the keyboard, the menus and the palette.

use rune::Tx;
use tty_core::Appearance;
use tty_lang::{later, t};
use tty_session::{Direction, ModemKind};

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
    CloseTab,
    Reconnect,
    XmodemReceive,
    YmodemReceive,
    XmodemSend,
    YmodemSend,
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
    Hotkeys,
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
        Action::XmodemReceive,
        Action::YmodemReceive,
        Action::XmodemSend,
        Action::YmodemSend,
        Action::SendDelete,
        Action::ClosePane,
        Action::CloseTab,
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
        Action::Hotkeys,
        Action::Updates,
    ];

    pub fn name(self) -> &'static str {
        t(self.english())
    }

    /// The same in English, which it can be searched by in every language.
    pub fn english(self) -> &'static str {
        match self {
            Action::Palette => later("Search"),
            Action::NewTerminal => later("New terminal"),
            Action::Shell(_) => later("Open shell"),
            Action::NewHost => later("New host…"),
            Action::NewFolder => later("New folder…"),
            Action::Import => later("Import file…"),
            Action::ImportPutty => later("Import from PuTTY"),
            Action::Export => later("Export hosts as a table…"),
            Action::ExportSetup => later("Export backup…"),
            Action::Beside => later("Connect selected side by side"),
            Action::Commands => later("Saved commands…"),
            Action::Versions => later("Earlier file versions…"),
            Action::Log => later("Start or stop session log"),
            Action::ImportSshConfig => later("Import SSH config"),
            Action::SplitRight => later("Split right"),
            Action::SplitDown => later("Split down"),
            Action::ClosePane => later("Close pane"),
            Action::CloseTab => later("Close tab"),
            Action::Reconnect => later("Reconnect"),
            Action::XmodemReceive => later("Receive files with XMODEM…"),
            Action::YmodemReceive => later("Receive files with YMODEM…"),
            Action::XmodemSend => later("Send files with XMODEM…"),
            Action::YmodemSend => later("Send files with YMODEM…"),
            Action::Together => later("Broadcast input"),
            Action::Gather => later("Tile all sessions"),
            Action::Scatter => later("Sessions to separate tabs"),
            Action::Find => later("Find in output…"),
            Action::Files => later("Toggle files/hosts"),
            Action::Disks => later("Disks"),
            Action::Ports => later("Forward ports…"),
            Action::Sidebar => later("Toggle sidebar"),
            Action::NextTab => later("Next tab"),
            Action::LastTab => later("Previous tab"),
            Action::Tab(_) => later("Go to tab"),
            Action::Go(_) => later("Go to pane"),
            Action::Copy => later("Copy"),
            Action::Paste => later("Paste"),
            Action::SelectAll => later("Select all"),
            Action::SendDelete => later("Send Ctrl+Alt+Del"),
            Action::Bigger => later("Larger text"),
            Action::Smaller => later("Smaller text"),
            Action::NormalSize => later("Reset text size"),
            Action::Font => later("Terminal font…"),
            Action::Settings => later("Settings…"),
            Action::Hotkeys => later("Hotkeys…"),
            Action::Updates => later("Updates…"),
            Action::Safe => later("Password safe…"),
            Action::LockSafe => later("Lock password safe"),
            Action::Look(Appearance::System) => later("System appearance"),
            Action::Look(Appearance::Light) => later("Light appearance"),
            Action::Look(Appearance::Dark) => later("Dark appearance"),
            Action::Theme => later("Theme…"),
            Action::EditTheme => later("Edit theme…"),
            Action::ImportTheme => later("Import a Ghostty theme…"),
        }
    }
}

impl Window {
    /// How the action's hotkey is written. Empty: it has none.
    pub fn shortcut(&self, action: Action) -> String {
        crate::hotkeys::shown(&self.settings.hotkeys, action, MAC)
    }

    /// The name, with the hotkey if there is one.
    pub fn hint(&self, name: &str, action: Action) -> String {
        match self.shortcut(action) {
            keys if keys.is_empty() => name.to_owned(),
            keys => format!("{name} ({keys})"),
        }
    }

    /// The menu of a Mac has the keys too, so it is made again.
    pub fn hotkeys_changed(&mut self, _tx: &mut Tx) {
        #[cfg(target_os = "macos")]
        crate::mac::set_menus(self);
    }

    /// On a Mac these are also the keys of every field, list and window. So they are the terminal's
    /// only while it has the keyboard, and Cmd+W closes the window when there is nothing else to close.
    pub fn takes_on_mac(&self, action: Action) -> bool {
        match action {
            Action::Copy | Action::Paste | Action::SelectAll | Action::Find => {
                self.typing.is_some()
            }
            Action::ClosePane | Action::CloseTab => self.focused_pane().is_some(),
            _ => true,
        }
    }

    fn start_xymodem(&mut self, protocol: ModemKind, direction: Direction) {
        if !self.settings.zmodem_enabled {
            self.say(t("File transfer is turned off"));
            return;
        }
        let Some(pane) = self.focused_pane() else {
            self.say(t("No open terminal"));
            return;
        };
        if !pane.is_live() {
            self.say(t("No open terminal"));
            return;
        }
        if let Some(session) = pane.session.as_ref() {
            session.zmodem_start(protocol, direction);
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
            Action::Log => self.say(t("No open terminal")),
            Action::ImportSshConfig => self.import_ssh_config(tx),
            Action::SplitRight => self.split(true, tx),
            Action::SplitDown => self.split(false, tx),
            Action::ClosePane => {
                if let Some(id) = focused {
                    self.close_pane(id, tx);
                }
            }
            Action::CloseTab => self.close_tab(self.active, tx),
            Action::Reconnect => {
                let over = |run: &Run| matches!(run, Run::Ended(_) | Run::Failed { .. });
                if let Some(id) = focused
                    && self.focused_pane().is_some_and(|p| over(&p.run))
                {
                    self.start(id, tx);
                }
            }
            Action::XmodemReceive if session(self) => {
                self.start_xymodem(ModemKind::Xmodem, Direction::Download);
            }
            Action::YmodemReceive if session(self) => {
                self.start_xymodem(ModemKind::Ymodem, Direction::Download);
            }
            Action::XmodemSend if session(self) => {
                self.start_xymodem(ModemKind::Xmodem, Direction::Upload);
            }
            Action::YmodemSend if session(self) => {
                self.start_xymodem(ModemKind::Ymodem, Direction::Upload);
            }
            Action::XmodemReceive
            | Action::YmodemReceive
            | Action::XmodemSend
            | Action::YmodemSend => self.say(t("No open terminal")),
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
                self.look_in_sight();
                if let Some(id) = self.files_pane() {
                    self.look_for_root(id);
                }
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
                if let Some(id) = focused {
                    self.session(id)
                        .inspect(|s| s.select(tty_ghostty::Select::All));
                    self.select_only_in(id);
                }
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
            Action::Hotkeys => self.show_hotkeys(tx),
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
