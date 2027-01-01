//! The dialogs: which there are, their frame, and the parts that they share.

use std::ops::Range;
use tty_lang::{t, tf};

use rune::{El, Link as TextLink, Span, TextStyle, Tx, col, rich, row, text};
use rune_kit::ScrollBar as _;
use rune_kit::{Button, ButtonVariant, Dialog as Frame};

use crate::cheatsheet::Sheet;
use crate::confirms::Confirm;
use crate::hostform::HostForm;
use crate::layout::PaneId;
use crate::look::{BODY, Look, SMALL, STRONG};
use crate::offer::Offer;
use crate::ports::PortsForm;
use crate::prompts::{Prompt, SudoForm};
use crate::safe::SafeForm;
use crate::saved::SessionForm;
use crate::setup::SetupForm;
use crate::state::Window;
use crate::tags::TagsForm;

pub enum Dialog {
    Message {
        title: String,
        words: String,
        /// Shown as it is, such as what a program said.
        quote: String,
    },
    Prompt(Box<Prompt>),
    Confirm(Box<Confirm>),
    Host(Box<HostForm>),
    Settings,
    Hotkeys(Box<Sheet>),
    Updates,
    /// The disks of a pane's machine.
    Disks(PaneId),
    /// Earlier versions of the file in this editor, or of all files.
    Versions(Option<PaneId>),
    /// The ports that lead through a pane's connection.
    Ports(Box<PortsForm>),
    Safe(Box<SafeForm>),
    Sudo(Box<SudoForm>),
    Setup(Box<SetupForm>),
    Tags(Box<TagsForm>),
    Session(Box<SessionForm>),
    /// Which serial port a session should open.
    SerialPick(Box<crate::serial::SerialPick>),
    /// To save what was typed to sign in.
    Offer(Box<Offer>),
}

impl Dialog {
    pub fn message(title: &str, words: String) -> Dialog {
        Dialog::Message {
            title: title.into(),
            words,
            quote: String::new(),
        }
    }

    pub fn with_quote(mut self, said: String) -> Dialog {
        if let Dialog::Message { quote, .. } = &mut self {
            *quote = said;
        }
        self
    }

    /// What of a copy or a delete did not work, by name. `did` is such as "copied".
    pub fn partly(did: &str, done: usize, failed: &[(String, String)], stopped: bool) -> Dialog {
        const SHOWN: usize = 6;
        let words = match (done, stopped) {
            (0, false) => String::new(),
            (0, true) => t("Stopped: too many errors.").into(),
            (1, false) => tf!("1 item {did}.", did),
            (n, false) => tf!("{n} items {did}.", n, did),
            (n, true) => tf!("{n} {did}. Stopped: too many errors.", n, did),
        };
        let lines = failed.iter().take(SHOWN);
        let mut lines: Vec<_> = lines.map(|(what, why)| format!("{what}: {why}")).collect();
        if failed.len() > SHOWN {
            lines.push(tf!("and {n} more", n = failed.len() - SHOWN));
        }
        let title = match failed.len() {
            1 => tf!("1 item not {did}", did),
            n => tf!("{n} items not {did}", n, did),
        };
        Dialog::message(&title, words).with_quote(lines.join("\n"))
    }
}

impl Window {
    pub fn show(&mut self, dialog: Dialog, tx: &mut Tx) {
        self.dialog = Some(dialog);
        self.focus_dialog(tx);
        match &self.dialog {
            Some(Dialog::Host(form)) if form.host.protocol == tty_core::Protocol::Serial => {
                self.refresh_host_serial_ports();
            }
            Some(Dialog::SerialPick(_)) => {
                self.refresh_pick_serial_ports();
            }
            _ => {}
        }
    }

    /// Shows something that came up by itself, without taking the place of what the user is at.
    pub fn show_in_turn(&mut self, dialog: Dialog, tx: &mut Tx) {
        match self.dialog.is_some() || self.palette.is_some() {
            true => self.later.push_back(dialog),
            false => self.show(dialog, tx),
        }
    }

    /// Puts the keyboard in a dialog that just came up. Its keys are its own, so nothing of the
    /// one before it carries over.
    pub fn focus_dialog(&mut self, tx: &mut Tx) {
        self.asked += 1;
        tx.focus_when_shown(self.first(), false);
    }

    pub fn frame(&self, title: &str, width: f32, close: Act) -> Frame {
        Frame::new(format!("dialog-{}", self.asked), title)
            .open(true)
            .width(width)
            .fit()
            .body_padded(true)
            .on_close_tx(close)
    }

    /// The key of what has the keyboard first in the dialog.
    pub fn first(&self) -> String {
        format!("dialog-first-{}", self.asked)
    }

    pub fn close_dialog(&mut self, tx: &mut Tx) {
        self.dialog = None;
        if self.take_dialog_back(None, tx) {
            return;
        }
        if let Some(next) = self.later.pop_front() {
            return self.show(next, tx);
        }
        if self.questions.is_empty() {
            self.refocus(tx);
        } else {
            self.focus_dialog(tx);
        }
    }
}

// Views

pub type Act = fn(&mut Window, &mut Tx);

pub fn view(s: &Window, layer: &mut Vec<El>) {
    let l = s.look();
    match &s.dialog {
        Some(Dialog::Message {
            title,
            words,
            quote: said,
        }) => {
            s.frame(title, 460.0, Window::close_dialog)
                .child(said_with(l, words, said))
                .footer(buttons(vec![
                    primary(l, t("Close"), false, Window::close_dialog).key(s.first()),
                ]))
                .build(&l.kit, layer);
        }
        Some(Dialog::Prompt(prompt)) => crate::prompts::view(s, l, prompt, layer),
        Some(Dialog::Confirm(confirm)) => crate::confirms::view(s, l, confirm, layer),
        Some(Dialog::Host(form)) => crate::hostform::view(s, l, form, layer),
        Some(Dialog::Settings) => crate::settings::view(s, l, layer),
        Some(Dialog::Hotkeys(sheet)) => crate::cheatsheet::view(s, l, sheet, layer),
        Some(Dialog::Updates) => crate::update::view(s, l, layer),
        Some(Dialog::Disks(id)) => crate::usage::disks(s, l, *id, layer),
        Some(Dialog::Versions(of)) => crate::versions::view(s, l, *of, layer),
        Some(Dialog::Ports(form)) => crate::ports::view(s, l, form, layer),
        Some(Dialog::Safe(form)) => crate::safe::view(s, l, form, layer),
        Some(Dialog::Setup(form)) => crate::setup::view(s, l, form, layer),
        Some(Dialog::Offer(offer)) => crate::offer::view(s, l, offer, layer),
        Some(Dialog::Tags(form)) => crate::tags::view(s, l, form, layer),
        Some(Dialog::Session(form)) => crate::saved::session_view(s, l, form, layer),
        Some(Dialog::SerialPick(pick)) => crate::serial::pick_view(s, l, pick, layer),
        Some(Dialog::Sudo(form)) => crate::prompts::sudo_view(s, l, form, layer),
        None => {
            if let Some(question) = s.questions.front() {
                crate::signin::view(s, l, question, layer);
            }
        }
    }
}

pub fn buttons(buttons: Vec<El>) -> El {
    row().w_full().gap(8.0).justify_end().children(buttons)
}

pub fn cancel(l: &Look, act: Act) -> El {
    Button::new(t("Cancel"))
        .variant(ButtonVariant::Ghost)
        .on_press(act)
        .build(&l.kit)
}

pub fn primary(l: &Look, label: &str, danger: bool, act: Act) -> El {
    let variant = if danger {
        ButtonVariant::Danger
    } else {
        ButtonVariant::Contrast
    };
    Button::new(label)
        .variant(variant)
        .on_press(act)
        .build(&l.kit)
}

pub fn paragraph(l: &Look, words: &str) -> El {
    let words = text(words).font(BODY).color(l.muted);
    // The name of a server can be longer than a line.
    words.wrap_anywhere().w_full()
}

/// Words, and below them something as it is. Either can be empty.
pub fn said_with(l: &Look, words: &str, said: &str) -> El {
    col()
        .w_full()
        .gap(12.0)
        .children((!words.is_empty()).then(|| paragraph(l, words)))
        .children((!said.is_empty()).then(|| quote(l, said)))
}

pub fn quote(l: &Look, words: &str) -> El {
    quote_with(l, words, &[])
}

/// The same, with web addresses in it to press.
pub fn quote_with(l: &Look, words: &str, links: &[Range<usize>]) -> El {
    let mono = TextStyle::new(12.0, 400.0).mono();
    let spans = links.iter().map(|at| {
        let span = Span::new(at.start, at.end);
        span.color(l.accent).underline(l.accent)
    });
    let mut said = rich(words, spans.collect())
        .font(mono)
        .color(l.text)
        .wrap_anywhere()
        .selectable(true);
    for at in links {
        said = said.link(TextLink::new(at.clone(), &words[at.clone()]));
    }
    col()
        .w_full()
        .max_h(180.0)
        .padding(10.0)
        .radius(7.0)
        .fill(l.hover)
        .child(said.on_link(|s: &mut Window, url: &str, tx| {
            s.show(Dialog::servers_link(url), tx);
        }))
        .key("quote")
        .scroll(rune::ScrollSpec::default())
        .scroll_bar(&l.kit)
}

pub fn labelled(l: &Look, label: &str, control: El) -> El {
    col()
        .w_full()
        .gap(5.0)
        .child(text(label).font(SMALL).color(l.muted))
        .child(control.w_full())
}

/// A line with a name, what it is about, and what to set it with.
pub fn setting(l: &Look, label: &str, about: &str, control: El) -> El {
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(text(label).font(STRONG).color(l.text));
    let words = match about {
        "" => words,
        _ => words.child(text(about).font(SMALL).color(l.muted).wrap()),
    };
    row()
        .w_full()
        .min_h(36.0)
        .gap(16.0)
        .items_center()
        .child(words)
        .child(control)
}
