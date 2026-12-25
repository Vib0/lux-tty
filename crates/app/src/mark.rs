//! Lux's mark, an open door and the light that falls out of it, and how it comes in when the program starts.

use rune::{Beat, Easing, El, Icon, Sequence, el, icon};

use crate::look::Look;

// The parts of `assets/icon.svg`, without its dark tile.
static DOOR: Icon = Icon {
    name: "mark-door",
    view: 146.0,
    body: r#"<path fill="currentColor" d="M0 24.5L46 0V95L0 120Z" />"#,
};
static LIGHT: Icon = Icon {
    name: "mark-light",
    view: 146.0,
    body: r#"<path fill="currentColor" d="M0 120L46 95L140 146H48Z" />"#,
};

/// The light comes on, for a third of a second. Nothing waits for it, and with Windows' animations
/// turned off it is on at once.
const COME_ON: &[Beat] = &[
    Beat::new(0.0).opacity(0.0),
    Beat::new(0.32).easing(Easing::EASE_OUT),
];

pub fn view(l: &Look, size: f32, starting: bool) -> El {
    let part = |symbol| icon(symbol, size).pin(Some(0.0), Some(0.0), None, None);
    let light = part(&LIGHT).color(l.accent);
    let light = match starting {
        true => light.sequence(Sequence::new(COME_ON)),
        false => light,
    };
    el().size(size, size)
        .child(part(&DOOR).color(l.text))
        .child(light)
}
