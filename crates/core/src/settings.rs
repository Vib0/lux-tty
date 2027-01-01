use std::collections::BTreeMap;
use tty_lang::t;

use serde::{Deserialize, Serialize};

use crate::{Theme, theme::luminance};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    /// As the system is set.
    #[default]
    System,
    Light,
    Dark,
}

/// The language of the interface.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String")]
pub enum LanguageChoice {
    /// As the system is set. Also in the place of one that this version doesn't know.
    #[default]
    #[serde(rename = "system")]
    System,
    #[serde(rename = "en")]
    English,
    /// Simplified Chinese.
    #[serde(rename = "zh-Hans")]
    Chinese,
}

impl From<String> for LanguageChoice {
    fn from(name: String) -> LanguageChoice {
        match name.as_str() {
            "en" => LanguageChoice::English,
            "zh-Hans" => LanguageChoice::Chinese,
            _ => LanguageChoice::System,
        }
    }
}

/// How much of what is behind the window shows through it, blurred.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Glass {
    Off,
    #[default]
    Light,
    Strong,
}

/// How blurred the background image is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Blur {
    #[default]
    Off,
    Light,
    Strong,
}

/// What the background image is behind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImageArea {
    /// The terminals. All else looks as it does without an image.
    #[default]
    Terminal,
    Window,
}

/// How the background image takes up its area.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImageFit {
    /// All of the area, without what sticks out.
    #[default]
    Fill,
    /// All of the image.
    Fit,
    /// Side by side, at its own size.
    Tile,
}

/// The colour of what is chosen or in use, in the place of the theme's own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Accent {
    #[default]
    Theme,
    Blue,
    Purple,
    Pink,
    Orange,
    Yellow,
    Green,
    Gray,
}

impl Accent {
    pub const ALL: [Accent; 8] = [
        Accent::Theme,
        Accent::Blue,
        Accent::Purple,
        Accent::Pink,
        Accent::Orange,
        Accent::Yellow,
        Accent::Green,
        Accent::Gray,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Accent::Theme => t("From the theme"),
            Accent::Blue => t("Blue"),
            Accent::Purple => t("Purple"),
            Accent::Pink => t("Pink"),
            Accent::Orange => t("Orange"),
            Accent::Yellow => t("Yellow"),
            Accent::Green => t("Green"),
            Accent::Gray => t("Gray"),
        }
    }

    /// The colour to use with `theme`, as `0xRRGGBB`.
    pub fn on(self, theme: &Theme) -> u32 {
        let (dark, light) = match self {
            Accent::Theme => return theme.accent,
            Accent::Blue => (0x74a9f7, 0x2f6fd0),
            Accent::Purple => (0xb39df3, 0x7550c8),
            Accent::Pink => (0xee8fbd, 0xbd3f80),
            Accent::Orange => (0xeda263, 0xb35c12),
            Accent::Yellow => (0xdfc364, 0x8a6b00),
            Accent::Green => (0x8ccb84, 0x3b7f3a),
            Accent::Gray => (0xb3bac0, 0x5c656d),
        };
        if theme.is_dark() { dark } else { light }
    }
}

/// What the grays of the default look lean to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Grays {
    Green,
    #[default]
    Neutral,
    Cool,
    Warm,
}

impl Grays {
    pub const ALL: [Grays; 4] = [Grays::Neutral, Grays::Green, Grays::Cool, Grays::Warm];

    /// `color` as this kind of gray, just as bright. The default look is made of green ones.
    pub fn on(self, color: u32) -> u32 {
        let lean = match self {
            Grays::Green => return color,
            Grays::Neutral => [0.0, 0.0, 0.0],
            Grays::Cool => [-0.6, 0.0, 1.0],
            Grays::Warm => [0.8, 0.1, -0.6],
        };
        let gray = |level: u32| {
            let level = level as f32;
            // Black and white have no room to lean.
            let far = 1.5 + 13.0 * (level / 255.0) * (1.0 - level / 255.0);
            lean.iter().fold(0, |out, by| {
                out << 8 | (level + by * far).round().clamp(0.0, 255.0) as u32
            })
        };
        let bright = luminance(color);
        let off = |c: &u32| (luminance(*c) - bright).abs();
        let grays = (0..=255).map(gray);
        grays
            .min_by(|a, b| off(a).total_cmp(&off(b)))
            .unwrap_or(color)
    }
}

/// Whose keys the text editor knows, besides the usual ones.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EditorKeys {
    #[default]
    Normal,
    Vim,
    Nano,
}

/// What the files of a server are sorted by. Folders are always first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileSort {
    #[default]
    Name,
    /// The newest first.
    Date,
    /// The largest first.
    Size,
}

/// `settings.toml`. A missing key keeps its default, so an older file still loads.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub language: LanguageChoice,
    pub appearance: Appearance,
    /// The themes for a dark and a light window, by name.
    pub dark_theme: String,
    pub light_theme: String,
    pub accent: Accent,
    pub grays: Grays,
    pub glass: Glass,
    /// The logo of a system in its brand's colour.
    pub colored_icons: bool,
    /// The file of an image behind the terminals. Empty: none. It stays on this computer.
    pub background_image: String,
    pub background_area: ImageArea,
    /// From 1 to 100, where the text on it can still be read.
    pub background_opacity: u32,
    pub background_blur: Blur,
    pub background_fit: ImageFit,
    /// The size of everything in the window, in percent, on top of what the system does.
    pub interface_size: u16,
    /// Terminal font size in points.
    pub font_size: f32,
    /// The terminal's font, by family name. Empty: the one that comes with the app.
    pub font: String,
    /// What each terminal keeps of its output, in MB of memory.
    pub scrollback: u32,
    pub sidebar_width: f32,
    pub sidebar_open: bool,
    /// The files of the host in use take the place of the host list.
    pub sidebar_files: bool,
    /// A new connection turns the sidebar to its files. Without this it stays on the hosts.
    pub files_after_connect: bool,
    /// The files go where the terminal goes.
    pub files_follow: bool,
    /// The files are open as root while the shell in front is root's.
    pub files_follow_sudo: bool,
    pub files_sort: FileSort,
    /// The program that files open in. Empty: the built-in editor. It stays on this computer.
    pub external_editor: String,
    /// A double click still opens the built-in editor, and only the menu of a file has that program.
    pub external_editor_in_menu: bool,
    /// Each save in that program is uploaded at once, also an autosave in the middle of a word. Without
    /// this Lux asks. It stays on this computer too.
    pub auto_upload: bool,
    /// Settings that can do harm are in sight, and only work, with this. It stays on this computer.
    pub expert: bool,
    pub editor_keys: EditorKeys,
    /// The first save of a file in the editor leaves the old one beside it, as `name.bak`. Without
    /// this it is only there while saving.
    ///
    /// It was `keep_old_files` in 0.1.0-alpha.15, on without being asked for. So that name is no
    /// longer read.
    pub leave_backups: bool,
    /// A red frame around what is on a host marked as production.
    pub frame_prod: bool,
    /// Asks before closing what runs on a production host.
    pub confirm_prod: bool,
    /// Selecting text in a terminal copies it.
    pub copy_on_select: bool,
    /// Ask before pasting several lines into a program that would run them.
    pub confirm_multiline_paste: bool,
    /// See which hosts answer, at the start and when the list shows more of them. It was on at first
    /// under the name `check_hosts`, which every older file has, chosen or not.
    #[serde(rename = "ask_hosts")]
    pub check_hosts: bool,
    /// See what runs on a host after connecting to it.
    pub look_for_guests: bool,
    /// Sign in for that once a host is added, if [`Settings::look_for_guests`] is on too.
    pub look_at_new_hosts: bool,
    /// Show how busy the host in use is, below its terminal.
    pub show_usage: bool,
    /// Ask GitHub once a day for a newer version.
    pub look_for_updates: bool,
    /// Ask for the master password at every start, not only once on this computer.
    pub ask_master: bool,
    /// Minutes without use after which the password safe locks, if it asks at every start.
    pub lock_after: u32,
    /// A right click in a terminal copies what is selected, or pastes. With Shift it is the menu.
    pub right_click_pastes: bool,
    /// Ctrl+C copies what is selected, and Ctrl+V pastes.
    pub plain_copy: bool,
    /// Connect again when a connection is lost.
    pub reconnect: bool,
    /// Open the hosts that were open when the window closed.
    pub reopen: bool,
    /// Write what every session prints to a file.
    pub log_sessions: bool,
    /// Commands kept to be typed again.
    pub commands: Vec<String>,
    /// Shells of this computer that were set up to be opened again.
    pub local_sessions: Vec<LocalSession>,
    /// The local shell. Empty: the system's.
    pub shell: String,
    /// Local shells that are not listed with the hosts, by name.
    pub hidden_shells: Vec<String>,
    /// The local shells in the list are folded.
    pub shells_closed: bool,
    /// The sessions of a host, below its files, are folded.
    pub sessions_closed: bool,
    /// The same for its containers and virtual machines.
    pub containers_closed: bool,
    /// Only the hotkeys that were changed, by name. Empty: none.
    pub hotkeys: BTreeMap<String, String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            language: LanguageChoice::System,
            appearance: Appearance::System,
            dark_theme: Theme::default_dark().name,
            light_theme: Theme::default_light().name,
            accent: Accent::Theme,
            grays: Grays::Neutral,
            glass: Glass::default(),
            colored_icons: true,
            background_image: String::new(),
            background_area: ImageArea::Terminal,
            background_opacity: 100,
            background_blur: Blur::Off,
            background_fit: ImageFit::Fill,
            interface_size: 100,
            font_size: 14.0,
            font: String::new(),
            scrollback: 24,
            sidebar_width: 248.0,
            sidebar_open: true,
            sidebar_files: true,
            files_after_connect: true,
            files_follow: true,
            files_follow_sudo: false,
            files_sort: FileSort::Name,
            external_editor: String::new(),
            external_editor_in_menu: false,
            auto_upload: false,
            expert: false,
            editor_keys: EditorKeys::Normal,
            leave_backups: false,
            frame_prod: true,
            confirm_prod: true,
            copy_on_select: false,
            confirm_multiline_paste: true,
            check_hosts: false,
            look_for_guests: true,
            look_at_new_hosts: true,
            show_usage: true,
            look_for_updates: true,
            ask_master: false,
            lock_after: 15,
            right_click_pastes: false,
            plain_copy: false,
            reconnect: false,
            reopen: false,
            log_sessions: false,
            commands: Vec::new(),
            local_sessions: Vec::new(),
            shell: String::new(),
            hidden_shells: Vec::new(),
            shells_closed: false,
            sessions_closed: false,
            containers_closed: false,
            hotkeys: BTreeMap::new(),
        }
    }
}

/// A shell of this computer with a name, a folder to start in and a command to begin with.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalSession {
    pub name: String,
    /// By name, as in the list. Empty: the default one.
    pub shell: String,
    /// Empty: the home folder.
    pub folder: String,
    pub start: String,
}

impl Settings {
    /// Whether a save in the external editor goes to the server without asking.
    pub fn uploads_at_once(&self) -> bool {
        self.expert && self.auto_upload
    }

    /// What it unlocks is off at first each time, as each of them is asked about.
    pub fn set_expert(&mut self, on: bool) {
        self.expert = on;
        self.auto_upload = false;
    }

    /// A number written by hand is kept to what a computer has room for.
    /// 1.0 for the usual size. No size leaves the settings out of reach.
    pub fn interface_scale(&self) -> f32 {
        f32::from(self.interface_size.clamp(80, 150)) / 100.0
    }

    pub fn scrollback_bytes(&self) -> usize {
        (self.scrollback.clamp(1, 1024) as usize) << 20
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_language_is_kept_and_an_unknown_one_is_the_systems() {
        let load = |text: &str| toml::from_str::<Settings>(text).unwrap().language;
        for language in [
            LanguageChoice::System,
            LanguageChoice::English,
            LanguageChoice::Chinese,
        ] {
            let settings = Settings {
                language,
                ..Settings::default()
            };
            assert_eq!(load(&toml::to_string(&settings).unwrap()), language);
        }
        assert_eq!(load("language = \"tlh\""), LanguageChoice::System);
        assert_eq!(load("font_size = 15.0"), LanguageChoice::System);
    }

    #[test]
    fn hosts_are_only_asked_when_that_was_switched_on() {
        let load = |text| toml::from_str::<Settings>(text).unwrap();
        assert!(!load("check_hosts = true").check_hosts);
        let on = Settings {
            check_hosts: true,
            ..Settings::default()
        };
        assert!(load(&toml::to_string(&on).unwrap()).check_hosts);
    }

    #[test]
    fn settings_of_looks_that_were_only_tried_do_no_harm() {
        let old = "mac_window = \"liquid\"\ntab_style = \"plain\"\nlist_style = \"details\"\n\
                   side_switch = \"icons\"\nrecent = [3]\nfont_size = 15.0\n";
        assert_eq!(toml::from_str::<Settings>(old).unwrap().font_size, 15.0);
    }

    #[test]
    fn system_icons_are_colored_unless_switched_off() {
        let load = |text| toml::from_str::<Settings>(text).unwrap();
        assert!(load("font_size = 15.0").colored_icons);
        assert!(!load("colored_icons = false").colored_icons);
    }

    #[test]
    fn older_settings_have_no_background_image() {
        let old: Settings = toml::from_str("glass = \"strong\"\nfont_size = 12.0").unwrap();
        let usual = Settings::default();
        assert_eq!(old.background_image, "");
        assert_eq!(old.background_area, ImageArea::Terminal);
        assert_eq!(old.background_opacity, usual.background_opacity);
        assert_eq!(old.background_blur, Blur::Off);
        assert_eq!(old.background_fit, ImageFit::Fill);
    }

    #[test]
    fn expert_settings_only_work_in_expert_mode() {
        let mut settings = Settings {
            auto_upload: true,
            ..Settings::default()
        };
        assert!(!settings.uploads_at_once());
        settings.set_expert(true);
        assert!(!settings.uploads_at_once());
        settings.auto_upload = true;
        assert!(settings.uploads_at_once());
        settings.set_expert(false);
        settings.set_expert(true);
        assert!(!settings.uploads_at_once());
    }

    #[test]
    fn backups_are_off_after_the_version_that_had_them_on() {
        let old: Settings = toml::from_str("keep_old_files = true\nfont_size = 12.0").unwrap();
        assert!(!old.leave_backups);
        assert_eq!(old.font_size, 12.0);
    }
}
