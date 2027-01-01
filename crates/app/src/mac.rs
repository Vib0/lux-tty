//! The menu bar of a Mac. The keys in it are the ones that work without it too: the window looks at a
//! key first, and only what it leaves goes to the menu.

use rune::{App, MenuItem};
use tty_lang::{later, t};

use crate::actions::Action;
use crate::hotkeys::{self, Own};
use crate::state::Window;

const MENUS: &[(&str, &[Action])] = &[
    (
        later("File"),
        &[
            Action::NewTerminal,
            Action::DuplicateTab,
            Action::NewHost,
            Action::NewFolder,
            Action::Import,
            Action::ImportSshConfig,
            Action::Export,
            Action::ExportSetup,
        ],
    ),
    (
        later("Terminal"),
        &[
            Action::Find,
            Action::Commands,
            Action::Reconnect,
            Action::Together,
            Action::Ports,
            Action::Log,
            Action::SplitRight,
            Action::SplitDown,
            Action::ClosePane,
            Action::CloseTab,
        ],
    ),
    (
        later("View"),
        &[
            Action::Palette,
            Action::Sidebar,
            Action::Files,
            Action::Bigger,
            Action::Smaller,
            Action::NormalSize,
            Action::Theme,
            Action::Hotkeys,
        ],
    ),
];

fn items(own: &Own) -> Vec<MenuItem<Window>> {
    let mut items = vec![item(Action::Settings, own), item(Action::Safe, own)];
    for (name, actions) in MENUS {
        items.extend(actions.iter().map(|a| item(*a, own).menu(t(name))));
    }
    items
}

pub fn menus(app: App<Window>, own: &Own) -> App<Window> {
    let mut app = app
        .standard_menus()
        .on_quit_request(|s, tx| match s.may_close(tx) {
            true => rune::QuitResponse::Quit,
            false => rune::QuitResponse::Defer,
        });
    for item in items(own) {
        app = app.menu_item(item);
    }
    app
}

pub fn set_menus(window: &Window) {
    let menus = items(&window.settings.hotkeys);
    // A menu that can't be changed still has its entries.
    let _ = window.link.app.set_menu(menus);
}

fn item(action: Action, own: &Own) -> MenuItem<Window> {
    let item = MenuItem::with_action(action.name(), move |s: &mut Window, tx| {
        // A question comes first, as it does for the keys.
        let busy = s.dialog.is_some() || !s.questions.is_empty();
        if !busy {
            s.act(action, tx);
        }
    });
    let keys = hotkeys::chord(own, action, true).and_then(|c| c.stored().parse().ok());
    match keys {
        Some(keys) => item.key_equivalent(keys).keys_first(),
        None => item,
    }
}
