//! Colours, type and sizes. Everything on screen takes them from here.

use std::cell::RefCell;
use std::collections::HashMap;

use rune::{Color, TextStyle};
use rune_kit::{ButtonMetrics, Kit, PaletteFocus, PaletteSeed, SegmentedLook, SegmentedMetrics};
use tty_core::{Grays, Tag, TagColor, Theme, contrast, luminance, mix};
use tty_ghostty::Rgb;

use crate::keys::MAC;

pub const BAR: f32 = 42.0;
pub const PANE_HEADER: f32 = 34.0;
/// Between a pane's edge and its text.
pub const TERM_PAD: f32 = 10.0;
/// Between panes, and around them.
pub const GAP: f32 = 6.0;
pub const RADIUS: f32 = 10.0;

pub const BODY: TextStyle = TextStyle::new(13.0, 400.0);
pub const MEDIUM: TextStyle = TextStyle::new(13.0, 500.0);
pub const FOLDER: TextStyle = TextStyle::new(13.0, 600.0);
pub const STRONG: TextStyle = TextStyle::new(13.0, 550.0);
pub const SMALL: TextStyle = TextStyle::new(12.0, 400.0);
pub const TINY: TextStyle = TextStyle::new(10.5, 600.0).tracking(0.4);
pub const HEADING: TextStyle = TextStyle::new(20.0, 550.0);

pub struct Look {
    pub kit: Kit,
    /// Behind the panes.
    pub bg: Color,
    /// Over `bg`, for the sidebar and the bars: they are made to be read, not looked through.
    pub edge: Color,
    pub card: Color,
    /// The card as it is painted: the desktop may show through.
    pub pane: Color,
    pub text: Color,
    pub muted: Color,
    pub faint: Color,
    pub line: Color,
    pub hover: Color,
    pub active: Color,
    /// While the pointer is down on a button or a line: clearly more than the pointer over it.
    pub press: Color,
    pub accent: Color,
    pub prod: Color,
    pub test: Color,
    /// How many sessions a tab has: as it is, in the tab in use, with news, and with one that
    /// lost its connection.
    pub counts: [Count; 4],
    /// Of tags, in the order of [`TagColor::ALL`].
    tags: [Color; 8],
    /// What a logo can be drawn on, in the order of [`Under::ALL`].
    under: [u32; 3],
    pub term: tty_ghostty::Theme,
}

/// Where a logo is drawn.
#[derive(Clone, Copy, Debug)]
pub enum Under {
    /// A line of the list, also under the pointer.
    Row,
    /// A selected line of the list.
    Picked,
    /// The palette, a card or a dialog.
    Card,
}

impl Under {
    #[cfg(test)]
    pub const ALL: [Under; 3] = [Under::Row, Under::Picked, Under::Card];
}

/// The least contrast over a background image, and what is kept of one that is lower without it:
/// for the terminal's text, and for its other colours.
const TEXT: (f32, f32) = (4.5, 0.85);
const COLORS: (f32, f32) = (2.5, 0.7);

/// A number on a filled circle. Neither lets anything through, so that it can always be read.
#[derive(Clone, Copy)]
pub struct Count {
    pub fill: Color,
    pub ink: Color,
}

/// The first colour of the window that can be read on `fill`, or else black or white.
fn on_fill(fill: u32, a: &Around) -> u32 {
    let inks = [a.behind, a.text, 0x000000, 0xffffff];
    let mut fits = inks.into_iter().filter(|ink| contrast(*ink, fill) >= 4.5);
    fits.next().unwrap_or(0x000000)
}

fn counts(accent: u32, a: &Around) -> [Count; 4] {
    let quiet = mix(a.text, a.behind, 0.25);
    [quiet, a.text, accent, a.prod].map(|fill| Count {
        fill: Color::srgb(fill),
        ink: Color::srgb(on_fill(fill, a)),
    })
}

impl Look {
    /// Production is gray in lists and names. Its red is only around the panes, so that it stands out.
    pub fn of_tag(&self, tag: &Tag) -> Color {
        match tag.production {
            true => self.muted,
            false => self.tag(tag.color),
        }
    }

    /// A brand's colour, made lighter or darker where it could not be seen. Its hue stays.
    pub fn brand(&self, color: u32, under: Under) -> Color {
        let back = self.under(under);
        if contrast(0x000000, back) > contrast(0xffffff, back) {
            return Color::srgb(readable(color, back, 0x000000, 3.0));
        }
        // As bright as its hue goes before any white, which would wash it out.
        let color = readable(color, back, brightest(color), 3.0);
        Color::srgb(readable(color, back, 0xffffff, 3.0))
    }

    pub fn under(&self, under: Under) -> u32 {
        self.under[under as usize]
    }

    pub fn tag(&self, color: TagColor) -> Color {
        self.tags[color as usize]
    }

    /// A colour of the lists with the lightest or the darkest that an image can make of it.
    fn on_image(&self, color: u32, lightest: bool) -> u32 {
        let shades = (0..=16).map(|step| (step * 255 / 16) * 0x010101);
        let mixed = shades.map(|end| mix(color, end, self.most_in_lists([end; 2])));
        mixed.fold(color, |most, other| {
            match (luminance(other) > luminance(most)) == lightest {
                true => other,
                false => most,
            }
        })
    }

    /// The largest part that an image can have in the lists, where more covers it.
    pub fn most_in_lists(&self, ends: [u32; 2]) -> f32 {
        self.most_image(ends) * (1.0 - self.edge.a) / (1.0 - self.pane.a)
    }

    /// The largest part that a background image can have in what is behind the text of a terminal,
    /// so that all of the theme's colours can still be read. `ends` are its lightest and its
    /// darkest colour.
    pub fn most_image(&self, ends: [u32; 2]) -> f32 {
        let number = |Rgb(r, g, b): Rgb| u32::from_be_bytes([0, r, g, b]);
        let term = &self.term;
        let card = number(term.bg);
        // What the system blurs is not known. It is tinted like the window, so it counts half.
        let through = |image: f32| (1.0 - self.pane.a - image) * (1.0 - self.bg.a) / 2.0;
        let inks = (term.ansi.iter().enumerate())
            .filter(|(at, _)| !matches!(at, 0 | 7 | 15))
            .map(|(_, ink)| (number(*ink), COLORS))
            .chain([(number(term.fg), TEXT)]);
        let mut most = 1.0 - self.pane.a;
        for end in ends {
            let ground = |image: f32| mix(card, end, image + through(image));
            for (ink, (least, kept)) in inks.clone() {
                let least = least.min(contrast(ink, card) * kept);
                let fits = |image: f32| contrast(ink, ground(image)) >= least;
                if fits(most) {
                    continue;
                }
                let (mut low, mut high) = (0.0, most);
                for _ in 0..7 {
                    let half = (low + high) / 2.0;
                    match fits(half) {
                        true => low = half,
                        false => high = half,
                    }
                }
                most = low;
            }
        }
        most
    }
}

/// How much shows through, and what.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Through {
    Off,
    Light,
    Strong,
}

/// By the kind of gray, by what shows through, by whether there is an image behind it, and by
/// whether it is the clearer one.
type Looks = [[[[Option<&'static Look>; 2]; 2]; 3]; 4];

thread_local! {
    /// Every look that was needed so far. Each stays for good, so that views can hold on to it;
    /// even a long session in the theme editor only makes a few megabytes of them.
    static MADE: RefCell<HashMap<Theme, Looks>> = RefCell::default();
}

/// The look of a theme. The grays only count for the default one. `clear` is for lists that are
/// read at a glance: stronger text, and on a Mac as much showing through as in the terminals.
/// `image` is whether a background image is behind it.
pub fn look(
    theme: &Theme,
    grays: Grays,
    through: Through,
    image: bool,
    clear: bool,
) -> &'static Look {
    let at = [image, clear].map(usize::from);
    let find = |made: &HashMap<Theme, Looks>| {
        made.get(theme)?[grays as usize][through as usize][at[0]][at[1]]
    };
    if let Some(look) = MADE.with_borrow(find) {
        return look;
    }
    let look: &'static Look = Box::leak(Box::new(make(theme, grays, through, image, clear)));
    MADE.with_borrow_mut(|made| {
        let looks = made.entry(theme.clone()).or_default();
        looks[grays as usize][through as usize][at[0]][at[1]] = Some(look);
    });
    look
}

/// The colours of the window around the terminals. A theme does not name them, so they are mixed
/// from those it has.
struct Around {
    text: u32,
    /// What raised surfaces are tinted with.
    tint: u32,
    behind: u32,
    muted: u32,
    faint: u32,
    prod: u32,
    test: u32,
    /// From orange to purple, but yellow, which is `test`.
    orange: u32,
    green: u32,
    teal: u32,
    blue: u32,
    purple: u32,
}

/// Whether they differ in nothing but the accent.
fn is(theme: &Theme, other: &Theme) -> bool {
    let accent = theme.accent;
    *theme
        == Theme {
            accent,
            ..other.clone()
        }
}

fn around(theme: &Theme) -> Around {
    if is(theme, &Theme::default_dark()) || is(theme, &Theme::muted_dark()) {
        return Around {
            text: 0xdde1df,
            tint: 0xdde1df,
            behind: 0x0d0f10,
            muted: 0x9aa29f,
            faint: 0x68706d,
            prod: 0xe85b52,
            test: 0xdcae55,
            orange: 0xe08a4f,
            green: 0x86bd78,
            teal: 0x5fbdb0,
            blue: 0x7daedb,
            purple: 0xb497dd,
        };
    }
    if is(theme, &Theme::default_light()) {
        return Around {
            text: 0x1b211f,
            // The ink itself is far too green on near white.
            tint: 0x232424,
            behind: 0xeef1ef,
            muted: 0x525b58,
            faint: 0x717a77,
            prod: 0xc0453a,
            test: 0x99690a,
            orange: 0xb0561a,
            green: 0x3f7d3a,
            teal: 0x1f7d76,
            blue: 0x2f6da8,
            purple: 0x7c55b5,
        };
    }
    let (card, text) = (theme.background, theme.foreground);
    let clear = |color, least| readable(color, card, text, least);
    Around {
        text,
        // Raised surfaces would take the ink's colour. Gray leaves them that of the background.
        tint: gray(text),
        behind: match theme.is_dark() {
            true => mix(card, 0x000000, 0.36),
            false => mix(card, text, 0.08),
        },
        muted: clear(mix(text, card, 0.34), 4.5),
        faint: clear(mix(text, card, 0.56), 3.0),
        prod: clear(theme.ansi[1], 3.0),
        test: clear(theme.ansi[3], 3.0),
        orange: clear(mix(theme.ansi[1], theme.ansi[3], 0.5), 3.0),
        green: clear(theme.ansi[2], 3.0),
        teal: clear(theme.ansi[6], 3.0),
        blue: clear(theme.ansi[4], 3.0),
        purple: clear(theme.ansi[5], 3.0),
    }
}

/// A gray about as light as `color`.
fn gray(color: u32) -> u32 {
    let [r, g, b] = [color >> 16, color >> 8, color].map(|c| c & 0xff);
    (r * 3 + g * 6 + b) / 10 * 0x010101
}

/// `color`, moved toward the text's until it can be read on `card`, as far as the text can.
fn readable(color: u32, card: u32, text: u32, least: f32) -> u32 {
    let steps = (0..=8).map(|step| mix(color, text, step as f32 / 8.0));
    let mut fits = steps.filter(|c| contrast(*c, card) >= least);
    fits.next().unwrap_or(text)
}

/// Whether it is the default look, in dark, muted dark or light.
pub fn is_default(theme: &Theme) -> bool {
    [
        Theme::default_dark(),
        Theme::muted_dark(),
        Theme::default_light(),
    ]
    .iter()
    .any(|own| is(theme, own))
}

/// The default look's own colours with other grays; any other theme as it is.
pub fn with_grays(theme: &Theme, grays: Grays) -> Theme {
    let mut theme = theme.clone();
    if grays != Grays::Green && is_default(&theme) {
        let Theme {
            background,
            foreground,
            cursor,
            ansi: [black, .., white],
            ..
        } = &mut theme;
        for color in [background, foreground, cursor, black, white] {
            *color = grays.on(*color);
        }
        for at in [7, 8] {
            theme.ansi[at] = grays.on(theme.ansi[at]);
        }
    }
    theme
}

fn make(theme: &Theme, grays: Grays, through: Through, image: bool, clear: bool) -> Look {
    let mut a = around(theme);
    if is_default(theme) {
        for color in [
            &mut a.text,
            &mut a.tint,
            &mut a.behind,
            &mut a.muted,
            &mut a.faint,
        ] {
            *color = grays.on(*color);
        }
    }
    // Gray gets lost on a background that is not one colour.
    let uneven = image || MAC && through != Through::Off;
    if uneven {
        (a.muted, a.faint) = (mix(a.muted, a.text, 0.2), mix(a.faint, a.text, 0.3));
    }
    if clear {
        (a.muted, a.faint) = (mix(a.muted, a.text, 0.6), mix(a.faint, a.text, 0.5));
    }
    let theme = &with_grays(theme, grays);
    let mut ansi = theme.ansi;
    if uneven {
        ansi[8] = mix(ansi[8], theme.foreground, 0.3);
    }
    let card = Color::srgb(theme.background);
    let ink = Color::srgb(a.text);
    let accent = readable(theme.accent, theme.background, a.text, 3.0);
    // Panes lie on the window, so less shows through them than through what is around them.
    // The sidebar and the bars end up at 8 % for Light and 20 % for Strong.
    // On a light window the same amounts turn white to a dull gray as soon as something dark is
    // behind it, and the gaps between the panes to dark seams. So it keeps to 6 % and 11 %.
    let (behind, edge, pane) = match (through, theme.is_dark()) {
        (Through::Off, _) => (1.0, 1.0, 1.0),
        (Through::Light, true) => (0.62, 0.79, 0.62),
        (Through::Strong, true) => (0.36, 0.69, 0.42),
        (Through::Light, false) => (0.90, 0.40, 0.70),
        (Through::Strong, false) => (0.72, 0.60, 0.60),
    };
    // The blur of a Mac is even enough for as much as in the terminals. Windows' keeps the shapes
    // of what is behind it.
    let edge = if clear && MAC { pane } else { edge };
    // The image is under the panes and the bars, and twice as strong in the panes: it has shapes,
    // which the names in the lists would get lost in.
    // Less of the desktop comes through than without one, or the text could not be read on both.
    let (behind, edge, pane) = match image {
        true => ((1.0 + behind) / 2.0, 0.75, 0.5),
        false => (behind, edge, pane),
    };
    let [hover, active] = if clear { [0.08, 0.16] } else { [0.05, 0.09] };
    let kit = kit(theme.background, a.tint, accent, a.text);
    // As if nothing showed through.
    let under = [
        mix(a.behind, a.text, hover),
        mix(a.behind, accent, 0.24),
        mix(number(kit.c.layer_02), a.text, active),
    ];
    let mut look = Look {
        kit,
        under,
        bg: Color::srgb(a.behind).alpha(behind),
        edge: Color::srgb(a.behind).alpha(edge),
        card,
        pane: card.alpha(pane),
        text: ink,
        muted: Color::srgb(a.muted),
        faint: Color::srgb(a.faint),
        line: ink.alpha(if theme.is_dark() { 0.07 } else { 0.11 }),
        hover: ink.alpha(hover),
        active: ink.alpha(active),
        press: ink.alpha(active * 1.4),
        accent: Color::srgb(accent),
        prod: Color::srgb(a.prod),
        test: Color::srgb(a.test),
        counts: counts(accent, &a),
        tags: [
            a.prod, a.orange, a.test, a.green, a.teal, a.blue, a.purple, a.muted,
        ]
        .map(Color::srgb),
        term: tty_ghostty::Theme {
            fg: Rgb::hex(theme.foreground),
            bg: Rgb::hex(theme.background),
            cursor: Rgb::hex(theme.cursor),
            ansi: ansi.map(Rgb::hex),
        },
    };
    if image {
        // The lists have it behind their logos too. The image that takes most from them counts.
        let [row, picked, _] = look.under;
        look.under[0] = look.on_image(row, theme.is_dark());
        look.under[1] = look.on_image(picked, theme.is_dark());
    }
    look
}

/// `color` with its strongest part full. The hue stays.
fn brightest(color: u32) -> u32 {
    let parts = [16, 8, 0].map(|shift| color >> shift & 0xff);
    let most = parts.into_iter().fold(1, u32::max);
    parts
        .into_iter()
        .fold(0, |out, part| (out << 8) | (part * 255 / most))
}

/// An opaque colour as `0xRRGGBB`.
fn number(color: Color) -> u32 {
    u32::from_str_radix(&color.hex()[1..7], 16).unwrap_or_default()
}

fn kit(bg: u32, fg: u32, accent: u32, text: u32) -> Kit {
    let [bg, fg, accent, text] = [bg, fg, accent, text].map(Color::srgb);
    let mut kit = Kit::from_palette_focus(PaletteSeed { bg, fg, accent }, PaletteFocus::Accent);
    (kit.c.knob, kit.c.knob_on) = (Color::WHITE, Color::WHITE);
    // Choices are capsules like the tabs, and buttons as round.
    kit.metrics.segmented = Some(SegmentedMetrics {
        height: 28.0,
        padding_x: 12.0,
        radius: 14.0,
        inset: 2.0,
        gap: 2.0,
    });
    kit.metrics.segmented_look = Some(SegmentedLook {
        track_fill: text.alpha(0.06),
        track_border_width: 1.0,
        track_border_color: text.alpha(0.09),
        indicator_fill: text.alpha(0.13),
        indicator_border_width: 1.0,
        indicator_border_color: text.alpha(0.14),
        hover_fill: text.alpha(0.06),
        ..SegmentedLook::kit(&kit)
    });
    let mut buttons = ButtonMetrics::kit(&kit);
    for size in [
        &mut buttons.mini,
        &mut buttons.small,
        &mut buttons.regular,
        &mut buttons.large,
        &mut buttons.extra_large,
    ] {
        size.radius = size.height / 2.0;
    }
    kit.metrics.button = Some(buttons);
    kit
}

#[cfg(test)]
mod tests {
    use tty_core::Accent;

    use super::*;

    #[test]
    fn other_grays_are_as_easy_to_read() {
        for theme in [
            Theme::default_dark(),
            Theme::muted_dark(),
            Theme::default_light(),
        ] {
            assert_eq!(with_grays(&theme, Grays::Green), theme);
            for grays in Grays::ALL {
                let other = with_grays(&theme, grays);
                let a = around(&theme);
                for color in [theme.foreground, a.muted, a.faint] {
                    let was = contrast(color, theme.background);
                    let is = contrast(grays.on(color), other.background);
                    assert!((is / was - 1.0).abs() < 0.04, "{grays:?}: {was} {is}");
                }
            }
        }
    }

    fn solid(color: Color) -> u32 {
        assert_eq!(color.a, 1.0, "nothing shows through");
        number(color)
    }

    #[test]
    fn text_can_be_read_on_every_background_image() {
        let hex = |Rgb(r, g, b): Rgb| u32::from_be_bytes([0, r, g, b]);
        for theme in Theme::built_in() {
            for through in [Through::Off, Through::Light, Through::Strong] {
                let look = make(&theme, Grays::Neutral, through, true, false);
                let card = hex(look.term.bg);
                for image in [0xffffff, 0x000000, 0x808080, 0xc04020, hex(look.term.fg)] {
                    let most = look.most_image([image, image]);
                    let name = format!("{}, {through:?}, {image:06x}: {most}", theme.name);
                    assert!(most <= 1.0 - look.pane.a, "{name}");
                    let ground = mix(card, image, most);
                    let was = contrast(theme.foreground, card);
                    let is = contrast(theme.foreground, ground);
                    assert!(
                        is >= TEXT.0.min(was * TEXT.1) - 0.01,
                        "{name}: {is} of {was}"
                    );
                    for at in (1..=14).filter(|at| *at != 7) {
                        let ink = hex(look.term.ansi[at]);
                        let [was, is] = [card, ground].map(|ground| contrast(ink, ground));
                        assert!(
                            is >= COLORS.0.min(was * COLORS.1) - 0.01,
                            "{name}, {at}: {is} of {was}"
                        );
                    }
                }
                // One that is much like the theme has all the room there is.
                assert_eq!(look.most_image([card, card]), 1.0 - look.pane.a);
            }
        }
    }

    #[test]
    fn the_number_on_a_tab_can_always_be_read() {
        for theme in Theme::built_in() {
            for (accent, grays) in Accent::ALL
                .into_iter()
                .flat_map(|a| Grays::ALL.map(|g| (a, g)))
            {
                let theme = Theme {
                    accent: accent.on(&theme),
                    ..theme.clone()
                };
                let look = make(&theme, grays, Through::Strong, true, true);
                for (at, count) in look.counts.iter().enumerate() {
                    let [fill, ink] = [count.fill, count.ink].map(solid);
                    let got = contrast(fill, ink);
                    assert!(got >= 4.5, "{}, {grays:?}, {at}: {got}", theme.name);
                    let beside = contrast(fill, solid(look.bg.alpha(1.0)));
                    assert!(beside >= 2.5, "{}, {at}: {beside}", theme.name);
                }
            }
        }
    }

    #[test]
    fn the_window_can_be_read_in_every_theme() {
        for theme in Theme::built_in() {
            for accent in Accent::ALL {
                let got = contrast(accent.on(&theme), theme.background);
                assert!(got >= 2.5, "{}: {accent:?} {got}", theme.name);
            }
            let a = around(&theme);
            // Some popular themes have a text colour that is fainter than this to begin with.
            let most = contrast(a.text, theme.background);
            for (what, color, least) in [("muted", a.muted, 4.5_f32), ("faint", a.faint, 3.0)] {
                let got = contrast(color, theme.background);
                assert!(
                    got >= least.min(most) - 0.01,
                    "{}: {what} {got}",
                    theme.name
                );
            }
            for tag in [a.orange, a.green, a.teal, a.blue, a.purple] {
                let got = contrast(tag, theme.background);
                assert!(got >= 3.0_f32.min(most) - 0.01, "{}: {got}", theme.name);
            }
        }
    }
}
