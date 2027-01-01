//! The image behind the terminals or the whole window. It is read, scaled and blurred once, beside
//! the window, and then only drawn. From behind: what the system blurs, the theme's tint of the
//! window, the image, the theme's tint of the panes and the bars, the text.

use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::Path;
use tty_lang::{t, t_in, tf};

use rune::{
    El, FileDialogOptions, ImageLimits, Pixels, RasterFormat, SurfaceFit, Tx, el,
    probe_raster_with_format, raster_rgba_contain, row, text,
};
use rune_kit::{SegmentedControl, Slider};
use tty_core::{Blur, ImageArea, ImageFit, is_elsewhere, luminance};

use crate::icons;
use crate::look::{BODY, Look, RADIUS};
use crate::settings::Line;
use crate::state::Window;
use crate::view::icon_button;

const LARGEST_FILE: u64 = 32 << 20;
const MOST_PIXELS: u64 = 50_000_000;
/// What is kept of an image: as much as most screens show. A blurred one needs far less.
const SHARP: f64 = 2560.0 * 1600.0;
const BLURRED: f64 = 960.0 * 600.0;
const LONGEST: f64 = 4096.0;
/// The light and dark parts of an image are looked for in this many steps along its longer side.
/// One is about as wide as a character.
const PARTS: u32 = 128;
/// The lowest opacity to choose, in percent.
const LEAST: u32 = 10;

/// What an image is made from.
type Source = (String, Blur);

#[derive(Default)]
pub struct Background {
    /// What was last asked for, whether it is there yet or not.
    asked: Option<Source>,
    shown: Option<Image>,
    /// Why there is none.
    pub error: Option<&'static str>,
    /// The size of all panes together. One image goes across them.
    pub room: [f32; 2],
}

impl Background {
    pub fn is_shown(&self) -> bool {
        self.shown.is_some()
    }
}

struct Image {
    pixels: Pixels,
    /// Its own size, but not more than what is kept of a sharp one.
    size: [u32; 2],
    /// Its lightest and its darkest colour.
    ends: [u32; 2],
}

impl Window {
    /// Whether there is an image, and it is behind this.
    pub fn is_image_behind(&self, area: ImageArea) -> bool {
        self.background.is_shown() && self.settings.background_area == area
    }

    fn background_source(&self) -> Option<Source> {
        let path = &self.settings.background_image;
        (!path.is_empty()).then(|| (path.clone(), self.settings.background_blur))
    }

    pub fn is_background_new(&self) -> bool {
        let asked = self.background.asked.as_ref();
        let asked = asked.map_or(("", Blur::Off), |(path, blur)| (path, *blur));
        let path = self.settings.background_image.as_str();
        asked.0 != path || !path.is_empty() && asked.1 != self.settings.background_blur
    }

    /// Makes the image that the settings name. The one before stays until it is there.
    pub fn load_background(&mut self) {
        if !self.is_background_new() {
            return;
        }
        let source = self.background_source();
        self.background.asked.clone_from(&source);
        self.background.error = None;
        let Some(source) = source else {
            self.background.shown = None;
            return;
        };
        let of = source.clone();
        self.link.run(prepare(source), move |s, made, _| {
            // Another one may have been chosen meanwhile.
            if s.background.asked.as_ref() == Some(&of) {
                match made {
                    Ok(image) => s.background.shown = Some(image),
                    Err(why) => (s.background.shown, s.background.error) = (None, Some(why)),
                }
            }
        });
    }

    pub fn choose_background(&mut self, tx: &mut Tx) {
        let options = FileDialogOptions::new()
            .filter(t("Images"), &["png", "jpg", "jpeg"])
            .add_to_recent(false);
        let options = FileDialogOptions {
            title: t("Background image").into(),
            ..options
        };
        crate::picker::open_file(
            &self.link,
            tx,
            options,
            |s: &mut Window, picked, _| match picked {
                Ok(Some(path)) => match path.to_str() {
                    Some(path) => s.use_background(path.to_owned()),
                    None => s.say(t("Image not readable")),
                },
                Ok(None) => {}
                Err(e) => s.say(tf!("The file dialog did not open. {e}", e)),
            },
        );
    }

    /// Takes over an image if it can be shown. Otherwise all stays as it is.
    fn use_background(&mut self, path: String) {
        let source = (path, self.settings.background_blur);
        let of = source.clone();
        self.link
            .run(prepare(source), move |s, made, _| match made {
                Ok(image) => {
                    s.settings.background_image.clone_from(&of.0);
                    s.background.asked = Some(of);
                    s.background.shown = Some(image);
                    s.background.error = None;
                    s.save_settings();
                }
                Err(why) => s.say(why),
            });
    }

    pub fn remove_background(&mut self) {
        self.settings.background_image.clear();
        self.save_settings();
    }
}

/// The image under everything but the window's own background.
pub fn behind_window(s: &Window, l: &Look) -> Option<El> {
    s.is_image_behind(ImageArea::Window)
        .then(|| view(s, l, [0.0; 4]))
        .flatten()
}

/// The part of the image behind one terminal, with the tint over it. `beyond` is how far the image
/// goes on past it: to the left, up, to the right and down.
pub fn behind_terminal(s: &Window, l: &Look, beyond: [f32; 4]) -> Option<El> {
    if !s.is_image_behind(ImageArea::Terminal) {
        return None;
    }
    let layer = || el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).inert();
    // The window lets more of the desktop through than there may be behind an image. This halves it.
    let less = (l.bg.a < 1.0).then(|| layer().fill(l.bg.alpha(0.5)));
    let parts = layer().key("behind").clip_rounded(RADIUS);
    let parts = parts.children(less).children(view(s, l, beyond));
    Some(parts.child(layer().fill(l.pane)))
}

/// Keeps the size of all panes, so that it is known once the image is there.
pub fn measured(s: &Window, panes: El) -> El {
    if s.settings.background_image.is_empty() {
        return panes;
    }
    panes.on_layout(|s: &mut Window, [_, _, w, h]| s.background.room = [w, h])
}

fn view(s: &Window, l: &Look, beyond: [f32; 4]) -> Option<El> {
    let image = s.background.shown.as_ref()?;
    let room = 1.0 - l.pane.a;
    let part = s.settings.background_opacity.clamp(1, 100) as f32 / 100.0;
    let [left, top, right, bottom] = beyond.map(|by| Some(-by));
    let base = el()
        .key("background")
        .pin(left, top, right, bottom)
        .opacity(l.most_image(image.ends) * part / room)
        .inert();
    Some(match s.settings.background_fit {
        ImageFit::Fill => base.pixels_fit(&image.pixels, SurfaceFit::Fill),
        ImageFit::Fit => base.pixels_fit(&image.pixels, SurfaceFit::Fit),
        ImageFit::Tile => {
            let tile = image.size.map(|side| side as f32 / s.scale);
            base.pixels_tile(&image.pixels, tile)
        }
    })
}

/// The lines in the settings. How the image looks is only asked once there is one.
pub fn settings(s: &Window, l: &'static Look) -> Vec<Line> {
    let set = &s.settings;
    let name = Path::new(&set.background_image).file_name();
    let name = name.map(|name| name.to_string_lossy().into_owned());
    let chosen = name.is_some();
    let choose = row()
        .key("background-choose")
        .h(28.0)
        .px(12.0)
        .items_center()
        .radius(14.0)
        .fill(l.hover)
        .hover_fill(l.active)
        .role("button")
        .label(t("Choose a background image"))
        .child(
            text(name.unwrap_or(t("Choose…").into()))
                .font(BODY)
                .color(l.text)
                .truncate_middle()
                .max_w(220.0),
        )
        .on_press(Window::choose_background);
    let remove = chosen.then(|| {
        icon_button(l, "background-remove", &icons::CLOSE, t("Remove image"))
            .on_press(|s: &mut Window| s.remove_background())
    });
    let file = row().gap(4.0).items_center().children(remove);
    let about = s.background.error.unwrap_or_default();
    let mut rows = vec![Line::new(
        l,
        t("Background image"),
        about,
        file.child(choose),
    )];
    if !chosen {
        return rows;
    }
    let areas = [ImageArea::Terminal, ImageArea::Window];
    let at = areas.iter().position(|a| *a == set.background_area);
    let area = SegmentedControl::new(&[t("Terminal"), t("Window")], at)
        .label(t("Image area"))
        .fit()
        .on_pick(move |s: &mut Window, at, _| {
            s.settings.background_area = areas[at];
            s.save_settings();
        })
        .build(&l.kit);
    let percent = set.background_opacity.clamp(LEAST, 100);
    let opacity = Slider::new("background-opacity", percent as f32)
        .range(LEAST as f32..=100.0)
        .step(5.0)
        .label(t("Image opacity"))
        .hide_label()
        .value_text(format!("{percent}%"))
        .on_change(|s: &mut Window, value, done| {
            s.settings.background_opacity = value.round() as u32;
            if done {
                s.save_settings();
            }
        })
        .build(&l.kit);
    let number = text(format!("{percent}%")).font(BODY).color(l.muted);
    let opacity = row()
        .gap(6.0)
        .items_center()
        .child(opacity)
        .child(row().w(38.0).justify_end().child(number));
    let blurs = [Blur::Off, Blur::Light, Blur::Strong];
    let at = blurs.iter().position(|b| *b == set.background_blur);
    let blur = SegmentedControl::new(&[t("Off"), t_in("strength", "Light"), t("Strong")], at)
        .label(t("Image blur"))
        .fit()
        .on_pick(move |s: &mut Window, at, _| {
            s.settings.background_blur = blurs[at];
            s.save_settings();
        })
        .build(&l.kit);
    let fits = [ImageFit::Fill, ImageFit::Fit, ImageFit::Tile];
    let at = fits.iter().position(|f| *f == set.background_fit);
    let fit = SegmentedControl::new(&[t("Fill"), t("Fit"), t("Tile")], at)
        .label(t("Image fit"))
        .fit()
        .on_pick(move |s: &mut Window, at, _| {
            s.settings.background_fit = fits[at];
            s.save_settings();
        })
        .build(&l.kit);
    rows.push(Line::new(l, t("Image area"), "", area));
    rows.push(Line::new(l, t("Image opacity"), "", opacity));
    rows.push(Line::new(l, t("Image blur"), "", blur));
    rows.push(Line::new(l, t("Image fit"), "", fit));
    rows
}

/// Reads and prepares an image on a thread of its own. A decoder that fails badly ends only that.
async fn prepare(source: Source) -> Result<Image, &'static str> {
    let work = move || make(&read(&source.0)?, source.1);
    let made = tokio::task::spawn_blocking(work).await;
    made.unwrap_or(Err(t("Image is damaged")))
}

fn read(path: &str) -> Result<Vec<u8>, &'static str> {
    // Windows would sign in to another computer to open it, at every start.
    if is_elsewhere(path) {
        return Err(t("Image must be on this computer"));
    }
    let bad = |e: std::io::Error| match e.kind() {
        ErrorKind::NotFound => t("Image not found"),
        _ => t("Image not readable"),
    };
    // Looked at first, as opening a pipe waits for someone to write to it.
    if !Path::new(path).metadata().map_err(bad)?.is_file() {
        return Err(t("Image not readable"));
    }
    let file = File::open(path).map_err(bad)?;
    let mut bytes = Vec::new();
    let mut some = file.take(LARGEST_FILE + 1);
    some.read_to_end(&mut bytes).map_err(bad)?;
    match bytes.len() as u64 > LARGEST_FILE {
        true => Err(t("Image larger than 32 MB")),
        false => Ok(bytes),
    }
}

fn make(bytes: &[u8], blur: Blur) -> Result<Image, &'static str> {
    // The size is looked at below, to say what is wrong.
    let any = ImageLimits::new()
        .with_max_source_side(u32::MAX)
        .with_max_source_pixels(u64::MAX);
    let format = t("Only PNG and JPEG images");
    let (info, kind) = probe_raster_with_format(bytes, any).map_err(|_| format)?;
    if !matches!(kind, RasterFormat::Png | RasterFormat::Jpeg) {
        return Err(format);
    }
    let [w, h] = info.upright_size.unwrap_or(info.encoded_size);
    if u64::from(w) * u64::from(h) > MOST_PIXELS {
        return Err(t("Image larger than 50 megapixels"));
    }
    let limits = ImageLimits::new()
        .with_max_source_side(w.max(h))
        .with_max_source_pixels(MOST_PIXELS);
    let kept = match blur {
        Blur::Off => SHARP,
        _ => BLURRED,
    };
    let [max_w, max_h] = within([w, h], kept);
    let (w_now, h_now, mut rgba) =
        raster_rgba_contain(bytes, max_w, max_h, limits).map_err(|_| t("Image is damaged"))?;
    let longer = w_now.max(h_now) as usize;
    match blur {
        Blur::Off => {}
        Blur::Light => soften(&mut rgba, w_now as usize, longer / 200),
        Blur::Strong => soften(&mut rgba, w_now as usize, longer / 50),
    }
    Ok(Image {
        ends: ends(&rgba, w_now),
        pixels: Pixels::from_rgba(w_now, h_now, rgba),
        size: within([w, h], SHARP),
    })
}

/// A size of the same shape with at most `most` pixels, never larger than it was.
fn within([w, h]: [u32; 2], most: f64) -> [u32; 2] {
    let (w, h) = (f64::from(w), f64::from(h));
    let by = (most / (w * h)).sqrt().min(LONGEST / w.max(h)).min(1.0);
    [w, h].map(|side| (side * by).round().max(1.0) as u32)
}

/// Blurs by taking the mean of the pixels around each one, three times, which comes close to a
/// Gaussian blur.
fn soften(rgba: &mut [u8], width: usize, radius: usize) {
    if radius == 0 {
        return;
    }
    let height = rgba.len() / 4 / width;
    // What shows through has no say in the colour.
    for px in rgba
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .filter(|px| px[3] < 255)
    {
        let a = u32::from(px[3]);
        for c in &mut px[..3] {
            *c = ((u32::from(*c) * a + 127) / 255) as u8;
        }
    }
    let mut line = vec![0; width.max(height) * 4];
    for _ in 0..3 {
        for y in 0..height {
            mean(rgba, y * width * 4, 4, width, radius, &mut line);
        }
        for x in 0..width {
            mean(rgba, x * 4, width * 4, height, radius, &mut line);
        }
    }
    for px in rgba
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .filter(|px| px[3] < 255)
    {
        let a = u32::from(px[3]).max(1);
        for c in &mut px[..3] {
            *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
        }
    }
}

/// One pass over `len` pixels that are `step` bytes apart. The first and the last go on past the end.
fn mean(rgba: &mut [u8], from: usize, step: usize, len: usize, radius: usize, line: &mut [u8]) {
    for (at, out) in line.as_chunks_mut::<4>().0.iter_mut().take(len).enumerate() {
        let px = from + at * step;
        out.copy_from_slice(&rgba[px..px + 4]);
    }
    let count = 2 * radius as u32 + 1;
    for c in 0..4 {
        let value = |at: usize| u32::from(line[at.min(len - 1) * 4 + c]);
        let mut sum = value(0) * radius as u32 + (0..=radius).map(value).sum::<u32>();
        for at in 0..len {
            rgba[from + at * step + c] = ((sum + count / 2) / count) as u8;
            sum = sum + value(at + radius + 1) - value(at.saturating_sub(radius));
        }
    }
}

/// The lightest and the darkest colour, each as the mean of an area about as large as a character.
fn ends(rgba: &[u8], width: u32) -> [u32; 2] {
    let height = (rgba.len() / 4) as u32 / width;
    let side = (width.max(height) / PARTS).max(1);
    let part = |left: u32, top: u32| {
        let (mut sum, mut solid) = ([0u64; 3], 0u64);
        for y in top..(top + side).min(height) {
            let row = (y * width) as usize * 4;
            let row = &rgba[row + left as usize * 4..row + (left + side).min(width) as usize * 4];
            for px in row.as_chunks::<4>().0 {
                let a = u64::from(px[3]);
                solid += a;
                for (sum, c) in sum.iter_mut().zip(px) {
                    *sum += u64::from(*c) * a;
                }
            }
        }
        let color = sum.map(|c| (c / solid.max(1)) as u32);
        (solid > 0).then_some(color[0] << 16 | color[1] << 8 | color[2])
    };
    let tops = (0..height).step_by(side as usize);
    let parts = tops.flat_map(|y| (0..width).step_by(side as usize).map(move |x| (x, y)));
    let mut colors = parts.filter_map(|(x, y)| part(x, y));
    let first = colors.next().unwrap_or(0x808080);
    colors.fold([first; 2], |[light, dark], color| {
        let is = luminance(color);
        [
            if is > luminance(light) { color } else { light },
            if is < luminance(dark) { color } else { dark },
        ]
    })
}

#[cfg(feature = "demo")]
impl Window {
    /// An image that came from no file.
    pub fn picture_background(&mut self, png: &[u8]) {
        self.settings.background_image = "/pictures/hills.png".into();
        self.background.asked = self.background_source();
        match make(png, self.settings.background_blur) {
            Ok(image) => self.background.shown = Some(image),
            Err(why) => self.background.error = Some(why),
        }
    }
}

#[cfg(test)]
mod tests {
    use rune::{App, AppSpec};

    use super::*;
    use crate::state::Link;

    /// 8 by 8 pixels, all in the same dark red.
    const JPEG: &[u8] = &[
        255, 216, 255, 219, 0, 67, 0, 16, 11, 12, 14, 12, 10, 16, 14, 13, 14, 18, 17, 16, 19, 24,
        40, 26, 24, 22, 22, 24, 49, 35, 37, 29, 40, 58, 51, 61, 60, 57, 51, 56, 55, 64, 72, 92, 78,
        64, 68, 87, 69, 55, 56, 80, 109, 81, 87, 95, 98, 103, 104, 103, 62, 77, 113, 121, 112, 100,
        120, 92, 101, 103, 99, 255, 219, 0, 67, 1, 17, 18, 18, 24, 21, 24, 47, 26, 26, 47, 99, 66,
        56, 66, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
        99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
        99, 99, 99, 99, 99, 99, 255, 192, 0, 17, 8, 0, 8, 0, 8, 3, 1, 17, 0, 2, 17, 1, 3, 17, 1,
        255, 196, 0, 20, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 6, 255, 196, 0, 20, 16,
        1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 196, 0, 21, 1, 1, 1, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 5, 255, 196, 0, 20, 17, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 255, 218, 0, 12, 3, 1, 0, 2, 17, 3, 17, 0, 63, 0, 54, 50, 227, 255, 217,
    ];

    fn png(width: u32, height: u32, color: [u8; 4]) -> Vec<u8> {
        let rgba = color.repeat((width * height) as usize);
        Pixels::from_rgba(width, height, rgba).to_png().unwrap()
    }

    fn why(bytes: &[u8]) -> &'static str {
        make(bytes, Blur::Off).err().unwrap()
    }

    #[test]
    fn images_are_made_no_larger_than_a_screen() {
        for blur in [Blur::Off, Blur::Light, Blur::Strong] {
            let image = make(&png(3000, 2000, [200, 40, 10, 255]), blur).unwrap();
            let (w, h) = image.pixels.size();
            let most = if blur == Blur::Off { SHARP } else { BLURRED };
            assert!(f64::from(w) * f64::from(h) <= most * 1.01, "{w}x{h}");
            // Only the size changes, and it is still one colour.
            assert_eq!(image.ends, [0xc8280a; 2], "{blur:?}");
        }
        let small = make(&png(64, 40, [0, 0, 0, 255]), Blur::Off).unwrap();
        assert_eq!((small.pixels.size(), small.size), ((64, 40), [64, 40]));
        assert_eq!(within([60_000, 10], SHARP), [4096, 1]);
        let red = make(JPEG, Blur::Off).unwrap().ends[0];
        assert!(luminance(red) < 0.2 && red >> 16 > 0x70, "{red:06x}");
    }

    #[test]
    fn what_is_no_image_or_too_large_is_refused() {
        let format = "Only PNG and JPEG images";
        assert_eq!(why(b""), format);
        assert_eq!(why(b"<svg xmlns='http://www.w3.org/2000/svg'/>"), format);
        assert_eq!(why(b"GIF89a\x01\0\x01\0\0\0\0"), format);
        let whole = png(300, 300, [9, 9, 9, 255]);
        assert_eq!(why(&whole[..whole.len() / 2]), "Image is damaged");
        assert_eq!(why(&JPEG[..200]), "Image is damaged");
        // The size it says it has is enough to know.
        for (w, h) in [(50_000u32, 50_000u32), (1_000_000, 51), (u32::MAX >> 1, 2)] {
            let mut huge = whole.clone();
            huge[16..20].copy_from_slice(&w.to_be_bytes());
            huge[20..24].copy_from_slice(&h.to_be_bytes());
            assert_eq!(why(&huge), "Image larger than 50 megapixels", "{w}x{h}");
        }
    }

    #[test]
    fn only_files_on_this_computer_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name).to_str().unwrap().to_owned();
        std::fs::write(at("a.png"), png(4, 4, [1, 2, 3, 255])).unwrap();
        assert!(read(&at("a.png")).is_ok());
        assert_eq!(read(&at("b.png")), Err("Image not found"));
        assert_eq!(read(&at("")), Err("Image not readable"));
        let large = File::create(at("large.png")).unwrap();
        large.set_len(LARGEST_FILE + 1).unwrap();
        assert_eq!(read(&at("large.png")), Err("Image larger than 32 MB"));
        for path in [r"\\server.example\share\x.png", "//server.example/x.png"] {
            assert_eq!(read(path), Err("Image must be on this computer"));
        }
    }

    #[test]
    fn blur_mixes_neighbours_and_leaves_out_what_shows_through() {
        // Half white, half nothing that says it is red.
        let row: Vec<u8> = [[255; 4].repeat(20), [255, 0, 0, 0].repeat(20)].concat();
        let mut rgba = row.repeat(30);
        soften(&mut rgba, 40, 3);
        let px = |x: usize| &rgba[(15 * 40 + x) * 4..][..4];
        assert_eq!((px(0), px(39)[3]), (&[255; 4][..], 0));
        assert!((100..156).contains(&px(20)[3]), "{:?}", px(20));
        assert!(px(20)[1] > 250, "still white: {:?}", px(20));
    }

    #[test]
    fn the_lightest_and_the_darkest_part_are_found() {
        let mut rgba = [90, 90, 90, 255].repeat(256 * 256);
        for y in 100..140 {
            for x in 100..140 {
                rgba[(y * 256 + x) * 4..][..3].copy_from_slice(&[250, 250, 240]);
            }
        }
        // A single dot is no ground for a character.
        rgba[..3].copy_from_slice(&[0; 3]);
        let [light, dark] = ends(&rgba, 256);
        assert_eq!(light, 0xfafaf0);
        assert!(dark > 0x404040, "{dark:06x}");
    }

    #[test]
    fn an_image_is_made_once_for_a_file_and_a_blur() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let view = crate::view::view;
        let app = App::new(AppSpec::without_init(tty_core::NAME, (800.0, 600.0), view));
        let link = Link {
            app: app.handle(),
            runtime: threads.handle().clone(),
        };
        let mut s = Window::new(link, None);
        assert!(!s.is_background_new(), "there is none at first");
        s.settings.background_blur = Blur::Strong;
        assert!(!s.is_background_new());
        s.settings.background_image = "/nowhere/hills.png".into();
        assert!(s.is_background_new());
        s.load_background();
        assert!(!s.is_background_new());
        s.settings.background_opacity = 20;
        s.settings.background_fit = ImageFit::Tile;
        s.scale = 2.0;
        assert!(!s.is_background_new());
        s.settings.background_blur = Blur::Light;
        assert!(s.is_background_new());
        s.load_background();
        s.remove_background();
        assert!(s.is_background_new());
        s.load_background();
        assert!(!s.is_background_new() && !s.background.is_shown());
    }

    #[test]
    fn behind_the_terminals_it_changes_nothing_else() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let view = crate::view::view;
        let app = App::new(AppSpec::without_init(tty_core::NAME, (800.0, 600.0), view));
        let link = Link {
            app: app.handle(),
            runtime: threads.handle().clone(),
        };
        let mut s = Window::new(link, None);
        let looks = |s: &Window| [s.look(), s.look_of_lists(), s.look_of_terminals()];
        let same = |a: &Look, b: &Look| std::ptr::eq(a, b);
        let [all, lists, terminals] = looks(&s);
        assert!(same(all, terminals));
        s.background.shown = make(&png(8, 8, [200, 40, 10, 255]), Blur::Off).ok();
        let now = looks(&s);
        assert!(same(all, now[0]) && same(lists, now[1]) && !same(terminals, now[2]));
        assert!(behind_window(&s, now[0]).is_none());
        assert!(behind_terminal(&s, now[2], [0.0; 4]).is_some());
        s.settings.background_area = ImageArea::Window;
        let now = looks(&s);
        assert!(!same(all, now[0]) && !same(lists, now[1]));
        assert!(behind_window(&s, now[0]).is_some());
        assert!(behind_terminal(&s, now[2], [0.0; 4]).is_none());
    }
}
