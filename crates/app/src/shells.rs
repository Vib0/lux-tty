//! The shells of this computer: in the list of hosts, in the menu for a new tab, and which of them
//! are listed.

use rune::{El, Icon, col, icon, row, text};
use rune_kit::{Button, ButtonVariant, MenuItem, Switch};
use tty_lang::{t, tf};
use tty_session::{Shell, can_be_admin, local_shells, open_as_admin};

use crate::actions::Action;
use crate::icons;
use crate::logos;
use crate::look::{BODY, Look, SMALL, Under};
use crate::state::Window;

/// The logo of its Linux distribution, if it is in one.
pub fn symbol(shell: &Shell) -> &'static Icon {
    if !shell.program.ends_with("wsl.exe") {
        return &icons::TERMINAL;
    }
    // The name is the user's to choose, and older versions of WSL tell nothing else.
    let known = logos::of(&shell.system).or_else(|| logos::of(&shell.name));
    known.unwrap_or(&icons::TERMINAL)
}

/// The listed shells with every word of `filter` in their names.
pub fn matching<'a>(s: &'a Window, filter: &str) -> Vec<&'a Shell> {
    let words: Vec<String> = filter.split_whitespace().map(str::to_lowercase).collect();
    let fits = |shell: &&Shell| {
        let name = shell.name.to_lowercase();
        is_listed(s, shell) && words.iter().all(|word| name.contains(word))
    };
    s.shells.iter().filter(fits).collect()
}

fn is_listed(s: &Window, shell: &Shell) -> bool {
    shell.saved.is_some() || !s.settings.hidden_shells.contains(&shell.name)
}

/// What the menu for a new tab begins with: the usual shell, the other listed ones, and PowerShell as
/// administrator.
pub fn to_open(s: &Window) -> Vec<MenuItem> {
    let usual = s.default_shell();
    let others = matching(s, "").into_iter().cloned();
    let others = others.filter(|shell| Some(shell) != usual.as_ref());
    let item = |(at, shell): (usize, Shell)| {
        let item = MenuItem::new(&shell.name)
            .icon(symbol(&shell))
            .key(format!("shell-{at}"));
        let item = match at == 0 && usual.is_some() {
            true => item.shortcut(s.shortcut(Action::NewTerminal)),
            false => item,
        };
        item.on_select_tx(move |s: &mut Window, tx| {
            s.menu = None;
            s.note_capture_change();
            s.open_shell(Some(shell.clone()), tx);
        })
    };
    let shells = usual.iter().cloned().chain(others).enumerate();
    let admin = s.shells.iter().find(|shell| {
        // The first one is the newest.
        shell.saved.is_none() && can_be_admin(shell) && shell.name.ends_with("PowerShell")
    });
    let admin = admin.map(|shell| {
        let name = shell.name.clone();
        MenuItem::new(tf!("{name} as administrator", name))
            .icon(&icons::SHIELD)
            .on_select_tx(move |s: &mut Window, _| {
                s.menu = None;
                s.note_capture_change();
                s.open_admin(&name);
            })
    });
    shells.map(item).chain(admin).collect()
}

impl Window {
    /// Distributions come and go while Lux runs.
    pub fn look_at_shells(&mut self) {
        // Those two name shells by their place in the list. Example pictures have shells of their own.
        if !cfg!(feature = "demo") && self.menu.is_none() && self.palette.is_none() {
            self.shells = local_shells();
            self.list_sessions();
            self.drop_gone_picks();
        }
    }

    pub fn fold_shells(&mut self) {
        self.settings.shells_closed = !self.settings.shells_closed;
        self.save_settings();
    }

    /// Takes a shell out of the list, or puts it back.
    fn list_shell(&mut self, name: &str, on: bool) {
        let hidden = &mut self.settings.hidden_shells;
        hidden.retain(|n| n != name);
        if !on {
            hidden.push(name.to_owned());
        }
        self.save_settings();
    }

    pub fn hide_shell(&mut self, name: &str) {
        self.list_shell(name, false);
        self.sidebar.picks.clear();
        self.say(tf!("Removed {name}. New host > Local adds it again", name));
    }

    /// In a window of its own, after Windows' question.
    pub fn open_admin(&mut self, name: &str) {
        let name = name.to_owned();
        let open = async { tokio::task::spawn_blocking(move || open_as_admin(&name)).await };
        self.link.run(open, |s, opened, _| {
            if let Ok(Err(reason)) = opened {
                s.say(tf!("Not opened as administrator. {reason}", reason));
            }
        });
    }
}

/// Every shell of this computer, with a switch for whether it is listed.
pub fn choice(s: &Window, l: &'static Look) -> El {
    let line = |shell: &Shell| {
        let (on, name) = (is_listed(s, shell), shell.name.clone());
        let switch = Switch::new(on)
            .label(&shell.name)
            .hide_label()
            .on_toggle(move |s: &mut Window| s.list_shell(&name, !on))
            .build(&l.kit);
        let mark = symbol(shell);
        row()
            .key(format!("list-{}", shell.name))
            .w_full()
            .h(32.0)
            .gap(9.0)
            .items_center()
            .child(icon(mark, 14.0).color(logos::ink(s, mark, Under::Card, l.muted)))
            .child(text(shell.name.as_str()).font(BODY).color(l.text).grow(1.0))
            .child(switch)
    };
    let none = || text(t("No shells found")).font(SMALL).color(l.muted);
    col()
        .w_full()
        .children(s.shells.iter().filter(|sh| sh.saved.is_none()).map(line))
        .children(s.shells.is_empty().then(none))
        .child(
            row().pt(8.0).child(
                Button::new(t("New local session…"))
                    .variant(ButtonVariant::Ghost)
                    .on_press(Window::new_session)
                    .build(&l.kit),
            ),
        )
}
