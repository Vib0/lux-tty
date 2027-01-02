//! Sending Alt+Tab to VNC panes, and the switch in their header.
//!
//! Embedded Remote Desktop follows the same shape, and is kept in mind by the common parts, but
//! its side is not wired up yet.

use rune::{El, Tx};
use tty_core::{Host, HostId};
use tty_lang::t;

use crate::actions::Action;
use crate::icons;
use crate::layout::PaneId;
use crate::look::Look;
use crate::state::{Pane, SaveOutcome, Window};
use crate::view::icon_toggle;

/// Windows uses the narrow keyboard hook; Linux uses Rune's focused-window inhibition.
pub const fn is_supported() -> bool {
    cfg!(any(windows, target_os = "linux"))
}

#[cfg(target_os = "linux")]
fn plain_alt(mods: rune::Mods) -> bool {
    mods.alt && !mods.ctrl && !mods.logo && !mods.cmd
}

/// Whether two hosts are the same saved connection: the same saved entry, through the same route
/// to the same place. An unsaved host has id 0 and is never the same saved host.
pub fn same_saved_place(a: &Host, b: &Host) -> bool {
    a.id != HostId(0) && a.id == b.id && a.jump == b.jump && a.same_place(b)
}

/// Whether a pane is a live VNC desktop with a connection to send to.
///
/// Embedded Remote Desktop is meant to go here too, once its side is wired up.
fn is_connected_desktop(pane: &Pane) -> bool {
    pane.is_desktop() && pane.is_live() && pane.desktop_link().is_some()
}

/// Whether a press that was caught for a token may still act on the watched target now.
fn accepts(watched: Option<tty_capture::Watched>, caught: tty_capture::Caught) -> bool {
    let Some(watched) = watched else {
        return false;
    };
    match caught {
        tty_capture::Caught::AltTab { token, .. } => token == watched.token && watched.capture,
        tty_capture::Caught::Toggle { token } => token == watched.token,
        tty_capture::Caught::AltTabEnd { .. } => false,
    }
}

/// The capture qualification last looked at. Anything that can change it, including an overlay
/// opening and closing again or the capture switch flipping twice, gives a new token.
#[derive(Clone, Copy, PartialEq, Eq)]
struct CaptureFacts {
    pane: u64,
    start: u64,
    capture: bool,
    hotkey: Option<tty_capture::Hotkey>,
}

/// Advances whenever the watched capture qualification changes, so an old caught press cannot
/// match the same pane after it stopped qualifying and qualified again.
///
/// Overlay open and close paths call `note_capture_change`, so the generation moves right away
/// even when the state changes back before a frame is drawn. `observe` also catches any other
/// qualification change since the last look.
#[derive(Default)]
pub struct CaptureEpoch {
    epoch: std::cell::Cell<u64>,
    seen: std::cell::Cell<Option<CaptureFacts>>,
    active: std::cell::Cell<Option<tty_capture::Token>>,
    #[cfg(all(target_os = "linux", not(test)))]
    linux_requested: std::cell::Cell<bool>,
    #[cfg(target_os = "linux")]
    linux_status: std::cell::Cell<rune::ShortcutsInhibitStatus>,
    #[cfg(target_os = "linux")]
    linux_tab_claimed: bool,
    #[cfg(all(windows, not(test)))]
    switch_generation: std::cell::Cell<u64>,
}

impl CaptureEpoch {
    #[cfg(test)]
    pub fn get(&self) -> u64 {
        self.epoch.get()
    }

    pub fn bump(&self) {
        self.epoch.set(self.epoch.get().wrapping_add(1));
    }

    /// Records what qualifies now, advancing the epoch when it changed since last time.
    fn observe(&self, facts: Option<CaptureFacts>) -> u64 {
        if self.seen.get() != facts {
            self.seen.set(facts);
            self.bump();
        }
        self.epoch.get()
    }
}

#[cfg(test)]
thread_local! {
    /// Runs after the host list is read and before a capture change is saved, to imitate another
    /// window writing the file in between.
    static AFTER_CAPTURE_READ: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

fn after_capture_read() {
    #[cfg(test)]
    {
        let after = AFTER_CAPTURE_READ.with(|slot| slot.borrow_mut().take());
        if let Some(after) = after {
            after();
        }
    }
}

impl Window {
    /// Whether something over the panes keeps the hook from catching keys.
    fn capture_blocked(&self) -> bool {
        self.dialog.is_some()
            || !self.questions.is_empty()
            || self.palette.is_some()
            || self.menu.is_some()
            || self.carry.is_some()
            || self.themes.editor.is_some()
            || self.waiting.is_some()
    }

    /// The pane that has the keyboard, when it is a shown, live, connected VNC desktop.
    pub fn capture_pane(&self) -> Option<PaneId> {
        let id = self.typing?;
        if self.focused() != Some(id) || !self.is_shown(id) {
            return None;
        }
        let pane = self.panes.get(&id)?;
        is_connected_desktop(pane).then_some(id)
    }

    /// What the hook should watch now, if anything.
    pub fn capture_watch(&self) -> Option<tty_capture::Watched> {
        let facts = if self.front && !self.capture_blocked() {
            self.capture_pane().and_then(|id| {
                let pane = self.panes.get(&id)?;
                Some(CaptureFacts {
                    pane: id.0,
                    start: pane.start_count(),
                    capture: pane.host().is_some_and(|host| host.capture_alt_tab),
                    hotkey: self.capture_hotkey(),
                })
            })
        } else {
            None
        };
        let epoch = self.capture_epoch.observe(facts);
        let facts = facts?;
        let token = tty_capture::Token([facts.pane, facts.start, epoch]);
        Some(tty_capture::Watched {
            token,
            capture: facts.capture,
        })
    }

    /// The configured toggle hotkey, as the hook understands it.
    fn capture_hotkey(&self) -> Option<tty_capture::Hotkey> {
        crate::hotkeys::chord(
            &self.settings.hotkeys,
            Action::CaptureKeys,
            crate::keys::MAC,
        )
        .and_then(crate::hotkeys::capture)
    }

    /// Something that qualifies or blocks capture changed, such as an overlay opening or closing,
    /// the capture switch flipping or the questions changing. Advances the generation at once, even
    /// if the state changes back before the next frame, and tells the hook.
    pub fn note_capture_change(&mut self) {
        self.capture_epoch.bump();
        self.sync_capture();
    }

    /// Tells the hook what to watch. Called as the view is drawn and as focus and settings change,
    /// so the hook follows at once. If installing it fails or delivery stops, the user is told once.
    pub fn sync_capture(&self) {
        let watched = self.capture_watch();
        if self
            .capture_epoch
            .active
            .get()
            .is_some_and(|token| !watched.is_some_and(|w| w.capture && w.token == token))
        {
            self.finish_alt_tab();
        }
        #[cfg(all(target_os = "linux", not(test)))]
        self.sync_linux_inhibition(watched);
        #[cfg(all(windows, not(test)))]
        {
            if let Some(problem) = tty_capture::sync(watched, self.capture_hotkey()) {
                self.finish_alt_tab();
                let app = self.link.app.clone();
                app.update(move |s, _| {
                    s.say(match problem {
                        tty_capture::Problem::Install => t("Alt+Tab capture could not start"),
                        tty_capture::Problem::Delivery => t("Alt+Tab capture stopped"),
                    });
                });
            }
        }
    }

    /// Linux inhibition is scoped by Rune to this window, and never requested for a shell,
    /// an overlay, an unfocused pane or a desktop whose capture switch is off.
    #[cfg(all(target_os = "linux", not(test)))]
    fn sync_linux_inhibition(&self, watched: Option<tty_capture::Watched>) {
        let wanted = watched.is_some_and(|w| w.capture);
        if self.capture_epoch.linux_requested.replace(wanted) != wanted {
            self.link.app.update(|s, tx| {
                // Re-evaluate on the UI turn, not when the asynchronous request was posted.
                let wanted = s.capture_watch().is_some_and(|w| w.capture);
                s.capture_epoch.linux_requested.set(wanted);
                tx.set_inhibit_shortcuts(wanted);
            });
        }
    }

    /// Observe the actual platform response, including asynchronous Wayland revocation.
    #[cfg(target_os = "linux")]
    pub fn linux_capture_status(&self, status: rune::ShortcutsInhibitStatus) {
        use rune::ShortcutsInhibitStatus as Status;
        let before = self.capture_epoch.linux_status.replace(status);
        if before == Status::Active && status != Status::Active {
            self.finish_alt_tab();
        }
        if before != status
            && self.capture_watch().is_some_and(|w| w.capture)
            && matches!(status, Status::Unsupported | Status::PermissionRequired)
        {
            self.link.app.update(|s, _| {
                if s.capture_watch().is_some_and(|w| w.capture) {
                    s.say(t("System shortcut capture is unavailable on this desktop"));
                }
            });
        }
    }

    /// An actual Linux Alt+Tab event delivered by X11 or Wayland. The framework owns
    /// the system grab; we only own Tab events of the qualifying VNC target.
    #[cfg(target_os = "linux")]
    pub fn linux_capture_key(
        &mut self,
        event: &rune::KeyEvent,
        repeat: bool,
        alt_gr: bool,
    ) -> bool {
        if event.key != rune::Key::Tab {
            self.finish_alt_tab();
            return false;
        }
        let Some(watched) = self
            .capture_watch()
            .filter(|w| w.capture && plain_alt(event.mods) && !alt_gr)
        else {
            self.finish_alt_tab();
            return self.capture_epoch.linux_tab_claimed && repeat;
        };
        // A key held across a focus/capture change may not start another gesture.
        if !repeat
            || (self.capture_epoch.linux_tab_claimed
                && self.capture_epoch.active.get() == Some(watched.token))
        {
            self.capture_epoch.linux_tab_claimed = true;
            self.step_alt_tab(watched.token, event.mods.shift);
        }
        true
    }

    #[cfg(target_os = "linux")]
    pub fn linux_capture_key_up(&mut self, event: &rune::KeyEvent) -> bool {
        if event.key == rune::Key::Tab {
            return std::mem::take(&mut self.capture_epoch.linux_tab_claimed);
        }
        false
    }

    #[cfg(target_os = "linux")]
    pub fn linux_capture_modifiers(&self, mods: rune::Mods) {
        if !plain_alt(mods) {
            self.finish_alt_tab();
        }
    }

    /// Follows the window from front to back and back. A focus change gets a new token and syncs
    /// the hook directly, without waiting for the next frame.
    pub fn note_window_focus(&mut self, front: bool) {
        #[cfg(target_os = "linux")]
        if !front {
            self.capture_epoch.linux_tab_claimed = false;
        }
        if self.front != front {
            self.front = front;
            self.capture_epoch.bump();
        }
        self.sync_capture();
    }

    /// A press the hook caught. The target and the capture setting are checked again here, before
    /// anything is sent, so a queued old press can't go to a new desktop or after capture stopped.
    pub fn caught_key(&mut self, caught: tty_capture::Caught) {
        match caught {
            // Cleanup belongs to the original session even if the current pane changed.
            tty_capture::Caught::AltTabEnd { token } => {
                if self.capture_epoch.active.get() == Some(token) {
                    self.finish_alt_tab();
                }
            }
            _ if !accepts(self.capture_watch(), caught) => {}
            tty_capture::Caught::AltTab { token, backward } => self.step_alt_tab(token, backward),
            tty_capture::Caught::Toggle { token } => self.toggle_capture(PaneId(token.0[0])),
        }
    }

    /// Both platforms advance the same validated target. Only Windows needs a release watchdog.
    fn step_alt_tab(&self, token: tty_capture::Token, backward: bool) {
        let Some(link) = self.capture_link(token) else {
            return;
        };
        if self.capture_epoch.active.get() != Some(token) {
            self.finish_alt_tab();
            self.capture_epoch.active.set(Some(token));
            #[cfg(all(windows, not(test)))]
            self.watch_alt_tab_release();
        }
        link.alt_tab_step(backward);
    }

    /// The original connection, not a replacement in the same pane.
    fn capture_link(
        &self,
        tty_capture::Token([pane, start, _]): tty_capture::Token,
    ) -> Option<&tty_vnc::Desktop> {
        self.panes
            .get(&PaneId(pane))
            .filter(|pane| pane.start_count() == start)?
            .desktop_link()
    }

    /// While a switcher is active, check for a lost release even if no more input wakes
    /// the window. The generation keeps a timer from a previous gesture from touching a
    /// newer gesture on the same pane.
    #[cfg(all(windows, not(test)))]
    fn watch_alt_tab_release(&self) {
        let generation = self.capture_epoch.switch_generation.get();
        self.link.run(
            async { tokio::time::sleep(std::time::Duration::from_millis(200)).await },
            move |s, (), _| {
                if s.capture_epoch.switch_generation.get() != generation
                    || s.capture_epoch.active.get().is_none()
                {
                    return;
                }
                s.sync_capture();
                if s.capture_epoch.active.get().is_none() {
                    return;
                }
                if tty_capture::alt_tab_held() {
                    s.watch_alt_tab_release();
                } else {
                    s.finish_alt_tab();
                }
            },
        );
    }

    /// Ends the original desktop's switcher, never a replacement connection in the same pane.
    fn finish_alt_tab(&self) {
        let Some(token) = self.capture_epoch.active.take() else {
            return;
        };
        #[cfg(all(windows, not(test)))]
        self.capture_epoch
            .switch_generation
            .set(self.capture_epoch.switch_generation.get().wrapping_add(1));
        if let Some(link) = self.capture_link(token) {
            link.alt_tab_end();
        }
    }

    /// Toggles capture for the focused desktop, for the hotkey and its action.
    pub fn toggle_capture_focused(&mut self, _tx: &mut Tx) {
        if is_supported()
            && self.front
            && !self.capture_blocked()
            && let Some(id) = self.capture_pane()
        {
            self.toggle_capture(id);
        } else {
            self.say(t("Only for remote desktops"));
        }
    }

    /// Toggles capture for `id` and says what Alt+Tab does now.
    pub fn toggle_capture(&mut self, id: PaneId) {
        if !self.panes.get(&id).is_some_and(is_connected_desktop) {
            return;
        }
        if let Some(on) = self.flip_capture(id) {
            self.say(match on {
                #[cfg(target_os = "linux")]
                true => t("Alt+Tab capture requested for this desktop"),
                #[cfg(not(target_os = "linux"))]
                true => t("Alt+Tab now goes to the remote desktop"),
                false => t("Alt+Tab goes to local windows again"),
            });
        }
        self.sync_capture();
    }

    /// Flips the capture setting for the host of `id`. The saved host is read once and the new
    /// value is the opposite of the latest saved one. If another window writes the file before the
    /// save, the newer value is loaded and not overwritten; the local change is rolled back only
    /// when saving failed for another reason. Returns the new value when it took effect.
    pub fn flip_capture(&mut self, id: PaneId) -> Option<bool> {
        let host = self.panes.get(&id).and_then(Pane::host).cloned()?;
        self.look_at_hosts();
        after_capture_read();
        let saved = self
            .library
            .host(host.id)
            .cloned()
            .filter(|saved| same_saved_place(&host, saved));
        if let Some(mut saved) = saved {
            saved.capture_alt_tab = !saved.capture_alt_tab;
            let on = saved.capture_alt_tab;
            let before = self.library.clone();
            self.library.put(saved.clone());
            match self.save_library_outcome() {
                SaveOutcome::Ok => {
                    self.adopt_capture_settings();
                    Some(on)
                }
                // `look_at_hosts` has already loaded the value that won.
                SaveOutcome::Changed => None,
                SaveOutcome::Failed => {
                    if self.library.host(saved.id) == Some(&saved) {
                        self.library = before;
                    }
                    None
                }
            }
        } else {
            let host = self.panes.get_mut(&id)?.desktop_host()?;
            host.capture_alt_tab = !host.capture_alt_tab;
            Some(host.capture_alt_tab)
        }
    }

    /// Gives every active desktop pane the capture setting of its saved host, when it still leads
    /// to the same place by the same route. Other hosts and unsaved ones keep theirs.
    pub fn adopt_capture_settings(&mut self) {
        let library = &self.library;
        for pane in self.panes.values_mut() {
            let Some(host) = pane.desktop_host() else {
                continue;
            };
            if let Some(saved) = library
                .host(host.id)
                .filter(|saved| same_saved_place(host, saved))
            {
                host.capture_alt_tab = saved.capture_alt_tab;
            }
        }
    }
}

/// The switch in the header of a live VNC pane, on Windows and Linux.
pub fn button(s: &Window, l: &'static Look, id: PaneId, pane: &Pane) -> Option<El> {
    if !is_supported() || !is_connected_desktop(pane) {
        return None;
    }
    let on = pane.host().is_some_and(|host| host.capture_alt_tab);
    let label = match on {
        #[cfg(target_os = "linux")]
        true if s.capture_pane() == Some(id)
            && s.capture_epoch.linux_status.get() != rune::ShortcutsInhibitStatus::Active =>
        {
            t("Alt+Tab capture requested; system inhibition is not active")
        }
        true => t("Alt+Tab goes to this desktop"),
        false => t("Send Alt+Tab to this desktop"),
    };
    let help = s.hint(label, Action::CaptureKeys);
    #[cfg(target_os = "linux")]
    let help = format!(
        "{help}\n{}",
        t(
            "Other system shortcuts may also be inhibited. Use this button if the desktop reserves the toggle hotkey."
        )
    );
    Some(
        icon_toggle(l, format!("capture-{}", id.0), &icons::CAPTURE, &help, on)
            .size(26.0, 26.0)
            .on_press(move |s: &mut Window, tx: &mut Tx| {
                s.focus_pane(id, tx);
                s.toggle_capture(id);
            }),
    )
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use rune::{App, AppSpec};
    use tty_core::{Host, HostId, Library, NAME, Paths, Protocol};

    use super::*;
    use crate::layout::{Layout, PaneId};
    use crate::state::{Link, Run, Source};

    fn window(threads: &tokio::runtime::Runtime, dir: &Path) -> Window {
        let app = App::new(AppSpec::without_init(
            NAME,
            (800.0, 600.0),
            crate::view::view,
        ));
        let link = Link {
            app: app.handle(),
            runtime: threads.handle().clone(),
        };
        Window::new(link, Some(Paths::in_dir(dir)))
    }

    fn vnc(name: &str) -> Host {
        Host {
            name: name.into(),
            address: "desk.example".into(),
            protocol: Protocol::Vnc,
            ..Host::default()
        }
    }

    fn place(s: &mut Window, host: Host) -> PaneId {
        let id = s.add_pane(Source::Desktop(Box::new(host)));
        let pane = s.panes.get_mut(&id).unwrap();
        pane.run = Run::Live;
        pane.desktop = Some(Box::new(crate::desktop::Desktop::detached_for_test()));
        id
    }

    fn show(s: &mut Window, ids: &[PaneId]) {
        let tab = s.new_tab(Layout::grid(ids), ids[0]);
        s.tabs.push(tab);
        s.active = s.tabs.len() - 1;
        s.tabs[s.active].focus = ids[0];
        s.typing = Some(ids[0]);
    }

    #[cfg(target_os = "linux")]
    fn linux_desktop(s: &mut Window) -> PaneId {
        let mut host = vnc("desk");
        host.capture_alt_tab = true;
        let pane = place(s, host);
        show(s, &[pane]);
        pane
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_switcher_keeps_alt_across_tab_releases_and_ends_on_modifier_change() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut s = window(&threads, dir.path());
        linux_desktop(&mut s);
        let token = s.capture_watch().unwrap().token;
        let tab = rune::KeyEvent {
            key: rune::Key::Tab,
            mods: rune::Mods::ALT,
        };
        let back = rune::KeyEvent {
            key: rune::Key::Tab,
            mods: rune::Mods::ALT | rune::Mods::SHIFT,
        };
        for event in [&tab, &tab, &back] {
            assert!(s.linux_capture_key(event, false, false));
            assert_eq!(s.capture_epoch.active.get(), Some(token));
            assert!(s.linux_capture_key(event, true, false));
            assert!(s.linux_capture_key_up(event));
            assert_eq!(s.capture_epoch.active.get(), Some(token));
        }
        s.linux_capture_modifiers(rune::Mods::NONE);
        assert_eq!(s.capture_epoch.active.get(), None);
        assert!(s.linux_capture_key(&tab, false, false));
        s.linux_capture_modifiers(rune::Mods::NONE);
        assert!(s.linux_capture_key(&tab, true, false));
        assert_eq!(s.capture_epoch.active.get(), None);
        assert!(s.linux_capture_key_up(&tab));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_switcher_only_captures_plain_alt_tab_and_stops_on_focus_or_disable() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut s = window(&threads, dir.path());
        let pane = linux_desktop(&mut s);
        let tab = rune::KeyEvent {
            key: rune::Key::Tab,
            mods: rune::Mods::ALT,
        };
        for mods in [
            rune::Mods::NONE,
            rune::Mods::CTRL | rune::Mods::ALT,
            rune::Mods::LOGO | rune::Mods::ALT,
        ] {
            let event = rune::KeyEvent {
                key: rune::Key::Tab,
                mods,
            };
            assert!(!s.linux_capture_key(&event, false, false));
        }
        assert!(!s.linux_capture_key(&tab, false, true));
        assert!(s.capture_epoch.active.get().is_none());
        assert!(s.linux_capture_key(&tab, false, false));
        s.note_window_focus(false);
        assert!(s.capture_epoch.active.get().is_none());
        assert!(!s.linux_capture_key(&tab, false, false));
        s.note_window_focus(true);
        assert!(s.linux_capture_key(&tab, true, false));
        assert!(s.capture_epoch.active.get().is_none());
        assert!(s.linux_capture_key(&tab, false, false));
        s.toggle_capture(pane);
        assert!(s.capture_epoch.active.get().is_none());
        assert!(s.linux_capture_key_up(&tab));
        assert!(!s.linux_capture_key(&tab, false, false));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_inhibition_revoked_ends_the_switcher_and_other_keys_stay_local() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut s = window(&threads, dir.path());
        linux_desktop(&mut s);
        let tab = rune::KeyEvent {
            key: rune::Key::Tab,
            mods: rune::Mods::ALT,
        };
        s.linux_capture_status(rune::ShortcutsInhibitStatus::Active);
        assert!(s.linux_capture_key(&tab, false, false));
        s.linux_capture_status(rune::ShortcutsInhibitStatus::Inactive);
        assert_eq!(s.capture_epoch.active.get(), None);
        assert!(s.linux_capture_key_up(&tab));
        assert!(s.linux_capture_key(&tab, false, false));
        let enter = rune::KeyEvent {
            key: rune::Key::Enter,
            mods: rune::Mods::NONE,
        };
        assert!(!s.linux_capture_key(&enter, false, false));
        assert_eq!(s.capture_epoch.active.get(), None);
    }

    #[test]
    fn the_switcher_ends_on_alt_release_or_focus_change_and_ignores_an_old_end() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut s = window(&threads, dir.path());
        let mut host = vnc("desk");
        host.capture_alt_tab = true;
        let first = place(&mut s, host.clone());
        let second = place(&mut s, host);
        show(&mut s, &[first, second]);
        let first_token = s.capture_watch().unwrap().token;
        s.caught_key(tty_capture::Caught::AltTab {
            token: first_token,
            backward: false,
        });
        assert_eq!(s.capture_epoch.active.get(), Some(first_token));
        s.caught_key(tty_capture::Caught::AltTabEnd { token: first_token });
        assert_eq!(s.capture_epoch.active.get(), None);
        s.caught_key(tty_capture::Caught::AltTab {
            token: first_token,
            backward: false,
        });
        s.note_window_focus(false);
        assert_eq!(s.capture_epoch.active.get(), None);
        s.note_window_focus(true);
        s.tabs[s.active].focus = second;
        s.term_focus(second, true);
        let second_token = s.capture_watch().unwrap().token;
        s.caught_key(tty_capture::Caught::AltTab {
            token: second_token,
            backward: false,
        });
        s.caught_key(tty_capture::Caught::AltTabEnd { token: first_token });
        assert_eq!(s.capture_epoch.active.get(), Some(second_token));
        s.toggle_capture(second);
        assert_eq!(s.capture_epoch.active.get(), None);
    }

    #[test]
    fn the_watched_token_follows_the_pane_focus_and_overlays() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut s = window(&threads, dir.path());
        let hid = s.library.put(vnc("desk"));
        assert!(s.save_library());
        let host = s.library.host(hid).unwrap().clone();
        let pane = place(&mut s, host);
        show(&mut s, &[pane]);

        let watched = s.capture_watch().unwrap();
        assert_eq!(
            watched.token,
            tty_capture::Token([pane.0, s.panes[&pane].start_count(), s.capture_epoch.get()])
        );
        assert!(!watched.capture);

        s.note_window_focus(false);
        assert!(s.capture_watch().is_none());
        s.note_window_focus(true);
        let after_focus = s.capture_watch().unwrap();
        assert_ne!(after_focus.token, watched.token);

        let mut tx = rune::Tx::default();
        s.act(Action::Palette, &mut tx);
        assert!(s.capture_watch().is_none());
        s.act(Action::Palette, &mut tx);
        let after_palette = s.capture_watch().unwrap();
        assert_ne!(after_palette.token, after_focus.token);

        s.term_focus(pane, true);
        let after_term = s.capture_watch().unwrap();
        assert_ne!(after_term.token, after_palette.token);

        s.panes
            .get_mut(&pane)
            .unwrap()
            .desktop_host()
            .unwrap()
            .capture_alt_tab = true;
        let after_switch = s.capture_watch().unwrap();
        assert!(after_switch.capture);
        assert_ne!(after_switch.token, after_term.token);

        s.panes.get_mut(&pane).unwrap().run = Run::Ended("done".into());
        assert!(s.capture_watch().is_none());
    }

    #[test]
    fn toggling_capture_off_and_on_discards_a_queued_alt_tab() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut s = window(&threads, dir.path());
        let pane = place(&mut s, vnc("desk"));
        show(&mut s, &[pane]);
        s.panes
            .get_mut(&pane)
            .unwrap()
            .desktop_host()
            .unwrap()
            .capture_alt_tab = true;

        let watched = s.capture_watch().unwrap();
        assert!(watched.capture);
        let old = tty_capture::Caught::AltTab {
            token: watched.token,
            backward: false,
        };

        s.toggle_capture(pane);
        assert!(!s.capture_watch().unwrap().capture);
        s.toggle_capture(pane);
        let now = s.capture_watch().unwrap();
        assert!(now.capture);
        assert_ne!(now.token, watched.token);
        assert!(!accepts(Some(now), old));
    }

    #[test]
    fn closing_an_overlay_discards_a_queued_alt_tab() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut s = window(&threads, dir.path());
        let pane = place(&mut s, vnc("desk"));
        show(&mut s, &[pane]);
        s.panes
            .get_mut(&pane)
            .unwrap()
            .desktop_host()
            .unwrap()
            .capture_alt_tab = true;

        let watched = s.capture_watch().unwrap();
        let old = tty_capture::Caught::AltTab {
            token: watched.token,
            backward: false,
        };
        // No frame or `capture_watch` runs while the overlay is up.
        let mut tx = rune::Tx::default();
        s.act(Action::Palette, &mut tx);
        assert!(s.palette.is_some());
        s.act(Action::Palette, &mut tx);
        assert!(s.palette.is_none());
        let now = s.capture_watch().unwrap();
        assert_ne!(now.token, watched.token);
        assert!(!accepts(Some(now), old));
        assert!(accepts(
            Some(now),
            tty_capture::Caught::AltTab {
                token: now.token,
                backward: false,
            }
        ));
    }

    #[test]
    fn a_live_desktop_without_a_link_is_not_watched_or_toggled() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut s = window(&threads, dir.path());
        let hid = s.library.put(vnc("desk"));
        assert!(s.save_library());
        let host = s.library.host(hid).unwrap().clone();
        let pane = place(&mut s, host);
        assert!(is_connected_desktop(&s.panes[&pane]));
        s.panes.get_mut(&pane).unwrap().desktop = None;
        show(&mut s, &[pane]);

        assert!(!is_connected_desktop(&s.panes[&pane]));
        assert!(s.capture_pane().is_none());
        assert!(s.capture_watch().is_none());
        if is_supported() {
            assert!(button(&s, s.look(), pane, &s.panes[&pane]).is_none());
        }
        s.toggle_capture_focused(&mut rune::Tx::default());
        s.toggle_capture(pane);
        assert!(!s.library.host(hid).unwrap().capture_alt_tab);
        assert!(!s.panes[&pane].host().unwrap().capture_alt_tab);
    }

    #[test]
    fn queued_events_are_checked_against_the_current_token_and_capture() {
        let old = tty_capture::Watched {
            token: tty_capture::Token([7, 1, 2]),
            capture: true,
        };
        assert!(accepts(
            Some(old),
            tty_capture::Caught::AltTab {
                token: old.token,
                backward: false,
            }
        ));
        assert!(!accepts(
            None,
            tty_capture::Caught::AltTab {
                token: old.token,
                backward: false,
            }
        ));
        assert!(!accepts(
            Some(tty_capture::Watched {
                capture: false,
                ..old
            }),
            tty_capture::Caught::AltTab {
                token: old.token,
                backward: false,
            }
        ));
        assert!(accepts(
            Some(tty_capture::Watched {
                capture: false,
                ..old
            }),
            tty_capture::Caught::Toggle { token: old.token }
        ));
        assert!(!accepts(
            Some(old),
            tty_capture::Caught::Toggle {
                token: tty_capture::Token([7, 1, 3])
            }
        ));

        let threads = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut s = window(&threads, dir.path());
        let hid = s.library.put(vnc("desk"));
        assert!(s.save_library());
        let host = s.library.host(hid).unwrap().clone();
        let pane = place(&mut s, host);
        show(&mut s, &[pane]);
        let watched = s.capture_watch().unwrap();
        let before = s.notice.clone();

        // An old token is dropped.
        s.caught_key(tty_capture::Caught::Toggle {
            token: tty_capture::Token([pane.0, 0, 999]),
        });
        assert!(!s.library.host(hid).unwrap().capture_alt_tab);
        assert_eq!(s.notice, before);

        // The current one toggles the shown desktop.
        s.caught_key(tty_capture::Caught::Toggle {
            token: watched.token,
        });
        assert!(s.library.host(hid).unwrap().capture_alt_tab);
        assert!(s.panes[&pane].host().unwrap().capture_alt_tab);
        assert!(s.notice.is_some());

        // After the focus changed, the event caught before is old too.
        s.term_focus(pane, true);
        s.caught_key(tty_capture::Caught::Toggle {
            token: watched.token,
        });
        assert!(s.library.host(hid).unwrap().capture_alt_tab);
    }

    #[test]
    fn saved_places_need_the_same_entry_route_and_place() {
        let base = Host {
            id: HostId(5),
            address: "desk.example".into(),
            protocol: Protocol::Vnc,
            jump: "gateway".into(),
            ..Host::default()
        };
        assert!(same_saved_place(&base, &base.clone()));
        let different = |change: fn(&mut Host)| {
            let mut host = base.clone();
            change(&mut host);
            !same_saved_place(&base, &host)
        };
        assert!(different(|h| h.id = HostId(0)));
        assert!(different(|h| h.id = HostId(6)));
        assert!(different(|h| h.jump = "other".into()));
        assert!(different(|h| h.user = "someone".into()));
        assert!(different(|h| h.port = 5901));
        assert!(different(|h| h.protocol = Protocol::Rdp));
        let unsaved = Host {
            id: HostId(0),
            ..base
        };
        assert!(!same_saved_place(&unsaved, &unsaved));
    }

    #[test]
    fn flipping_a_saved_host_reaches_its_panes_and_no_other() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut s = window(&threads, dir.path());
        let hid = s.library.put(vnc("desk"));
        assert!(s.save_library());
        let saved = s.library.host(hid).unwrap().clone();

        let first = place(&mut s, saved.clone());
        let second = place(&mut s, saved.clone());
        let other_route = place(
            &mut s,
            Host {
                jump: "gateway".into(),
                ..saved.clone()
            },
        );
        let unsaved = place(
            &mut s,
            Host {
                id: HostId(0),
                ..saved.clone()
            },
        );
        show(&mut s, &[first, second, other_route, unsaved]);

        assert_eq!(s.flip_capture(first), Some(true));
        assert!(s.library.host(hid).unwrap().capture_alt_tab);
        assert!(s.panes[&first].host().unwrap().capture_alt_tab);
        assert!(s.panes[&second].host().unwrap().capture_alt_tab);
        assert!(!s.panes[&other_route].host().unwrap().capture_alt_tab);
        assert!(!s.panes[&unsaved].host().unwrap().capture_alt_tab);
    }

    #[test]
    fn changing_the_host_list_reaches_active_panes() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut s = window(&threads, dir.path());
        let hid = s.library.put(vnc("desk"));
        assert!(s.save_library());
        let saved = s.library.host(hid).unwrap().clone();
        let pane = place(&mut s, saved);
        show(&mut s, &[pane]);
        assert!(!s.capture_watch().unwrap().capture);

        assert!(s.change_hosts(|library| {
            let mut host = library.host(hid).unwrap().clone();
            host.capture_alt_tab = true;
            library.put(host);
        }));
        assert!(s.library.host(hid).unwrap().capture_alt_tab);
        assert!(s.panes[&pane].host().unwrap().capture_alt_tab);
        assert!(s.capture_watch().unwrap().capture);
        let on_disk = tty_core::load::<Library>(&dir.path().join("hosts.toml")).unwrap();
        assert!(on_disk.host(hid).unwrap().capture_alt_tab);
    }

    #[test]
    fn undoing_a_host_list_change_restores_active_panes() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut s = window(&threads, dir.path());
        let hid = s.library.put(vnc("desk"));
        assert!(s.save_library());
        let saved = s.library.host(hid).unwrap().clone();
        let pane = place(&mut s, saved);
        show(&mut s, &[pane]);
        let before = s.capture_watch().unwrap();
        assert!(!before.capture);

        assert!(s.change_hosts(|library| {
            let mut host = library.host(hid).unwrap().clone();
            host.capture_alt_tab = true;
            library.put(host);
        }));
        assert!(s.capture_watch().unwrap().capture);

        s.undo_hosts();
        assert!(!s.library.host(hid).unwrap().capture_alt_tab);
        assert!(!s.panes[&pane].host().unwrap().capture_alt_tab);
        let after = s.capture_watch().unwrap();
        // The switch changed in between, so a press from before still cannot match.
        assert_ne!(after.token, before.token);
        assert!(!after.capture);
        let on_disk = tty_core::load::<Library>(&dir.path().join("hosts.toml")).unwrap();
        assert!(!on_disk.host(hid).unwrap().capture_alt_tab);
    }

    #[test]
    fn flipping_uses_the_latest_saved_value_from_another_window() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut first = window(&threads, dir.path());
        let hid = first.library.put(vnc("desk"));
        assert!(first.save_library());
        let saved = first.library.host(hid).unwrap().clone();
        let pane = place(&mut first, saved);
        show(&mut first, &[pane]);

        let mut second = window(&threads, dir.path());
        let mut changed = second.library.host(hid).unwrap().clone();
        changed.capture_alt_tab = true;
        second.library.put(changed);
        assert!(second.save_library());

        // The first window still has false on its pane, but the saved value is true now.
        assert_eq!(first.flip_capture(pane), Some(false));
        assert!(!first.library.host(hid).unwrap().capture_alt_tab);
        assert!(!first.panes[&pane].host().unwrap().capture_alt_tab);
        let on_disk = tty_core::load::<Library>(&dir.path().join("hosts.toml")).unwrap();
        assert!(!on_disk.host(hid).unwrap().capture_alt_tab);
    }

    #[test]
    fn a_save_conflict_keeps_the_other_windows_value() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hosts.toml");
        let mut s = window(&threads, dir.path());
        let hid = s.library.put(vnc("desk"));
        assert!(s.save_library());
        let saved = s.library.host(hid).unwrap().clone();
        let pane = place(&mut s, saved);
        show(&mut s, &[pane]);

        let writer = path.clone();
        AFTER_CAPTURE_READ.with(|slot| {
            *slot.borrow_mut() = Some(Box::new(move || {
                let mut library = tty_core::load::<Library>(&writer).unwrap();
                let mut host = library.host(hid).unwrap().clone();
                host.name = "changed elsewhere".into();
                host.capture_alt_tab = true;
                library.put(host);
                tty_core::save(&writer, &library).unwrap();
            }));
        });

        // The flip would have saved its old copy with true; the other window also wrote true, with
        // another name. The reloaded value must reach the active pane too.
        assert_eq!(s.flip_capture(pane), None);
        let on_disk = tty_core::load::<Library>(&path).unwrap();
        assert_eq!(on_disk.host(hid).unwrap().name, "changed elsewhere");
        assert!(on_disk.host(hid).unwrap().capture_alt_tab);
        assert_eq!(s.library.host(hid).unwrap().name, "changed elsewhere");
        assert!(s.library.host(hid).unwrap().capture_alt_tab);
        assert!(s.panes[&pane].host().unwrap().capture_alt_tab);
        assert!(
            s.notice
                .as_deref()
                .is_some_and(|notice| { notice.contains("Host list changed in another window") })
        );
    }

    #[test]
    fn an_unsaved_host_flips_only_the_pane_in_front_of_it() {
        let threads = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut s = window(&threads, dir.path());
        let host = Host {
            id: HostId(0),
            ..vnc("loose")
        };
        let first = place(&mut s, host.clone());
        let second = place(&mut s, host);
        show(&mut s, &[first, second]);
        assert!(s.library.hosts().is_empty());

        assert_eq!(s.flip_capture(first), Some(true));
        assert!(s.panes[&first].host().unwrap().capture_alt_tab);
        assert!(!s.panes[&second].host().unwrap().capture_alt_tab);
        assert!(s.library.hosts().is_empty());
    }
}
