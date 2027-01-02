//! Themes: the one in use, choosing another, making one, and what shows through the window.

use rune::{
    ColorScheme, El, FileDialogOptions, MacVisualEffectMaterial, MaterialParams, ScrollSpec,
    SystemMaterial, TextEdit, Tx, WindowBackdrop, col, el, row, text,
};
use rune_kit::{Button, ButtonVariant, ColorPicker, Hsv, ScrollBar as _, TextInput};
use tty_core::{
    Accent, Appearance, Glass, Grays, ImageArea, Settings, Theme, bad_theme_name, contrast,
};
use tty_lang::{later, t, tf};

use crate::dialogs::{Dialog, cancel, labelled, primary};
use crate::icons;
use crate::keys::MAC;
use crate::look::{self, BAR, BODY, GAP, Look, SMALL, STRONG, Through};
use crate::palette::Palette;
use crate::state::{Window, field};
use crate::view::icon_button;

const NAME_FIELD: &str = "theme-name";
const WIDTH: f32 = 236.0;

pub struct Themes {
    /// The built-in ones, then the user's own.
    pub all: Vec<Theme>,
    pub editor: Option<Box<Editor>>,
    /// The system draws its blur behind the window at the moment.
    pub glass: bool,
    /// What the terminals were last drawn with.
    drawn: Option<(Theme, Accent, Grays, Through, bool)>,
}

impl Default for Themes {
    fn default() -> Self {
        Themes {
            all: Theme::built_in(),
            editor: None,
            glass: false,
            drawn: None,
        }
    }
}

/// A theme being made. The whole window shows it meanwhile.
pub struct Editor {
    theme: Theme,
    name: TextEdit,
    /// The user's own theme that this replaces.
    of: Option<String>,
    part: Part,
    /// The colour of `part`. Kept, because gray has no hue to read back.
    hsv: Hsv,
    code: TextEdit,
    error: Option<String>,
}

/// One colour of a theme.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    Background,
    Text,
    Cursor,
    Accent,
    Ansi(usize),
}

impl Part {
    const MAIN: [Part; 4] = [Part::Background, Part::Text, Part::Cursor, Part::Accent];

    fn name(self) -> &'static str {
        const ANSI: [&str; 16] = [
            later("Black"),
            later("Red"),
            later("Green"),
            later("Yellow"),
            later("Blue"),
            later("Magenta"),
            later("Cyan"),
            later("White"),
            later("Bright black"),
            later("Bright red"),
            later("Bright green"),
            later("Bright yellow"),
            later("Bright blue"),
            later("Bright magenta"),
            later("Bright cyan"),
            later("Bright white"),
        ];
        match self {
            Part::Background => t("Background"),
            Part::Text => t("Text"),
            Part::Cursor => t("Cursor"),
            Part::Accent => t("Accent"),
            Part::Ansi(at) => t(ANSI[at]),
        }
    }

    fn of(self, theme: &mut Theme) -> &mut u32 {
        match self {
            Part::Background => &mut theme.background,
            Part::Text => &mut theme.foreground,
            Part::Cursor => &mut theme.cursor,
            Part::Accent => &mut theme.accent,
            Part::Ansi(at) => &mut theme.ansi[at],
        }
    }
}

impl Editor {
    fn new(mut theme: Theme, mine: bool) -> Editor {
        let name = match mine {
            true => theme.name.clone(),
            false => format!("My {}", theme.name),
        };
        let part = Part::Background;
        let hsv = hsv(*part.of(&mut theme));
        let mut code = field("");
        ColorPicker::sync_hex(&mut code, hsv);
        Editor {
            of: mine.then(|| theme.name.clone()),
            name: field(&name),
            theme,
            part,
            hsv,
            code,
            error: None,
        }
    }

    fn edit(&mut self, part: Part) {
        self.part = part;
        self.hsv = hsv(*part.of(&mut self.theme));
        ColorPicker::sync_hex(&mut self.code, self.hsv);
    }

    fn paint(&mut self, hsv: Hsv) {
        self.hsv = hsv;
        *self.part.of(&mut self.theme) = number(hsv);
    }
}

fn hsv(color: u32) -> Hsv {
    Hsv::from_color(rune::Color::srgb(color))
}

fn number(hsv: Hsv) -> u32 {
    // `#rrggbbaa`
    let code = hsv.to_color().hex();
    u32::from_str_radix(&code[1..7], 16).unwrap_or_default()
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

impl Window {
    /// The theme to show: the one being made, the one marked in the list, or the chosen one.
    pub fn theme(&self) -> &Theme {
        if let Some(editor) = &self.themes.editor {
            return &editor.theme;
        }
        let marked = self.palette.as_ref().and_then(|p| p.marked_theme(self));
        marked.unwrap_or_else(|| self.chosen_theme())
    }

    pub fn chosen_theme(&self) -> &Theme {
        let (name, fallback) = match self.dark {
            true => (&self.settings.dark_theme, 0),
            false => (&self.settings.light_theme, 1),
        };
        let all = &self.themes.all;
        all.iter()
            .find(|t| t.name == *name && t.is_dark() == self.dark)
            .unwrap_or(&all[fallback])
    }

    pub fn look(&self) -> &'static Look {
        self.look_for(false, self.is_image_behind(ImageArea::Window))
    }

    /// For what is in a terminal, which can have an image behind it that the rest has not.
    pub fn look_of_terminals(&self) -> &'static Look {
        self.look_for(false, self.background.is_shown())
    }

    /// For the hosts and the tabs, which are read at a glance.
    pub fn look_of_lists(&self) -> &'static Look {
        self.look_for(true, self.is_image_behind(ImageArea::Window))
    }

    /// What shows through now.
    fn shows_through(&self) -> Through {
        // The system tints its blur dark or light like the window. While a theme of the other kind
        // is tried out, it would only look dull.
        match self.themes.glass && self.theme().is_dark() == self.dark {
            true => through(&self.settings),
            false => Through::Off,
        }
    }

    fn look_for(&self, clear: bool, image: bool) -> &'static Look {
        let theme = self.theme();
        let through = self.shows_through();
        let grays = self.settings.grays;
        let accent = self.accent().on(theme);
        if accent == theme.accent {
            return look::look(theme, grays, through, image, clear);
        }
        let theme = Theme {
            accent,
            ..theme.clone()
        };
        look::look(&theme, grays, through, image, clear)
    }

    /// The chosen accent colour. The editor shows its theme's own.
    fn accent(&self) -> Accent {
        match self.themes.editor {
            Some(_) => Accent::Theme,
            None => self.settings.accent,
        }
    }

    pub fn set_grays(&mut self, grays: Grays) {
        self.settings.grays = grays;
        self.save_settings();
    }

    pub fn set_accent(&mut self, accent: Accent) {
        self.settings.accent = accent;
        self.save_settings();
    }

    /// Whether the terminals still have the colours of another theme.
    pub fn is_theme_new(&self) -> bool {
        let drawn = self.themes.drawn.as_ref();
        drawn.is_none_or(|(theme, accent, grays, through, image)| {
            theme != self.theme()
                || *accent != self.accent()
                || *grays != self.settings.grays
                || *image != self.background.is_shown()
                || (MAC && *through != self.shows_through())
        })
    }

    pub fn draw_theme(&mut self) {
        let grays = self.settings.grays;
        let through = self.shows_through();
        let image = self.background.is_shown();
        self.themes.drawn = Some((self.theme().clone(), self.accent(), grays, through, image));
        self.restyle();
    }

    /// Reads the user's own themes again: they are files that anyone may put there.
    pub fn read_themes(&mut self) {
        self.themes.all = Theme::built_in();
        if let Some(paths) = &self.paths {
            self.themes.all.extend(tty_core::load_themes(&paths.themes));
        }
    }

    pub fn own_themes(&self) -> &[Theme] {
        self.themes
            .all
            .get(Theme::built_in().len()..)
            .unwrap_or(&[])
    }

    pub fn is_own_theme(&self, name: &str) -> bool {
        self.own_themes().iter().any(|t| same(&t.name, name))
    }

    pub fn choose_theme(&mut self, name: &str, tx: &mut Tx) {
        let Some(theme) = self.themes.all.iter().find(|t| t.name == name) else {
            return;
        };
        let (dark, name) = (theme.is_dark(), theme.name.clone());
        match dark {
            true => self.settings.dark_theme = name,
            false => self.settings.light_theme = name,
        }
        // Someone who picks a light theme in the dark wants to see it.
        if dark != self.dark {
            self.dark = dark;
            self.settings.appearance = match dark {
                true => Appearance::Dark,
                false => Appearance::Light,
            };
            tx.set_color_scheme(scheme(self.settings.appearance));
        }
        self.save_settings();
    }

    pub fn list_themes(&mut self, tx: &mut Tx) {
        if self.themes.editor.is_some() {
            return self.say(t("Save or cancel the current theme edit first"));
        }
        self.dialog = None;
        self.read_themes();
        let chosen = self.chosen_theme();
        let at = self.themes.all.iter().position(|t| t == chosen);
        let at = at.unwrap_or(0);
        self.palette = Some(Palette::themes(at));
        self.note_capture_change();
        tx.focus_when_shown(crate::palette::FIELD, false);
        tx.scroll_into_view(format!("item-{at}"));
    }

    pub fn edit_theme(&mut self, tx: &mut Tx) {
        if self.themes.editor.is_some() {
            return;
        }
        self.dialog = None;
        self.palette = None;
        let mut theme = look::with_grays(self.chosen_theme(), self.settings.grays);
        theme.accent = self.settings.accent.on(&theme);
        let mine = self.is_own_theme(&theme.name);
        self.themes.editor = Some(Box::new(Editor::new(theme, mine)));
        self.note_capture_change();
        tx.focus_when_shown(NAME_FIELD, false);
    }

    #[cfg(feature = "demo")]
    pub fn picture_theme_editor(&mut self) {
        let theme = self.chosen_theme().clone();
        self.themes.editor = Some(Box::new(Editor::new(theme, true)));
    }

    fn cancel_theme(&mut self, tx: &mut Tx) {
        self.themes.editor = None;
        self.note_capture_change();
        self.refocus(tx);
    }

    fn save_theme(&mut self, tx: &mut Tx) {
        let Some(editor) = &self.themes.editor else {
            return;
        };
        let name = editor.name.text.trim().to_owned();
        let (of, theme) = (editor.of.clone(), editor.theme.clone());
        let kept = of.as_ref().is_some_and(|of| same(of, &name));
        let bad = match bad_theme_name(&name) {
            Some(why) => Some(why.to_owned()),
            None if !kept && self.is_own_theme(&name) => {
                Some(t("Theme name already exists").into())
            }
            None => self
                .keep_theme(Theme {
                    name: name.clone(),
                    ..theme.clone()
                })
                .err(),
        };
        if let Some(why) = bad {
            if let Some(editor) = &mut self.themes.editor {
                editor.error = Some(why);
            }
            return;
        }
        if let (Some(old), false, Some(paths)) = (of, kept, &self.paths) {
            // Renamed. The old file is all that is left of the old name.
            if let Err(e) = tty_core::delete_theme(&paths.themes, &old) {
                self.say(tf!("Old theme name remains. {e}", e));
            }
        }
        self.read_themes();
        self.themes.editor = None;
        self.note_capture_change();
        // An accent made in the editor is one to see.
        if self.settings.accent.on(&theme) != theme.accent {
            self.settings.accent = Accent::Theme;
        }
        self.choose_theme(&name, tx);
        self.refocus(tx);
    }

    pub fn keep_theme(&self, theme: Theme) -> Result<(), String> {
        let Some(paths) = &self.paths else {
            return Err(t("No theme folder").into());
        };
        tty_core::save_theme(&paths.themes, &theme)
            .map_err(|e| tf!("The theme was not saved. {e}", e))
    }

    pub fn delete_theme(&mut self, name: &str) {
        let Some(paths) = &self.paths else { return };
        match tty_core::delete_theme(&paths.themes, name) {
            Ok(()) => self.themes.editor = None,
            Err(e) => self.say(tf!("The theme was not deleted. {e}", e)),
        }
        self.note_capture_change();
        self.read_themes();
    }

    pub fn import_theme(&mut self, tx: &mut Tx) {
        let options = FileDialogOptions {
            title: t("Import a Ghostty theme").into(),
            ..Default::default()
        };
        crate::picker::open_file(&self.link, tx, options, |s: &mut Window, picked, tx| {
            let path = match picked {
                Ok(Some(path)) => path,
                Ok(None) => return,
                Err(e) => return s.say(tf!("The file dialog did not open. {e}", e)),
            };
            let Some(theme) = tty_core::read_theme(&path) else {
                return s.say(t("This file is not a Ghostty theme"));
            };
            let name = theme.name.clone();
            if let Some(why) = bad_theme_name(&name) {
                return s.say(format!("{why}: {name}"));
            }
            if s.is_own_theme(&name) {
                return s.say(tf!("Theme {name} already exists", name));
            }
            if let Err(e) = s.keep_theme(theme) {
                return s.say(e);
            }
            s.read_themes();
            s.choose_theme(&name, tx);
        });
    }

    /// Brings the window in line with settings that came from elsewhere.
    pub fn show_settings(&mut self, tx: &mut Tx) {
        tx.set_color_scheme(scheme(self.settings.appearance));
        self.show_frame(tx);
        tx.set_font_families(
            crate::fonts::INTERFACE,
            crate::fonts::terminal(&self.settings.font),
        );
    }

    pub fn set_glass(&mut self, glass: Glass, tx: &mut Tx) {
        self.settings.glass = glass;
        self.show_frame(tx);
        self.save_settings();
    }

    fn show_frame(&self, tx: &mut Tx) {
        let (transparent, backdrop) = frame(&self.settings);
        tx.set_window_transparent(transparent);
        tx.set_window_backdrop(backdrop);
    }
}

/// Whether the window lets anything through, and what Windows draws behind it.
pub fn frame(settings: &Settings) -> (bool, WindowBackdrop) {
    match through(settings) {
        Through::Off => (false, WindowBackdrop::None),
        _ if MAC => (true, WindowBackdrop::None),
        _ => (true, WindowBackdrop::Acrylic),
    }
}

/// Whether the window can be transparent here. Without graphics that can do DirectX 12, built in or
/// on a card, Windows would draw all of it in software. Rune draws a solid window without DirectX
/// there.
pub fn can_show_through() -> bool {
    #[cfg(windows)]
    {
        static CARD: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
            // Where Windows does not say, Lux takes it that there is one.
            !crate::start::is_solid() && rune::gpu::pick::dxgi_has_hardware_adapter() != Some(false)
        });
        *CARD
    }
    #[cfg(not(windows))]
    true
}

/// What is set to show through, whether or not the system draws it now.
pub fn through(settings: &Settings) -> Through {
    match settings.glass {
        Glass::Off => Through::Off,
        _ if !can_show_through() => Through::Off,
        Glass::Light => Through::Light,
        Glass::Strong => Through::Strong,
    }
}

/// What a Mac draws behind the whole window: a blur without a tone of its own.
pub fn mac_backdrop(l: &Look) -> El {
    let blur = MaterialParams::new()
        .blur(28.0)
        .saturation(1.5)
        .macos_material(MacVisualEffectMaterial::HudWindow);
    el().key("blur")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .system_material_with(SystemMaterial::Backdrop, blur)
        .fill(l.card)
        .inert()
}

pub fn scheme(appearance: Appearance) -> ColorScheme {
    match appearance {
        Appearance::System => ColorScheme::System,
        Appearance::Light => ColorScheme::Light,
        Appearance::Dark => ColorScheme::Dark,
    }
}

/// A theme in small: its background with some of its colours on it.
pub fn sample(l: &Look, theme: &Theme) -> El {
    let dot = |color: u32| {
        el().size(5.0, 5.0)
            .radius(2.5)
            .fill(rune::Color::srgb(color))
    };
    row()
        .size(46.0, 18.0)
        .center()
        .gap(4.0)
        .radius(5.0)
        .fill(rune::Color::srgb(theme.background))
        .border(1.0, l.text.alpha(0.16))
        .children(
            [
                theme.foreground,
                theme.ansi[1],
                theme.ansi[2],
                theme.ansi[4],
            ]
            .map(dot),
        )
}

/// The accent colours to choose from.
pub fn accents(s: &Window, l: &'static Look) -> El {
    let theme = s.theme();
    let chosen = s.settings.accent;
    let swatch = |accent: Accent| {
        let on = accent == chosen;
        let ring = if on { l.text } else { l.text.alpha(0.16) };
        el().key(format!("accent-{}", accent.name()))
            .size(20.0, 20.0)
            .radius(10.0)
            .fill(rune::Color::srgb(accent.on(theme)))
            .border(if on { 2.0 } else { 1.0 }, ring)
            .role("radio")
            .checked(on)
            .label(accent.name())
            .help(accent.name())
            .on_press(move |s: &mut Window| s.set_accent(accent))
    };
    row()
        .gap(8.0)
        .items_center()
        .child(text(chosen.name()).font(SMALL).color(l.muted))
        .children(Accent::ALL.map(swatch))
}

/// The theme editor, beside the terminals it changes.
pub fn view(s: &Window, layer: &mut Vec<El>) {
    let Some(editor) = &s.themes.editor else {
        return;
    };
    let l = s.look();
    let pick = |part: Part, size: f32| {
        let on = editor.part == part;
        let color = rune::Color::srgb(*part.of(&mut editor.theme.clone()));
        let ring = if on { l.text } else { l.text.alpha(0.16) };
        el().key(format!("part-{}", part.name()))
            .size(size, size)
            .radius(6.0)
            .fill(color)
            .border(if on { 2.0 } else { 1.0 }, ring)
            .role("radio")
            .checked(on)
            .label(part.name())
            .help(part.name())
            .on_press(move |s: &mut Window| {
                if let Some(editor) = &mut s.themes.editor {
                    editor.edit(part);
                }
            })
    };
    let main = Part::MAIN.map(|part| {
        let name = text(part.name()).font(SMALL).color(l.muted);
        col()
            .w(56.0)
            .gap(4.0)
            .items_center()
            .child(pick(part, 26.0))
            .child(name)
    });
    let ansi = |from: usize| {
        let parts = (from..from + 8).map(|at| pick(Part::Ansi(at), 24.0));
        row().w_full().justify_between().children(parts)
    };
    let picker = ColorPicker::new(editor.hsv)
        .label(editor.part.name())
        .size(WIDTH, 110.0)
        .on_change(|s: &mut Window, hsv, _| {
            if let Some(editor) = &mut s.themes.editor {
                editor.paint(hsv);
            }
        })
        .hex_field(&editor.code, |s: &mut Window| {
            // The field is only there with the editor.
            &mut s.themes.editor.as_mut().expect("the editor is open").code
        })
        .build(&l.kit);
    let name = TextInput::new(&editor.name)
        .label(t("Name"))
        .on_edit_opt(|s: &mut Window| s.themes.editor.as_mut().map(|e| &mut e.name))
        .on_submit(Window::save_theme)
        .build(&l.kit)
        .key(NAME_FIELD);
    let hard = contrast(editor.theme.background, editor.theme.foreground) < 4.5;
    let hard = hard.then(|| t("Low contrast").to_owned());
    let word = |words: &String, color| {
        text(words.as_str())
            .font(SMALL)
            .color(color)
            .wrap()
            .w_full()
    };
    let delete = editor.of.clone().map(|name| {
        Button::new(t("Delete"))
            .variant(ButtonVariant::Ghost)
            .on_press(move |s: &mut Window, tx: &mut Tx| {
                s.show(Dialog::delete_theme(&name), tx);
            })
            .build(&l.kit)
    });
    let head = row()
        .w_full()
        .items_center()
        .child(text(t("Edit theme")).font(STRONG).color(l.text).grow(1.0))
        .child(
            icon_button(l, "theme-close", &icons::CLOSE, t("Close without saving"))
                .on_press(Window::cancel_theme),
        );
    let foot = row()
        .w_full()
        .gap(6.0)
        .children(delete)
        .child(el().grow(1.0))
        .child(cancel(l, Window::cancel_theme))
        .child(primary(l, t("Save"), false, Window::save_theme));
    let body = col()
        .w_full()
        .padding(14.0)
        .gap(12.0)
        .child(head)
        .child(labelled(l, t("Name"), name))
        .child(row().w_full().justify_between().children(main))
        .child(
            col()
                .w_full()
                .gap(6.0)
                .child(text(t("Terminal colours")).font(SMALL).color(l.muted))
                .child(ansi(0))
                .child(ansi(8)),
        )
        .child(picker)
        .children(hard.as_ref().map(|w| word(w, l.test)))
        .children(editor.error.as_ref().map(|w| word(w, l.prod).role("alert")))
        .child(foot);
    layer.push(
        col()
            .key("theme-editor")
            .pin(None, Some(BAR + 8.0), Some(GAP + 8.0), None)
            .w(WIDTH + 28.0)
            .max_h_frac(0.9)
            .radius(12.0)
            .fill(l.kit.c.layer_01)
            .border(1.0, l.text.alpha(0.12))
            .shadow(14.0, 44.0, rune::Color::BLACK.alpha(0.35))
            .clip_rounded(12.0)
            .role("dialog")
            .label(t("Edit theme"))
            .font(BODY)
            // A press in the card is not one on the terminal under it.
            .on_press(|_: &mut Window| {})
            .child(body)
            .scroll(ScrollSpec::default())
            .scroll_bar(&l.kit),
    );
}
