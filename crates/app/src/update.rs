//! Updates: looking for a newer version, and changing over to it.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tty_lang::{t, tf};

use rune::{El, Tx, col, el, icon, row, text};
use tty_core::NAME;
use tty_update::{Error, Files, Github, Source, Update, Version};

use crate::dialogs::{Act, Dialog, buttons, cancel, paragraph, primary};
use crate::icons;
use crate::keys::MAC;
use crate::look::{BODY, Look, SMALL};
use crate::state::{Link, Window};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const REPOSITORY: &str = "Vib0/lux-tty";
/// The public half of the owner's key. `SECURITY.md` says who has the other one.
const OWNER: [u8; 32] = [
    0xf5, 0x8f, 0x93, 0x5c, 0xc2, 0xad, 0x40, 0xb7, 0xb4, 0x63, 0x6e, 0x02, 0x75, 0x2d, 0x4a, 0x0d,
    0x60, 0x06, 0x53, 0x58, 0x24, 0x49, 0xaf, 0x2d, 0x17, 0x18, 0x48, 0x09, 0x8c, 0x3d, 0x16, 0xe6,
];

/// After the start, so that it is in nobody's way.
const FIRST_LOOK: Duration = Duration::from_secs(5);
const NEXT_LOOK: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Default)]
enum Step {
    #[default]
    Idle,
    Looking,
    UpToDate,
    Ready(Update),
    /// How much of it is here.
    Fetching(Update, u64),
    /// It runs from the next start on.
    Installed(Version),
}

#[derive(Default)]
pub struct Updates {
    github: Option<Arc<Github>>,
    /// The sign-in that earlier versions needed. Deleted at the start.
    login: PathBuf,
    /// `Lux.exe` or `Lux.app`. Asked for at the start: once replaced, the system tells the old
    /// program's new name.
    program: PathBuf,
    step: Step,
    error: Option<String>,
    stop: Arc<AtomicBool>,
    /// The new program is being started, and has the tabs of this window.
    leaves: bool,
}

impl Updates {
    pub fn leaves(&self) -> bool {
        self.leaves
    }

    /// On Linux there are none.
    pub fn at(login: Option<PathBuf>) -> Updates {
        let program = std::env::current_exe().ok();
        let program = program.and_then(|p| tty_update::installed(&p));
        let (Some(login), Some(program), Some(files)) = (login, program, Files::here()) else {
            return Updates::default();
        };
        let source = Source::github(REPOSITORY, &[OWNER], files);
        Updates {
            github: Some(Arc::new(Github::new(source))),
            login,
            program,
            ..Updates::default()
        }
    }
}

/// Runs something that takes its time on a thread of its own, which closing the window does not
/// wait for.
async fn aside<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    let (done, result) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || done.send(work()).ok());
    result.await.unwrap_or(Err(Error::Stopped))
}

fn current() -> Version {
    Version::parse(VERSION).expect("Cargo checked it")
}

impl Window {
    /// Looks once a day, unless that is switched off. Call once.
    pub fn watch_updates(&self) {
        if self.updates.github.is_none() {
            return;
        }
        look_later(&self.link, FIRST_LOOK);
        // By then this version has shown that it runs, and the one before it can go.
        let (program, login) = (self.updates.program.clone(), self.updates.login.clone());
        let tidy = async move {
            tokio::time::sleep(FIRST_LOOK).await;
            aside(move || {
                tty_update::tidy(&program);
                let _ = std::fs::remove_file(login);
                tty_update::note_version(&program, VERSION);
                Ok(())
            })
            .await
        };
        self.link.run(tidy, |_, _, _| {});
    }

    pub fn show_updates(&mut self, tx: &mut Tx) {
        self.show(Dialog::Updates, tx);
        let idle = matches!(self.updates.step, Step::Idle | Step::UpToDate);
        if idle {
            self.look_for_update();
        }
    }

    fn close_updates(&mut self, tx: &mut Tx) {
        self.updates.error = None;
        self.close_dialog(tx);
    }

    /// Runs one step of an update. A failure shows in the dialog.
    fn step<T: Send + 'static>(
        &mut self,
        step: Step,
        wait: Duration,
        work: impl FnOnce(&Github) -> Result<T, Error> + Send + 'static,
        then: impl FnOnce(&mut Window, T) + Send + 'static,
    ) {
        let Some(github) = self.updates.github.clone() else {
            return;
        };
        self.updates.step = step;
        self.updates.error = None;
        let work = async move {
            tokio::time::sleep(wait).await;
            aside(move || work(&github)).await
        };
        self.link.run(work, |s, result, _| match result {
            Ok(result) => then(s, result),
            Err(e) => s.fail_update(e),
        });
    }

    fn fail_update(&mut self, e: Error) {
        self.updates.step = match std::mem::take(&mut self.updates.step) {
            // Still there to be tried again.
            Step::Fetching(update, _) => Step::Ready(update),
            _ => Step::Idle,
        };
        self.updates.error = match e {
            Error::Stopped => None,
            e => Some(e.to_string()),
        };
    }

    fn look_for_update(&mut self) {
        let look = |github: &Github| github.newer(&current());
        self.step(Step::Looking, Duration::ZERO, look, |s, found| {
            s.updates.step = found.map_or(Step::UpToDate, Step::Ready);
        });
    }

    fn fetch_update(&mut self, _: &mut Tx) {
        let Step::Ready(update) = &self.updates.step else {
            return;
        };
        let update = update.clone();
        let stop = Arc::new(AtomicBool::new(false));
        self.updates.stop = stop.clone();
        let app = self.link.app.clone();
        let program = self.updates.program.clone();
        let (wanted, mut told) = (update.clone(), 0);
        let fetch = move |github: &Github| {
            let new = github.download(&wanted, &program, |size| {
                let percent = size * 100 / wanted.size.max(1);
                if percent > told {
                    told = percent;
                    app.update(move |s, _| {
                        if let Step::Fetching(_, at) = &mut s.updates.step {
                            *at = size;
                        }
                    });
                }
                !stop.load(Ordering::Relaxed)
            })?;
            Ok((new, program, wanted))
        };
        let step = Step::Fetching(update, 0);
        self.step(step, Duration::ZERO, fetch, |s, (new, program, update)| {
            let version = update.version.clone();
            // The runtime waits for this one at the end, so it is never left half done.
            let work = async move {
                let swap = move || {
                    tty_update::install(&update, &new, &program)?;
                    tty_update::note_version(&program, &update.version.to_string());
                    Ok(())
                };
                let done = tokio::task::spawn_blocking(swap).await;
                done.unwrap_or(Err(Error::Stopped))
            };
            s.link.run(work, |s, result, _| match result {
                Ok(()) => s.updates.step = Step::Installed(version),
                Err(e) => s.fail_update(e),
            });
        });
    }

    fn stop_fetching(&mut self, _: &mut Tx) {
        self.updates.stop.store(true, Ordering::Relaxed);
    }

    /// Example pictures: a new version, and one that is installed.
    #[cfg(feature = "demo")]
    pub fn picture_updates(&mut self, at: usize) {
        let source = Source::github(REPOSITORY, &[OWNER], &tty_update::WINDOWS);
        self.updates.github = Some(Arc::new(Github::new(source)));
        let version = Version::new(0, 2, 0);
        self.updates.step = match at {
            0 => Step::Ready(Update {
                version,
                size: 63_000_000,
                sha256: String::new(),
                asset: 0,
            }),
            _ => Step::Installed(version),
        };
        self.dialog = Some(Dialog::Updates);
    }

    #[cfg(test)]
    pub fn restart_with(&mut self, program: PathBuf, tx: &mut Tx) {
        self.updates.program = program;
        self.restart(tx);
    }

    #[cfg(test)]
    pub fn update_error(&self) -> Option<&str> {
        self.updates.error.as_deref()
    }

    /// Starts the new program, which opens the tabs again, and closes this one. The dialog has said
    /// what ends with it.
    fn restart(&mut self, _: &mut Tx) {
        if self.updates.leaves {
            return;
        }
        // The new program reads it while this one may still be open.
        self.remember_size();
        self.remember_tabs();
        let note = self.paths.as_ref().map(|p| p.reopen.clone());
        if let Some(note) = &note
            && let Err(e) = self.open_tabs().leave(note)
        {
            self.updates.error = Some(tf!("Saving open tabs failed. {e}", e));
            return;
        }
        self.updates.leaves = true;
        self.updates.error = None;
        let program = self.updates.program.clone();
        let start = async move { aside(move || Ok(tty_update::start(&program)?)).await };
        self.link.run(start, |s, started, tx| {
            let Err(e) = started else {
                // Closing the last window would ask about the sessions there.
                return if MAC { tx.quit() } else { tx.close_window() };
            };
            if let Some(note) = note {
                let _ = std::fs::remove_file(note);
            }
            s.updates.leaves = false;
            s.remember_tabs();
            s.updates.error = Some(match e {
                Error::Io(e) => tf!("Restart failed. {e}", e),
                e => e.to_string(),
            });
        });
    }
}

fn look_later(link: &Link, wait: Duration) {
    link.run(async move { tokio::time::sleep(wait).await }, |s, (), _| {
        let idle = matches!(s.updates.step, Step::Idle | Step::UpToDate);
        let shown = matches!(s.dialog, Some(Dialog::Updates));
        if idle && !shown && s.settings.look_for_updates {
            s.look_for_update();
        }
        look_later(&s.link, NEXT_LOOK);
    });
}

/// A line in the sidebar, only while there is something to do.
pub fn line(s: &Window, l: &Look) -> Option<El> {
    let words = match &s.updates.step {
        Step::Ready(update) => tf!("Update to {version}", version = update.version),
        Step::Fetching(..) => t("Updating…").into(),
        Step::Installed(_) => t("Restart to update").into(),
        _ => return None,
    };
    let line = row()
        .key("update")
        .w_full()
        .h(30.0)
        .px(8.0)
        .gap(9.0)
        .items_center()
        .radius(6.0)
        .hover_fill(l.hover)
        .role("button")
        .label(t("Update"))
        .child(icon(&icons::DOWNLOAD, 14.0).color(l.accent))
        .child(text(words).font(BODY).color(l.text).truncate().grow(1.0))
        .on_press(Window::show_updates);
    Some(row().w_full().px(8.0).pt(5.0).child(line))
}

/// What the settings show, which opens the rest.
pub fn setting(s: &Window, l: &Look) -> Option<El> {
    s.updates.github.as_ref()?;
    let words = match &s.updates.step {
        Step::Ready(_) => t("Update"),
        Step::Fetching(..) => t("Updating…"),
        Step::Installed(_) => t("Restart"),
        _ => t("Check now"),
    };
    let button = row()
        .key("updates")
        .h(28.0)
        .px(10.0)
        .gap(6.0)
        .items_center()
        .radius(14.0)
        .fill(l.hover)
        .hover_fill(l.active)
        .role("button")
        .label(t("Updates"))
        .child(text(words).font(BODY).color(l.text))
        .child(icon(&icons::CHEVRON_RIGHT, 13.0).color(l.muted))
        .on_press(Window::show_updates);
    Some(button)
}

pub fn about() -> String {
    tf!("This is {NAME} {VERSION}.", NAME, VERSION)
}

pub fn view(s: &Window, l: &'static Look, layer: &mut Vec<El>) {
    let u = &s.updates;
    let first = |button: El| button.key(s.first());
    let close: Act = Window::close_updates;
    let later = |words: &str| primary(l, words, false, close);
    let mut body = col().w_full().gap(12.0);
    let say = |words: &str| paragraph(l, words);
    let foot;
    match &u.step {
        Step::Looking => {
            body = body.child(say(t("Checking…")));
            foot = vec![first(cancel(l, close))];
        }
        Step::Idle => {
            let again = primary(l, t("Try again"), false, |s, _| s.look_for_update());
            foot = vec![cancel(l, close), first(again)];
        }
        Step::UpToDate => {
            body = body.child(say(&tf!("{about} Up to date.", about = about())));
            foot = vec![first(later(t("Close")))];
        }
        Step::Ready(update) => {
            body = body.child(say(&tf!(
                "{NAME} {version} available, {size} MB. {about} Sessions stay open until restart.",
                NAME,
                version = update.version,
                size = update.size.div_ceil(1_000_000),
                about = about(),
            )));
            let go = primary(l, t("Update"), false, Window::fetch_update);
            foot = vec![cancel(l, close), first(go)];
        }
        Step::Fetching(update, size) => {
            let part = *size as f32 / update.size.max(1) as f32;
            let full = el().h_full().w_frac(part.clamp(0.0, 1.0)).radius(2.5);
            let bar = el().w_full().h(5.0).radius(2.5).clip_rounded(2.5);
            body = body
                .child(say(&tf!(
                    "Downloading {NAME} {version}…",
                    NAME,
                    version = update.version
                )))
                .child(bar.fill(l.active).child(full.fill(l.accent)));
            foot = vec![cancel(l, Window::stop_fetching), first(later(t("Hide")))];
        }
        Step::Installed(version) => {
            let (live, unsaved) = (s.live_panes(), s.unsaved_panes());
            let copies = s.copies();
            let ends = match (unsaved, live) {
                (0, _) if copies > 0 => t(" Restart cancels running copies.").into(),
                (0, 0) => String::new(),
                (0, 1) => t(
                    " Restart ends 1 session. Running programs stop, tabs of saved hosts open again.",
                )
                .into(),
                (0, n) => tf!(
                    " Restart ends {n} sessions. Running programs stop, tabs of saved hosts open again.",
                    n
                ),
                (1, _) => t(" Restart discards 1 unsaved file.").into(),
                (n, _) => tf!(" Restart discards {n} unsaved files.", n),
            };
            body = body.child(say(&tf!(
                "{NAME} {version} installed. Active after restart.{ends}",
                NAME,
                version,
                ends
            )));
            let loses = live + unsaved + copies > 0;
            let again = primary(l, t("Restart now"), loses, Window::restart);
            let wait = rune_kit::Button::new(t("Later"))
                .variant(rune_kit::ButtonVariant::Ghost)
                .on_press(close)
                .build(&l.kit);
            // Enter is pressed without reading, so it never ends a session.
            foot = match loses {
                true => vec![first(wait), again],
                false => vec![wait, first(again)],
            };
        }
    }
    if let Some(error) = &u.error {
        let error = text(error.as_str()).font(SMALL).color(l.prod).wrap();
        body = body.child(error.role("alert"));
    }
    s.frame(t("Updates"), 420.0, close)
        .child(body)
        .footer(buttons(foot))
        .build(&l.kit, layer);
}
