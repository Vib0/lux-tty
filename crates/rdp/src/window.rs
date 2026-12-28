//! The other process: one window with one desktop in it, which ends with the pipe from Lux.
#![allow(unsafe_code)]

use std::cell::{Cell, OnceCell, RefCell};
use std::fs::File;
use std::io::{stdin, stdout};
use std::os::windows::io::AsHandle;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};
use tty_lang::tf;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateSolidBrush, FillRect, GetDC, GetMonitorInfoW, HBRUSH, InvalidateRect,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, ReleaseDC, UpdateWindow,
};
use windows::Win32::System::LibraryLoader::{
    GetModuleHandleW, LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
};
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetAsyncKeyState, GetFocus, SetFocus, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EVENT_OBJECT_FOCUS,
    EnumWindows, GA_ROOT, GetAncestor, GetClientRect, GetCursorPos, GetMessageW,
    GetWindowThreadProcessId, IsChild, IsWindowVisible, KillTimer, LWA_ALPHA, MSG, PostMessageW,
    PostQuitMessage, RegisterClassW, SetForegroundWindow, SetLayeredWindowAttributes, SetTimer,
    TranslateMessage, WINEVENT_OUTOFCONTEXT, WM_APP, WM_DESTROY, WM_SETFOCUS, WM_SIZE, WM_TIMER,
    WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN, WS_DISABLED, WS_EX_LAYERED, WS_EX_NOPARENTNOTIFY,
    WS_TABSTOP, WS_VISIBLE, WindowFromPoint,
};
use windows::core::{BOOL, Result, w};

use crate::control::{Control, events, sizes_of};
use crate::wire::{Connect, End, News, Order};

/// An order waits.
const ORDER: u32 = WM_APP;
/// The control says something.
const EVENT: u32 = WM_APP + 1;

/// Timers: the window has another size, it is time to go without a goodbye, a click is over, and the
/// desktop should have its new size by now.
const RESIZE: usize = 1;
const LEAVE: usize = 2;
const CLICK: usize = 3;
const CHANGED: usize = 4;
const ASKED: usize = 5;
const KEPT: usize = 6;
/// How often to look whether the buttons are up again.
const HELD: u32 = 30;
/// Dragging an edge changes the size all the time, and every change is work for the server.
const SETTLED: u32 = 300;
/// A desktop can't be resized for the first seconds, and nothing tells when that is over.
const AGAIN: u32 = 1000;
const EARLY: Duration = Duration::from_secs(10);
/// Connecting again for a size takes longer than asking for one, so the window has to rest first.
const RESTED: u32 = 1500;
/// How often to look whether Windows asks something on the way, and where the keyboard is.
const LOOK: u32 = 200;
/// Longer than this looks like a question that can't be seen from here.
const LONG: Duration = Duration::from_secs(15);
/// The control takes the keyboard no later than this after it connected.
const KEEP: u32 = 3000;
/// So little is not worth connecting again. The picture is scaled for it.
const LITTLE: u32 = 16;
/// How long it goes on trying to change the size of a server that doesn't. Also how soon after
/// connecting again in full screen its end counts as the control's doing.
const TRYING: Duration = Duration::from_secs(3);
/// How long the server may take to change it.
const CHANGING: u32 = 5000;
const GOODBYE: u32 = 1500;
/// For taking everything down. After it the process ends as it is.
const PATIENCE: Duration = Duration::from_secs(2);

/// The least and the most that servers take.
const SMALLEST: u32 = 200;
const LARGEST: u32 = 8192;

struct Shown {
    window: HWND,
    control: OnceCell<Control>,
    orders: Receiver<Order>,
    /// There was a picture. Only that counts, as xrdp never says that somebody signed in.
    shown: Cell<bool>,
    signed_in: Cell<bool>,
    since: Cell<Instant>,
    full_screen: Cell<bool>,
    /// The control left full screen to connect again. Doing both would never end.
    only_scaled_there: Cell<bool>,
    /// When it was connected again in full screen.
    back_there: Cell<Option<Instant>>,
    /// The size the desktop has or was asked to have.
    size: Cell<(u32, u32, u32)>,
    /// The size of the picture as it is.
    desktop: Cell<(u32, u32)>,
    /// The user wants the desktop to keep its size, and the picture scaled.
    scaled: Cell<bool>,
    /// The server can't change the size while connected.
    fixed: Cell<bool>,
    /// The server has changed the size while connected, so a failure is only for the moment.
    live: Cell<bool>,
    /// Since when changing the size fails.
    failing: Cell<Option<Instant>>,
    /// The server took the order for the size that the window has.
    coming: Cell<bool>,
    /// Connecting again for a size leads to a question, so only the user does it.
    by_hand: Cell<bool>,
    /// It connected while the keyboard was elsewhere. The control takes it then, and what is
    /// typed into a terminal next to it would go to the desktop.
    keep_out: Cell<bool>,
    /// Since when it connects again.
    again: Cell<Option<Instant>>,
    /// The size it connected again for because the user wanted that.
    asked: Cell<(u32, u32)>,
    /// The user wants it now.
    now: Cell<bool>,
    ground: HBRUSH,
    over: Cell<bool>,
}

thread_local! {
    /// The one window's. Not borrowed while the control does something, as that can lead back here.
    static SHOWN: RefCell<Option<Rc<Shown>>> = const { RefCell::new(None) };
}

fn say(news: &News) {
    // Without Lux nobody is there to hear it, and the end of its pipe ends this.
    let _ = news.send(&mut stdout().lock());
}

/// Servers want an even width.
fn sizes(width: u32, height: u32) -> (u32, u32) {
    let within = |n: u32| n.clamp(SMALLEST, LARGEST);
    (within(width) & !1, within(height))
}

/// Whether a button of the mouse is down.
fn is_held() -> bool {
    [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON]
        .iter()
        // SAFETY: a plain call.
        .any(|key| unsafe { GetAsyncKeyState(key.0.into()) } < 0)
}

impl Shown {
    fn end(&self, code: u32, words: String) {
        if !self.over.replace(true) {
            say(&News::Ended(End { code, words }));
            // SAFETY: a plain call.
            unsafe { PostQuitMessage(0) };
        }
    }

    fn wait(&self, timer: usize, time: u32) {
        // SAFETY: the window is this thread's.
        unsafe { SetTimer(Some(self.window), timer, time, None) };
    }

    fn has_keyboard(&self) -> bool {
        // SAFETY: plain calls. This thread shares its focus with that of Lux's window.
        unsafe {
            let now = GetFocus();
            now == self.window || IsChild(self.window, now).as_bool()
        }
    }

    /// In another part of Lux, and not just between two windows.
    fn keyboard_is_elsewhere(&self) -> bool {
        // SAFETY: a plain call.
        let now = unsafe { GetFocus() };
        !now.is_invalid() && !self.has_keyboard()
    }

    fn is_pointed_at(&self) -> bool {
        let mut at = POINT::default();
        // SAFETY: plain calls.
        unsafe {
            let _ = GetCursorPos(&mut at);
            let under = WindowFromPoint(at);
            under == self.window || IsChild(self.window, under).as_bool()
        }
    }

    /// Lux moves the keyboard on a click, which would break off a click that is not over yet.
    fn clicked(&self) {
        if !is_held() {
            // SAFETY: the window is this thread's.
            let _ = unsafe { KillTimer(Some(self.window), CLICK) };
            if self.has_keyboard() {
                say(&News::Clicked);
            }
        }
    }

    /// Gives the keyboard to Lux's window. Lux does so as well, but only while it knows that the
    /// keyboard is here, and a click moves it here without telling.
    fn release(&self) {
        if self.has_keyboard() {
            // SAFETY: plain calls. The two windows share their focus, as one is in the other.
            let _ = unsafe { SetFocus(Some(GetAncestor(self.window, GA_ROOT))) };
        }
    }

    /// Full screen is a window of its own, which Windows leaves behind Lux.
    fn show_full_screen(&self) {
        let found = self.own_window();
        // SAFETY: plain calls.
        unsafe {
            if !found.is_invalid() {
                let _ = SetForegroundWindow(found);
            }
            // The place in Lux is empty now.
            let _ = InvalidateRect(Some(self.window), None, true);
        }
    }

    fn follow_orders(&self) {
        while let Ok(order) = self.orders.try_recv() {
            let control = self.control.get();
            match order {
                Order::Ping => say(&News::Pong),
                Order::FullScreen => {
                    if control.is_some_and(|c| c.full_screen().is_ok()) {
                        self.show_full_screen();
                    }
                }
                Order::Release => {
                    if self.again.get().is_some() {
                        self.keep_out.set(true);
                    }
                    self.release();
                }
                Order::Scale => self.scale(true),
                Order::Match => {
                    self.now.set(true);
                    self.scale(false);
                    self.look_at_size();
                }
                Order::Fit => self.fit_now(),
                Order::Delete => drop(control.map(Control::delete)),
                Order::End => match control.is_some_and(Control::disconnect) {
                    true => self.wait(LEAVE, GOODBYE),
                    false => self.end(1, String::new()),
                },
                // There is only one, and it came first.
                Order::Connect(_) => {}
            }
        }
    }

    /// The user sees that the size is wrong, whatever is known here.
    fn fit_now(&self) {
        // Lux shows it so already.
        self.scale(false);
        let (Some(wanted), None) = (self.wanted(), self.again.get()) else {
            return;
        };
        if self.asked.get() == (wanted.0, wanted.1) {
            return say(&News::Stuck);
        }
        self.size.set(Default::default());
        self.now.set(true);
        self.look_at_size();
    }

    fn look_at_size(&self) {
        let rest = self.fixed.get() && !self.now.get();
        self.wait(RESIZE, if rest { RESTED } else { SETTLED });
    }

    /// Gives the control the room for the picture, in the desktop's shape. While a new size is on its
    /// way it is all of the window: the control has to be in place before that comes, or it goes on
    /// in the shape of before.
    fn fit(&self) {
        let Some(control) = self.control.get() else {
            return;
        };
        // That is another window.
        if self.full_screen.get() {
            return;
        }
        let shape = match self.coming.get() {
            false => self.desktop.get(),
            true => {
                let mut room = RECT::default();
                // SAFETY: a plain call for this thread's own window.
                let _ = unsafe { GetClientRect(self.window, &mut room) };
                sizes(room.right.max(0) as u32, room.bottom.max(0) as u32)
            }
        };
        control.fit(shape);
        self.paint();
    }

    /// Fills what the desktop leaves free. Windows does not always do so where the window grew.
    fn paint(&self) {
        // SAFETY: plain calls for this thread's own window. The desktop's own window is left out,
        // as this one has `WS_CLIPCHILDREN`.
        unsafe {
            let mut room = RECT::default();
            let to = GetDC(Some(self.window));
            if GetClientRect(self.window, &mut room).is_ok() {
                FillRect(to, &room, self.ground);
            }
            ReleaseDC(Some(self.window), to);
        }
    }

    fn scale(&self, scaled: bool) {
        if self.scaled.replace(scaled) != scaled {
            self.fit();
        }
    }

    /// The server can't change the size. From now on, connecting again does.
    fn give_up(&self) {
        self.size.set(Default::default());
        self.fixed.set(true);
        self.coming.set(false);
        self.fit();
        self.look_at_size();
    }

    /// The picture is scaled until the user wants to connect again.
    fn leave_it(&self) {
        self.by_hand.set(true);
        self.scale(true);
        say(&News::Fixed);
    }

    /// Looks after connecting again. When Windows asks something then, nobody wants that at each
    /// change of the size.
    fn look_for_question(&self) {
        // SAFETY: the window is this thread's.
        let _ = unsafe { KillTimer(Some(self.window), ASKED) };
        let Some(since) = self.again.get() else {
            return;
        };
        // Full screen is a window of this process, too.
        let full = self.full_screen.get();
        if !full && self.keyboard_is_elsewhere() {
            self.keep_out.set(true);
        }
        if since.elapsed() > LONG || !full && !self.own_window().is_invalid() {
            self.by_hand.set(true);
        }
        if since.elapsed() <= LONG {
            self.wait(ASKED, LOOK);
        }
    }

    /// The window of this process that is not in Lux's, if there is one.
    fn own_window(&self) -> HWND {
        let mut found = HWND::default();
        // SAFETY: `found` outlives the call, and nothing else uses it meanwhile.
        let _ = unsafe { EnumWindows(Some(ours), LPARAM(&raw mut found as isize)) };
        found
    }

    fn event(&self, number: i32, value: isize) {
        match number {
            events::CONNECTED => {
                // SAFETY: the window is this thread's.
                let _ = unsafe { EnableWindow(self.window, true) };
                self.fit();
                // SAFETY: as above.
                let _ = unsafe { KillTimer(Some(self.window), ASKED) };
                if self.again.take().is_some() && self.full_screen.get() {
                    self.back_there.set(Some(Instant::now()));
                }
                if !self.shown.replace(true) {
                    // Some servers round the size it connected with, but not one asked for later.
                    let (width, height, _) = self.size.get();
                    if self.desktop.get() != (width, height) {
                        self.size.set(Default::default());
                    }
                    // Lux may ask something just now, and gives it the keyboard when it is time.
                    self.keep_out.set(!self.has_keyboard());
                }
                self.wait(KEPT, KEEP);
                self.since.set(Instant::now());
                self.look_at_size();
                say(&News::Connected);
            }
            events::FULL_SCREEN => {
                self.full_screen.set(true);
                self.show_full_screen();
                self.wait(RESIZE, SETTLED);
            }
            events::FULL_SCREEN_LEFT => {
                self.full_screen.set(false);
                let back = self.back_there.take();
                if self.again.get().is_some() || back.is_some_and(|b| b.elapsed() < TRYING) {
                    self.only_scaled_there.set(true);
                }
                self.fit();
                self.wait(RESIZE, SETTLED);
            }
            events::SIGNED_IN => {
                if !self.signed_in.replace(true) {
                    // Whatever failed before this says nothing.
                    self.fixed.set(false);
                }
                self.since.set(Instant::now());
                self.look_at_size();
            }
            events::RESIZED => {
                let size = sizes_of(value);
                if size.0 > 0 && size.1 > 0 {
                    // SAFETY: the window is this thread's.
                    let _ = unsafe { KillTimer(Some(self.window), CHANGED) };
                    let was = self.desktop.replace(size);
                    let (width, height, _) = self.size.get();
                    if !far(size, (width, height)) {
                        // Only the server's own doing: `coming` is not set by connecting again.
                        if self.coming.get() && was != size {
                            self.live.set(true);
                        }
                        self.arrived();
                    }
                    if !self.coming.get() {
                        self.fit();
                    }
                }
            }
            events::DISCONNECTED => {
                let code = value as u32;
                let words = self.control.get().and_then(|c| c.explain(code));
                self.end(code, words.unwrap_or_default());
            }
            events::FATAL => self.end(0, tf!("Remote Desktop failed, with error {value}", value)),
            _ if self
                .control
                .get()
                .is_some_and(|c| c.released == Some(number)) =>
            {
                self.release();
                say(&News::Released);
            }
            _ => {}
        }
    }

    /// The size that goes with the window, or with the whole screen, and the scale. `None` while
    /// there is nothing to see.
    fn wanted(&self) -> Option<(u32, u32, u32)> {
        // SAFETY: plain calls for this thread's own window.
        let (room, scale) = unsafe {
            let mut room = RECT::default();
            let _ = GetClientRect(self.window, &mut room);
            if self.full_screen.get() {
                let screen = MonitorFromWindow(self.window, MONITOR_DEFAULTTONEAREST);
                let mut about = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if GetMonitorInfoW(screen, &mut about).as_bool() {
                    let all = about.rcMonitor;
                    (room.right, room.bottom) = (all.right - all.left, all.bottom - all.top);
                }
            }
            (room, GetDpiForWindow(self.window) * 100 / 96)
        };
        let (width, height) = (room.right.max(0) as u32, room.bottom.max(0) as u32);
        // Lux keeps the window tiny while there is nothing to see.
        if !self.shown.get() || width < SMALLEST / 2 || height < SMALLEST / 2 {
            return None;
        }
        let (width, height) = sizes(width, height);
        Some((width, height, scale))
    }

    /// Gives the desktop the size it should have, if the server can do that while connected.
    fn resize(&self) {
        // SAFETY: the window is this thread's.
        let _ = unsafe { KillTimer(Some(self.window), RESIZE) };
        self.paint();
        let (Some(wanted), Some(control)) = (self.wanted(), self.control.get()) else {
            return;
        };
        if self.scaled.get() {
            return self.arrived();
        }
        if self.size.get() == wanted {
            if !far(self.desktop.get(), (wanted.0, wanted.1)) {
                self.arrived();
            }
            return;
        }
        if !control.is_connected() {
            // The line dropped, which says nothing about the server.
            return self.wait(RESIZE, AGAIN);
        }
        let (width, height, scale) = wanted;
        if self.fixed.get() {
            return self.connect_for(wanted, control);
        }
        if control.resize(width, height, scale).is_ok() {
            self.size.set(wanted);
            self.coming.set(true);
            self.fit();
            match self.desktop.get() == (width, height) {
                true => self.arrived(),
                false => self.wait(CHANGED, CHANGING),
            }
        } else if !self.now.get() && !self.live.get() && self.since.get().elapsed() < EARLY {
            self.wait(RESIZE, AGAIN);
        } else {
            self.has_failed(wanted, control);
        }
    }

    /// Nothing is left to do for the size.
    fn arrived(&self) {
        self.now.set(false);
        self.failing.set(None);
    }

    /// The server did not change the size. It may be busy, so once says nothing.
    fn has_failed(&self, wanted: (u32, u32, u32), control: &Control) {
        // One from long ago has nothing to do with this.
        let first = self.failing.get().filter(|f| f.elapsed() < LONG);
        let since = first.unwrap_or_else(Instant::now);
        self.failing.set(Some(since));
        if since.elapsed() < TRYING {
            self.size.set(Default::default());
            return self.wait(RESIZE, AGAIN);
        }
        self.failing.set(None);
        if !self.live.get() {
            return self.give_up();
        }
        // The picture is scaled until the window has another size.
        self.size.set(wanted);
        self.coming.set(false);
        self.fit();
        if self.now.get() {
            // Unless this has to wait, for which the size must still be missing.
            self.size.set(Default::default());
            self.connect_for(wanted, control);
        }
    }

    /// Connects again to give the desktop this size.
    fn connect_for(&self, wanted: (u32, u32, u32), control: &Control) {
        let (width, height, _) = wanted;
        if self.full_screen.get() && self.only_scaled_there.get() {
            return;
        }
        if is_held() {
            return self.wait(RESIZE, SETTLED);
        }
        let now = self.now.take();
        if !far(self.desktop.get(), (width, height)) && !now {
            return;
        }
        if self.by_hand.get() && !now {
            return self.leave_it();
        }
        // Once is enough, whatever comes of it.
        self.size.set(wanted);
        if now {
            self.asked.set((width, height));
        }
        // Full screen is another window, and has the keyboard.
        let there = self.full_screen.get() || self.has_keyboard();
        self.keep_out.set(!there);
        self.again.set(Some(Instant::now()));
        if control.connect_as(width, height) {
            // Until the new picture says otherwise. The control has its place before that comes.
            self.desktop.set((width, height));
            self.fit();
            self.wait(ASKED, LOOK);
        } else {
            self.again.set(None);
            self.keep_out.set(false);
            self.leave_it();
        }
    }

    /// Some servers take the order to change the size, and don't.
    fn has_changed(&self) {
        // SAFETY: the window is this thread's.
        let _ = unsafe { KillTimer(Some(self.window), CHANGED) };
        let Some(control) = self.control.get().filter(|c| c.is_connected()) else {
            return self.wait(CHANGED, CHANGING);
        };
        let wanted = self.size.get();
        if wanted == Default::default() {
            // It is asked for again just now.
            return;
        }
        // A server may round the size. Connecting again would not help there.
        if self.shown.get() && far(self.desktop.get(), (wanted.0, wanted.1)) {
            self.has_failed(wanted, control);
        }
    }
}

/// Whether the sizes differ by more than is worth connecting again.
fn far(is: (u32, u32), wanted: (u32, u32)) -> bool {
    is.0.abs_diff(wanted.0).max(is.1.abs_diff(wanted.1)) > LITTLE
}

/// Something of this process has the keyboard now. The control takes it on a click, and tells nobody.
unsafe extern "system" fn focused(
    _: HWINEVENTHOOK,
    _: u32,
    _: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    if let Some(shown) = SHOWN.with(|s| s.try_borrow().ok().and_then(|s| s.clone())) {
        if is_held() && shown.is_pointed_at() {
            shown.keep_out.set(false);
        }
        match shown.keep_out.get() {
            true => shown.release(),
            false => shown.wait(CLICK, HELD),
        }
    }
}

/// Finds the one window of this process that is not in another one. `found` points to an `HWND`.
unsafe extern "system" fn ours(window: HWND, found: LPARAM) -> BOOL {
    let mut process = 0;
    // SAFETY: plain calls, and `own_window` keeps what `found` points to.
    unsafe {
        GetWindowThreadProcessId(window, Some(&mut process));
        let ours = process == std::process::id() && IsWindowVisible(window).as_bool();
        if ours {
            *(found.0 as *mut HWND) = window;
        }
        (!ours).into()
    }
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let shown = SHOWN.with(|s| s.try_borrow().ok().and_then(|s| s.clone()));
    if let Some(shown) = shown {
        match (message, wparam.0) {
            (ORDER, _) => shown.follow_orders(),
            (EVENT, number) => shown.event(number as i32, lparam.0),
            (WM_SIZE, _) => {
                shown.coming.set(false);
                shown.fit();
                shown.look_at_size();
            }
            (WM_TIMER, RESIZE) => shown.resize(),
            (WM_TIMER, KEPT) => {
                if shown.again.get().is_none() {
                    shown.keep_out.set(false);
                }
                // SAFETY: the window is this thread's.
                let _ = unsafe { KillTimer(Some(window), KEPT) };
            }
            (WM_TIMER, ASKED) => shown.look_for_question(),
            (WM_TIMER, CHANGED) => shown.has_changed(),
            (WM_TIMER, CLICK) => shown.clicked(),
            (WM_TIMER, LEAVE) => shown.end(1, String::new()),
            (WM_SETFOCUS, _) => {
                shown.keep_out.set(false);
                if let Some(control) = shown.control.get() {
                    control.focus();
                }
            }
            // Lux's window went, and took this one with it.
            (WM_DESTROY, _) => shown.end(1, String::new()),
            // SAFETY: passed on as it came.
            _ => return unsafe { DefWindowProcW(window, message, wparam, lparam) },
        }
        return LRESULT(0);
    }
    // SAFETY: passed on as it came.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

/// Shows the desktop that Lux asks for on the standard input, until it is over.
pub fn run() {
    // The control loads more libraries by itself. They have to be Windows' own, and not some that
    // lie beside Lux.
    // SAFETY: a plain call.
    if let Err(e) = unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) } {
        return failed(&e);
    }
    // Not through Rust's own buffer, where the password would stay.
    let Ok(pipe) = stdin().as_handle().try_clone_to_owned() else {
        return;
    };
    let mut pipe = File::from(pipe);
    // Whoever starts this by hand has nothing to ask for.
    let Ok(Some(Order::Connect(to))) = Order::read(&mut pipe) else {
        return;
    };
    let shown = show(&to, pipe);
    // The password goes as soon as the control has it.
    drop(to);
    if let Err(e) = shown {
        return failed(&e);
    }
    let mut message = MSG::default();
    // SAFETY: the usual loop.
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
        // SAFETY: as above.
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    thread::spawn(|| {
        thread::sleep(PATIENCE);
        std::process::exit(0);
    });
    if let Some(shown) = SHOWN.take() {
        let window = shown.window;
        drop(shown);
        // SAFETY: the window is this thread's, and nothing uses OLE after this.
        unsafe {
            let _ = DestroyWindow(window);
            OleUninitialize();
        }
    }
}

fn failed(why: &windows::core::Error) {
    let words = tf!(
        "Windows Remote Desktop did not start. {message}",
        message = why.message()
    );
    say(&News::Ended(End { code: 0, words }));
}

fn show(to: &Connect, mut pipe: File) -> Result<()> {
    let [red, green, blue] = to.back.map(u32::from);
    let class = w!("LuxRemoteDesktop");
    let ground;
    // SAFETY: the class and the window belong to this thread, and what they point to stays.
    let window = unsafe {
        // Has to be as Lux's own window is, or the two don't go together. An error means that it
        // was set already.
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        OleInitialize(None)?;
        ground = CreateSolidBrush(COLORREF(red | green << 8 | blue << 16));
        let module = GetModuleHandleW(None)?;
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: module.into(),
            lpszClassName: class,
            hbrBackground: ground,
            ..Default::default()
        });
        // Disabled, so that nothing in it takes the keyboard, and with it brings Lux to the front,
        // while it connects.
        // As small as its place while there is nothing to see. Lux makes both larger later.
        let create = |style| {
            CreateWindowExW(
                style,
                class,
                w!("Remote Desktop"),
                WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN | WS_TABSTOP | WS_DISABLED,
                0,
                0,
                1,
                1,
                Some(HWND(to.parent as isize as *mut _)),
                None,
                Some(module.into()),
                None,
            )
        };
        // A see-through window of Lux has no picture that plain windows in it could draw on, so
        // this one brings its own. Without it, the desktop shows only where Lux is opaque.
        match create(WS_EX_NOPARENTNOTIFY | WS_EX_LAYERED) {
            Ok(window) => {
                SetLayeredWindowAttributes(window, COLORREF(0), 255, LWA_ALPHA)?;
                window
            }
            Err(_) => create(WS_EX_NOPARENTNOTIFY)?,
        }
    };
    let (sender, orders) = channel();
    let (width, height) = sizes(to.width, to.height);
    let shown = Rc::new(Shown {
        window,
        control: OnceCell::new(),
        orders,
        shown: Cell::new(false),
        signed_in: Cell::new(false),
        since: Cell::new(Instant::now()),
        full_screen: Cell::new(false),
        back_there: Cell::new(None),
        only_scaled_there: Cell::new(false),
        size: Cell::new((width, height, to.scale)),
        desktop: Cell::new((width, height)),
        scaled: Cell::new(to.scaled),
        fixed: Cell::new(false),
        live: Cell::new(false),
        failing: Cell::new(None),
        coming: Cell::new(false),
        by_hand: Cell::new(false),
        keep_out: Cell::new(false),
        again: Cell::new(None),
        asked: Cell::new((0, 0)),
        now: Cell::new(false),
        ground,
        over: Cell::new(false),
    });
    SHOWN.set(Some(shown.clone()));

    let wake = window.0 as isize;
    thread::spawn(move || {
        loop {
            let order = Order::read(&mut pipe);
            // Lux is gone, or makes no sense.
            let last = !matches!(order, Ok(Some(_)));
            let order = order.ok().flatten().unwrap_or(Order::End);
            if sender.send(order).is_err() {
                return;
            }
            // SAFETY: a plain call, which any thread may make.
            let _ =
                unsafe { PostMessageW(Some(HWND(wake as *mut _)), ORDER, WPARAM(0), LPARAM(0)) };
            if last {
                // Even if the window is stuck.
                thread::sleep(Duration::from_millis(GOODBYE.into()) + PATIENCE);
                std::process::exit(0);
            }
        }
    });

    // SAFETY: the function is there as long as the process, and is called from this thread's loop.
    unsafe {
        let (kind, how) = (EVENT_OBJECT_FOCUS, WINEVENT_OUTOFCONTEXT);
        SetWinEventHook(kind, kind, None, Some(focused), std::process::id(), 0, how);
    }

    let control = Control::new(window, EVENT)?;
    let to = Connect {
        width,
        height,
        ..to.clone()
    };
    let connected = control.connect(&to);
    // Kept in either case: what it said meanwhile comes to the window later.
    let _ = shown.control.set(control);
    shown.fit();
    // SAFETY: a plain call.
    let _ = unsafe { UpdateWindow(window) };
    connected
}
