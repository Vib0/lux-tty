//! The terminal's font: which ones there are, and changing it.

use rune::Tx;

use crate::state::Window;

pub const INTERFACE: &str = "Inter";
/// In the program itself, so it is always there.
pub const BUILT_IN: &str = "JetBrains Mono";
/// The icons that prompts use, for fonts without them. In the program as well.
const ICONS: &str = "Symbols Nerd Font";

/// The families to draw a terminal with, as a CSS list. The built-in one fills in for a font that
/// is no longer installed.
pub fn terminal(name: &str) -> String {
    match name.trim() {
        "" | BUILT_IN => format!("\"{BUILT_IN}\", \"{ICONS}\""),
        name => format!(
            "\"{}\", \"{BUILT_IN}\", \"{ICONS}\"",
            name.replace(['"', '\\'], "")
        ),
    }
}

/// Whether a family has the icons of Nerd Fonts, going by its name.
pub fn is_nerd(name: &str) -> bool {
    name.contains("Nerd Font") || name.split(' ').any(|word| matches!(word, "NF" | "NFM"))
}

/// Whether a family is for text in columns. Most Nerd Fonts don't say so of themselves, because
/// their icons are wider than their letters.
fn fits_columns(name: &str, monospace: bool) -> bool {
    let icons_only = name.starts_with("Symbols Nerd Font");
    let proportional = name.contains("Nerd Font Propo") || name.split(' ').any(|w| w == "NFP");
    (monospace || is_nerd(name)) && !icons_only && !proportional
}

/// The fonts on this computer that a terminal can use, by name. The first call takes a while.
fn installed() -> Vec<String> {
    let mut names: Vec<String> = rune::text::installed_families()
        .iter()
        .filter(|f| fits_columns(f.name(), f.monospace()) && f.name() != BUILT_IN)
        .map(|f| f.name().to_owned())
        .collect();
    names.insert(0, BUILT_IN.to_owned());
    names
}

impl Window {
    /// The name of the terminal's font.
    pub fn font(&self) -> &str {
        match self.settings.font.as_str() {
            "" => BUILT_IN,
            name => name,
        }
    }

    pub fn find_fonts(&self) {
        let find = async { tokio::task::spawn_blocking(installed).await };
        self.link.run(find, |s, found, _| {
            if let Ok(found) = found {
                s.fonts = found;
            }
        });
    }

    pub fn set_font(&mut self, name: &str, tx: &mut Tx) {
        let name = if name == BUILT_IN { "" } else { name };
        self.settings.font = name.to_owned();
        self.save_settings();
        // The view notices when the new font is there to measure.
        tx.set_font_families(INTERFACE, terminal(name));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nerd_fonts_are_offered_whatever_they_say_of_themselves() {
        assert!(fits_columns("JetBrainsMono Nerd Font", false));
        assert!(fits_columns("CaskaydiaCove NFM", true));
        assert!(fits_columns("Consolas", true));
        assert!(!fits_columns("Arial", false));
        assert!(!fits_columns("JetBrainsMono Nerd Font Propo", false));
        assert!(!fits_columns("Symbols Nerd Font Mono", true));
    }

    #[test]
    fn a_missing_font_falls_back_to_the_built_in_one() {
        let rest = "\"JetBrains Mono\", \"Symbols Nerd Font\"";
        assert_eq!(terminal(""), rest);
        assert_eq!(terminal("Hack NF"), format!("\"Hack NF\", {rest}"));
        assert_eq!(terminal("a\", b"), format!("\"a, b\", {rest}"));
    }
}
