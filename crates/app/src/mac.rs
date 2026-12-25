//! The menu bar of a Mac. The keys in it are the ones that work without it too: the window looks at a
//! key first, and only what it leaves goes to the menu.

use rune::{App, MenuItem};

use crate::actions::Action;
use crate::state::Window;

const MENUS: &[(&str, &[(Action, &str)])] = &[
    (
        "File",
        &[
            (Action::NewTerminal, "cmd+t"),
            (Action::NewHost, "cmd+n"),
            (Action::NewFolder, ""),
            (Action::Import, ""),
            (Action::ImportSshConfig, ""),
            (Action::Export, ""),
            (Action::ExportSetup, ""),
        ],
    ),
    (
        "Terminal",
        &[
            (Action::Find, "cmd+f"),
            (Action::Commands, "shift+cmd+s"),
            (Action::Reconnect, "shift+cmd+r"),
            (Action::Together, "shift+cmd+m"),
            (Action::Ports, ""),
            (Action::Log, ""),
            (Action::SplitRight, "cmd+d"),
            (Action::SplitDown, "shift+cmd+d"),
            (Action::ClosePane, "cmd+w"),
        ],
    ),
    (
        "View",
        &[
            (Action::Palette, "shift+cmd+p"),
            (Action::Sidebar, "shift+cmd+b"),
            (Action::Files, "shift+cmd+o"),
            (Action::Bigger, "cmd+plus"),
            (Action::Smaller, "cmd+minus"),
            (Action::NormalSize, "cmd+0"),
            (Action::Theme, ""),
        ],
    ),
];

pub fn menus(app: App<Window>) -> App<Window> {
    let safe = item(Action::Safe, "");
    let mut app = app
        .standard_menus()
        .on_quit_request(|s, tx| match s.may_close(tx) {
            true => rune::QuitResponse::Quit,
            false => rune::QuitResponse::Defer,
        })
        .menu_item(item(Action::Settings, "cmd+comma"))
        .menu_item(safe);
    for (name, items) in MENUS {
        for (action, keys) in *items {
            app = app.menu_item(item(*action, keys).menu(*name));
        }
    }
    app
}

fn item(action: Action, keys: &str) -> MenuItem<Window> {
    let item = MenuItem::with_action(action.name(), move |s: &mut Window, tx| {
        // A question comes first, as it does for the keys.
        let busy = s.dialog.is_some() || !s.questions.is_empty();
        if !busy {
            s.act(action, tx);
        }
    });
    match keys.parse() {
        Ok(keys) => item.key_equivalent(keys).keys_first(),
        Err(_) => item,
    }
}
