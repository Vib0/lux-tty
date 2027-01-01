//! What files were like before they were saved in the editor.
//!
//! They may hold passwords, so they are only ever in memory, and gone when the app closes.

use std::collections::VecDeque;
use std::path::Path;
use std::time::SystemTime;
use tty_lang::{t, tf};

use rune::{El, FileDialogOptions, ScrollSpec, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, ScrollBar as _};
use tty_core::Host;
use tty_ssh::{RemotePath, Zeroizing};

use crate::dialogs::{Dialog, buttons, paragraph, primary};
use crate::editor::{Editor, Form};
use crate::files::size;
use crate::layout::PaneId;
use crate::look::{BODY, Look, SMALL};
use crate::state::Window;

/// Bytes of all versions together, and versions of one file. The oldest go first.
const MOST_BYTES: usize = 32 << 20;
const MOST_OF_ONE: usize = 20;

/// Where a file is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// Address, port and the way there.
    host: Option<(String, u16, String)>,
    inside: Option<String>,
    path: RemotePath,
}

impl Place {
    pub fn new(host: Option<&Host>, inside: Option<&str>, path: &RemotePath) -> Place {
        Place {
            host: host.map(|h| (h.address.clone(), h.port(), h.jump.clone())),
            inside: inside.map(str::to_owned),
            path: path.clone(),
        }
    }
}

pub struct Version {
    number: u64,
    place: Place,
    /// What the host is called.
    host: String,
    form: Form,
    text: Zeroizing<String>,
    /// When it was replaced.
    when: SystemTime,
}

#[derive(Default)]
pub struct Versions {
    /// The oldest first.
    all: VecDeque<Version>,
    last: u64,
}

impl Versions {
    pub fn has(&self, place: &Place) -> bool {
        self.all.iter().any(|v| v.place == *place)
    }

    /// Keeps what a file was like, unless that is what was kept of it last.
    pub fn keep(&mut self, place: Place, host: String, form: Form, text: &str) {
        let newest = self.all.iter().rev().find(|v| v.place == place);
        if text.len() > MOST_BYTES || newest.is_some_and(|v| *v.text == text && v.form == form) {
            return;
        }
        if self.all.iter().filter(|v| v.place == place).count() >= MOST_OF_ONE {
            let oldest = self.all.iter().position(|v| v.place == place);
            oldest.and_then(|at| self.all.remove(at));
        }
        self.last += 1;
        self.all.push_back(Version {
            number: self.last,
            place,
            host,
            form,
            text: Zeroizing::new(text.to_owned()),
            when: SystemTime::now(),
        });
        let mut bytes: usize = self.all.iter().map(|v| v.text.len()).sum();
        while bytes > MOST_BYTES {
            bytes -= self.all.pop_front().map_or(bytes, |v| v.text.len());
        }
    }

    fn get(&self, number: u64) -> Option<&Version> {
        self.all.iter().find(|v| v.number == number)
    }
}

/// The first line that is not the same, counted from 1.
fn differs(a: &str, b: &str) -> Option<usize> {
    if a == b {
        return None;
    }
    let same = a.split('\n').zip(b.split('\n'));
    Some(same.take_while(|(a, b)| a == b).count() + 1)
}

impl Window {
    /// Lists the earlier versions of the file in an editor, or of all files.
    pub fn show_versions(&mut self, of: Option<PaneId>, tx: &mut Tx) {
        if self.versions.all.is_empty() {
            return self.say(t("No saved versions yet"));
        }
        self.show(Dialog::Versions(of), tx);
    }

    fn put_back(&mut self, id: PaneId, number: u64, tx: &mut Tx) {
        let version = self.versions.get(number);
        let version = version.map(|v| (v.form, v.text.to_string()));
        if let Some((place, host, form, text)) = self.editor(id).and_then(|e| e.not_uploaded()) {
            // The copy in the other program is replaced too, and there is no undo.
            self.versions.keep(place, host, form, &text);
        }
        let editor = self
            .panes
            .get_mut(&id)
            .and_then(|p| p.editor.as_deref_mut());
        if let (Some((form, text)), Some(editor)) = (version, editor) {
            let all = editor.put_back(form, &text);
            self.say(match all {
                true => t("Old version loaded. Save to apply, or undo"),
                false => t("Old version and line endings loaded. Undo restores text only"),
            });
        }
        self.close_dialog(tx);
    }

    /// Writes a version to a file on this computer.
    fn export_version(&mut self, number: u64, tx: &mut Tx) {
        let Some(version) = self.versions.get(number) else {
            return;
        };
        let options = FileDialogOptions {
            title: t("Save version locally").into(),
            file_name: Some(version.place.path.local_name()),
            ..Default::default()
        };
        crate::picker::save_file(&self.link, tx, options, move |s: &mut Window, picked, _| {
            match picked {
                Ok(Some(path)) => s.write_version(number, &path),
                Ok(None) => {}
                Err(e) => s.say(tf!("File dialog failed. {e}", e)),
            }
        });
    }

    fn write_version(&mut self, number: u64, path: &Path) {
        let Some(version) = self.versions.get(number) else {
            return;
        };
        let bytes = Zeroizing::new(version.form.write(&version.text));
        let done = tty_core::write(path, &bytes);
        self.say(match done {
            Ok(()) => tf!("Saved as {path}", path = path.display()),
            Err(e) => tf!("Not saved. {e}", e),
        });
    }

    fn forget_versions(&mut self, of: Option<PaneId>, tx: &mut Tx) {
        let place = of.and_then(|id| self.panes.get(&id)?.editor.as_deref().map(Editor::place));
        match place {
            Some(place) => self.versions.all.retain(|v| v.place != place),
            None => self.versions.all.clear(),
        }
        self.close_dialog(tx);
    }

    fn close_versions(&mut self, tx: &mut Tx) {
        self.close_dialog(tx);
    }
}

/// The list. `of` is the editor whose file it is about, or it is about all files.
pub fn view(s: &Window, l: &'static Look, of: Option<PaneId>, layer: &mut Vec<El>) {
    let editor = of.and_then(|id| s.panes.get(&id)?.editor.as_deref().map(|e| (id, e)));
    let place = editor.map(|(_, e)| e.place());
    let shown = s.versions.all.iter().rev();
    let shown = shown.filter(|v| place.as_ref().is_none_or(|p| v.place == *p));
    let list = col()
        .key("versions")
        .w_full()
        .max_h(420.0)
        .gap(2.0)
        .children(shown.map(|v| line(l, v, editor)))
        .scroll(ScrollSpec::default())
        .scroll_bar(&l.kit);
    let title = match editor {
        Some((_, e)) => tf!("Earlier versions of {e}", e = e.path.name()),
        None => t("Earlier file versions").to_owned(),
    };
    let words = t("Kept in memory only, until Lux closes.");
    let forget = Button::new(t("Clear"))
        .variant(ButtonVariant::Ghost)
        .on_press(move |s: &mut Window, tx: &mut Tx| s.forget_versions(of, tx))
        .build(&l.kit);
    let done = primary(l, t("Done"), false, Window::close_versions).key(s.first());
    s.frame(&title, 560.0, Window::close_versions)
        .child(paragraph(l, words))
        .child(list.pt(8.0))
        .footer(buttons(vec![forget, done]))
        .build(&l.kit, layer);
}

fn line(l: &'static Look, version: &Version, editor: Option<(PaneId, &Editor)>) -> El {
    let number = version.number;
    let small = |words: String| text(words).font(SMALL).color(l.faint).truncate();
    let ago = match crate::files::age(version.when) {
        now if now == t("now") => t("Just now").to_owned(),
        age => tf!("{age} ago", age),
    };
    let bytes = size(version.text.len() as u64);
    let (title, about) = match editor {
        Some((_, editor)) => {
            let differs = match differs(&version.text, &editor.text.text) {
                Some(line) => tf!("differs from line {line}", line),
                None => t("identical").to_owned(),
            };
            (ago, [bytes, differs].join(t("facts|, ")))
        }
        None => (
            version.place.path.to_string(),
            [version.host.as_str(), &ago.to_lowercase(), &bytes].join(t("facts|, ")),
        ),
    };
    let button = |name: &str| Button::new(name).variant(ButtonVariant::Ghost);
    let back = editor.map(|(id, _)| {
        button(t("Put back"))
            .on_press(move |s: &mut Window, tx: &mut Tx| s.put_back(id, number, tx))
            .build(&l.kit)
    });
    let export = button(t("Save as…"))
        .on_press(move |s: &mut Window, tx: &mut Tx| s.export_version(number, tx))
        .build(&l.kit);
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(3.0)
        .child(text(title).font(BODY).color(l.text).truncate())
        .child(small(about));
    row()
        .key(format!("version-{number}"))
        .w_full()
        .py(6.0)
        .gap(4.0)
        .items_center()
        .child(words)
        .children(back)
        .child(export)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(path: &str) -> Place {
        Place::new(None, None, &RemotePath::absolute(path).unwrap())
    }

    fn keep(versions: &mut Versions, path: &str, text: &str) {
        versions.keep(place(path), "web".into(), Form::default(), text);
    }

    #[test]
    fn the_oldest_go_first() {
        let mut versions = Versions::default();
        keep(&mut versions, "/other", "other");
        for n in 0..MOST_OF_ONE + 3 {
            keep(&mut versions, "/file", &n.to_string());
            keep(&mut versions, "/file", &n.to_string());
        }
        let of = |versions: &Versions, path| {
            let of = versions.all.iter().filter(|v| v.place == place(path));
            of.map(|v| v.text.to_string()).collect::<Vec<_>>()
        };
        let kept = of(&versions, "/file");
        assert_eq!((kept.len(), kept[0].as_str()), (MOST_OF_ONE, "3"));
        assert!(versions.has(&place("/other")));
        // Too much for all of them.
        for n in 0..3 {
            let large = n.to_string().repeat(MOST_BYTES / 2);
            keep(&mut versions, "/large", &large);
        }
        assert!(!versions.has(&place("/other")) && !versions.has(&place("/file")));
        assert_eq!(of(&versions, "/large").len(), 2);
        keep(&mut versions, "/x", &"x".repeat(MOST_BYTES + 1));
        assert!(!versions.has(&place("/x")));
    }

    #[test]
    fn a_file_is_known_by_its_host_and_container() {
        let path = RemotePath::absolute("/etc/hosts").unwrap();
        let host = |address: &str, name: &str| Host {
            address: address.into(),
            name: name.into(),
            ..Host::default()
        };
        let at = |host: &Host, inside| Place::new(Some(host), inside, &path);
        assert_eq!(at(&host("a", "one"), None), at(&host("a", "two"), None));
        assert_ne!(at(&host("a", ""), None), at(&host("b", ""), None));
        assert_ne!(at(&host("a", ""), None), at(&host("a", ""), Some("pct")));
    }

    #[test]
    fn the_first_other_line_is_named() {
        assert_eq!(differs("a\nb", "a\nb"), None);
        assert_eq!(differs("a\nb", "a\nc"), Some(2));
        assert_eq!(differs("a", "a\nb"), Some(2));
    }
}
