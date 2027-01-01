//! The bar that says how busy the host in use is, and the overview of its disks.

use std::time::{Duration, Instant};
use tty_lang::{t, tf};

use rune::{Color, Cursor, El, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit::ScrollBar as _;
use tty_core::usage::{ANSWERED, ASK_DISKS, ASK_USAGE, Disk, FULL, HIGH, HISTORY, WATCH};
use tty_core::{GuestKind, Usage};
use tty_ssh::{RemotePath, Watch};

use crate::actions::Action;
use crate::dialogs::{Dialog, paragraph};
use crate::files::size;
use crate::icons;
use crate::layout::PaneId;
use crate::look::{BODY, GAP, Look, SMALL, STRONG};
use crate::state::{Pane, Run, Source, Window};

const PACE: Duration = Duration::from_secs(3);
/// Two readings make the first figure for the processor, so the second comes soon.
const SOON: Duration = Duration::from_millis(700);
/// How long what is known about the disks will do.
const DISKS: Duration = Duration::from_secs(30);
/// After this long without a look, the figures start over.
const PAUSE: Duration = Duration::from_secs(12);
/// Until the next try where the server had no room for the question.
const FULL_WAIT: Duration = Duration::from_secs(15);
const BAR: f32 = 26.0;

/// What is known about the machine a pane is on.
#[derive(Default)]
pub struct Monitor {
    pub usage: Usage,
    /// Lent to the question that is on its way.
    watch: Option<Watch>,
    /// A question is on its way, or waits for its turn.
    busy: bool,
    /// When it answered last, and when it told about its disks.
    seen: Option<Instant>,
    disks: Option<Instant>,
    /// Questions in a row that got no good answer.
    failed: u32,
    /// The server lets no more run over this connection for now.
    no_room: bool,
}

#[cfg(feature = "demo")]
impl Monitor {
    #[cfg(test)]
    pub fn full() -> Monitor {
        Monitor {
            no_room: true,
            ..Monitor::default()
        }
    }

    pub fn picture(usage: Usage) -> Monitor {
        Monitor {
            usage,
            seen: Some(Instant::now()),
            ..Monitor::default()
        }
    }
}

impl Monitor {
    /// It can't say. Asked again only after connecting again.
    fn is_silent(&self) -> bool {
        self.failed > if self.seen.is_none() { 0 } else { 3 }
    }
}

/// The host a pane's figures are of, when that is not what its header names. A Podman or Docker
/// container only sees its host's, and a virtual machine can't be looked into.
fn elsewhere(pane: &Pane) -> Option<&str> {
    match &pane.source {
        Source::Guest(_, guest) if guest.kind != GuestKind::Lxc => Some(pane.machine()),
        _ => None,
    }
}

/// Whether its machine can be asked. A desktop's connection may only be to a host on the way.
fn has_figures(pane: &Pane) -> bool {
    pane.host().is_some() && !pane.is_desktop()
}

impl Window {
    /// The pane whose machine the bar is about.
    fn usage_pane(&self) -> Option<PaneId> {
        let id = self.focused()?;
        let id = match &self.panes.get(&id)?.editor {
            Some(editor) => editor.from,
            None => id,
        };
        self.panes.get(&id).is_some_and(has_figures).then_some(id)
    }

    /// Asks the machine in use how it is doing, again and again, for as long as it is in use.
    pub fn watch_usage(&mut self) {
        if let Some(id) = self.usage_pane() {
            self.ask_usage(id, Duration::ZERO);
        }
    }

    fn ask_usage(&mut self, id: PaneId, wait: Duration) {
        if !self.settings.show_usage || self.usage_pane() != Some(id) {
            return;
        }
        let Some(pane) = self.panes.get_mut(&id).filter(|p| p.is_live()) else {
            return;
        };
        let Some(connection) = pane.connection.clone() else {
            return;
        };
        let inside = match &pane.source {
            Source::Guest(_, guest) if guest.kind == GuestKind::Lxc => guest.inside(),
            Source::Guest(_, guest) => guest.lxc.as_ref().and_then(|l| l.inside().ok()),
            Source::Mux(..) => pane.inside(),
            _ => None,
        };
        let start = pane.start_count();
        let monitor = &mut pane.monitor;
        if monitor.busy || monitor.is_silent() {
            return;
        }
        monitor.busy = true;
        if monitor.seen.is_some_and(|at| at.elapsed() > PAUSE) {
            monitor.usage.pause();
        }
        let disks = monitor.disks.is_none_or(|at| at.elapsed() > DISKS);
        let watch = monitor.watch.take();
        let work = async move {
            tokio::time::sleep(wait).await;
            let mut watch = match watch {
                Some(watch) => watch,
                None => connection.watch(inside.as_deref(), WATCH).await?,
            };
            drop(connection);
            let question = if disks { ASK_DISKS } else { ASK_USAGE };
            let answer = watch.ask(question, ANSWERED).await?;
            Ok::<_, tty_ssh::Error>((watch, answer, Instant::now()))
        };
        self.link.run(work, move |s, result, _| {
            let Some(pane) = s.panes.get_mut(&id) else {
                return;
            };
            // After the end, its watch would hold the connection.
            if pane.start_count() != start || !pane.is_live() {
                return;
            }
            let monitor = &mut pane.monitor;
            monitor.busy = false;
            monitor.no_room = matches!(&result, Err(e) if e.is_no_room());
            match result {
                Ok((watch, answer, at)) if monitor.usage.read(&answer, at) => {
                    monitor.watch = Some(watch);
                    monitor.seen = Some(at);
                    monitor.failed = 0;
                    if disks {
                        monitor.disks = Some(at);
                    }
                }
                _ if monitor.no_room => {}
                _ => monitor.failed += 1,
            }
            let wait = match monitor.usage.net {
                _ if monitor.no_room => FULL_WAIT,
                None => SOON,
                Some(_) => PACE,
            };
            s.ask_usage(id, wait);
            // Not asked again for now. The server lets only a few of these run.
            if let Some(pane) = s.panes.get_mut(&id).filter(|p| !p.monitor.busy) {
                pane.monitor.watch = None;
            }
        });
    }

    pub fn toggle_usage(&mut self) {
        self.settings.show_usage = !self.settings.show_usage;
        self.save_settings();
        self.watch_usage();
    }

    pub fn show_disks(&mut self, tx: &mut Tx) {
        let known = self.usage_pane().filter(|id| {
            let monitor = self.panes.get(id).map(|p| &p.monitor);
            monitor.is_some_and(|m| !m.usage.disks.is_empty())
        });
        match known {
            Some(id) => {
                if let Some(pane) = self.panes.get_mut(&id) {
                    pane.monitor.disks = None;
                }
                self.show(Dialog::Disks(id), tx);
            }
            None if !self.settings.show_usage => {
                self.say(t("Enable Monitoring in settings first"));
            }
            None => self.say(t("No disk data")),
        }
    }
}

fn level(l: &Look, part: f32) -> Option<Color> {
    match part {
        _ if part >= FULL => Some(l.prod),
        _ if part >= HIGH => Some(l.test),
        _ => None,
    }
}

fn percent(part: f32) -> String {
    format!("{:.0}%", part * 100.0)
}

fn meter(l: &Look, part: f32, height: f32) -> El {
    el().h(height)
        .radius(height / 2.0)
        .fill(l.active)
        .clip_rounded(height / 2.0)
        .child(
            el().h_full()
                .w_frac(part.clamp(0.0, 1.0))
                .radius(height / 2.0)
                .fill(level(l, part).unwrap_or(l.accent)),
        )
}

/// The bar under a tab's panes. It has its place as soon as one of them connects to a host, so that
/// nothing moves when the figures come. After the last connection there is nothing to show.
pub fn bar(s: &Window, l: &'static Look) -> Option<El> {
    let over = |pane: &Pane| matches!(pane.run, Run::Failed { .. } | Run::Ended(_));
    let remote = |id: &PaneId| s.panes.get(id).is_some_and(|p| has_figures(p) && !over(p));
    let from = |id: &PaneId| s.panes.get(id)?.editor.as_ref().map(|e| e.from);
    let mut panes = s.tab()?.layout.panes().into_iter();
    if !s.settings.show_usage || !panes.any(|id| remote(&from(&id).unwrap_or(id))) {
        return None;
    }
    let base = row()
        .key("usage")
        .w_full()
        .fill(l.edge)
        .h(BAR)
        .pl(12.0)
        .pr(12.0 + GAP)
        .pb(4.0)
        .gap(20.0)
        .items_center()
        .clip_rounded(0.0);
    let Some(pane) = s.usage_pane().and_then(|id| s.panes.get(&id)) else {
        return Some(base);
    };
    let monitor = &pane.monitor;
    let words = if monitor.no_room {
        Some(t("No monitoring: too many sessions on this connection"))
    } else if monitor.is_silent() {
        Some(t("Monitoring not supported on this host"))
    } else {
        None
    };
    if let Some(words) = words.filter(|_| pane.is_live()) {
        return Some(base.child(text(words).font(SMALL).color(l.faint)));
    }
    if monitor.seen.is_none() || !pane.is_live() {
        return Some(base);
    }
    Some(base.children(figures(l, pane, &monitor.usage)))
}

fn figures(l: &'static Look, pane: &Pane, usage: &Usage) -> Vec<El> {
    let name = |name: &str| text(name).font(SMALL).color(l.faint);
    let value = |value: String, part: f32| {
        let ink = level(l, part).unwrap_or(l.muted);
        text(value).font(SMALL).color(ink)
    };
    let group = |key: &str| row().key(key).gap(7.0).items_center();
    let mut out = Vec::new();
    out.extend(elsewhere(pane).map(name));

    let now = usage.cpu.back().copied();
    let [one, five, fifteen] = usage.load;
    let cores = match usage.cores {
        1 => t("1 processor").into(),
        n => tf!("{n} processors", n),
    };
    out.push(
        group("cpu")
            .child(name("CPU"))
            .child(history(l, usage))
            .child(value(now.map_or("–".into(), percent), now.unwrap_or(0.0)).w(30.0))
            .help(tf!(
                "{cores}. Load {one}, {five}, {fifteen}. {up}",
                cores,
                one = format!("{one:.2}"),
                five = format!("{five:.2}"),
                fifteen = format!("{fifteen:.2}"),
                up = up(usage.up)
            )),
    );
    let memory = usage.memory;
    let swap = match usage.swap.total {
        0 => t("No swap").into(),
        total => tf!(
            "Swap: {used} of {total}",
            used = size(usage.swap.used),
            total = size(total)
        ),
    };
    out.push(
        group("memory")
            .child(name(t("Memory")))
            .child(meter(l, memory.part(), 4.0).w(44.0))
            .child(value(
                tf!(
                    "{used} of {total}",
                    used = size(memory.used),
                    total = size(memory.total)
                ),
                memory.part(),
            ))
            .help(swap),
    );
    // The system's disk, and another one that needs a look.
    let main = usage.root().or(usage.disks.first());
    let worst = usage.fullest().filter(|d| d.worst() >= HIGH);
    let worst = worst.filter(|w| main.is_none_or(|m| m.at != w.at));
    let shown = main.into_iter().chain(worst).map(|disk| {
        row()
            .gap(7.0)
            .items_center()
            .child(name(&disk.at).truncate().max_w(140.0))
            .child(meter(l, disk.worst(), 4.0).w(44.0))
            .child(value(percent(disk.worst()), disk.worst()))
    });
    if main.is_some() {
        out.push(
            group("disks")
                .h(20.0)
                .px(7.0)
                .radius(6.0)
                .hover_fill(l.hover)
                .role("button")
                .label(t("Disks"))
                .help(t("Show all disks"))
                .child(icon(&icons::HARD_DRIVE, 13.0).color(l.faint))
                .child(row().gap(14.0).items_center().children(shown))
                .on_press(|s: &mut Window, tx: &mut Tx| s.act(Action::Disks, tx)),
        );
    }
    out.push(el().grow(1.0));
    if let Some([down, up]) = usage.net {
        let rate = |bytes: f64| text(format!("{}/s", size(bytes as u64)));
        let rate = |bytes| rate(bytes).font(SMALL).color(l.muted).w(62.0);
        out.push(
            group("net")
                .child(name("↓"))
                .child(rate(down))
                .child(name("↑"))
                .child(rate(up))
                .help(t("Network, in and out")),
        );
    }
    out
}

/// How busy the processor was, a bar for each reading.
fn history(l: &Look, usage: &Usage) -> El {
    let empty = HISTORY - usage.cpu.len();
    let parts = std::iter::repeat_n(0.0, empty).chain(usage.cpu.iter().copied());
    let bars = parts.map(|part: f32| {
        let ink = level(l, part).unwrap_or(l.accent);
        el().w(2.0)
            .h((part * 12.0).max(1.0))
            .radius(1.0)
            .fill(if part > 0.0 { ink } else { l.active })
    });
    row().h(12.0).gap(1.0).items_end().children(bars)
}

fn up(seconds: u64) -> String {
    match seconds / 60 {
        1 => t("Up 1 minute").into(),
        n @ 0..60 => tf!("Up {n} minutes", n),
        60..120 => t("Up 1 hour").into(),
        n @ 120..1440 => tf!("Up {n} hours", n = n / 60),
        1440..2880 => t("Up 1 day").into(),
        n => tf!("Up {n} days", n = n / 1440),
    }
}

/// Every disk of a pane's machine.
pub fn disks(s: &Window, l: &'static Look, id: PaneId, layer: &mut Vec<El>) {
    let Some(pane) = s.panes.get(&id) else { return };
    // A Podman container sees its host's disks, whose folders are not in its files.
    let opens = pane.has_files() && elsewhere(pane).is_none();
    let name = elsewhere(pane).unwrap_or(pane.name());
    let disks = &pane.monitor.usage.disks;
    let list = col()
        .key("disks")
        .w_full()
        .max_h(460.0)
        .gap(2.0)
        .children(disks.iter().map(|disk| disk_row(l, id, disk, opens)))
        .scroll(ScrollSpec::default())
        .scroll_bar(&l.kit);
    let mut frame = s
        .frame(&tf!("Disks of {name}", name), 520.0, Window::close_dialog)
        .child(list);
    if opens {
        frame = frame.child(paragraph(l, t("Click a disk to browse it.")).pt(6.0));
    }
    frame.build(&l.kit, layer);
}

fn disk_row(l: &'static Look, id: PaneId, disk: &Disk, opens: bool) -> El {
    let small = |words: String, ink| text(words).font(SMALL).color(ink);
    let ink = level(l, disk.part());
    let head = row()
        .w_full()
        .gap(12.0)
        .items_center()
        .child(
            text(disk.at.as_str())
                .font(STRONG)
                .color(l.text)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .child(
            text(tf!("{free} free", free = size(disk.free)))
                .font(BODY)
                .color(ink.unwrap_or(l.text)),
        );
    let used = tf!(
        "{used} of {disk} used, {part}",
        used = size(disk.used),
        disk = size(disk.size),
        part = percent(disk.part())
    );
    let about = row()
        .w_full()
        .gap(12.0)
        .items_center()
        .child(
            small(
                tf!("{kind} on {device}", kind = disk.kind, device = disk.device),
                l.faint,
            )
            .truncate()
            .grow(1.0)
            .min_w(0.0),
        )
        .child(small(used, l.muted));
    let files = disk.files.filter(|f| *f >= HIGH).map(|part| {
        let words = tf!("Inodes {part} used", part = percent(part));
        small(words, level(l, part).unwrap_or(l.muted)).wrap()
    });
    let base = col()
        .key(format!("disk-{}", disk.at))
        .w_full()
        .px(10.0)
        .py(10.0)
        .gap(7.0)
        .radius(8.0)
        .cursor(Cursor::Default)
        .child(head)
        .child(meter(l, disk.part(), 5.0).w_full())
        .child(about)
        .children(files);
    if !opens {
        return base;
    }
    let at = disk.at.clone();
    base.hover_fill(l.hover)
        .role("button")
        .label(tf!("Show the files in {at}", at))
        .on_press(move |s: &mut Window, tx: &mut Tx| {
            s.close_dialog(tx);
            if let Some(folder) = RemotePath::absolute(&at) {
                s.show_folder(id, folder);
            }
        })
}

#[cfg(test)]
mod tests {
    use super::up;

    #[test]
    fn time_since_the_start_stays_short() {
        assert_eq!(up(59), "Up 0 minutes");
        assert_eq!(up(3_700), "Up 1 hour");
        assert_eq!(up(86_400 * 34), "Up 34 days");
    }
}
