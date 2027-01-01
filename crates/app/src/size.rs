//! The window opens at the size it was closed at. Its place on the screen is the system's choice, as
//! long as all of it is on the screen.

use rune::{Tx, WindowGeometry, WindowPlacement};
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
    /// It has been looked at where the window opened.
    placed: bool,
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
            placed: false,
        }
    }

    fn take(&mut self, points: (f32, f32), maximized: bool, snapped: bool) {
        let before = self.seen.unwrap_or(WindowSize {
            width: USUAL.0,
            height: USUAL.1,
            maximized: false,
        });
        // A maximized or snapped window keeps the size it goes back to.
        let (width, height) = match maximized || snapped {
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

/// How far the left, top, right and bottom of the content are inside the work area of its screen.
fn room(at: &WindowPlacement) -> Option<[i64; 4]> {
    let ((x, y), (w, h)) = at.work_area?;
    let (left, top) = at.content_position;
    let (width, height) = at.content_size;
    let end = |from: i32, size: u32| i64::from(from) + i64::from(size);
    Some([
        i64::from(left) - i64::from(x),
        i64::from(top) - i64::from(y),
        end(x, w) - end(left, width),
        end(y, h) - end(top, height),
    ])
}

/// Whether it fills a side or a corner of the screen, as Windows places a snapped window.
fn is_snapped(at: &WindowPlacement) -> bool {
    let near = (4.0 * at.scale.max(1.0)) as i64;
    let Some(room) = room(at) else { return false };
    let [left, top, right, bottom] = room.map(|side| side.abs() <= near);
    top && bottom || (left || right) && (top || bottom)
}

/// Where its content is, in points, if a part of it is off the screen.
fn off_screen(at: &WindowPlacement) -> Option<[f32; 4]> {
    let normal = !at.maximized && !at.minimized && !at.full_screen;
    let outside = room(at)?.iter().any(|side| *side < 0);
    (normal && outside && at.scale > 0.0).then(|| {
        let points = |side: f64| (side / at.scale) as f32;
        [
            points(at.content_position.0.into()),
            points(at.content_position.1.into()),
            points(at.content_size.0.into()),
            points(at.content_size.1.into()),
        ]
    })
}

impl Window {
    /// Not called on Wayland, where only the system knows the place.
    pub fn window_placed(&mut self, at: WindowPlacement, tx: &mut Tx) -> bool {
        if !std::mem::replace(&mut self.size.placed, true)
            && let Some(frame) = off_screen(&at)
        {
            // This keeps all of it within the screen.
            tx.instant();
            tx.set_window_frame(frame);
        }
        if cfg!(windows) && !at.minimized && !at.full_screen {
            let size = at.logical_content_size();
            let points = (size.0.round(), size.1.round());
            self.size.take(points, at.maximized, is_snapped(&at));
        }
        false
    }

    pub fn window_changed(&mut self, window: WindowGeometry, tx: &mut Tx) -> bool {
        // It may have been saved on a larger screen. This keeps it within the one it is on.
        if let Some(size) = self.size.fit.take() {
            tx.resize_window_instant(size);
        }
        let (width, height) = window.physical_size;
        // A minimized window has no size, and full screen is not opened again.
        // On Windows `window_placed` takes the size, as it knows whether the window is snapped.
        if !cfg!(windows) && width > 0 && height > 0 && !window.full_screen {
            let points = |side: u32| (f64::from(side) / window.scale_factor).round() as f32;
            self.size
                .take((points(width), points(height)), window.maximized, false);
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
        size.take((900.0, 700.0), false, false);
        size.take((1920.0, 1040.0), true, false);
        let kept = size.seen.unwrap();
        assert_eq!(
            (kept.width, kept.height, kept.maximized),
            (900.0, 700.0, true)
        );
        size.take((800.0, 600.0), false, false);
        let kept = size.seen.unwrap();
        assert_eq!(
            (kept.width, kept.height, kept.maximized),
            (800.0, 600.0, false)
        );
    }

    /// On a screen of 1920 by 1080 with a taskbar of 40 below.
    fn placed(x: i32, y: i32, width: u32, height: u32) -> WindowPlacement {
        WindowPlacement {
            content_position: (x, y),
            content_size: (width, height),
            scale: 1.0,
            work_area: Some(((0, 0), (1920, 1040))),
            ..WindowPlacement::default()
        }
    }

    #[test]
    fn a_snapped_window_keeps_the_size_it_had_before() {
        let halves = [placed(960, 0, 960, 1040), placed(1, 1, 958, 1038)];
        let parts = [placed(640, 0, 640, 1040), placed(0, 520, 960, 520)];
        for at in halves.iter().chain(&parts) {
            assert!(is_snapped(at), "{at:?}");
        }
        let free = [placed(200, 100, 900, 700), placed(0, 100, 900, 700)];
        for at in free.iter().chain(&[placed(100, 0, 900, 700)]) {
            assert!(!is_snapped(at), "{at:?}");
        }

        let mut size = Size::default();
        size.take((900.0, 700.0), false, false);
        size.take((960.0, 1040.0), false, true);
        let kept = size.seen.unwrap();
        assert_eq!(
            (kept.width, kept.height, kept.maximized),
            (900.0, 700.0, false)
        );
    }

    #[test]
    fn a_window_that_hangs_over_the_edge_is_noticed() {
        let low = placed(300, 200, 960, 1040);
        assert_eq!(off_screen(&low), Some([300.0, 200.0, 960.0, 1040.0]));
        let scaled = WindowPlacement { scale: 2.0, ..low };
        assert_eq!(off_screen(&scaled), Some([150.0, 100.0, 480.0, 520.0]));
        assert_eq!(off_screen(&placed(300, 200, 900, 700)), None);
        let maximized = WindowPlacement {
            maximized: true,
            ..placed(-8, -8, 1936, 1056)
        };
        assert_eq!(off_screen(&maximized), None);
    }
}
