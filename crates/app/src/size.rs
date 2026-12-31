//! The window opens at the size it was closed at. Its place on the screen is the system's choice.

use rune::{Tx, WindowGeometry};
use tty_core::{Paths, WindowSize};

use crate::state::Window;

pub const USUAL: (f32, f32) = (1180.0, 760.0);
pub const SMALLEST: (f32, f32) = (560.0, 360.0);

/// What is known about the size of this window.
#[derive(Default)]
pub struct Size {
    /// As the window system last had it. `None` until it has said.
    seen: Option<WindowSize>,
    /// The saved size, until it has been made to fit the screen.
    fit: Option<(f32, f32)>,
}

impl Size {
    /// What the last window left behind. A file that can't be read is as good as none.
    pub fn saved(paths: Option<&Paths>) -> WindowSize {
        let read = paths.map(|p| tty_core::load(&p.window));
        read.and_then(Result::ok).unwrap_or_default()
    }

    pub fn opened_with(saved: WindowSize) -> Size {
        let size = saved.size(SMALLEST);
        Size {
            seen: size.map(|_| saved),
            fit: size.filter(|_| !saved.maximized),
        }
    }

    fn take(&mut self, points: (f32, f32), maximized: bool) {
        let before = self.seen.unwrap_or(WindowSize {
            width: USUAL.0,
            height: USUAL.1,
            maximized: false,
        });
        // A maximized window keeps the size it goes back to.
        let (width, height) = match maximized {
            true => (before.width, before.height),
            false => points,
        };
        self.seen = Some(WindowSize {
            width,
            height,
            maximized,
        });
    }
}

impl Window {
    pub fn window_changed(&mut self, window: WindowGeometry, tx: &mut Tx) -> bool {
        // It may have been saved on a larger screen. This keeps it within the one it is on.
        if let Some(size) = self.size.fit.take() {
            tx.resize_window_instant(size);
        }
        let (width, height) = window.physical_size;
        // A minimized window has no size, and full screen is not opened again.
        if width > 0 && height > 0 && !window.full_screen {
            let points = |side: u32| (f64::from(side) / window.scale_factor).round() as f32;
            self.size
                .take((points(width), points(height)), window.maximized);
        }
        false
    }

    pub fn remember_size(&self) {
        if let (Some(paths), Some(size)) = (&self.paths, &self.size.seen) {
            // The window is closing, and the next one only opens at the usual size.
            let _ = tty_core::save(&paths.window, size);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_maximized_window_keeps_the_size_it_goes_back_to() {
        let mut size = Size::default();
        size.take((900.0, 700.0), false);
        size.take((1920.0, 1040.0), true);
        let kept = size.seen.unwrap();
        assert_eq!(
            (kept.width, kept.height, kept.maximized),
            (900.0, 700.0, true)
        );
        size.take((800.0, 600.0), false);
        let kept = size.seen.unwrap();
        assert_eq!(
            (kept.width, kept.height, kept.maximized),
            (800.0, 600.0, false)
        );
    }
}
