//! The language of the interface: which one it is, and changing it.

use std::sync::OnceLock;

use rune::{Label, Tx, labels, text};
use rune_kit::SegmentedControl;
use tty_core::LanguageChoice;
use tty_lang::{Language, t, t_in, tf};

use crate::look::{Look, SMALL};
use crate::settings::Line;
use crate::state::Window;

/// Where to say what is wrong with a translation.
const CORRECTIONS: &str = "https://github.com/Vib0/lux-tty/issues/23";

/// Only the app itself asks for it, so that tests are in English on every computer.
static SYSTEM: OnceLock<Language> = OnceLock::new();

pub fn find_system() {
    SYSTEM.get_or_init(|| Language::of_system(&rune::system_languages()));
}

/// Shows everything in the language chosen from now on.
pub fn settle(choice: LanguageChoice) {
    let language = match choice {
        LanguageChoice::System => SYSTEM.get().copied().unwrap_or_default(),
        LanguageChoice::English => Language::English,
        LanguageChoice::Chinese => Language::Chinese,
    };
    if language == tty_lang::language() {
        return;
    }
    tty_lang::set(language);
    // English says nothing about which fonts Chinese names of files and hosts are drawn with.
    text::set_language((language != Language::English).then(|| language.tag()));
    labels::set_labels(own_label);
}

/// The toolkit's own texts. `None` leaves one as it is.
fn own_label(label: Label<'_>) -> Option<String> {
    if tty_lang::language() == Language::English {
        return None;
    }
    Some(match label {
        Label::Cut => t("Cut").into(),
        Label::Copy => t("Copy").into(),
        Label::Paste => t("Paste").into(),
        Label::SelectAll => t("Select all").into(),
        Label::Undo => t("Undo").into(),
        Label::Redo => t("Redo").into(),
        Label::Menu(name) => t(name).into(),
        Label::Minimize => t("Minimize").into(),
        Label::Maximize => t("Maximize").into(),
        Label::Restore => t("Restore").into(),
        Label::Zoom => t("Zoom").into(),
        Label::Close => t("Close").into(),
        Label::BringAllToFront => t("Bring all to front").into(),
        Label::StartDictation => t("Start dictation…").into(),
        Label::EmojiAndSymbols => t("Emoji and symbols").into(),
        Label::About(app) => tf!("About {app}", app),
        Label::Services => t("Services").into(),
        Label::Hide(app) => tf!("Hide {app}", app),
        Label::HideOthers => t("Hide others").into(),
        Label::ShowAll => t("Show all").into(),
        Label::Quit(app) => tf!("Quit {app}", app),
        Label::MoreNestedLines(n) => tf!("{n} more nested lines", n),
        Label::OpenLink => t("Open link").into(),
        Label::CopyLink => t("Copy link").into(),
        Label::Clear => t("Clear").into(),
        Label::CloseTab => t("Close tab").into(),
        Label::Loading => t("Loading…").into(),
        Label::Search(_) => t("Search").into(),
        Label::ContextMenu => t("Context menu").into(),
        Label::MoveUp => t("Move up").into(),
        Label::MoveDown => t("Move down").into(),
        Label::PreviousMatch => t("Previous match").into(),
        Label::NextMatch => t("Next match").into(),
        Label::NoMatches => t("No matches").into(),
        Label::MatchCount(at, all) => tf!("{at} of {all}", at, all),
        Label::ExpandFold(line) => tf!("Expand fold at line {line}", line),
        Label::CollapseFold(line) => tf!("Collapse fold at line {line}", line),
        Label::TextInput => t("Text input").into(),
        Label::PasswordInput => t("Password input").into(),
        Label::Cancel => t("Cancel").into(),
        _ => return None,
    })
}

impl Window {
    /// Goes by the settings, after they were read or changed.
    pub fn settle_language(&self) {
        settle(self.settings.language);
        #[cfg(target_os = "macos")]
        crate::mac::set_menus(self);
    }
}

/// The choice, and in Chinese where to say what could be better.
pub fn rows(s: &Window, l: &'static Look) -> [Option<Line>; 2] {
    let choices = [
        LanguageChoice::System,
        LanguageChoice::English,
        LanguageChoice::Chinese,
    ];
    let at = choices.iter().position(|c| *c == s.settings.language);
    // A language is called what it calls itself, to be found in every other one.
    let names = [t_in("language", "System"), "English", "简体中文"];
    let control = SegmentedControl::new(&names, at)
        .label(t("Language"))
        .fit()
        .on_pick(move |s: &mut Window, at, _| {
            s.settings.language = choices[at];
            s.save_settings();
            s.settle_language();
        })
        .build(&l.kit);
    let note = (tty_lang::language() != Language::English).then(|| {
        text(t(
            "This translation was generated. Corrections are welcome here.",
        ))
        .font(SMALL)
        .color(l.accent)
        .role("link")
        .on_press(|s: &mut Window, tx: &mut Tx| s.visit(CORRECTIONS, tx))
    });
    let note = note.map(|note| Line::plain(t("Language").into(), note));
    [
        Some(Line::new(l, t("Language"), "", control).also(&["English", "简体中文"])),
        note,
    ]
}

#[cfg(test)]
mod tests {
    use rune::{App, AppSpec, Env, Runtime};

    use super::*;
    use crate::dialogs::Dialog;
    use crate::settings::Page;
    use crate::state::Link;

    #[test]
    #[ignore = "the language is one for all tests, so run it alone"]
    fn a_new_language_shows_at_once_and_actions_are_found_in_both() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let app = App::new(AppSpec::without_init(
            "Lux",
            (900.0, 700.0),
            crate::view::view,
        ));
        let link = Link {
            app: app.handle(),
            runtime: threads.handle().clone(),
        };
        let window = Window::new(link, None);
        let mut run = Runtime::new(window, crate::view::view, (900.0, 700.0), Env::default());
        run.update(|s, _| {
            s.dialog = Some(Dialog::Settings);
            s.settings_page = Page::App;
        });
        run.frame(0.016);
        assert!(run.presented("Export…").is_some());
        run.update(|s, _| {
            s.settings.language = LanguageChoice::Chinese;
            s.settle_language();
        });
        run.frame(0.016);
        assert!(run.presented("导出…").is_some());
        for typed in ["close tab", "关闭标签页"] {
            let found = crate::palette::commands_for(&run.state, typed);
            assert!(found.contains(&"关闭标签页"), "{typed}");
        }
        settle(LanguageChoice::English);
    }
}
