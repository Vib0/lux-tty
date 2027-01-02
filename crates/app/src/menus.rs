//! The menus that open at the pointer or under a button.

use rune::{El, PointerPress, Tx, el};
use rune_kit::{MenuEntry, MenuItem, context_menu};
use tty_core::{GuestKind, Host, HostId, Protocol};
use tty_lang::{t, tf};

use crate::actions::Action;
use crate::dialogs::Dialog;
use crate::guests::{GuestId, MuxId, Spot};
use crate::icons;
use crate::layout::PaneId;
use crate::picks::Selected;
use crate::state::Window;

#[derive(Clone, Debug, PartialEq)]
pub enum About {
    Host(HostId),
    Guest(GuestId),
    Mux(MuxId),
    Folder(String),
    /// Everything selected in the list in sight.
    Picks,
    /// A shell of this computer, by name.
    Shell(String),
    /// All of those in the list.
    Shells,
    /// The empty space under the hosts.
    Hosts,
    /// What a new tab can be.
    New,
    /// A tab along the top, by id.
    Tab(u64),
    Terminal(PaneId),
    Desktop(PaneId),
    Files(PaneId),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Open {
    pub about: About,
    pub at: PointerPress,
    /// Whether the tags show beside it.
    pub tags: bool,
    /// Tells it from others, also from one at the same place.
    number: u64,
    /// Where the one session of the tab it is about is, once that is found.
    pub found: Option<At>,
}

/// The folder a session is in.
#[derive(Clone, Debug, PartialEq)]
pub struct At {
    pub pane: PaneId,
    /// Which start of it that is from.
    pub start: u64,
    pub folder: String,
}

impl Window {
    pub fn open_menu(&mut self, about: About, at: PointerPress) {
        self.close_peek();
        self.menus += 1;
        self.menu = Some(Open {
            about,
            at,
            tags: false,
            number: self.menus,
            found: None,
        });
        self.note_capture_change();
        self.find_menu_folder();
    }

    /// Closes the menu of a tab that has gone.
    pub fn close_tab_menu(&mut self, id: u64) {
        let of_tab = self
            .menu
            .as_ref()
            .is_some_and(|open| open.about == About::Tab(id));
        if of_tab {
            self.menu = None;
            self.note_capture_change();
        }
    }
}

/// Opens a menu under the button `key`.
pub fn menu_under(tx: &mut Tx, key: impl Into<String>, about: About) {
    tx.read_layout(key, move |s: &mut Window, place, _| {
        let [x, y, _, h] = place.unwrap_or_default();
        s.open_menu(about, PointerPress { x, y: y + h + 4.0 });
    });
}

fn item(s: &Window, action: Action) -> MenuItem {
    let item =
        MenuItem::new(action.name()).on_select_tx(move |s: &mut Window, tx| s.act(action, tx));
    match s.shortcut(action) {
        keys if keys.is_empty() => item,
        keys => item.shortcut(keys),
    }
}

/// The tags for the selected hosts, which a right click made of the one under it.
fn tags(s: &Window, hosts: &[HostId]) -> MenuItem {
    let have = |name: &str| {
        let mut hosts = hosts.iter().filter_map(|id| s.library.host(*id));
        hosts.all(|h| h.tag == name)
    };
    let none = then(t("None"), |s, _| s.mark_picks("")).radio(have(""));
    let mut entries = vec![MenuEntry::item(none.key("no-tag"))];
    for (at, tag) in s.library.tags().iter().enumerate() {
        let name = tag.name.clone();
        let item = then(&tag.name, move |s, _| s.mark_picks(&name))
            .key(format!("tag-{at}"))
            .lead(crate::sidebar::mark(s.look(), tag))
            .radio(have(&tag.name));
        entries.push(MenuEntry::item(item));
    }
    entries.push(MenuEntry::Separator);
    entries.push(MenuEntry::item(
        then(t("Edit tags…"), Window::show_tags).icon(&icons::PENCIL),
    ));
    let open = s.menu.as_ref().is_some_and(|m| m.tags);
    MenuItem::new(t("Tag"))
        .icon(&icons::TAG)
        .submenu(entries, open)
        .on_submenu(|s: &mut Window, open| {
            if let Some(menu) = &mut s.menu {
                menu.tags = open;
            }
        })
}

/// Lists hosts at the top, or in their folders again when all of them are there.
fn pin(s: &Window, hosts: &[HostId]) -> MenuItem {
    let mut listed = hosts.iter().filter_map(|id| s.library.host(*id));
    let on = !listed.all(|h| h.pinned);
    let hosts = hosts.to_vec();
    let name = if on { t("Pin to top") } else { t("Unpin") };
    let pin = move |s: &mut Window, _: &mut Tx| _ = s.change_hosts(|l| l.pin(&hosts, on));
    then(name, pin).icon(&icons::PIN)
}

/// Takes the mark of an import from the hosts, if one of them has it.
fn clear_notes(s: &Window, hosts: &[HostId]) -> Option<MenuItem> {
    let mut listed = hosts.iter().filter_map(|id| s.library.host(*id));
    listed.find(|h| !h.import_notes.is_empty())?;
    let hosts = hosts.to_vec();
    let clear =
        move |s: &mut Window, _: &mut Tx| _ = s.change_hosts(|l| l.clear_import_notes(&hosts));
    Some(then(t("Clear import warning"), clear).icon(&icons::CIRCLE_ALERT))
}

fn by_name(folder: &str) -> MenuItem {
    let folder = folder.to_owned();
    let sort = move |s: &mut Window, tx: &mut Tx| {
        s.change_hosts(|l| l.sort_by_name(&folder));
        tx.animated();
    };
    then(t("Sort by name"), sort).icon(&icons::SORT)
}

/// Chooses one identity for everything selected, folders and all.
fn pick_identity(s: &mut Window, tx: &mut Tx) {
    let hosts = s.picked_hosts();
    s.show_safe(hosts, tx);
}

fn beside() -> MenuItem {
    then(t("Connect side by side"), Window::open_picks_beside).icon(&icons::GRID)
}

/// An item that closes the menu and then does something.
fn then(name: &str, f: impl Fn(&mut Window, &mut Tx) + 'static) -> MenuItem {
    MenuItem::new(name).on_select_tx(move |s: &mut Window, tx| {
        s.menu = None;
        s.note_capture_change();
        f(s, tx);
    })
}

fn keep(host: Host) -> MenuItem {
    let keep = move |s: &mut Window, tx: &mut Tx| s.show(Dialog::for_host(host.clone()), tx);
    then(t("Save to hosts…"), keep).icon(&icons::ADD)
}

pub fn view(s: &Window, layer: &mut Vec<El>) {
    let Some(open) = &s.menu else { return };
    let mut menu = context_menu("menu", el(), Some(open.at)).min_width(200.0);
    match &open.about {
        About::Host(id) => {
            let id = *id;
            let Some(host) = s.library.host(id) else {
                return;
            };
            menu =
                menu.item(then(t("Connect"), move |s, tx| s.open_host(id, tx)).icon(&icons::PLAY));
            if let Some(pane) = s.open_at(id) {
                let show = move |s: &mut Window, tx: &mut Tx| s.focus_pane(pane, tx);
                menu = menu.item(then(t("Go to tab"), show).icon(&icons::TERMINAL));
            }
            if host.protocol == Protocol::Ssh {
                let target = host.target();
                menu = menu.item(
                    then(t("Copy address"), move |_, tx| tx.copy(target.clone()))
                        .icon(&icons::COPY),
                );
            }
            if host.protocol == Protocol::Ssh && !host.undetected {
                menu = menu.item(
                    then(t("Detect containers and VMs"), move |s, _| s.ask_look(id))
                        .icon(&icons::REFRESH),
                );
                let by_itself = then(t("Detect at every start"), move |s, _| s.toggle_look(id));
                menu = menu.item(by_itself.icon(&icons::MONITOR).checked(host.look_at_start));
            }
            if host.protocol == Protocol::Ssh {
                let ports = move |s: &mut Window, tx: &mut Tx| s.show_host_ports(id, tx);
                menu = menu.item(then(t("Forward ports…"), ports).icon(&icons::PORTS));
            }
            let account = host.clone();
            let identity = move |s: &mut Window, tx: &mut Tx| {
                s.show_safe(vec![account.clone()], tx);
            };
            menu = menu
                .item(then(t("Identity…"), identity).icon(&icons::KEY))
                .item(then(t("Edit…"), move |s, tx| s.edit_host(id, tx)).icon(&icons::PENCIL))
                .item(
                    then(t("Duplicate…"), move |s, tx| s.duplicate_host(id, tx))
                        .icon(&icons::FILES),
                )
                .item(pin(s, &[id]))
                .item(tags(s, &[id]));
            if let Some(clear) = clear_notes(s, &[id]) {
                menu = menu.item(clear);
            }
            menu = menu
                .item(then(t("Move to…"), Window::ask_move).icon(&icons::FOLDER))
                .separator()
                .item(
                    then(t("Delete…"), |s, tx| s.ask_delete_picks(tx))
                        .icon(&icons::TRASH)
                        .danger(true),
                );
        }
        About::Guest(id) => {
            let Some(guest) = s.guest(id) else {
                return;
            };
            // A VM's terminal asks for a name and password first, and sudo may do so for a container
            // of root, so nothing is typed there.
            let types = guest.kind != GuestKind::Vm && !guest.root;
            let name = guest.name.clone();
            let start = id.clone();
            let spot = Spot {
                host: id.host,
                lxc: id.lxc.clone(),
            };
            let id = id.clone();
            menu = menu
                .item(
                    then(t("Open terminal"), move |s, tx| s.open_guest(&id, tx))
                        .icon(&icons::TERMINAL),
                )
                .item(then(t("Copy name"), move |_, tx| tx.copy(name.clone())).icon(&icons::COPY));
            if types {
                let ask = move |s: &mut Window, tx: &mut Tx| s.ask_container_start(&start, tx);
                menu = menu.item(then(t("Startup command…"), ask).icon(&icons::KEYBOARD));
            }
            menu = menu.separator().item(
                then(t("Refresh"), move |s, _| s.ask_look(spot.clone())).icon(&icons::REFRESH),
            );
        }
        About::Mux(id) => {
            let Some(session) = s.mux_session(id) else {
                return;
            };
            let name = session.name.clone();
            let open = match s.attached_to(id) {
                Some(_) => t("Go to tab"),
                None => t("Open terminal"),
            };
            let spot = Spot {
                host: id.host,
                lxc: id.lxc.clone(),
            };
            let id = id.clone();
            menu = menu
                .item(then(open, move |s, tx| s.open_mux_session(&id, tx)).icon(&icons::TERMINAL))
                .item(then(t("Copy name"), move |_, tx| tx.copy(name.clone())).icon(&icons::COPY))
                .separator()
                .item(
                    then(t("Refresh"), move |s, _| s.ask_look(spot.clone())).icon(&icons::REFRESH),
                );
        }
        About::Folder(path) => {
            let of = || path.clone();
            let (a, b, c) = (of(), of(), of());
            if s.picked_to_connect().len() > 1 {
                menu = menu.item(beside()).separator();
            }
            menu = menu
                .item(
                    then(t("New host…"), move |s, tx| {
                        s.show(Dialog::new_host(a.clone()), tx)
                    })
                    .icon(&icons::ADD),
                )
                .item(
                    then(t("New folder…"), move |s, tx| {
                        s.show(Dialog::new_folder(b.clone()), tx)
                    })
                    .icon(&icons::FOLDER_PLUS),
                )
                .separator();
            if s.library.has_order(path) {
                menu = menu.item(by_name(path));
            }
            if !s.picked_hosts().is_empty() {
                menu = menu.item(then(t("Identity…"), pick_identity).icon(&icons::KEY));
            }
            let picked: Vec<HostId> = s.picked_hosts().iter().map(|h| h.id).collect();
            if let Some(clear) = clear_notes(s, &picked) {
                menu = menu.item(clear);
            }
            menu = menu
                .item(
                    then(t("Rename…"), move |s, tx| {
                        s.show(Dialog::rename_folder(&c), tx)
                    })
                    .icon(&icons::PENCIL),
                )
                .item(then(t("Move to…"), Window::ask_move).icon(&icons::FOLDER))
                .item(
                    then(t("Delete…"), |s, tx| s.ask_delete_picks(tx))
                        .icon(&icons::TRASH)
                        .danger(true),
                );
        }
        About::Picks => {
            let picked = s.picked_to_open();
            let count = picked.len();
            if count > 0 {
                let only_hosts = picked.iter().all(|one| matches!(one, Selected::Host(_)));
                let name = match only_hosts {
                    true => tf!("Connect to {hosts}", hosts = count),
                    false => tf!("Open {count}", count),
                };
                menu = menu.item(then(&name, Window::open_picks).icon(&icons::PLAY));
            }
            if s.picked_to_connect().len() > 1 {
                menu = menu.item(beside());
            }
            if !s.picked_hosts().is_empty() {
                menu = menu.item(then(t("Identity…"), pick_identity).icon(&icons::KEY));
            }
            let batch = s.picks().batch();
            if !batch.hosts.is_empty() {
                menu = menu.item(pin(s, &batch.hosts)).item(tags(s, &batch.hosts));
            }
            // What runs on a host is neither moved nor deleted.
            if batch.len() > 0 {
                menu = menu
                    .item(then(t("Move to…"), Window::ask_move).icon(&icons::FOLDER))
                    .separator()
                    .item(
                        then(t("Delete…"), Window::ask_delete_picks)
                            .icon(&icons::TRASH)
                            .danger(true),
                    );
            }
        }
        About::Shell(name) => {
            let Some(shell) = s.shells.iter().find(|shell| shell.name == *name) else {
                return;
            };
            let (opened, hidden) = (shell.clone(), name.clone());
            let open = move |s: &mut Window, tx: &mut Tx| s.open_shell(Some(opened.clone()), tx);
            menu = menu.item(then(t("Open"), open).icon(&icons::PLAY));
            if shell.saved.is_some() {
                let (edited, gone) = (name.clone(), name.clone());
                let edit = move |s: &mut Window, tx: &mut Tx| s.edit_session(&edited, tx);
                let delete = move |s: &mut Window, tx: &mut Tx| s.ask_delete_session(&gone, tx);
                menu = menu
                    .item(then(t("Edit…"), edit).icon(&icons::PENCIL))
                    .separator()
                    .item(then(t("Delete…"), delete).icon(&icons::TRASH).danger(true));
            } else {
                if tty_session::can_be_admin(shell) {
                    let name = name.clone();
                    let open = move |s: &mut Window, _: &mut Tx| s.open_admin(&name);
                    menu = menu.item(then(t("Open as administrator"), open).icon(&icons::SHIELD));
                }
                let hide = move |s: &mut Window, _: &mut Tx| s.hide_shell(&hidden);
                menu = menu
                    .separator()
                    .item(then(t("Remove"), hide).icon(&icons::TRASH).danger(true));
            }
        }
        About::Shells => {
            let choose = |s: &mut Window, tx: &mut Tx| s.show(Dialog::local_shells(), tx);
            menu = menu
                .item(then(t("Local shells…"), choose).icon(&icons::TERMINAL))
                .item(then(t("New local session…"), Window::new_session).icon(&icons::ADD));
        }
        About::Hosts => {
            let choose = |s: &mut Window, tx: &mut Tx| s.show(Dialog::local_shells(), tx);
            menu = menu
                .item(item(s, Action::NewHost).icon(&icons::ADD))
                .item(then(t("Local shells…"), choose).icon(&icons::TERMINAL))
                .item(item(s, Action::NewFolder).icon(&icons::FOLDER_PLUS));
            if s.library.has_order("") {
                menu = menu.item(by_name(""));
            }
            menu = menu
                .separator()
                .item(item(s, Action::Import).icon(&icons::IMPORT));
            if cfg!(windows) {
                menu = menu.item(item(s, Action::ImportPutty).icon(&icons::IMPORT));
            }
            menu = menu
                .item(item(s, Action::ImportSshConfig).icon(&icons::IMPORT))
                .item(item(s, Action::Export).icon(&icons::SAVE))
                .item(item(s, Action::ExportSetup).icon(&icons::SAVE));
        }
        About::New => {
            for item in crate::shells::to_open(s) {
                menu = menu.item(item);
            }
            menu = menu
                .separator()
                .item(item(s, Action::Gather).icon(&icons::GRID))
                .item(item(s, Action::Palette).icon(&icons::SEARCH));
        }
        About::Tab(id) => {
            let id = *id;
            let Some(at) = s.tab_at(id) else { return };
            let duplicate = s.can_duplicate(id);
            let untile = s.tabs[at].layout.panes().len() > 1;
            let tile = s.tab().is_some_and(|tab| s.root_of(tab.id) != id);
            if tile {
                for (name, key, icon, across) in [
                    (
                        t("Split right with current tab"),
                        "split-right-with-current",
                        &icons::SPLIT_RIGHT,
                        true,
                    ),
                    (
                        t("Split down with current tab"),
                        "split-down-with-current",
                        &icons::SPLIT_DOWN,
                        false,
                    ),
                ] {
                    menu = menu.item(
                        then(name, move |s, tx| s.tile_with_current(id, across, tx))
                            .key(key)
                            .icon(icon),
                    );
                }
            }
            if duplicate {
                menu = menu.item(
                    then(t("Duplicate tab"), move |s, tx| s.duplicate_tab(id, tx))
                        .key("duplicate-tab")
                        .icon(&icons::COPY),
                );
                if s.can_duplicate_in_folder(id) {
                    let found = open.found.clone().filter(|at| s.is_still_at(id, at));
                    let unknown = found.is_none();
                    let copy = move |s: &mut Window, tx: &mut Tx| {
                        if let Some(at) = &found {
                            s.duplicate_tab_in(id, at, tx);
                        }
                    };
                    menu = menu.item(
                        then(t("Duplicate tab in same folder"), copy)
                            .key("duplicate-tab-in-folder")
                            .icon(&icons::FOLDER)
                            .disabled(unknown),
                    );
                }
            }
            if untile {
                menu = menu.item(
                    then(t("Untile"), move |s, tx| s.scatter_tab(id, tx))
                        .key("untile")
                        .icon(&icons::GRID),
                );
            }
            if tile || duplicate || untile {
                menu = menu.separator();
            }
            let close = move |s: &mut Window, tx: &mut Tx| {
                if let Some(at) = s.tab_at(id) {
                    s.close_tab(at, tx);
                }
            };
            menu = menu.item(
                then(t("Close tab"), close)
                    .key("close-tab")
                    .icon(&icons::CLOSE),
            );
        }
        About::Terminal(id) => {
            let host = s.panes.get(id).and_then(|p| p.host());
            menu = menu
                .item(item(s, Action::Copy).icon(&icons::COPY))
                .item(item(s, Action::Paste).icon(&icons::CLIPBOARD_PASTE))
                .item(item(s, Action::SelectAll).icon(&icons::TEXT_SELECT))
                .item(item(s, Action::Find).icon(&icons::SEARCH))
                .item(item(s, Action::Commands).icon(&icons::KEYBOARD));
            let log = match s.panes.get(id).is_some_and(|p| p.log.is_some()) {
                true => t("Stop logging"),
                false => t("Start logging"),
            };
            let id = *id;
            menu = menu
                .item(then(log, move |s, _| s.toggle_log(id)).icon(&icons::SAVE))
                .separator()
                .item(item(s, Action::SplitRight).icon(&icons::SPLIT_RIGHT))
                .item(item(s, Action::SplitDown).icon(&icons::SPLIT_DOWN));
            if s.can_type_together() {
                let on = s.tab().is_some_and(|t| t.together.is_some());
                menu = menu.item(item(s, Action::Together).icon(&icons::KEYBOARD).checked(on));
            }
            if s.panes.get(&id).is_some_and(|p| p.gets_files()) {
                menu = menu.item(item(s, Action::Files).icon(&icons::FOLDER));
            }
            if let Some(host) = host {
                if s.panes.get(&id).is_some_and(|p| p.connection.is_some()) {
                    menu = menu.item(item(s, Action::Ports).icon(&icons::PORTS));
                }
                if s.library.host(host.id).is_none() {
                    menu = menu.item(keep(host.clone()));
                }
            }
            menu = menu
                .separator()
                .item(item(s, Action::ClosePane).icon(&icons::CLOSE));
        }
        About::Desktop(id) => {
            menu = match s.panes.get(id).is_some_and(|p| p.remote.is_some()) {
                true => menu.item(
                    then(t("Full screen"), |s, _| {
                        s.tell_remote(tty_rdp::Order::FullScreen)
                    })
                    .icon(&icons::MONITOR),
                ),
                false => menu
                    .item(item(s, Action::Copy).icon(&icons::COPY))
                    .item(item(s, Action::Paste).icon(&icons::CLIPBOARD_PASTE))
                    .separator(),
            };
            menu = menu.item(item(s, Action::SendDelete).icon(&icons::KEYBOARD));
            let host = s.panes.get(id).and_then(|p| p.host());
            if let Some(host) = host.filter(|h| s.library.host(h.id).is_none()) {
                menu = menu.separator().item(keep(host.clone()));
            }
        }
        About::Files(id) => menu = crate::files::menu(s, *id, menu, then),
    }
    menu.on_close(|s: &mut Window| {
        s.menu = None;
        s.note_capture_change();
    })
    .build_overlay(&s.look().kit, layer);
}
