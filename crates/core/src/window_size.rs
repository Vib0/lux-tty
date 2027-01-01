//! `window.toml`: how large the window was when it was closed.

use serde::{Deserialize, Serialize};

/// In points. Written by hand or not at all, so nothing in it is taken as it stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowSize {
    /// The size the window has, or goes back to from maximized.
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
}

impl WindowSize {
    /// The size to open at, no smaller than `smallest`. `None` when none was saved.
    pub fn size(&self, smallest: (f32, f32)) -> Option<(f32, f32)> {
        let side = |saved: f32, least: f32| {
            (saved.is_finite() && saved > 0.0).then(|| saved.clamp(least, 16_384.0))
        };
        Some((
            side(self.width, smallest.0)?,
            side(self.height, smallest.1)?,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_size_that_makes_sense_is_opened_at() {
        let size = |text| {
            let saved: WindowSize = toml::from_str(text).unwrap();
            saved.size((560.0, 360.0))
        };
        assert_eq!(size("width = 900.0\nheight = 700.0"), Some((900.0, 700.0)));
        assert_eq!(size("width = 1.0\nheight = 1e9"), Some((560.0, 16_384.0)));
        assert_eq!(size(""), None);
        assert_eq!(size("width = 900.0"), None);
        assert_eq!(size("width = nan\nheight = inf"), None);
        assert_eq!(size("width = -900.0\nheight = 700.0"), None);
    }
}
