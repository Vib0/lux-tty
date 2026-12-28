//! Colour themes: the built-in ones, and files in Ghostty's format in the user's `themes` folder.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use tty_lang::t;

use crate::StoreError;
use crate::store::write_atomic;

/// Colours are `0xRRGGBB`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Theme {
    pub name: String,
    pub background: u32,
    pub foreground: u32,
    pub cursor: u32,
    /// What is chosen or in use, in the window around the terminals.
    pub accent: u32,
    pub ansi: [u32; 16],
}

/// Longer files are no themes.
const LARGEST: u64 = 64 << 10;

impl Theme {
    /// Reads Ghostty's `key = value` lines. Keys that are not about these colours are skipped,
    /// and `None` means it is no theme: both main colours are needed.
    pub fn parse(name: &str, text: &str) -> Option<Theme> {
        let (mut background, mut foreground) = (None, None);
        let (mut cursor, mut accent) = (None, None);
        let mut ansi = Theme::default_dark().ansi;
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "background" => background = color(value),
                "foreground" => foreground = color(value),
                "cursor-color" => cursor = color(value),
                "accent" => accent = color(value),
                "palette" => {
                    if let Some((at, value)) = value.split_once('=')
                        && let Ok(at) = at.trim().parse::<usize>()
                        && let (Some(slot), Some(value)) = (ansi.get_mut(at), color(value.trim()))
                    {
                        *slot = value;
                    }
                }
                _ => {}
            }
        }
        let foreground = foreground?;
        Some(Theme {
            name: name.to_owned(),
            background: background?,
            foreground,
            cursor: cursor.unwrap_or(foreground),
            accent: accent.unwrap_or(ansi[4]),
            ansi,
        })
    }

    /// The file [`Theme::parse`] reads. Ghostty reads it too, apart from `accent`.
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for (at, color) in self.ansi.iter().enumerate() {
            let _ = writeln!(out, "palette = {at}=#{color:06x}");
        }
        for (key, color) in [
            ("background", self.background),
            ("foreground", self.foreground),
            ("cursor-color", self.cursor),
            ("accent", self.accent),
        ] {
            let _ = writeln!(out, "{key} = #{color:06x}");
        }
        out
    }

    pub fn is_dark(&self) -> bool {
        luminance(self.background) < luminance(self.foreground)
    }

    pub fn default_dark() -> Theme {
        BUILT_IN[0].theme()
    }

    pub fn default_light() -> Theme {
        BUILT_IN[1].theme()
    }

    pub fn muted_dark() -> Theme {
        BUILT_IN[2].theme()
    }

    pub fn built_in() -> Vec<Theme> {
        BUILT_IN.iter().map(BuiltIn::theme).collect()
    }
}

/// `#rrggbb`, or without the `#`.
fn color(text: &str) -> Option<u32> {
    let digits = text.strip_prefix('#').unwrap_or(text);
    let hex = digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit());
    hex.then(|| u32::from_str_radix(digits, 16).ok())?
}

/// How bright a colour is, from 0 to 1, as WCAG counts it.
pub fn luminance(color: u32) -> f32 {
    let part = |shift: u32| {
        let c = (color >> shift & 0xff) as f32 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * part(16) + 0.7152 * part(8) + 0.0722 * part(0)
}

/// How well one colour can be read on another: from 1, not at all, to 21.
pub fn contrast(a: u32, b: u32) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// `t` of the way from one colour to another.
pub fn mix(from: u32, to: u32, t: f32) -> u32 {
    [16, 8, 0].into_iter().fold(0, |out, shift| {
        let part = |c: u32| (c >> shift & 0xff) as f32;
        let c = part(from) + (part(to) - part(from)) * t;
        out | (c.round().clamp(0.0, 255.0) as u32) << shift
    })
}

/// Why a name can't be used for a theme's file, or `None` when it can.
pub fn bad_theme_name(name: &str) -> Option<&'static str> {
    // Devices, whatever the extension.
    const TAKEN: [&str; 6] = ["con", "prn", "aux", "nul", "com", "lpt"];
    let stem = name.split('.').next().unwrap_or("").trim().to_lowercase();
    let device = TAKEN.contains(&stem.trim_end_matches(|c: char| c.is_ascii_digit()));
    if name.trim().is_empty() {
        Some(t("Theme name required"))
    } else if name.len() > 60 {
        Some(t("Name too long"))
    } else if name.contains(|c: char| c.is_control() || "\\/:*?\"<>|".contains(c))
        || name.starts_with('.')
        || name.ends_with(['.', ' '])
        || device
    {
        Some(t("Invalid file name"))
    } else if BUILT_IN.iter().any(|b| b.name.eq_ignore_ascii_case(name)) {
        Some(t("Name used by a built-in theme"))
    } else {
        None
    }
}

/// The user's themes by name. What is no theme is left out.
pub fn load_themes(dir: &Path) -> Vec<Theme> {
    let files = fs::read_dir(dir).into_iter().flatten().flatten();
    let mut out: Vec<Theme> = files.filter_map(|f| read_theme(&f.path())).collect();
    out.retain(|t| bad_theme_name(&t.name).is_none());
    out.sort_by_key(|t| t.name.to_lowercase());
    out
}

pub fn read_theme(path: &Path) -> Option<Theme> {
    let about = fs::metadata(path).ok()?;
    if !about.is_file() || about.len() > LARGEST {
        return None;
    }
    let name = path.file_name()?.to_str()?;
    Theme::parse(name, &fs::read_to_string(path).ok()?)
}

pub fn save_theme(dir: &Path, theme: &Theme) -> Result<(), StoreError> {
    let path = dir.join(&theme.name);
    write_atomic(&path, theme.to_text().as_bytes()).map_err(|e| StoreError::Io(path, e))
}

pub fn delete_theme(dir: &Path, name: &str) -> Result<(), StoreError> {
    let path: PathBuf = dir.join(name);
    fs::remove_file(&path).map_err(|e| StoreError::Io(path, e))
}

struct BuiltIn {
    name: &'static str,
    /// Background, foreground, cursor, accent.
    main: [u32; 4],
    ansi: [u32; 16],
}

impl BuiltIn {
    fn theme(&self) -> Theme {
        let [background, foreground, cursor, accent] = self.main;
        Theme {
            name: self.name.to_owned(),
            background,
            foreground,
            cursor,
            accent,
            ansi: self.ansi,
        }
    }
}

/// The app's own three, then popular ones as Ghostty has them, from the iTerm2-Color-Schemes
/// collection.
#[rustfmt::skip]
const BUILT_IN: [BuiltIn; 18] = [
    BuiltIn {
        name: "Default dark",
        main: [0x16191b, 0xd5dad8, 0xdde1df, 0x74bfae],
        ansi: [
            0x2a2f31, 0xff5f56, 0x5fdc4e, 0xffc93c, 0x4fa8ff, 0xd97bff, 0x2fdcc4, 0xc3c9c6,
            0x737d7a, 0xff8279, 0x8cf27a, 0xffdd75, 0x82c4ff, 0xe9a6ff, 0x6cf2dd, 0xfafcfb,
        ],
    },
    BuiltIn {
        name: "Default light",
        main: [0xfcfdfc, 0x262c2a, 0x262c2a, 0x23796a],
        ansi: [
            0x262c2a, 0xb93d32, 0x3f7d2e, 0x8f640c, 0x2f6da8, 0x86489b, 0x23796a, 0x8b9491,
            0x5c6562, 0xd2584c, 0x55963f, 0xa87a1c, 0x4585c2, 0x9f62b3, 0x3a9282, 0xb9c0bd,
        ],
    },
    // The default dark window with softer colours in the terminal.
    BuiltIn {
        name: "Muted dark",
        main: [0x16191b, 0xd5dad8, 0xdde1df, 0x74bfae],
        ansi: [
            0x2a2f31, 0xe0786c, 0x8fbf7f, 0xd9b062, 0x7aa9d6, 0xba8fc9, 0x74bfae, 0xc3c9c6,
            0x5d6664, 0xf0958a, 0xa9d499, 0xebc67d, 0x98c1e8, 0xcfa9dc, 0x92d5c5, 0xeef1ef,
        ],
    },
    BuiltIn {
        name: "Catppuccin Mocha",
        main: [0x1e1e2e, 0xcdd6f4, 0xf5e0dc, 0xcba6f7],
        ansi: [
            0x45475a, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xbac2de,
            0x585b70, 0xf7aec2, 0xc2ecbf, 0xfcd682, 0xaeccfc, 0xf398da, 0xb1eae1, 0xa6adc8,
        ],
    },
    BuiltIn {
        name: "Catppuccin Latte",
        main: [0xeff1f5, 0x4c4f69, 0xdc8a78, 0x8839ef],
        ansi: [
            0xbcc0cc, 0xd20f39, 0x40a02b, 0xdf8e1d, 0x1e66f5, 0xea76cb, 0x179299, 0x5c5f77,
            0xacb0be, 0xe7103f, 0x46b02f, 0xe49931, 0x3878f6, 0xef95d7, 0x19a1a8, 0x6c6f85,
        ],
    },
    BuiltIn {
        name: "Tokyo Night",
        main: [0x1a1b26, 0xc0caf5, 0xc0caf5, 0x7aa2f7],
        ansi: [
            0x15161e, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xa9b1d6,
            0x414868, 0xff899d, 0x9fe044, 0xfaba4a, 0x8db0ff, 0xc7a9ff, 0xa4daff, 0xc0caf5,
        ],
    },
    BuiltIn {
        name: "Tokyo Night Day",
        main: [0xe1e2e7, 0x3760bf, 0x3760bf, 0x2e7de9],
        ansi: [
            0xe9e9ed, 0xf52a65, 0x587539, 0x8c6c3e, 0x2e7de9, 0x9854f1, 0x007197, 0x6172b0,
            0xa1a6c5, 0xff4774, 0x5c8524, 0xa27629, 0x358aff, 0xa463ff, 0x007ea8, 0x3760bf,
        ],
    },
    BuiltIn {
        name: "Dracula",
        main: [0x282a36, 0xf8f8f2, 0xf8f8f2, 0xbd93f9],
        ansi: [
            0x21222c, 0xff5555, 0x50fa7b, 0xf1fa8c, 0xbd93f9, 0xff79c6, 0x8be9fd, 0xf8f8f2,
            0x6272a4, 0xff6e6e, 0x69ff94, 0xffffa5, 0xd6acff, 0xff92df, 0xa4ffff, 0xffffff,
        ],
    },
    BuiltIn {
        name: "Nord",
        main: [0x2e3440, 0xd8dee9, 0xeceff4, 0x88c0d0],
        ansi: [
            0x3b4252, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x88c0d0, 0xe5e9f0,
            0x596377, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x8fbcbb, 0xeceff4,
        ],
    },
    BuiltIn {
        name: "Gruvbox Dark",
        main: [0x282828, 0xebdbb2, 0xebdbb2, 0xfabd2f],
        ansi: [
            0x282828, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0xa89984,
            0x928374, 0xfb4934, 0xb8bb26, 0xfabd2f, 0x83a598, 0xd3869b, 0x8ec07c, 0xebdbb2,
        ],
    },
    BuiltIn {
        name: "Gruvbox Light",
        main: [0xfbf1c7, 0x3c3836, 0x3c3836, 0xaf3a03],
        ansi: [
            0xfbf1c7, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0x7c6f64,
            0x928374, 0x9d0006, 0x79740e, 0xb57614, 0x076678, 0x8f3f71, 0x427b58, 0x3c3836,
        ],
    },
    BuiltIn {
        name: "Rosé Pine",
        main: [0x191724, 0xe0def4, 0xe0def4, 0xc4a7e7],
        ansi: [
            0x26233a, 0xeb6f92, 0x31748f, 0xf6c177, 0x9ccfd8, 0xc4a7e7, 0xebbcba, 0xe0def4,
            0x6e6a86, 0xeb6f92, 0x31748f, 0xf6c177, 0x9ccfd8, 0xc4a7e7, 0xebbcba, 0xe0def4,
        ],
    },
    BuiltIn {
        name: "Rosé Pine Dawn",
        main: [0xfaf4ed, 0x575279, 0x575279, 0x907aa9],
        ansi: [
            0xf2e9e1, 0xb4637a, 0x286983, 0xea9d34, 0x56949f, 0x907aa9, 0xd7827e, 0x575279,
            0x9893a5, 0xb4637a, 0x286983, 0xea9d34, 0x56949f, 0x907aa9, 0xd7827e, 0x575279,
        ],
    },
    BuiltIn {
        name: "Solarized Dark",
        main: [0x002b36, 0x839496, 0x839496, 0x2aa198],
        ansi: [
            0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5,
            0x335e69, 0xcb4b16, 0x586e75, 0x657b83, 0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3,
        ],
    },
    BuiltIn {
        name: "Solarized Light",
        main: [0xfdf6e3, 0x657b83, 0x657b83, 0x268bd2],
        ansi: [
            0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xbbb5a2,
            0x002b36, 0xcb4b16, 0x586e75, 0x657b83, 0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3,
        ],
    },
    BuiltIn {
        name: "One Dark",
        main: [0x21252b, 0xabb2bf, 0x528bff, 0x61afef],
        ansi: [
            0x21252b, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xabb2bf,
            0x767676, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xabb2bf,
        ],
    },
    BuiltIn {
        name: "Everforest Dark",
        main: [0x1e2326, 0xd3c6aa, 0xe69875, 0xa7c080],
        ansi: [
            0x7a8478, 0xe67e80, 0xa7c080, 0xdbbc7f, 0x7fbbb3, 0xd699b6, 0x83c092, 0xf2efdf,
            0xa6b0a0, 0xf85552, 0x8da101, 0xdfa000, 0x3a94c5, 0xdf69ba, 0x35a77c, 0xfffbef,
        ],
    },
    BuiltIn {
        name: "Kanagawa",
        main: [0x1f1f28, 0xdcd7ba, 0xdcd7ba, 0x7e9cd8],
        ansi: [
            0x090618, 0xc34043, 0x76946a, 0xc0a36e, 0x7e9cd8, 0x957fb8, 0x6a9589, 0xc8c093,
            0x727169, 0xe82424, 0x98bb6c, 0xe6c384, 0x7fb4ca, 0x938aa9, 0x7aa89f, 0xdcd7ba,
        ],
    },
];
