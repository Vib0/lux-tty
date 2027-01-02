//! The dialog for the tags that hosts can have.

use rune::{El, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, Switch, TextInput};
use tty_core::{Library, Tag, TagColor};
use tty_lang::{t, tf};

use crate::dialogs::{Dialog, buttons, cancel, paragraph, primary};
use crate::icons;
use crate::identity::Waiting;
use crate::look::{BODY, Look, SMALL};
use crate::state::{Window, field};
use crate::view::icon_button;

pub struct TagsForm {
    lines: Vec<Line>,
    /// Names of tags to take off.
    removed: Vec<String>,
    /// The line whose colours show.
    open: Option<usize>,
    error: Option<String>,
}

struct Line {
    /// What it was called when the dialog opened. Empty for a new one.
    old: String,
    name: TextEdit,
    color: TagColor,
    production: bool,
}

impl TagsForm {
    pub fn new(library: &Library) -> TagsForm {
        let line = |tag: &Tag| Line {
            old: tag.name.clone(),
            name: field(&tag.name),
            color: tag.color,
            production: tag.production,
        };
        TagsForm {
            lines: library.tags().iter().map(line).collect(),
            removed: Vec::new(),
            open: None,
            error: None,
        }
    }

    fn add(&mut self) {
        let used = |c: &TagColor| self.lines.iter().any(|line| line.color == *c);
        let free = TagColor::ALL.into_iter().find(|c| !used(c));
        self.lines.push(Line {
            old: String::new(),
            name: field(""),
            color: free.unwrap_or_default(),
            production: false,
        });
        self.open = None;
    }

    fn remove(&mut self, at: usize) {
        let line = self.lines.remove(at);
        if !line.old.is_empty() {
            self.removed.push(line.old);
        }
        self.open = None;
    }

    fn edits(&self) -> Vec<(String, Tag)> {
        let edit = |line: &Line| {
            let tag = Tag {
                name: line.name.text.clone(),
                color: line.color,
                production: line.production,
            };
            (line.old.clone(), tag)
        };
        self.lines.iter().map(edit).collect()
    }
}

impl Window {
    fn tags_form(&mut self) -> Option<&mut TagsForm> {
        match &mut self.dialog {
            Some(Dialog::Tags(form)) => Some(form),
            _ => None,
        }
    }

    fn tag_line(&mut self, at: usize) -> Option<&mut Line> {
        self.tags_form()?.lines.get_mut(at)
    }

    /// Opens the dialog, over the one it was asked for in.
    pub fn show_tags(&mut self, tx: &mut Tx) {
        self.waiting = match self.dialog.take() {
            Some(Dialog::Host(form)) => Some(Waiting::Tags(form)),
            Some(Dialog::Settings) => Some(Waiting::Settings),
            _ => None,
        };
        self.note_capture_change();
        let form = TagsForm::new(&self.library);
        self.show(Dialog::Tags(Box::new(form)), tx);
    }

    fn add_tag(&mut self, tx: &mut Tx) {
        if let Some(form) = self.tags_form() {
            form.add();
            let at = form.lines.len() - 1;
            tx.focus_when_shown(self.name_key(at), false);
        }
    }

    /// The first one has the keyboard when the dialog opens.
    fn name_key(&self, at: usize) -> String {
        match at {
            0 => self.first(),
            _ => format!("tag-name-{at}"),
        }
    }

    pub fn save_tags(&mut self, tx: &mut Tx) {
        // Another window may have changed the list.
        self.look_at_hosts();
        let mut library = self.library.clone();
        let Some(form) = self.tags_form() else { return };
        let (edits, removed) = (form.edits(), form.removed.clone());
        if let Err(reason) = library.change_tags(&edits, &removed) {
            form.error = Some(reason);
            return;
        }
        // The host that waits for this dialog goes along too.
        if let Some(Waiting::Tags(form)) = &mut self.waiting {
            let mut one = Library::default();
            one.clone_from(&self.library);
            let id = one.put(form.host.clone());
            if one.change_tags(&edits, &removed).is_ok()
                && let Some(host) = one.host(id)
            {
                form.host.tag.clone_from(&host.tag);
            }
        }
        if library != self.library {
            self.change_hosts(|l| *l = library);
        }
        self.close_dialog(tx);
    }
}

pub fn view(s: &Window, l: &'static Look, form: &TagsForm, layer: &mut Vec<El>) {
    let lines = form.lines.iter().enumerate();
    let lines = lines.map(|(at, line)| line_view(s, l, at, line, form.open == Some(at)));
    let add = Button::new(t("Add a tag"))
        .variant(ButtonVariant::Ghost)
        .on_press(Window::add_tag)
        .build(&l.kit);
    let titles = row()
        .w_full()
        .child(
            text(t("Name"))
                .font(SMALL)
                .color(l.muted)
                .grow(1.0)
                .pl(36.0),
        )
        .child(text(t("Production")).font(SMALL).color(l.muted).pr(36.0));
    let mut body = col()
        .w_full()
        .gap(8.0)
        .child(paragraph(
            l,
            t("Production tags add the red frame and confirmations."),
        ))
        .children((!form.lines.is_empty()).then_some(titles))
        .children(lines)
        .child(row().child(add));
    if let Some(error) = &form.error {
        let error = text(error.as_str()).font(BODY).color(l.prod).wrap();
        body = body.child(error.role("alert"));
    }
    s.frame(t("Tags"), 460.0, Window::close_dialog)
        .body_scrollable(true)
        .child(body)
        .footer(buttons(vec![
            cancel(l, Window::close_dialog),
            primary(l, t("Save"), false, Window::save_tags),
        ]))
        .build(&l.kit, layer);
}

fn line_view(s: &Window, l: &'static Look, at: usize, line: &Line, open: bool) -> El {
    let shape = match line.production {
        true => &icons::MARK_PROD,
        false => &icons::MARK_OTHER,
    };
    let color = el()
        .key(format!("tag-color-{at}"))
        .size(28.0, 28.0)
        .center()
        .radius(7.0)
        .fill(if open { l.active } else { l.hover })
        .hover_fill(l.active)
        .role("button")
        .focusable(true)
        .label(tf!("Colour: {color}", color = line.color.name()))
        .help(t("Colour"))
        .child(icon(shape, 11.0).color(l.tag(line.color)))
        .on_press(move |s: &mut Window| {
            if let Some(form) = s.tags_form() {
                form.open = (form.open != Some(at)).then_some(at);
            }
        });
    let name = TextInput::new(&line.name)
        .label(t("Name"))
        .placeholder(t("Customer, site, team…"))
        .on_edit_opt(move |s: &mut Window| s.tag_line(at).map(|line| &mut line.name))
        .on_submit(Window::save_tags)
        .build(&l.kit)
        .key(s.name_key(at));
    let production = Switch::new(line.production)
        .label(t("Counts as production"))
        .hide_label()
        .on_toggle(move |s: &mut Window| {
            if let Some(line) = s.tag_line(at) {
                line.production = !line.production;
            }
        })
        .build(&l.kit);
    let hosts = s.library.hosts().iter();
    let hosts = hosts
        .filter(|h| !line.old.is_empty() && h.tag == line.old)
        .count();
    let help = match hosts {
        0 => t("Remove").to_owned(),
        1 => t("Remove, also from 1 host").to_owned(),
        n => tf!("Remove, also from {n} hosts", n),
    };
    let remove = icon_button(l, format!("tag-remove-{at}"), &icons::CLOSE, &help).on_press(
        move |s: &mut Window| {
            if let Some(form) = s.tags_form() {
                form.remove(at);
            }
        },
    );
    let top = row()
        .w_full()
        .gap(8.0)
        .items_center()
        .child(color)
        .child(col().grow(1.0).min_w(0.0).child(name.w_full()))
        .child(production)
        .child(remove);
    col()
        .key(format!("tag-line-{at}"))
        .w_full()
        .gap(8.0)
        .child(top)
        .children(open.then(|| colors(l, at, line.color)))
}

fn colors(l: &'static Look, at: usize, chosen: TagColor) -> El {
    let swatch = |color: TagColor| {
        let on = color == chosen;
        let ring = if on { l.text } else { l.text.alpha(0.16) };
        el().key(format!("tag-color-{at}-{}", color.name()))
            .size(20.0, 20.0)
            .radius(10.0)
            .fill(l.tag(color))
            .border(if on { 2.0 } else { 1.0 }, ring)
            .role("radio")
            .checked(on)
            .focusable(true)
            .label(color.name())
            .help(color.name())
            .on_press(move |s: &mut Window| {
                if let Some(line) = s.tag_line(at) {
                    line.color = color;
                }
            })
    };
    row()
        .pl(36.0)
        .pb(4.0)
        .gap(8.0)
        .children(TagColor::ALL.map(swatch))
}
