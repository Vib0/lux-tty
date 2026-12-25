//! The picture of a desktop, as far as it has arrived.

/// A part of the picture: x, y, width and height.
pub type Part = [u32; 4];

/// With more parts than this, one that holds them all is quicker to draw.
const MOST_PARTS: usize = 32;

/// Never touches a pixel outside, whatever parts a server names.
#[derive(Default)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    changed: Vec<Part>,
}

impl Frame {
    /// Starts over in black. False when it has this size already.
    pub fn resize(&mut self, width: u32, height: u32) -> bool {
        if (self.width, self.height) == (width, height) {
            return false;
        }
        (self.width, self.height) = (width, height);
        self.rgba.clear();
        let black = [0, 0, 0, 255].into_iter().cycle();
        self.rgba
            .extend(black.take(width as usize * height as usize * 4));
        self.changed = vec![[0, 0, width, height]];
        true
    }

    fn holds(&self, [x, y, w, h]: Part) -> bool {
        w > 0 && h > 0 && x + w <= self.width && y + h <= self.height
    }

    fn row(&self, x: u32, y: u32, w: u32) -> std::ops::Range<usize> {
        let start = (y as usize * self.width as usize + x as usize) * 4;
        start..start + w as usize * 4
    }

    pub fn put(&mut self, part: Part, rgba: &[u8]) {
        let [x, y, w, h] = part;
        if !self.holds(part) || rgba.len() != w as usize * h as usize * 4 {
            return;
        }
        for (i, from) in (y..).zip(rgba.chunks_exact(w as usize * 4)) {
            let row = self.row(x, i, w);
            let to = &mut self.rgba[row];
            to.copy_from_slice(from);
            // The fourth byte means nothing in VNC.
            to.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
        }
        self.note(part);
    }

    /// Copies a part of the picture to another place, which may overlap.
    pub fn copy(&mut self, to: Part, [from_x, from_y]: [u32; 2]) {
        let [x, y, w, h] = to;
        if !self.holds(to) || !self.holds([from_x, from_y, w, h]) {
            return;
        }
        let mut line = |i: u32| {
            let from = self.row(from_x, from_y + i, w);
            let to = self.row(x, y + i, w).start;
            self.rgba.copy_within(from, to);
        };
        match y > from_y {
            true => (0..h).rev().for_each(&mut line),
            false => (0..h).for_each(&mut line),
        }
        self.note(to);
    }

    /// Never keeps more than a few parts, as nobody may ask for them while the desktop is hidden.
    fn note(&mut self, part: Part) {
        self.changed.push(part);
        if self.changed.len() <= MOST_PARTS {
            return;
        }
        let parts = self.changed.drain(..);
        let around = parts.reduce(|[ax, ay, aw, ah], [x, y, w, h]| {
            let (left, top) = (ax.min(x), ay.min(y));
            let (right, bottom) = ((ax + aw).max(x + w), (ay + ah).max(y + h));
            [left, top, right - left, bottom - top]
        });
        self.changed.extend(around);
    }

    /// What changed since this was last asked.
    pub fn take_changed(&mut self) -> Vec<Part> {
        std::mem::take(&mut self.changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture whose pixels are numbered in red.
    fn numbered() -> Frame {
        let mut frame = Frame::default();
        assert!(frame.resize(4, 3));
        let pixels: Vec<u8> = (0..12).flat_map(|n| [n, 0, 0, 7]).collect();
        frame.put([0, 0, 4, 3], &pixels);
        frame.take_changed();
        frame
    }

    fn reds(frame: &Frame) -> Vec<u8> {
        frame.rgba.iter().step_by(4).copied().collect()
    }

    #[test]
    fn copies_parts_that_overlap() {
        let mut down = numbered();
        down.copy([0, 1, 4, 2], [0, 0]);
        assert_eq!(reds(&down), [0, 1, 2, 3, 0, 1, 2, 3, 4, 5, 6, 7]);
        let mut up = numbered();
        up.copy([0, 0, 4, 2], [0, 1]);
        assert_eq!(reds(&up), [4, 5, 6, 7, 8, 9, 10, 11, 8, 9, 10, 11]);
        let mut right = numbered();
        right.copy([1, 0, 3, 1], [0, 0]);
        assert_eq!(reds(&right)[..4], [0, 0, 1, 2]);
        assert_eq!(right.take_changed(), [[1, 0, 3, 1]]);
        assert!(right.rgba.iter().skip(3).step_by(4).all(|a| *a == 255));
    }

    #[test]
    fn leaves_out_what_does_not_fit() {
        let mut frame = numbered();
        let before = frame.rgba.clone();
        frame.put([3, 0, 2, 1], &[9; 8]);
        frame.put([0, 0, 2, 1], &[9; 4]);
        frame.put([0, 0, 0, 0], &[]);
        frame.copy([0, 0, 2, 2], [3, 0]);
        frame.copy([0, 2, 2, 2], [0, 0]);
        assert!(frame.rgba == before && frame.take_changed().is_empty());
        assert!(!frame.resize(4, 3));
    }

    #[test]
    fn many_changes_become_one() {
        let mut frame = Frame::default();
        frame.resize(100, 100);
        assert_eq!(frame.take_changed(), [[0, 0, 100, 100]]);
        for n in 10..43 {
            frame.put([n, 2 * n - 10, 1, 1], &[1; 4]);
        }
        assert_eq!(frame.take_changed(), [[10, 10, 33, 65]]);
        // Also when nobody asks for a long time.
        for n in 0..100_000 {
            frame.put([n % 100, 7, 1, 1], &[1; 4]);
            assert!(frame.changed.len() <= MOST_PARTS && frame.changed.capacity() < 100);
        }
        assert!(!frame.take_changed().is_empty());
        assert!(frame.take_changed().is_empty());
    }
}
