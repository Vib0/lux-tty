//! Lines, corners, blocks and the arrows of Powerline prompts, drawn to the edges of their cell, so they join in every font and
//! size. Fonts leave gaps between rows.

use rune::{Color, LineCap, Shape};

use crate::term::Cell;

/// The arms of U+2500 to U+257F, left, right, up and down: 1 light, 2 heavy, 3 double. The
/// dashed, round and diagonal ones are drawn apart.
const ARMS: [&[u8; 4]; 128] = [
    b"1100", b"2200", b"0011", b"0022", b"1100", b"2200", b"0011",
    b"0022", // ─━│┃┄┅┆┇
    b"1100", b"2200", b"0011", b"0022", b"0101", b"0201", b"0102",
    b"0202", // ┈┉┊┋┌┍┎┏
    b"1001", b"2001", b"1002", b"2002", b"0110", b"0210", b"0120",
    b"0220", // ┐┑┒┓└┕┖┗
    b"1010", b"2010", b"1020", b"2020", b"0111", b"0211", b"0121",
    b"0112", // ┘┙┚┛├┝┞┟
    b"0122", b"0221", b"0212", b"0222", b"1011", b"2011", b"1021",
    b"1012", // ┠┡┢┣┤┥┦┧
    b"1022", b"2021", b"2012", b"2022", b"1101", b"2101", b"1201",
    b"2201", // ┨┩┪┫┬┭┮┯
    b"1102", b"2102", b"1202", b"2202", b"1110", b"2110", b"1210",
    b"2210", // ┰┱┲┳┴┵┶┷
    b"1120", b"2120", b"1220", b"2220", b"1111", b"2111", b"1211",
    b"2211", // ┸┹┺┻┼┽┾┿
    b"1121", b"1112", b"1122", b"2121", b"1221", b"2112", b"1212",
    b"2221", // ╀╁╂╃╄╅╆╇
    b"2212", b"2122", b"1222", b"2222", b"1100", b"2200", b"0011",
    b"0022", // ╈╉╊╋╌╍╎╏
    b"3300", b"0033", b"0301", b"0103", b"0303", b"3001", b"1003",
    b"3003", // ═║╒╓╔╕╖╗
    b"0310", b"0130", b"0330", b"3010", b"1030", b"3030", b"0311",
    b"0133", // ╘╙╚╛╜╝╞╟
    b"0333", b"3011", b"1033", b"3033", b"3301", b"1103", b"3303",
    b"3310", // ╠╡╢╣╤╥╦╧
    b"1130", b"3330", b"3311", b"1133", b"3333", b"0000", b"0000",
    b"0000", // ╨╩╪╫╬╭╮╯
    b"0000", b"0000", b"0000", b"0000", b"1000", b"0010", b"0100",
    b"0001", // ╰╱╲╳╴╵╶╷
    b"2000", b"0020", b"0200", b"0002", b"1200", b"0012", b"2100",
    b"0021", // ╸╹╺╻╼╽╾╿
];

pub fn is_box(c: char) -> bool {
    matches!(c, '\u{2500}'..='\u{259f}' | '\u{e0b0}'..='\u{e0bf}')
}

/// A cell to draw in, with everything on whole pixels.
struct Pen {
    shape: Shape,
    x: f32,
    w: f32,
    h: f32,
    px: f32,
    ink: Color,
}

impl Pen {
    /// From one point of the cell to another.
    fn fill(&mut self, x0: f32, y0: f32, x1: f32, y1: f32) {
        let snap = |v: f32| (v / self.px).round() * self.px;
        let [x0, x1, y0, y1] = [x0, x1, y0, y1].map(snap);
        if x1 > x0 && y1 > y0 {
            let area = [self.x + x0, y0, x1 - x0, y1 - y0];
            self.shape = std::mem::take(&mut self.shape).rect(area, self.ink);
        }
    }

    fn line(&mut self, from: [f32; 2], to: [f32; 2], width: f32) {
        let at = |[x, y]: [f32; 2]| [self.x + x, y];
        let line = std::mem::take(&mut self.shape);
        self.shape = line.line(at(from), at(to), width, LineCap::Butt, self.ink);
    }
}

/// Adds the character in column `col` to `shape`.
pub fn draw(shape: Shape, c: char, col: u16, cell: Cell, ink: Color) -> Shape {
    let x = f32::from(col) * cell.w;
    let mut pen = Pen {
        shape,
        x,
        w: cell.w,
        h: cell.h,
        px: cell.px,
        ink,
    };
    match c {
        '\u{2580}'..='\u{259f}' => block(&mut pen, c),
        '\u{e0b0}'..='\u{e0bf}' => arrow(&mut pen, c, light(cell)),
        '┄' | '┅' => dashes(&mut pen, 3, true, c == '┅'),
        '┆' | '┇' => dashes(&mut pen, 3, false, c == '┇'),
        '┈' | '┉' => dashes(&mut pen, 4, true, c == '┉'),
        '┊' | '┋' => dashes(&mut pen, 4, false, c == '┋'),
        '╌' | '╍' => dashes(&mut pen, 2, true, c == '╍'),
        '╎' | '╏' => dashes(&mut pen, 2, false, c == '╏'),
        '╭' | '╮' | '╯' | '╰' => corner(&mut pen, c, cell),
        '╱' | '╲' | '╳' => {
            let (w, h, width) = (pen.w, pen.h, light(cell));
            if c != '╲' {
                pen.line([0.0, h], [w, 0.0], width);
            }
            if c != '╱' {
                pen.line([0.0, 0.0], [w, h], width);
            }
        }
        '\u{2500}'..='\u{257f}' => {
            let arms = ARMS[c as usize - 0x2500].map(|b| b - b'0');
            lines(&mut pen, arms, light(cell));
        }
        _ => {}
    }
    pen.shape
}

fn light(cell: Cell) -> f32 {
    (cell.style.size / 14.0 / cell.px).round().max(1.0) * cell.px
}

/// The left or top edge of a line of that width in the middle of `room`.
fn middle(room: f32, width: f32, px: f32) -> f32 {
    ((room - width) / 2.0 / px).round() * px
}

fn lines(pen: &mut Pen, [left, right, up, down]: [u8; 4], thin: f32) {
    let (w, h, px) = (pen.w, pen.h, pen.px);
    let width = |arm: u8| if arm == 2 { thin * 2.0 } else { thin };
    // The middle of the light line; everything else is measured from it.
    let cx = middle(w, thin, px) + thin / 2.0;
    let cy = middle(h, thin, px) + thin / 2.0;
    // From the middle of a double line to each of its two.
    let rail = thin.max(px) * 1.5 + px / 2.0;
    let rail = (rail / px).round() * px;

    // Each arm as if it went right; `place` turns it. `side` is the arm on its first rail's side.
    let mut arm =
        |kind: u8, back: u8, side: [u8; 2], place: &mut dyn FnMut(&mut Pen, f32, f32, f32)| {
            // How far past the middle a line starts, to close corners without crossing them.
            let widest = side.map(|s| if s == 0 { 0.0 } else { width(s) / 2.0 });
            let reach = widest[0].max(widest[1]);
            match kind {
                0 => {}
                3 => {
                    for (near, far, offset) in [(side[0], side[1], -rail), (side[1], side[0], rail)]
                    {
                        let start = match (near, far) {
                            (3, _) => rail - thin / 2.0,
                            (0, 3) if back == 0 => -rail - thin / 2.0,
                            (0, _) if back == 0 => -reach,
                            _ => 0.0,
                        };
                        place(pen, start, offset, thin);
                    }
                }
                _ => {
                    let start = match side {
                        [3, 3] if back == 0 => rail - thin / 2.0,
                        [3, _] | [_, 3] if back == 0 => -rail - thin / 2.0,
                        _ if back == 0 => -reach,
                        _ => 0.0,
                    };
                    place(pen, start, 0.0, width(kind));
                }
            }
        };
    arm(right, left, [up, down], &mut |pen, start, offset, t| {
        pen.fill(cx + start, cy + offset - t / 2.0, w, cy + offset + t / 2.0);
    });
    arm(left, right, [up, down], &mut |pen, start, offset, t| {
        pen.fill(
            0.0,
            cy + offset - t / 2.0,
            cx - start,
            cy + offset + t / 2.0,
        );
    });
    arm(down, up, [left, right], &mut |pen, start, offset, t| {
        pen.fill(cx + offset - t / 2.0, cy + start, cx + offset + t / 2.0, h);
    });
    arm(up, down, [left, right], &mut |pen, start, offset, t| {
        pen.fill(
            cx + offset - t / 2.0,
            0.0,
            cx + offset + t / 2.0,
            cy - start,
        );
    });
}

fn dashes(pen: &mut Pen, count: u8, across: bool, heavy: bool) {
    let (w, h, px) = (pen.w, pen.h, pen.px);
    let width = (pen.h / 18.0 / px).round().max(1.0) * px * if heavy { 2.0 } else { 1.0 };
    let long = if across { w } else { h };
    let step = long / f32::from(count);
    let gap = (step * 0.3).max(px);
    for i in 0..count {
        let from = f32::from(i) * step + gap / 2.0;
        let to = from + step - gap;
        if across {
            let y = middle(h, width, px);
            pen.fill(from, y, to, y + width);
        } else {
            let x = middle(w, width, px);
            pen.fill(x, from, x + width, to);
        }
    }
}

fn corner(pen: &mut Pen, c: char, cell: Cell) {
    const STEPS: u8 = 10;
    let (w, h, thin) = (pen.w, pen.h, light(cell));
    let cx = middle(w, thin, pen.px) + thin / 2.0;
    let cy = middle(h, thin, pen.px) + thin / 2.0;
    let (right, down) = (matches!(c, '╭' | '╰'), matches!(c, '╭' | '╮'));
    let (dx, dy) = (
        if right { 1.0 } else { -1.0 },
        if down { 1.0 } else { -1.0 },
    );
    let radius = (w - cx).min(cx).min(h / 2.0);
    // The straight rest of the vertical arm, then the bend.
    let bend = cy + dy * radius;
    let (from, to) = if down { (bend, h) } else { (0.0, bend) };
    pen.fill(cx - thin / 2.0, from, cx + thin / 2.0, to);
    let points = (0..=STEPS).map(|i| {
        let turn = std::f32::consts::FRAC_PI_2 * f32::from(i) / f32::from(STEPS);
        [
            pen.x + cx + dx * radius * (1.0 - turn.cos()),
            cy + dy * radius * (1.0 - turn.sin()),
        ]
    });
    let points: Vec<_> = points.collect();
    pen.shape = std::mem::take(&mut pen.shape).stroke(points, thin, pen.ink);
    let (from, to) = if right {
        (cx + radius, w)
    } else {
        (0.0, cx - radius)
    };
    pen.fill(from, cy - thin / 2.0, to, cy + thin / 2.0);
}

/// The ends of a Powerline prompt's segments: points, half circles and slants, each once filled
/// and once as a line.
fn arrow(pen: &mut Pen, c: char, thin: f32) {
    const STEPS: u8 = 24;
    let (w, h) = (pen.w, pen.h);
    let kind = c as u32 - 0xe0b0;
    let mut points: Vec<[f32; 2]> = match kind {
        0 | 1 => vec![[0.0, 0.0], [w, h / 2.0], [0.0, h]],
        2 | 3 => vec![[w, 0.0], [0.0, h / 2.0], [w, h]],
        4..=7 => (0..=STEPS)
            .map(|i| {
                let turn = std::f32::consts::PI * f32::from(i) / f32::from(STEPS);
                let x = w * turn.sin();
                [
                    if kind < 6 { x } else { w - x },
                    h / 2.0 * (1.0 - turn.cos()),
                ]
            })
            .collect(),
        8 => vec![[0.0, 0.0], [w, h], [0.0, h]],
        10 => vec![[w, 0.0], [w, h], [0.0, h]],
        12 => vec![[0.0, 0.0], [w, 0.0], [0.0, h]],
        14 => vec![[0.0, 0.0], [w, 0.0], [w, h]],
        9 | 15 => vec![[0.0, 0.0], [w, h]],
        _ => vec![[0.0, h], [w, 0.0]],
    };
    for point in &mut points {
        point[0] += pen.x;
    }
    let shape = std::mem::take(&mut pen.shape);
    pen.shape = if kind.is_multiple_of(2) {
        shape.fill(points, pen.ink)
    } else {
        shape.stroke(points, thin, pen.ink)
    };
}

fn block(pen: &mut Pen, c: char) {
    let (w, h) = (pen.w, pen.h);
    let part = |n: u32| n as f32 / 8.0;
    let code = c as u32;
    match code {
        0x2580 => pen.fill(0.0, 0.0, w, h / 2.0),
        0x2581..=0x2588 => pen.fill(0.0, h * (1.0 - part(code - 0x2580)), w, h),
        0x2589..=0x258f => pen.fill(0.0, 0.0, w * part(0x2590 - code), h),
        0x2590 => pen.fill(w / 2.0, 0.0, w, h),
        0x2591..=0x2593 => {
            let ink = pen.ink;
            pen.ink = ink.alpha((code - 0x2590) as f32 * 0.25);
            pen.fill(0.0, 0.0, w, h);
            pen.ink = ink;
        }
        0x2594 => pen.fill(0.0, 0.0, w, h / 8.0),
        0x2595 => pen.fill(w * 7.0 / 8.0, 0.0, w, h),
        // Quarters: top left, top right, bottom left, bottom right.
        _ => {
            const QUARTERS: [u8; 10] = [
                0b0010, 0b0001, 0b1000, 0b1011, 0b1001, 0b1110, 0b1101, 0b0100, 0b0110, 0b0111,
            ];
            let set = QUARTERS[(code - 0x2596) as usize];
            for (bit, x, y) in [
                (0b1000, 0.0, 0.0),
                (0b0100, 0.5, 0.0),
                (0b0010, 0.0, 0.5),
                (0b0001, 0.5, 0.5),
            ] {
                if set & bit != 0 {
                    pen.fill(w * x, h * y, w * (x + 0.5), h * (y + 0.5));
                }
            }
        }
    }
}
