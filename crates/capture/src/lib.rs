//! Sending Alt+Tab to a remote desktop in Lux.
//!
//! The decisions are here, without any system calls, so they can be tested on every system. The
//! low-level keyboard hook that feeds them is only in [`windows`] on Windows.

use std::collections::{BTreeMap, BTreeSet};
use std::marker::PhantomData;
#[cfg(any(windows, test))]
use std::sync::Arc;
#[cfg(any(windows, test))]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(any(windows, test))]
use std::sync::mpsc::{Sender, channel};

#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub use windows::{alt_tab_held, listen, sync};

/// Whether a hook can be installed here.
pub const fn is_here() -> bool {
    cfg!(windows)
}

/// Where caught presses go and whether the receiving thread is still there.
#[cfg(any(windows, test))]
pub(crate) struct Delivery {
    sender: Sender<Caught>,
    alive: Arc<AtomicBool>,
}

#[cfg(any(windows, test))]
impl Delivery {
    pub(crate) fn ready(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    /// Sends a caught press. False when the receiver is gone; delivery stays unready afterwards.
    pub(crate) fn send(&self, caught: Caught) -> bool {
        if !self.ready() {
            return false;
        }
        let sent = self.sender.send(caught).is_ok();
        if !sent {
            self.alive.store(false, Ordering::Release);
        }
        sent
    }
}

#[cfg(any(windows, test))]
struct AliveGuard(Arc<AtomicBool>);

#[cfg(any(windows, test))]
impl Drop for AliveGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Starts delivering caught presses, through `spawn`. Returns None when the receiving thread could
/// not be started, so no hook is installed without a way to deliver what it catches.
#[cfg(any(windows, test))]
pub(crate) fn start_delivery<F>(
    deliver: F,
    spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> bool,
) -> Option<Delivery>
where
    F: Fn(Caught) + Send + 'static,
{
    let (sender, receiver) = channel::<Caught>();
    let alive = Arc::new(AtomicBool::new(true));
    let worker_alive = Arc::clone(&alive);
    let run: Box<dyn FnOnce() + Send> = Box::new(move || {
        let _alive = AliveGuard(worker_alive);
        for caught in receiver {
            deliver(caught);
        }
    });
    if !spawn(run) {
        return None;
    }
    Some(Delivery { sender, alive })
}

/// On other systems there is nothing to listen to.
#[cfg(not(windows))]
pub fn listen(_deliver: impl Fn(Caught) + Send + 'static) -> bool {
    false
}

/// On other systems nothing is hooked.
#[cfg(not(windows))]
pub fn sync(_watched: Option<Watched>, _hotkey: Option<Hotkey>) -> Option<Problem> {
    None
}

/// What a watched key press belongs to: the pane, the run of its desktop, and the focus it was seen
/// under. A press with an old token is dropped instead of going to whatever is focused now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Token(pub [u64; 3]);

/// What the window wants the hook to watch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Watched {
    pub token: Token,
    /// Alt+Tab goes to this desktop. False still watches the toggle hotkey.
    pub capture: bool,
}

/// A key press that the hook swallowed and that the window may act on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Caught {
    AltTab {
        token: Token,
        backward: bool,
    },
    /// The remote switcher must release Alt, without swallowing the local Alt release.
    AltTabEnd {
        token: Token,
    },
    Toggle {
        token: Token,
    },
}

/// The keys of [`Named`] as virtual-key numbers.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) mod vk {
    pub const BACK: u16 = 0x08;
    pub const TAB: u16 = 0x09;
    pub const RETURN: u16 = 0x0d;
    #[cfg(windows)]
    pub const SHIFT: u16 = 0x10;
    #[cfg(windows)]
    pub const CONTROL: u16 = 0x11;
    #[cfg(windows)]
    pub const MENU: u16 = 0x12;
    pub const ESCAPE: u16 = 0x1b;
    pub const SPACE: u16 = 0x20;
    pub const PRIOR: u16 = 0x21;
    pub const NEXT: u16 = 0x22;
    pub const END: u16 = 0x23;
    pub const HOME: u16 = 0x24;
    pub const LEFT: u16 = 0x25;
    pub const UP: u16 = 0x26;
    pub const RIGHT: u16 = 0x27;
    pub const DOWN: u16 = 0x28;
    pub const INSERT: u16 = 0x2d;
    pub const DELETE: u16 = 0x2e;
    pub const LWIN: u16 = 0x5b;
    pub const RWIN: u16 = 0x5c;
    pub const F1: u16 = 0x70;
    pub const LSHIFT: u16 = 0xa0;
    pub const RSHIFT: u16 = 0xa1;
    pub const LCONTROL: u16 = 0xa2;
    pub const RCONTROL: u16 = 0xa3;
    pub const LMENU: u16 = 0xa4;
    pub const RMENU: u16 = 0xa5;
}

/// The named keys that a toggle hotkey may use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Named {
    Tab,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    Backspace,
    Enter,
    Escape,
    Space,
}

impl Named {
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    pub(crate) const fn vk(self) -> u16 {
        match self {
            Named::Tab => vk::TAB,
            Named::Left => vk::LEFT,
            Named::Right => vk::RIGHT,
            Named::Up => vk::UP,
            Named::Down => vk::DOWN,
            Named::Home => vk::HOME,
            Named::End => vk::END,
            Named::PageUp => vk::PRIOR,
            Named::PageDown => vk::NEXT,
            Named::Insert => vk::INSERT,
            Named::Delete => vk::DELETE,
            Named::Backspace => vk::BACK,
            Named::Enter => vk::RETURN,
            Named::Escape => vk::ESCAPE,
            Named::Space => vk::SPACE,
        }
    }
}

/// The key of a toggle hotkey, without the modifier that Windows' layout may need to type it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// An ASCII letter or digit, lowercase.
    Char(char),
    /// A function key, counted from 1.
    Function(u8),
    Named(Named),
}

/// A toggle hotkey: the modifiers that are held and the key that is pressed with them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: Key,
}

/// The virtual-key code and Shift need that the layout maps a hotkey key to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    pub vk: u16,
    /// The layout needs Shift held to type this key.
    pub shift: bool,
}

/// A keyboard layout that can map a configured hotkey to the virtual key that types it.
pub trait Layout: Copy {
    fn target(self, hotkey: Hotkey) -> Option<Target>;
}

/// The configured toggle hotkey and what it maps to in the layout in use now.
pub struct ToggleMap<L> {
    hotkey: Option<Hotkey>,
    target: Option<Target>,
    layout: PhantomData<fn() -> L>,
}

impl<L> Default for ToggleMap<L> {
    fn default() -> ToggleMap<L> {
        ToggleMap {
            hotkey: None,
            target: None,
            layout: PhantomData,
        }
    }
}

impl<L: Layout> ToggleMap<L> {
    /// Sets the hotkey and maps it again for `layout`. A hotkey that the layout can't map stays
    /// configured without a target, so a later layout can map it.
    pub fn set(&mut self, hotkey: Option<Hotkey>, layout: Option<L>) {
        self.hotkey = hotkey;
        self.target = match (hotkey, layout) {
            (Some(hotkey), Some(layout)) => layout.target(hotkey),
            _ => None,
        };
    }

    pub fn hotkey(&self) -> Option<Hotkey> {
        self.hotkey
    }

    pub fn target(&self) -> Option<Target> {
        self.target
    }
}

/// Whether the low-level hook has to be installed.
///
/// `configured` is true while a toggle hotkey is set for a valid watched target, even if the
/// current layout can't map it: the hook stays installed and maps it again when the layout changes.
/// `taken` is true while a pressed key was already taken, so its release is still swallowed after
/// the target has gone.
pub fn needs_hook(capture: bool, configured: bool, taken: bool) -> bool {
    capture || configured || taken
}

/// Which modifier keys are down. Both sides of each key are kept apart, so right Alt can be told
/// from left Alt as AltGr is made from them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Held {
    ctrl_l: bool,
    ctrl_r: bool,
    alt_l: bool,
    alt_r: bool,
    shift_l: bool,
    shift_r: bool,
    win_l: bool,
    win_r: bool,
}

impl Held {
    fn set(&mut self, key: u16, down: bool) {
        match key {
            vk::LCONTROL => self.ctrl_l = down,
            vk::RCONTROL => self.ctrl_r = down,
            vk::LMENU => self.alt_l = down,
            vk::RMENU => self.alt_r = down,
            vk::LSHIFT => self.shift_l = down,
            vk::RSHIFT => self.shift_r = down,
            vk::LWIN => self.win_l = down,
            vk::RWIN => self.win_r = down,
            _ => {}
        }
    }

    pub fn ctrl(&self) -> bool {
        self.ctrl_l || self.ctrl_r
    }

    pub fn alt(&self) -> bool {
        self.alt_l || self.alt_r
    }

    pub fn shift(&self) -> bool {
        self.shift_l || self.shift_r
    }

    pub fn win(&self) -> bool {
        self.win_l || self.win_r
    }

    pub fn right_alt(&self) -> bool {
        self.alt_r
    }

    fn alt_tab(&self) -> bool {
        self.alt() && !self.ctrl() && !self.win() && !self.right_alt()
    }

    fn toggle(&self, hotkey: Hotkey, target: Target) -> bool {
        let shift = hotkey.shift || target.shift;
        self.ctrl() == hotkey.ctrl
            && self.alt() == hotkey.alt
            && self.shift() == shift
            && !self.win()
            && !self.right_alt()
    }
}

/// The key itself, apart from the layout-dependent virtual-key code it currently reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Physical {
    scan: u32,
    extended: bool,
}

impl Physical {
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    pub(crate) const fn new(scan: u32, extended: bool) -> Physical {
        Physical { scan, extended }
    }
}

/// One key press or release as the hook sees it. `key` is what the active layout says the key is;
/// `physical` is the key whose press owns the event until its release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    pub key: u16,
    pub(crate) physical: Physical,
    pub down: bool,
    pub injected: bool,
}

/// What the hook does with an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// The event goes on to Windows.
    Pass,
    /// The event is swallowed without sending anything.
    Eat,
    /// The event is swallowed and the window is told to act on it.
    Emit(Caught),
}

/// A capture problem the user should be told about once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// The low-level hook could not be installed.
    Install,
    /// The thread that delivers caught presses has stopped.
    Delivery,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClaimKind {
    AltTab,
    Toggle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Claim {
    kind: ClaimKind,
    token: Token,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Down {
    /// Its first press went through, and its repeats and release follow it.
    Passed,
    /// Its first press was swallowed, and so are its repeats and release.
    Claimed(Claim),
}

/// The decisions of the hook, without any system calls.
pub struct State<L> {
    held: Held,
    down: BTreeMap<Physical, Down>,
    /// Physical keys that were already down (or may have been, for aliases sharing one virtual
    /// key) when the hook started. Each one stays conservatively passed until its own release is
    /// seen, so its repeats and release go to Windows rather than being captured halfway through
    /// a press.
    down_before: BTreeSet<Physical>,
    watched: Option<Watched>,
    toggles: ToggleMap<L>,
    alt_tab: Option<Token>,
    alt_tab_end: Option<Token>,
}

impl<L> Default for State<L> {
    fn default() -> State<L> {
        State {
            held: Held::default(),
            down: BTreeMap::new(),
            down_before: BTreeSet::new(),
            watched: None,
            toggles: ToggleMap::default(),
            alt_tab: None,
            alt_tab_end: None,
        }
    }
}

impl<L> State<L> {
    pub fn new() -> State<L> {
        State::default()
    }

    pub fn clear(&mut self) {
        self.held = Held::default();
        self.down.clear();
        self.down_before.clear();
        self.alt_tab = None;
        self.alt_tab_end = None;
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn sync_modifier(&mut self, key: u16, down: bool) {
        self.held.set(key, down);
    }

    /// Marks a key as already down when the hook starts or starts over, so its repeats and release
    /// go to Windows instead of being captured halfway through the press. When a virtual key has
    /// several physical aliases that can't be told apart, each candidate is marked separately and
    /// stays conservatively passed until its own release is seen.
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    pub(crate) fn sync_pressed(&mut self, physical: Physical, down: bool) {
        if down {
            self.down_before.insert(physical);
        } else {
            self.down_before.remove(&physical);
        }
    }

    /// A switcher ended on an event that may itself be passed to Windows.
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    pub(crate) fn take_alt_tab_end(&mut self) -> Option<Caught> {
        self.alt_tab_end
            .take()
            .map(|token| Caught::AltTabEnd { token })
    }

    /// Whether this physical key's press has been taken and still awaits its release.
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    pub(crate) fn is_claimed(&self, physical: Physical) -> bool {
        matches!(self.down.get(&physical), Some(Down::Claimed(_)))
    }

    /// Lets the press of this physical key go on to Windows after all, so its repeats and release
    /// belong to Windows too.
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    pub(crate) fn pass_through(&mut self, physical: Physical) {
        if self.is_claimed(physical) {
            self.down.insert(physical, Down::Passed);
        }
    }
}

impl<L: Layout> State<L> {
    /// Updates what is watched and the toggle hotkey, and maps the hotkey again for `layout`.
    pub fn set(&mut self, watched: Option<Watched>, hotkey: Option<Hotkey>, layout: Option<L>) {
        // The application releases its previous target when the watch changes.
        if self
            .alt_tab
            .is_some_and(|token| !watched.is_some_and(|w| w.capture && w.token == token))
        {
            self.alt_tab = None;
        }
        self.watched = watched;
        self.toggles.set(hotkey, layout);
    }

    pub fn needed(&self) -> bool {
        let capture = self.watched.is_some_and(|w| w.capture);
        let configured = self.watched.is_some() && self.toggles.hotkey().is_some();
        let taken = self
            .down
            .values()
            .any(|key| matches!(key, Down::Claimed(_)));
        needs_hook(capture, configured, taken)
    }

    pub fn hotkey(&self) -> Option<Hotkey> {
        self.toggles.hotkey()
    }

    pub fn target(&self) -> Option<Target> {
        self.toggles.target()
    }

    /// Decides about one event. `allowed` is the hook's own defensive check that Lux's window may
    /// capture now; it stops new captures, but never the release of a key already taken.
    pub fn decide(&mut self, event: Event, allowed: bool) -> Decision {
        if event.injected {
            return Decision::Pass;
        }
        self.held.set(event.key, event.down);
        // Shift can change the direction during a switch. Losing Alt, gaining an excluded
        // modifier, another key press, or losing foreground ends the remote switcher.
        if (!allowed
            || !self.held.alt_tab()
            || (event.down && !matches!(event.key, vk::TAB | vk::LMENU | vk::LSHIFT | vk::RSHIFT)))
            && let Some(token) = self.alt_tab.take()
        {
            self.alt_tab_end = Some(token);
        }
        let decision = self.decide_key(event, allowed);
        if let Decision::Emit(Caught::AltTab { token, .. }) = decision {
            self.alt_tab = Some(token);
        }
        decision
    }

    fn decide_key(&mut self, event: Event, allowed: bool) -> Decision {
        if event.down {
            if let Some(existing) = self.down.get(&event.physical).copied() {
                return match existing {
                    Down::Passed => Decision::Pass,
                    Down::Claimed(claim) => self.repeat(claim, allowed),
                };
            }
            if self.down_before.contains(&event.physical) {
                self.down.insert(event.physical, Down::Passed);
                return Decision::Pass;
            }
            if allowed && let Some(watched) = self.watched {
                let target = self.toggles.target();
                if let (Some(hotkey), Some(target)) = (self.toggles.hotkey(), target)
                    && target.vk == event.key
                    && self.held.toggle(hotkey, target)
                {
                    let claim = Claim {
                        kind: ClaimKind::Toggle,
                        token: watched.token,
                    };
                    self.down.insert(event.physical, Down::Claimed(claim));
                    return Decision::Emit(Caught::Toggle {
                        token: watched.token,
                    });
                }
                if watched.capture && event.key == vk::TAB && self.held.alt_tab() {
                    let claim = Claim {
                        kind: ClaimKind::AltTab,
                        token: watched.token,
                    };
                    self.down.insert(event.physical, Down::Claimed(claim));
                    return Decision::Emit(Caught::AltTab {
                        token: watched.token,
                        backward: self.held.shift(),
                    });
                }
            }
            self.down.insert(event.physical, Down::Passed);
            Decision::Pass
        } else {
            self.down_before.remove(&event.physical);
            match self.down.remove(&event.physical) {
                Some(Down::Claimed(_)) => Decision::Eat,
                _ => Decision::Pass,
            }
        }
    }

    /// A repeat of a key whose first press was taken. It is always eaten. Alt+Tab advances
    /// the switcher only while the same target still captures and the combination is held.
    fn repeat(&self, claim: Claim, allowed: bool) -> Decision {
        if claim.kind != ClaimKind::AltTab
            || self.alt_tab != Some(claim.token)
            || !allowed
            || !self.held.alt_tab()
            || !self
                .watched
                .is_some_and(|w| w.token == claim.token && w.capture)
        {
            return Decision::Eat;
        }
        Decision::Emit(Caught::AltTab {
            token: claim.token,
            backward: self.held.shift(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct FakeLayout {
        maps: bool,
        needs_shift: bool,
        /// Where the letter T is, when it is not where a US layout puts it.
        t: u16,
    }

    impl Layout for FakeLayout {
        fn target(self, hotkey: Hotkey) -> Option<Target> {
            if !self.maps {
                return None;
            }
            match hotkey.key {
                Key::Char(c) if c.is_ascii_alphanumeric() => Some(Target {
                    vk: match c {
                        't' if self.t != 0 => self.t,
                        _ => c.to_ascii_uppercase() as u16,
                    },
                    shift: self.needs_shift,
                }),
                Key::Function(n) if (1..=24).contains(&n) => Some(Target {
                    vk: vk::F1 + u16::from(n) - 1,
                    shift: false,
                }),
                Key::Named(named) => Some(Target {
                    vk: named.vk(),
                    shift: false,
                }),
                _ => None,
            }
        }
    }

    const MAPS: FakeLayout = FakeLayout {
        maps: true,
        needs_shift: false,
        t: 0,
    };
    const BROKEN: FakeLayout = FakeLayout {
        maps: false,
        needs_shift: false,
        t: 0,
    };
    const REMAPPED: FakeLayout = FakeLayout {
        maps: true,
        needs_shift: false,
        t: 0x59,
    };

    fn token(n: u64) -> Token {
        Token([n, 0, 0])
    }

    fn watch(token: Token, capture: bool) -> Watched {
        Watched { token, capture }
    }

    fn toggle_hotkey() -> Hotkey {
        Hotkey {
            ctrl: true,
            alt: true,
            shift: false,
            key: Key::Char('t'),
        }
    }

    fn make_state(watched: Option<Watched>, hotkey: Option<Hotkey>) -> State<FakeLayout> {
        let mut state = State::new();
        let layout = hotkey.map(|_| MAPS);
        state.set(watched, hotkey, layout);
        state
    }

    fn physical(key: u16) -> Physical {
        Physical::new(u32::from(key), false)
    }

    fn key_event(key: u16, physical: Physical, down: bool) -> Event {
        Event {
            key,
            physical,
            down,
            injected: false,
        }
    }

    fn down_with(state: &mut State<FakeLayout>, key: u16, physical: Physical) -> Decision {
        state.decide(key_event(key, physical, true), true)
    }

    fn up_with(state: &mut State<FakeLayout>, key: u16, physical: Physical) -> Decision {
        state.decide(key_event(key, physical, false), true)
    }

    fn down(state: &mut State<FakeLayout>, key: u16) -> Decision {
        down_with(state, key, physical(key))
    }

    fn up(state: &mut State<FakeLayout>, key: u16) -> Decision {
        up_with(state, key, physical(key))
    }

    fn down_blocked(state: &mut State<FakeLayout>, key: u16) -> Decision {
        state.decide(key_event(key, physical(key), true), false)
    }

    fn up_blocked(state: &mut State<FakeLayout>, key: u16) -> Decision {
        state.decide(key_event(key, physical(key), false), false)
    }

    fn modifiers(state: &mut State<FakeLayout>, keys: &[u16]) {
        for key in keys {
            assert_eq!(down(state, *key), Decision::Pass);
        }
    }

    #[test]
    fn alt_tab_keeps_the_session_across_tabs_and_passes_the_final_alt_release() {
        let target = token(1);
        let mut state = make_state(Some(watch(target, true)), None);
        assert_eq!(down(&mut state, vk::LMENU), Decision::Pass);
        for backward in [false, false, true] {
            if backward {
                assert_eq!(down(&mut state, vk::LSHIFT), Decision::Pass);
            }
            assert_eq!(
                down(&mut state, vk::TAB),
                Decision::Emit(Caught::AltTab {
                    token: target,
                    backward
                })
            );
            assert_eq!(up(&mut state, vk::TAB), Decision::Eat);
            if backward {
                assert_eq!(up(&mut state, vk::LSHIFT), Decision::Pass);
            }
            assert_eq!(state.take_alt_tab_end(), None);
        }
        assert_eq!(up(&mut state, vk::LMENU), Decision::Pass);
        assert_eq!(
            state.take_alt_tab_end(),
            Some(Caught::AltTabEnd { token: target })
        );
        assert_eq!(state.take_alt_tab_end(), None);
    }

    #[test]
    fn releasing_alt_before_tab_or_losing_foreground_ends_the_switcher() {
        for blocked in [false, true] {
            let target = token(1);
            let mut state = make_state(Some(watch(target, true)), None);
            assert_eq!(down(&mut state, vk::LMENU), Decision::Pass);
            assert!(matches!(
                down(&mut state, vk::TAB),
                Decision::Emit(Caught::AltTab { .. })
            ));
            if blocked {
                assert_eq!(down_blocked(&mut state, vk::TAB), Decision::Eat);
            } else {
                assert_eq!(up(&mut state, vk::LMENU), Decision::Pass);
            }
            assert_eq!(
                state.take_alt_tab_end(),
                Some(Caught::AltTabEnd { token: target })
            );
            assert_eq!(up_blocked(&mut state, vk::TAB), Decision::Eat);
            assert_eq!(state.take_alt_tab_end(), None);
        }
    }

    #[test]
    fn a_tab_still_held_after_alt_release_cannot_restart_the_switcher() {
        let target = token(1);
        let mut state = make_state(Some(watch(target, true)), None);
        assert_eq!(down(&mut state, vk::LMENU), Decision::Pass);
        assert!(matches!(
            down(&mut state, vk::TAB),
            Decision::Emit(Caught::AltTab { .. })
        ));
        assert_eq!(up(&mut state, vk::LMENU), Decision::Pass);
        assert_eq!(
            state.take_alt_tab_end(),
            Some(Caught::AltTabEnd { token: target })
        );
        assert_eq!(down(&mut state, vk::LMENU), Decision::Pass);
        assert_eq!(down(&mut state, vk::TAB), Decision::Eat);
        assert_eq!(up(&mut state, vk::TAB), Decision::Eat);
        assert!(matches!(
            down(&mut state, vk::TAB),
            Decision::Emit(Caught::AltTab { .. })
        ));
        assert_eq!(state.take_alt_tab_end(), None);
    }

    #[test]
    fn alt_tab_goes_forward_and_backward() {
        for (shift, backward) in [(false, false), (true, true)] {
            let mut state = make_state(Some(watch(token(1), true)), None);
            modifiers(&mut state, &[vk::LMENU]);
            if shift {
                assert_eq!(down(&mut state, vk::LSHIFT), Decision::Pass);
            }
            assert_eq!(
                down(&mut state, vk::TAB),
                Decision::Emit(Caught::AltTab {
                    token: token(1),
                    backward,
                })
            );
            // The release of a taken key is always swallowed, and only once.
            assert_eq!(up(&mut state, vk::TAB), Decision::Eat);
            assert_eq!(up(&mut state, vk::TAB), Decision::Pass);
            if shift {
                assert_eq!(up(&mut state, vk::LSHIFT), Decision::Pass);
            }
            assert_eq!(up(&mut state, vk::LMENU), Decision::Pass);
        }
    }

    #[test]
    fn only_plain_left_alt_tab_is_forwarded() {
        for extra in [vk::LCONTROL, vk::LWIN, vk::RWIN] {
            let mut state = make_state(Some(watch(token(1), true)), None);
            modifiers(&mut state, &[vk::LMENU, extra]);
            assert_eq!(down(&mut state, vk::TAB), Decision::Pass);
        }
        // Right Alt is AltGr, also when left Alt is held too.
        for keys in [
            [vk::RMENU].as_slice(),
            &[vk::LMENU, vk::RMENU],
            &[vk::LCONTROL, vk::RMENU],
        ] {
            let mut state = make_state(Some(watch(token(1), true)), None);
            modifiers(&mut state, keys);
            assert_eq!(down(&mut state, vk::TAB), Decision::Pass);
        }
        // AltGr's Ctrl with right Alt does not turn into anything either.
        let mut state = make_state(Some(watch(token(1), true)), Some(toggle_hotkey()));
        modifiers(&mut state, &[vk::LCONTROL, vk::RMENU]);
        assert_eq!(down(&mut state, 0x54), Decision::Pass);
    }

    #[test]
    fn a_toggle_hotkey_matches_exactly_and_fires_once_per_press() {
        let hotkey = toggle_hotkey();
        let mut state = make_state(Some(watch(token(1), false)), Some(hotkey));
        modifiers(&mut state, &[vk::LCONTROL, vk::LMENU]);
        assert_eq!(
            down(&mut state, 0x54),
            Decision::Emit(Caught::Toggle { token: token(1) })
        );
        // Repeats are swallowed but do not toggle again.
        assert_eq!(down(&mut state, 0x54), Decision::Eat);
        assert_eq!(down(&mut state, 0x54), Decision::Eat);
        assert_eq!(up(&mut state, 0x54), Decision::Eat);
        assert_eq!(up_blocked(&mut state, vk::LMENU), Decision::Pass);
        assert_eq!(up_blocked(&mut state, vk::LCONTROL), Decision::Pass);

        // Missing Alt.
        let mut state = make_state(Some(watch(token(1), false)), Some(hotkey));
        modifiers(&mut state, &[vk::LCONTROL]);
        assert_eq!(down(&mut state, 0x54), Decision::Pass);

        // An extra Shift is not the configured hotkey.
        let mut state = make_state(Some(watch(token(1), false)), Some(hotkey));
        modifiers(&mut state, &[vk::LCONTROL, vk::LMENU, vk::LSHIFT]);
        assert_eq!(down(&mut state, 0x54), Decision::Pass);

        // An extra Win is not the configured hotkey.
        let mut state = make_state(Some(watch(token(1), false)), Some(hotkey));
        modifiers(&mut state, &[vk::LCONTROL, vk::LMENU, vk::LWIN]);
        assert_eq!(down(&mut state, 0x54), Decision::Pass);

        // Right Alt is never part of it.
        let mut state = make_state(Some(watch(token(1), false)), Some(hotkey));
        modifiers(&mut state, &[vk::LCONTROL, vk::RMENU]);
        assert_eq!(down(&mut state, 0x54), Decision::Pass);

        // A layout that needs Shift maps it into the combination.
        let shifted = FakeLayout {
            maps: true,
            needs_shift: true,
            t: 0,
        };
        let mut state = State::new();
        state.set(Some(watch(token(1), false)), Some(hotkey), Some(shifted));
        modifiers(&mut state, &[vk::LCONTROL, vk::LMENU]);
        assert_eq!(down(&mut state, 0x54), Decision::Pass);
        let mut state = State::new();
        state.set(Some(watch(token(1), false)), Some(hotkey), Some(shifted));
        modifiers(&mut state, &[vk::LCONTROL, vk::LMENU, vk::LSHIFT]);
        assert_eq!(
            down(&mut state, 0x54),
            Decision::Emit(Caught::Toggle { token: token(1) })
        );
    }

    #[test]
    fn a_pressed_key_keeps_its_owner_until_its_release() {
        let hotkey = toggle_hotkey();
        let mut state = make_state(Some(watch(token(1), false)), Some(hotkey));
        modifiers(&mut state, &[vk::LCONTROL, vk::LMENU]);
        assert!(matches!(
            down(&mut state, 0x54),
            Decision::Emit(Caught::Toggle { .. })
        ));

        // Releasing and pressing modifiers, rebinding the hotkey and losing the target do not free
        // the physical key until it is released.
        assert_eq!(up(&mut state, vk::LMENU), Decision::Pass);
        let new = Hotkey {
            key: Key::Char('g'),
            ..hotkey
        };
        state.set(Some(watch(token(2), false)), Some(new), Some(MAPS));
        assert_eq!(down(&mut state, 0x54), Decision::Eat);
        assert_eq!(down_blocked(&mut state, 0x54), Decision::Eat);
        assert_eq!(up_blocked(&mut state, 0x54), Decision::Eat);

        // The new hotkey works after that.
        modifiers(&mut state, &[vk::LMENU]);
        assert_eq!(
            down(&mut state, 0x47),
            Decision::Emit(Caught::Toggle { token: token(2) })
        );
    }

    #[test]
    fn keys_already_down_when_the_hook_starts_stay_passed() {
        // Tab and Alt were both held before the hook was installed.
        let mut state = make_state(Some(watch(token(1), true)), None);
        state.sync_modifier(vk::LMENU, true);
        state.sync_pressed(physical(vk::TAB), true);
        assert_eq!(down(&mut state, vk::TAB), Decision::Pass);
        assert_eq!(down(&mut state, vk::TAB), Decision::Pass);
        assert_eq!(up(&mut state, vk::TAB), Decision::Pass);
        // After its release, a fresh press is caught.
        assert_eq!(
            down(&mut state, vk::TAB),
            Decision::Emit(Caught::AltTab {
                token: token(1),
                backward: false,
            })
        );
        assert_eq!(up(&mut state, vk::TAB), Decision::Eat);

        // The toggle key was held before the hook was installed.
        let hotkey = toggle_hotkey();
        let mut state = make_state(Some(watch(token(1), false)), Some(hotkey));
        state.sync_modifier(vk::LCONTROL, true);
        state.sync_modifier(vk::LMENU, true);
        state.sync_pressed(physical(0x54), true);
        assert_eq!(down(&mut state, 0x54), Decision::Pass);
        assert_eq!(down(&mut state, 0x54), Decision::Pass);
        assert_eq!(up(&mut state, 0x54), Decision::Pass);
        assert_eq!(
            down(&mut state, 0x54),
            Decision::Emit(Caught::Toggle { token: token(1) })
        );
        assert_eq!(up(&mut state, 0x54), Decision::Eat);
    }

    #[test]
    fn a_passed_key_stays_passed_across_uninstall_and_reinstall() {
        let mut state = make_state(Some(watch(token(1), true)), None);
        state.sync_modifier(vk::LMENU, true);
        state.sync_pressed(physical(vk::TAB), true);
        assert_eq!(down(&mut state, vk::TAB), Decision::Pass);

        // Losing the window uninstalls the hook and clears its state.
        state.set(None, None, None);
        assert!(!state.needed());
        state.clear();

        // Focus returns while the same key is still held. The installed hook marks it as already
        // down again, so its repeat and release stay passed.
        state.set(Some(watch(token(2), true)), None, None);
        state.sync_modifier(vk::LMENU, true);
        state.sync_pressed(physical(vk::TAB), true);
        assert_eq!(down(&mut state, vk::TAB), Decision::Pass);
        assert_eq!(up(&mut state, vk::TAB), Decision::Pass);
        assert_eq!(
            down(&mut state, vk::TAB),
            Decision::Emit(Caught::AltTab {
                token: token(2),
                backward: false,
            })
        );
        assert_eq!(up(&mut state, vk::TAB), Decision::Eat);
    }

    #[test]
    fn a_pre_pressed_alias_without_events_passes_once_then_is_caught() {
        for (key, named, variants) in [
            (
                vk::RETURN,
                Named::Enter,
                [Physical::new(0x1c, false), Physical::new(0x1c, true)],
            ),
            (
                vk::HOME,
                Named::Home,
                [Physical::new(0x47, true), Physical::new(0x47, false)],
            ),
        ] {
            for held in 0..2 {
                let hotkey = Hotkey {
                    ctrl: true,
                    alt: true,
                    shift: false,
                    key: Key::Named(named),
                };
                let mut state = make_state(Some(watch(token(1), false)), Some(hotkey));
                state.sync_modifier(vk::LCONTROL, true);
                state.sync_modifier(vk::LMENU, true);
                // Only the shared virtual key can be read when the hook starts, so every physical
                // variant is conservatively passed until its own release is seen.
                for variant in variants {
                    state.sync_pressed(variant, true);
                }

                let first = variants[held];
                let other = variants[1 - held];
                assert_eq!(down_with(&mut state, key, first), Decision::Pass);
                assert_eq!(down_with(&mut state, key, first), Decision::Pass);
                assert_eq!(up_with(&mut state, key, first), Decision::Pass);
                // The alias that was not pressed cannot be told apart from a still-held one, so
                // its first press is conservatively passed; its own release ends that.
                assert_eq!(down_with(&mut state, key, other), Decision::Pass);
                assert_eq!(down_with(&mut state, key, other), Decision::Pass);
                assert_eq!(up_with(&mut state, key, other), Decision::Pass);
                // Only now is a fresh press caught.
                assert_eq!(
                    down_with(&mut state, key, other),
                    Decision::Emit(Caught::Toggle { token: token(1) })
                );
                assert_eq!(up_with(&mut state, key, other), Decision::Eat);
            }
        }
    }

    #[test]
    fn releasing_one_alias_first_does_not_take_over_the_held_other() {
        for (key, named, variants) in [
            (
                vk::RETURN,
                Named::Enter,
                [Physical::new(0x1c, false), Physical::new(0x1c, true)],
            ),
            (
                vk::HOME,
                Named::Home,
                [Physical::new(0x47, true), Physical::new(0x47, false)],
            ),
        ] {
            for held in 0..2 {
                let hotkey = Hotkey {
                    ctrl: true,
                    alt: true,
                    shift: false,
                    key: Key::Named(named),
                };
                let mut state = make_state(Some(watch(token(1), false)), Some(hotkey));
                state.sync_modifier(vk::LCONTROL, true);
                state.sync_modifier(vk::LMENU, true);
                // Both aliases were down before the hook started, so neither has a `down` entry.
                for variant in variants {
                    state.sync_pressed(variant, true);
                }
                let released = variants[held];
                let still_held = variants[1 - held];

                // One alias releases first; the other may still be held, so its next repeat must
                // stay passed instead of being taken as a fresh press.
                assert_eq!(up_with(&mut state, key, released), Decision::Pass);
                assert_eq!(down_with(&mut state, key, still_held), Decision::Pass);
                assert_eq!(down_with(&mut state, key, still_held), Decision::Pass);
                // After the held alias releases, a fresh press is caught.
                assert_eq!(up_with(&mut state, key, still_held), Decision::Pass);
                assert_eq!(
                    down_with(&mut state, key, still_held),
                    Decision::Emit(Caught::Toggle { token: token(1) })
                );
                assert_eq!(up_with(&mut state, key, still_held), Decision::Eat);
            }
        }
    }

    #[test]
    fn releasing_one_alias_keeps_the_other_seen_alias_passed() {
        let hotkey = Hotkey {
            ctrl: true,
            alt: true,
            shift: false,
            key: Key::Named(Named::Enter),
        };
        let mut state = make_state(Some(watch(token(1), false)), Some(hotkey));
        state.sync_modifier(vk::LCONTROL, true);
        state.sync_modifier(vk::LMENU, true);
        let main = Physical::new(0x1c, false);
        let numpad = Physical::new(0x1c, true);
        state.sync_pressed(main, true);
        state.sync_pressed(numpad, true);

        assert_eq!(down_with(&mut state, vk::RETURN, main), Decision::Pass);
        assert_eq!(down_with(&mut state, vk::RETURN, numpad), Decision::Pass);
        // Releasing one clears its own mark; the other was already seen down and stays passed.
        assert_eq!(up_with(&mut state, vk::RETURN, main), Decision::Pass);
        assert_eq!(down_with(&mut state, vk::RETURN, numpad), Decision::Pass);
        assert_eq!(up_with(&mut state, vk::RETURN, numpad), Decision::Pass);
        // Both are released, so a fresh press is caught.
        assert_eq!(
            down_with(&mut state, vk::RETURN, numpad),
            Decision::Emit(Caught::Toggle { token: token(1) })
        );
        assert_eq!(up_with(&mut state, vk::RETURN, numpad), Decision::Eat);
    }

    #[test]
    fn physical_keys_with_the_same_virtual_code_are_owned_separately() {
        let hotkey = Hotkey {
            ctrl: true,
            alt: true,
            shift: false,
            key: Key::Named(Named::Enter),
        };
        let mut state = make_state(Some(watch(token(1), false)), Some(hotkey));
        modifiers(&mut state, &[vk::LCONTROL, vk::LMENU]);
        let main = Physical::new(0x1c, false);
        let numpad = Physical::new(0x1c, true);
        assert_eq!(
            down_with(&mut state, vk::RETURN, main),
            Decision::Emit(Caught::Toggle { token: token(1) })
        );
        assert_eq!(down_with(&mut state, vk::RETURN, main), Decision::Eat);
        // The other key is a press of its own, not a repeat of the key that was already owned.
        assert_eq!(up(&mut state, vk::LMENU), Decision::Pass);
        assert_eq!(down_with(&mut state, vk::RETURN, numpad), Decision::Pass);
        assert_eq!(up_with(&mut state, vk::RETURN, numpad), Decision::Pass);
        // The first key is still owned until its own release.
        assert_eq!(down_with(&mut state, vk::RETURN, main), Decision::Eat);
        assert_eq!(up_with(&mut state, vk::RETURN, main), Decision::Eat);
        state.set(None, None, None);
        assert!(!state.needed());
    }

    #[test]
    fn a_held_key_stays_owned_when_the_layout_changes_its_virtual_code() {
        let hotkey = toggle_hotkey();
        let mut state = make_state(Some(watch(token(1), false)), Some(hotkey));
        modifiers(&mut state, &[vk::LCONTROL, vk::LMENU]);
        let key = Physical::new(0x14, false);
        assert_eq!(
            down_with(&mut state, 0x54, key),
            Decision::Emit(Caught::Toggle { token: token(1) })
        );
        // In the new layout the hotkey is on another virtual key, and the same physical key now
        // reports that virtual key for its repeats and release.
        state.set(Some(watch(token(1), false)), Some(hotkey), Some(REMAPPED));
        assert_eq!(state.target().unwrap().vk, 0x59);
        assert_eq!(down_with(&mut state, 0x59, key), Decision::Eat);
        assert_eq!(up_with(&mut state, 0x59, key), Decision::Eat);
        state.set(None, None, None);
        assert!(!state.needed());
    }

    #[test]
    fn a_key_that_was_passed_is_never_taken_over() {
        let mut state = make_state(Some(watch(token(1), true)), None);
        assert_eq!(down(&mut state, vk::TAB), Decision::Pass);
        assert_eq!(down(&mut state, vk::LMENU), Decision::Pass);
        // Still held from a first press that went through.
        assert_eq!(down(&mut state, vk::TAB), Decision::Pass);
        assert_eq!(up(&mut state, vk::TAB), Decision::Pass);

        // A repeat of an Alt+Tab key stays swallowed but is not sent once the context changes.
        let mut state = make_state(Some(watch(token(1), true)), None);
        assert_eq!(down(&mut state, vk::LMENU), Decision::Pass);
        assert!(matches!(
            down(&mut state, vk::TAB),
            Decision::Emit(Caught::AltTab { .. })
        ));
        state.set(Some(watch(token(2), true)), None, None);
        assert_eq!(down(&mut state, vk::TAB), Decision::Eat);
        assert_eq!(up(&mut state, vk::TAB), Decision::Eat);

        // The same target keeps sending on each repeat.
        let mut state = make_state(Some(watch(token(1), true)), None);
        assert_eq!(down(&mut state, vk::LMENU), Decision::Pass);
        for _ in 0..3 {
            assert_eq!(
                down(&mut state, vk::TAB),
                Decision::Emit(Caught::AltTab {
                    token: token(1),
                    backward: false,
                })
            );
        }
        assert_eq!(up(&mut state, vk::TAB), Decision::Eat);
    }

    #[test]
    fn losing_focus_eats_the_release_but_starts_nothing_new() {
        let mut state = make_state(Some(watch(token(1), true)), None);
        assert_eq!(down(&mut state, vk::LMENU), Decision::Pass);
        assert!(matches!(
            down(&mut state, vk::TAB),
            Decision::Emit(Caught::AltTab { .. })
        ));
        // Focus is gone: no new capture, but the key that was taken is still ours.
        state.set(None, None, None);
        assert!(state.needed());
        assert_eq!(down_blocked(&mut state, vk::TAB), Decision::Eat);
        assert_eq!(down_blocked(&mut state, 0x47), Decision::Pass);
        assert_eq!(up_blocked(&mut state, vk::TAB), Decision::Eat);
        assert!(!state.needed());

        // After that, without a target, Alt+Tab goes to Windows again.
        assert_eq!(up_blocked(&mut state, vk::LMENU), Decision::Pass);
        assert_eq!(down_blocked(&mut state, vk::LMENU), Decision::Pass);
        assert_eq!(down_blocked(&mut state, vk::TAB), Decision::Pass);
        assert_eq!(up_blocked(&mut state, vk::TAB), Decision::Pass);
        assert_eq!(up_blocked(&mut state, vk::LMENU), Decision::Pass);

        // Back on the same target, it is caught again.
        state.set(Some(watch(token(1), true)), None, None);
        assert_eq!(down(&mut state, vk::LMENU), Decision::Pass);
        assert_eq!(
            down(&mut state, vk::TAB),
            Decision::Emit(Caught::AltTab {
                token: token(1),
                backward: false,
            })
        );
        assert_eq!(up(&mut state, vk::TAB), Decision::Eat);
    }

    #[test]
    fn losing_delivery_still_eats_the_release_of_a_taken_key() {
        let mut state = make_state(Some(watch(token(1), true)), None);
        assert_eq!(down(&mut state, vk::LMENU), Decision::Pass);
        assert_eq!(
            down(&mut state, vk::TAB),
            Decision::Emit(Caught::AltTab {
                token: token(1),
                backward: false,
            })
        );
        // Delivery is gone: new keys pass, but the taken key is still ours until it is released.
        state.set(None, None, None);
        assert_eq!(down_blocked(&mut state, 0x47), Decision::Pass);
        assert!(state.needed());
        assert_eq!(up_blocked(&mut state, vk::TAB), Decision::Eat);
        assert!(!state.needed());
        assert_eq!(up_blocked(&mut state, vk::LMENU), Decision::Pass);
    }

    #[test]
    fn losing_delivery_eats_repeats_until_the_taken_key_is_released() {
        let mut state = make_state(Some(watch(token(1), true)), None);
        assert_eq!(down(&mut state, vk::LMENU), Decision::Pass);
        assert!(matches!(
            down(&mut state, vk::TAB),
            Decision::Emit(Caught::AltTab { .. })
        ));
        state.set(None, None, None);
        assert_eq!(down_blocked(&mut state, vk::TAB), Decision::Eat);
        assert!(state.needed());
        assert_eq!(down_blocked(&mut state, vk::TAB), Decision::Eat);
        assert_eq!(up_blocked(&mut state, vk::TAB), Decision::Eat);
        assert!(!state.needed());
    }

    #[test]
    fn syncing_before_release_keeps_a_taken_key() {
        let mut state = make_state(Some(watch(token(1), true)), None);
        assert_eq!(down(&mut state, vk::LMENU), Decision::Pass);
        assert!(matches!(
            down(&mut state, vk::TAB),
            Decision::Emit(Caught::AltTab { .. })
        ));
        state.set(None, None, None);
        state.set(None, None, None);
        assert!(state.needed());
        assert_eq!(up_blocked(&mut state, vk::TAB), Decision::Eat);
        assert!(!state.needed());
    }

    #[test]
    fn passing_an_undelivered_press_keeps_other_claims() {
        let hotkey = toggle_hotkey();
        let mut state = make_state(Some(watch(token(1), true)), Some(hotkey));
        modifiers(&mut state, &[vk::LCONTROL, vk::LMENU]);
        assert_eq!(
            down(&mut state, 0x54),
            Decision::Emit(Caught::Toggle { token: token(1) })
        );
        assert_eq!(up(&mut state, vk::LCONTROL), Decision::Pass);
        assert_eq!(
            down(&mut state, vk::TAB),
            Decision::Emit(Caught::AltTab {
                token: token(1),
                backward: false,
            })
        );
        assert!(state.is_claimed(physical(0x54)));
        assert!(state.is_claimed(physical(vk::TAB)));

        // Sending the Tab press failed: it goes through to Windows, while the toggle key stays
        // claimed and is eaten until released.
        state.set(None, None, None);
        state.pass_through(physical(vk::TAB));
        assert!(!state.is_claimed(physical(vk::TAB)));
        assert!(state.is_claimed(physical(0x54)));
        assert!(state.needed());
        assert_eq!(up_blocked(&mut state, vk::TAB), Decision::Pass);
        assert_eq!(up_blocked(&mut state, 0x54), Decision::Eat);
        assert!(!state.needed());
    }

    #[test]
    fn a_key_held_before_a_layout_maps_the_hotkey_does_not_fire() {
        let hotkey = toggle_hotkey();
        let mut state = make_state(Some(watch(token(1), false)), Some(hotkey));
        state.set(Some(watch(token(1), false)), Some(hotkey), Some(BROKEN));
        assert!(state.target().is_none());
        modifiers(&mut state, &[vk::LCONTROL, vk::LMENU]);
        let key = physical(0x54);
        state.sync_pressed(key, true);

        state.set(Some(watch(token(1), false)), Some(hotkey), Some(MAPS));
        assert!(state.target().is_some());
        assert_eq!(down(&mut state, 0x54), Decision::Pass);
        assert_eq!(down(&mut state, 0x54), Decision::Pass);
        assert_eq!(up(&mut state, 0x54), Decision::Pass);
        assert_eq!(
            down(&mut state, 0x54),
            Decision::Emit(Caught::Toggle { token: token(1) })
        );
        assert_eq!(up(&mut state, 0x54), Decision::Eat);
    }

    #[test]
    fn a_layout_that_cannot_map_the_hotkey_keeps_the_hook_and_recovers() {
        let hotkey = toggle_hotkey();
        let mut state = State::new();
        state.set(Some(watch(token(1), false)), Some(hotkey), Some(BROKEN));
        assert!(state.hotkey().is_some());
        assert!(state.target().is_none());
        assert!(state.needed());
        modifiers(&mut state, &[vk::LCONTROL, vk::LMENU]);
        assert_eq!(down(&mut state, 0x54), Decision::Pass);

        // The layout can map it again.
        state.set(Some(watch(token(1), false)), Some(hotkey), Some(MAPS));
        assert!(state.target().is_some());
        assert!(state.needed());
        // The Ctrl and Alt from before are still held, but the T press went through.
        assert_eq!(down(&mut state, 0x54), Decision::Pass);
        assert_eq!(up(&mut state, 0x54), Decision::Pass);
        assert_eq!(up(&mut state, vk::LMENU), Decision::Pass);
        assert_eq!(up(&mut state, vk::LCONTROL), Decision::Pass);

        modifiers(&mut state, &[vk::LCONTROL, vk::LMENU]);
        assert_eq!(
            down(&mut state, 0x54),
            Decision::Emit(Caught::Toggle { token: token(1) })
        );
        assert_eq!(up(&mut state, 0x54), Decision::Eat);
        assert_eq!(up(&mut state, vk::LMENU), Decision::Pass);
        assert_eq!(up(&mut state, vk::LCONTROL), Decision::Pass);

        // With the hotkey gone and capture off, there is nothing to hook.
        state.set(Some(watch(token(1), false)), None, None);
        assert!(!state.needed());
        // Capture alone keeps it installed.
        state.set(Some(watch(token(1), true)), None, None);
        assert!(state.needed());
        // No target means no hook at all.
        state.set(None, Some(hotkey), Some(MAPS));
        assert!(!state.needed());
    }

    #[test]
    fn injected_events_and_paired_releases_do_not_leak() {
        let mut state = make_state(Some(watch(token(1), true)), None);
        let injected = Event {
            key: vk::LMENU,
            physical: physical(vk::LMENU),
            down: true,
            injected: true,
        };
        assert_eq!(state.decide(injected, true), Decision::Pass);
        // The injected Alt did not count.
        assert_eq!(down(&mut state, vk::TAB), Decision::Pass);
        assert_eq!(up(&mut state, vk::TAB), Decision::Pass);

        assert_eq!(down(&mut state, vk::LMENU), Decision::Pass);
        let injected_tab = Event {
            key: vk::TAB,
            physical: physical(vk::TAB),
            down: true,
            injected: true,
        };
        assert_eq!(state.decide(injected_tab, true), Decision::Pass);
        // A real Tab still is a first press.
        assert_eq!(
            down(&mut state, vk::TAB),
            Decision::Emit(Caught::AltTab {
                token: token(1),
                backward: false,
            })
        );
        // An injected release does not end the claim of the real key.
        let injected_up = Event {
            key: vk::TAB,
            physical: physical(vk::TAB),
            down: false,
            injected: true,
        };
        assert_eq!(state.decide(injected_up, true), Decision::Pass);
        assert_eq!(up(&mut state, vk::TAB), Decision::Eat);
        assert_eq!(up(&mut state, vk::TAB), Decision::Pass);
    }

    #[test]
    fn the_hook_is_needed_for_capture_or_a_configured_hotkey_or_a_taken_key() {
        assert!(!needs_hook(false, false, false));
        assert!(needs_hook(true, false, false));
        assert!(needs_hook(false, true, false));
        assert!(needs_hook(false, false, true));
    }

    #[test]
    fn a_delivery_that_does_not_start_is_not_ready() {
        assert!(start_delivery(|_| {}, |_| false).is_none());
    }

    #[test]
    fn a_delivery_whose_receiver_is_gone_is_not_ready() {
        let delivery = start_delivery(
            |_| {},
            |run| {
                drop(run);
                true
            },
        )
        .unwrap();
        let caught = Caught::Toggle { token: token(1) };
        assert!(delivery.ready());
        assert!(!delivery.send(caught));
        assert!(!delivery.ready());
        assert!(!delivery.send(caught));
    }

    #[test]
    fn a_live_delivery_reaches_its_receiver() {
        let (seen, received) = std::sync::mpsc::channel();
        let delivery = start_delivery(
            move |caught| {
                let _ = seen.send(caught);
            },
            |run| {
                std::thread::spawn(run);
                true
            },
        )
        .unwrap();
        let caught = Caught::Toggle { token: token(1) };
        assert!(delivery.send(caught));
        assert_eq!(received.recv().unwrap(), caught);
    }
}
