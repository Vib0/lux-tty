//! The low-level keyboard hook. It lives on the window's own thread, which pumps messages.

#![allow(unsafe_code)]

use std::cell::RefCell;
use std::mem::size_of;
use std::sync::OnceLock;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetFocus, GetKeyboardLayout, HKL, MAPVK_VK_TO_VSC_EX, MAPVK_VSC_TO_VK_EX,
    MapVirtualKeyExW, MapVirtualKeyW, VkKeyScanExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GUITHREADINFO, GW_OWNER, GetForegroundWindow, GetGUIThreadInfo, GetWindow,
    GetWindowThreadProcessId, HHOOK, KBDLLHOOKSTRUCT, LLKHF_EXTENDED, LLKHF_INJECTED,
    LLKHF_LOWER_IL_INJECTED, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN,
    WM_SYSKEYDOWN,
};

use crate::{
    Caught, Decision, Delivery, Event, Hotkey, Key, Layout, Physical, Problem, State, Target,
    Watched, start_delivery, vk,
};

/// Where caught presses go once the window has asked to listen.
static DELIVERY: OnceLock<Option<Delivery>> = OnceLock::new();

/// Starts delivering caught presses to `deliver`, on a thread of its own so the hook callback never
/// waits for the window. Only the first call tries to start it; later calls only report whether
/// delivery is ready. Returns whether delivery is ready; the hook is never installed without a way
/// to deliver what it catches.
pub fn listen(deliver: impl Fn(Caught) + Send + 'static) -> bool {
    let delivery = DELIVERY.get_or_init(|| {
        start_delivery(deliver, |run| {
            std::thread::Builder::new()
                .name("tty-capture".into())
                .spawn(run)
                .is_ok()
        })
    });
    delivery.as_ref().is_some_and(Delivery::ready)
}

fn delivery_started() -> bool {
    DELIVERY.get().and_then(Option::as_ref).is_some()
}

fn delivery_ready() -> bool {
    DELIVERY
        .get()
        .and_then(Option::as_ref)
        .is_some_and(Delivery::ready)
}

/// A fallback check used only during an active remote switcher. Windows can silently
/// remove a low-level hook after a timeout, so the Alt-up notification alone is not
/// sufficient to release a remote modifier.
pub fn alt_tab_held() -> bool {
    if !delivery_ready() || !foreground_ok() {
        return false;
    }
    // SAFETY: plain async keyboard-state queries, outside the low-level callback.
    let down = |key| unsafe { GetAsyncKeyState(i32::from(key)) } < 0;
    down(vk::LMENU)
        && ![vk::RMENU, vk::LCONTROL, vk::RCONTROL, vk::LWIN, vk::RWIN]
            .into_iter()
            .any(down)
}

/// The layout of the thread that has the keyboard focus. Right Alt is recognized by its own key,
/// and characters that need AltGr or Ctrl are not toggle keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WinLayout(HKL);

impl Layout for WinLayout {
    fn target(self, hotkey: Hotkey) -> Option<Target> {
        match hotkey.key {
            Key::Char(c) => {
                if !c.is_ascii_alphanumeric() {
                    return None;
                }
                // SAFETY: a plain call for the layout that was queried.
                let scan = unsafe { VkKeyScanExW(c as u16, self.0) };
                if scan == -1 {
                    return None;
                }
                let scan = scan as u16;
                let modifiers = scan >> 8;
                // Bit 0 is Shift, bit 1 is Ctrl, bit 2 is Alt. Any other means the character is
                // not on a key that can be pressed with the configured modifiers alone.
                if modifiers & !0x01 != 0 {
                    return None;
                }
                let key = scan & 0xff;
                if key == 0 || key == 0xff {
                    return None;
                }
                Some(Target {
                    vk: key,
                    shift: modifiers & 0x01 != 0,
                })
            }
            Key::Function(n) => (1..=24).contains(&n).then_some(Target {
                vk: vk::F1 + u16::from(n) - 1,
                shift: false,
            }),
            Key::Named(named) => Some(Target {
                vk: named.vk(),
                shift: false,
            }),
        }
    }
}

/// The focus window, also when it belongs to the desktop's own process.
fn focus_window() -> HWND {
    // SAFETY: plain calls.
    unsafe {
        let focus = GetFocus();
        if !focus.is_invalid() {
            return focus;
        }
        let foreground = GetForegroundWindow();
        if foreground.is_invalid() {
            return HWND::default();
        }
        let thread = GetWindowThreadProcessId(foreground, None);
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        if GetGUIThreadInfo(thread, &mut info).is_ok() && !info.hwndFocus.is_invalid() {
            info.hwndFocus
        } else {
            foreground
        }
    }
}

/// The layout of the thread that has the focus window.
fn current_layout() -> Option<WinLayout> {
    let focus = focus_window();
    // SAFETY: plain calls. A thread of 0 is this one.
    let thread = if focus.is_invalid() {
        0
    } else {
        unsafe { GetWindowThreadProcessId(focus, None) }
    };
    // SAFETY: plain call.
    let mut layout = unsafe { GetKeyboardLayout(thread) };
    if layout.is_invalid() {
        // SAFETY: plain call.
        layout = unsafe { GetKeyboardLayout(0) };
    }
    (!layout.is_invalid()).then_some(WinLayout(layout))
}

/// Whether the foreground window is Lux's own, and not another window of this process such as a
/// native dialog, which has an owner. The window's Rune focus state is checked too before calling
/// the hook, so this is a second guard.
fn foreground_ok() -> bool {
    // SAFETY: plain calls.
    unsafe {
        let window = GetForegroundWindow();
        if window.is_invalid() {
            return false;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        if pid != std::process::id() {
            return false;
        }
        // A native dialog of this same process is owned by the window that opened it.
        if GetWindow(window, GW_OWNER).is_ok_and(|owner| !owner.is_invalid()) {
            return false;
        }
        true
    }
}

/// Whether a virtual key can be produced by two physical keys: Enter on the main keyboard and the
/// numpad, or a navigation key on the main keyboard and the numpad with NumLock off.
fn has_physical_aliases(key: u16) -> bool {
    matches!(
        key,
        vk::RETURN
            | vk::PRIOR
            | vk::NEXT
            | vk::END
            | vk::HOME
            | vk::LEFT
            | vk::UP
            | vk::RIGHT
            | vk::DOWN
            | vk::INSERT
            | vk::DELETE
    )
}

/// The physical keys a candidate virtual key can be. The navigation keys and Enter also appear on
/// the numpad with their own scan code or without the extended bit.
fn physical_keys(key: u16, layout: Option<HKL>) -> Vec<Physical> {
    // SAFETY: plain calls.
    let mapped = match layout {
        Some(layout) => unsafe {
            MapVirtualKeyExW(u32::from(key), MAPVK_VK_TO_VSC_EX, Some(layout))
        },
        None => unsafe { MapVirtualKeyW(u32::from(key), MAPVK_VK_TO_VSC_EX) },
    };
    let scan = mapped & 0xff;
    if scan == 0 {
        return Vec::new();
    }
    let extended = mapped >> 8 != 0;
    let mut keys = vec![Physical::new(scan, extended)];
    if extended {
        keys.push(Physical::new(scan, false));
    }
    // MAPVK_VK_TO_VSC_EX does not always mark these keys as extended (for example VK_HOME can
    // come back as 0x47), so add the other physical variant explicitly.
    if has_physical_aliases(key) {
        keys.push(Physical::new(scan, !extended));
    }
    keys.sort();
    keys.dedup();
    keys
}

/// A key code as the pure state machine expects: side-specific for the modifier keys, with right
/// Alt recognizable as AltGr.
fn normalize(key: u16, scan: u32, extended: bool) -> u16 {
    match key {
        vk::CONTROL if extended => vk::RCONTROL,
        vk::CONTROL => vk::LCONTROL,
        vk::MENU if extended => vk::RMENU,
        vk::MENU => vk::LMENU,
        vk::SHIFT => {
            // SAFETY: a plain call.
            let mapped = unsafe { MapVirtualKeyW(scan, MAPVK_VSC_TO_VK_EX) } as u16;
            match mapped {
                vk::RSHIFT => vk::RSHIFT,
                _ => vk::LSHIFT,
            }
        }
        _ => key,
    }
}

#[derive(Default)]
struct Runtime {
    state: State<WinLayout>,
    hook: Option<HHOOK>,
    failed: bool,
    watched: Option<Watched>,
    hotkey: Option<Hotkey>,
    /// The layout the hotkey was last mapped with, to notice a change even while the window isn't
    /// drawn again.
    layout: Option<WinLayout>,
    /// Whether what is down now was synced since the hook last started or its state was cleared.
    synced: bool,
    /// Whether a stopped delivery worker was already reported to the user.
    delivery_reported: bool,
}

impl Runtime {
    /// Maps the toggle hotkey again if the layout changed without a `sync`, as it can while the
    /// desktop's own child window holds the keyboard.
    fn follow_layout(&mut self, allowed: bool) {
        if !allowed || self.watched.is_none() || self.hotkey.is_none() {
            return;
        }
        let Some(layout) = current_layout() else {
            return;
        };
        if self.layout != Some(layout) {
            // Keys already down were recorded when the hook started, and keys pressed since are
            // in the state's down map, so the new target's physical keys are already accounted for.
            self.layout = Some(layout);
            self.state.set(self.watched, self.hotkey, Some(layout));
        }
    }

    /// Removes the installed hook. The handle is kept if Windows refuses, so a later sync tries
    /// again instead of installing a second hook beside the first.
    fn remove_hook(&mut self) {
        let Some(hook) = self.hook else { return };
        // SAFETY: a plain call for the hook this thread installed.
        if unsafe { UnhookWindowsHookEx(hook) }.is_ok() {
            self.hook = None;
        }
    }

    /// Stops taking new keys while leaving keys already taken until their release.
    fn stop_capturing(&mut self) {
        self.watched = None;
        self.hotkey = None;
        self.layout = None;
        self.state.set(None, None, None);
    }

    /// Removes the hook and clears its state once nothing taken remains.
    fn settle(&mut self) {
        if !self.state.needed() {
            self.remove_hook();
            self.state.clear();
            self.synced = false;
        }
    }

    /// Records the modifiers and keys that are already down, so a key pressed while the hook was
    /// not installed is not taken over halfway through its press.
    fn sync_down_keys(&mut self) {
        // SAFETY: plain calls.
        for key in [
            vk::LCONTROL,
            vk::RCONTROL,
            vk::LMENU,
            vk::RMENU,
            vk::LSHIFT,
            vk::RSHIFT,
            vk::LWIN,
            vk::RWIN,
        ] {
            let down = unsafe { GetAsyncKeyState(i32::from(key)) } < 0;
            self.state.sync_modifier(key, down);
        }
        let layout = self.layout.map(|WinLayout(layout)| layout);
        // A key down now can become the hotkey target under a later layout, so record every key
        // that is down, not only the keys the current layout maps today.
        for key in 1u16..=0xfe {
            if unsafe { GetAsyncKeyState(i32::from(key)) } >= 0 {
                continue;
            }
            record_pressed(&mut self.state, &physical_keys(key, layout));
        }
    }
}

/// Records the physical candidates of a virtual key that was down when the hook started. Aliases
/// sharing one virtual key can't tell which variant is held, so each candidate is conservatively
/// passed until its own release.
fn record_pressed(state: &mut State<WinLayout>, physicals: &[Physical]) {
    for &physical in physicals {
        state.sync_pressed(physical, true);
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.remove_hook();
    }
}

thread_local! {
    static RUNTIME: RefCell<Runtime> = RefCell::new(Runtime::default());
}

/// Synchronizes what the hook watches and which hotkey it recognizes. Returns a problem only once
/// when the user should be told, so a failed install is reported once and the next blur, focus,
/// setting or capture change tries again. A stopped delivery worker is reported once too.
pub fn sync(watched: Option<Watched>, hotkey: Option<Hotkey>) -> Option<Problem> {
    RUNTIME.with(|cell| {
        let mut runtime = cell.borrow_mut();
        if !delivery_ready() {
            runtime.stop_capturing();
            runtime.settle();
            runtime.failed = false;
            if delivery_started() && !runtime.delivery_reported {
                runtime.delivery_reported = true;
                return Some(Problem::Delivery);
            }
            return None;
        }
        let retry = watched != runtime.watched || hotkey != runtime.hotkey;
        if retry {
            runtime.failed = false;
        }
        runtime.watched = watched;
        runtime.hotkey = hotkey;
        let needed = matches!((watched, hotkey), (Some(_), Some(_)));
        let layout = match (needed, retry || runtime.layout.is_none()) {
            (true, true) => current_layout(),
            (true, false) => runtime.layout,
            (false, _) => None,
        };
        runtime.layout = layout;
        runtime.state.set(watched, hotkey, layout);
        if !runtime.state.needed() {
            runtime.remove_hook();
            runtime.state.clear();
            runtime.synced = false;
            runtime.failed = false;
            return None;
        }
        if runtime.hook.is_none() && !runtime.failed {
            // SAFETY: plain calls. The hook stays on this thread, which pumps messages.
            let module = unsafe { GetModuleHandleW(None) }.ok();
            let installed = match module {
                Some(module) => unsafe {
                    SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), Some(module.into()), 0)
                },
                None => Err(::windows::core::Error::from_thread()),
            };
            match installed {
                Ok(hook) => {
                    runtime.hook = Some(hook);
                    runtime.synced = false;
                }
                Err(_) => {
                    runtime.failed = true;
                    return Some(Problem::Install);
                }
            }
        }
        if runtime.hook.is_some() && !runtime.synced {
            runtime.sync_down_keys();
            runtime.synced = true;
        }
        None
    })
}

/// SAFETY: called by Windows on the thread that installed the hook with a `KBDLLHOOKSTRUCT`.
unsafe extern "system" fn keyboard_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code < 0 {
        // SAFETY: passed on as it came.
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }
    // SAFETY: Windows gives a `KBDLLHOOKSTRUCT` for a low-level keyboard hook with a nonnegative
    // code.
    let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
    let message = wparam.0 as u32;
    let down = message == WM_KEYDOWN || message == WM_SYSKEYDOWN;
    let flags = info.flags;
    let injected = flags.contains(LLKHF_INJECTED) || flags.contains(LLKHF_LOWER_IL_INJECTED);
    let extended = flags.contains(LLKHF_EXTENDED);
    let key = normalize(info.vkCode as u16, info.scanCode, extended);
    let delivery_up = delivery_ready();
    let allowed = !injected && foreground_ok() && delivery_up;
    let event = Event {
        key,
        physical: Physical::new(info.scanCode, extended),
        down,
        injected,
    };
    let (decision, was_claimed, ended) = RUNTIME.with(|cell| {
        let mut runtime = cell.borrow_mut();
        if !delivery_up {
            runtime.stop_capturing();
        }
        if down {
            runtime.follow_layout(allowed);
        }
        let was_claimed = runtime.state.is_claimed(event.physical);
        let decision = runtime.state.decide(event, allowed);
        let ended = runtime.state.take_alt_tab_end();
        runtime.settle();
        (decision, was_claimed, ended)
    });
    // Release notifications are independent of the decision to pass a local key to Windows.
    // The same FIFO delivers the final release after all preceding Tab steps.
    if let Some(ended) = ended {
        let _ = DELIVERY
            .get()
            .and_then(Option::as_ref)
            .is_some_and(|delivery| delivery.send(ended));
    }
    if let Decision::Emit(caught) = decision {
        let delivered = delivery_up
            && DELIVERY
                .get()
                .and_then(Option::as_ref)
                .is_some_and(|delivery| delivery.send(caught));
        if !delivered {
            let swallow = RUNTIME.with(|cell| {
                let mut runtime = cell.borrow_mut();
                runtime.stop_capturing();
                if !was_claimed {
                    runtime.state.pass_through(event.physical);
                }
                runtime.settle();
                was_claimed
            });
            if swallow {
                return LRESULT(1);
            }
            // SAFETY: passed on as it came.
            return unsafe { CallNextHookEx(None, code, wparam, lparam) };
        }
    }
    match decision {
        Decision::Pass => {
            // SAFETY: passed on as it came.
            unsafe { CallNextHookEx(None, code, wparam, lparam) }
        }
        Decision::Eat | Decision::Emit(_) => LRESULT(1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `VK_NUMPAD7`; with NumLock off the numpad key reports `VK_HOME` instead.
    const VK_NUMPAD7: u16 = 0x67;

    #[test]
    fn enter_and_navigation_keys_have_two_physical_variants() {
        for (key, scan) in [
            (vk::RETURN, 0x1c),
            (vk::PRIOR, 0x49),
            (vk::NEXT, 0x51),
            (vk::END, 0x4f),
            (vk::HOME, 0x47),
            (vk::LEFT, 0x4b),
            (vk::UP, 0x48),
            (vk::RIGHT, 0x4d),
            (vk::DOWN, 0x50),
            (vk::INSERT, 0x52),
            (vk::DELETE, 0x53),
        ] {
            assert_eq!(
                physical_keys(key, None),
                vec![Physical::new(scan, false), Physical::new(scan, true)],
                "virtual key {key:#x}"
            );
        }
        assert_eq!(
            physical_keys(VK_NUMPAD7, None),
            vec![Physical::new(0x47, false)]
        );
    }

    #[test]
    fn a_pressed_aliased_key_records_every_physical_candidate() {
        let mut state = State::new();
        record_pressed(&mut state, &physical_keys(vk::RETURN, None));
        assert!(state.down_before.contains(&Physical::new(0x1c, false)));
        assert!(state.down_before.contains(&Physical::new(0x1c, true)));

        let mut state = State::new();
        record_pressed(&mut state, &physical_keys(VK_NUMPAD7, None));
        assert!(state.down_before.contains(&Physical::new(0x47, false)));
    }
}
