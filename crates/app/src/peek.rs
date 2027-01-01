//! What is known about a host, on a card beside its line while the pointer rests on it. The list
//! itself never moves for it.

use std::time::Duration;
use tty_lang::{t, t_in};

use rune::{Curve, Easing, El, TextStyle, Tx, col, el, icon, row, text};
use tty_core::{HostId, Protocol};

use crate::guests;
use crate::logos;
use crate::look::{Look, SMALL, STRONG, Under};
use crate::sidebar::{host_key, symbol};
use crate::state::Window;

/// So long that nothing comes up when the pointer only passes.
const REST: Duration = Duration::from_millis(350);
/// From one line to the next, without waiting again.
const LINGER: Duration = Duration::from_millis(80);
const WIDTH: f32 = 290.0;
/// A card is hardly ever higher. It is moved up by this near the end of the window.
const HEIGHT: f32 = 190.0;

#[derive(Default)]
pub struct Card {
    /// The host, and where its card is.
    pub shown: Option<(HostId, [f32; 2])>,
    /// Counts what the pointer did, to tell an old wait from the last one.
    moves: u64,
}

#[cfg(feature = "demo")]
impl Card {
    /// As if the pointer rested on a host.
    pub fn picture(&mut self, id: HostId, at: [f32; 2]) {
        self.shown = Some((id, at));
    }

    #[cfg(test)]
    pub fn is_closed(&self) -> bool {
        self.shown.is_none()
    }
}

impl Window {
    pub fn rest_on_host(&mut self, id: HostId, on: bool, tx: &mut Tx) {
        let card = &mut self.sidebar.card;
        card.moves += 1;
        let moves = card.moves;
        let shown = card.shown.is_some();
        if on && shown {
            return self.show_card(id, tx);
        }
        tx.live_only();
        if !on && !shown {
            return;
        }
        let pause = if on { REST } else { LINGER };
        let wait = async move { tokio::time::sleep(pause).await };
        self.link.run(wait, move |s, (), tx| {
            if s.sidebar.card.moves != moves {
                return;
            }
            match on {
                true => s.show_card(id, tx),
                false => s.sidebar.card.shown = None,
            }
        });
    }

    pub fn show_card(&mut self, id: HostId, tx: &mut Tx) {
        if self.menu.is_some() || self.library.host(id).is_none() {
            return;
        }
        tx.read_layout("main", move |_: &mut Window, main, tx| {
            let [left, top, _, height] = main.unwrap_or_default();
            tx.read_layout(host_key(id), move |s: &mut Window, line, _| {
                let Some([_, y, ..]) = line else { return };
                let y = y.min(top + height - HEIGHT).max(top);
                s.sidebar.card.shown = Some((id, [left + 4.0, y]));
            });
        });
    }

    pub fn close_card(&mut self) {
        self.sidebar.card.shown = None;
        self.sidebar.card.moves += 1;
    }
}

pub fn view(s: &Window, layer: &mut Vec<El>) {
    let listed = s.settings.sidebar_open
        && (s.shown_files().is_none() || !s.sidebar.filter.text.trim().is_empty());
    let shown = s.sidebar.card.shown.filter(|_| listed && s.menu.is_none());
    let Some((id, [x, y])) = shown else { return };
    let Some(host) = s.library.host(id) else {
        return;
    };
    let l = s.look();
    let found = s.found(id);
    let mut login = host.address.clone();
    if !host.user.is_empty() {
        login = format!("{}@{login}", host.user);
    }
    let system = found.map_or(String::new(), |f| match f.system_name.is_empty() {
        true => f.system.clone(),
        false => f.system_name.clone(),
    });
    let tag = s.library.tag_of(host).map_or(String::new(), |t| t.name);
    let mut known: Vec<(&str, String)> = Vec::new();
    // Its line is not in the folder.
    if host.pinned {
        known.push((t("Folder"), host.folder.clone()));
    }
    if host.protocol == Protocol::Serial {
        let serial = host.serial.clone().unwrap_or_default();
        let port = match serial.port.as_str() {
            "" => t("Choose at session start").to_owned(),
            port => port.to_owned(),
        };
        known.push((t("Serial port"), port));
        known.push((t("Settings"), serial.summary()));
    } else {
        known.push((t("Address"), login));
        known.push((t("Port"), host.port().to_string()));
        known.push((t("Through"), host.jump.clone()));
    }
    known.push((t("Tag"), tag));
    known.push((t_in("host", "System"), system));
    let known = known.into_iter().filter(|(_, what)| !what.is_empty());
    let known = known.map(|(name, what)| line(l, name, &what));
    let notes = found.and_then(guests::refusal).into_iter();
    let notes = notes.chain(s.about_check(host));
    let notes = notes.map(|note| text(note).font(SMALL).color(l.muted).wrap());
    let import = host.import_notes.iter();
    let import = import.map(|note| text(note).font(SMALL).color(l.test).wrap_anywhere());
    let mark = symbol(s, host);
    let logo = el()
        .size(26.0, 26.0)
        .center()
        .radius(7.0)
        .fill(l.hover)
        .child(icon(mark, 15.0).color(logos::ink(s, mark, Under::Card, l.muted)));
    let name = text(host.title()).font(STRONG).color(l.text).truncate();
    let card = col()
        .key("host-card")
        .absolute(x, y)
        .frame_motion(Curve::tween(0.12, Easing::EASE_OUT))
        .w(WIDTH)
        .px(12.0)
        .py(11.0)
        .gap(5.0)
        .radius(10.0)
        .fill(l.kit.c.layer_02)
        .border(1.0, l.line)
        .shadow(6.0, 20.0, rune::Color::BLACK.alpha(0.3))
        .role("tooltip")
        // The pointer goes through it to what is below.
        .inert()
        .child(
            row()
                .gap(9.0)
                .pb(3.0)
                .items_center()
                .child(logo)
                .child(name.min_w(0.0)),
        )
        .children(known)
        .children(import)
        .children(notes);
    layer.push(card);
}

fn line(l: &Look, name: &'static str, what: &str) -> El {
    row()
        .w_full()
        .gap(8.0)
        .child(text(name).font(SMALL).color(l.muted).w(58.0))
        .child(
            text(what)
                .font(TextStyle::new(SMALL.size, 500.0))
                .color(l.text)
                .wrap()
                .grow(1.0)
                .min_w(0.0),
        )
}
