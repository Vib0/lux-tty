//! Lux's side: starting the process with the desktop, hearing from it, and ending it.

use std::io::{self, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};
use tty_lang::t;

use crate::wire::{Connect, End, News, Order};

/// How often the process is asked whether it still listens.
const BEAT: Duration = Duration::from_secs(3);
/// So many questions without an answer, and it is ended: windows of two processes that sit in each
/// other wait for each other, so one that hangs would soon stop Lux too.
const MISSED: u32 = 4;
/// How long it may take to say goodbye to the server.
const GOODBYE: Duration = Duration::from_secs(3);
/// More news than this in a second is not a person using a desktop.
const MOST_NEWS: u32 = 500;

type Process = Arc<Mutex<Child>>;

/// A desktop in a process of its own. Dropping it ends both.
pub struct Desktop {
    orders: Sender<Order>,
    process: Process,
}

impl Desktop {
    /// Starts `command`, which has to end up in [`crate::run`], and has it connect. `news` is
    /// called from a thread of its own, up to and including [`News::Gone`].
    pub fn start(
        command: Command,
        connect: Connect,
        news: impl FnMut(News) + Send + 'static,
    ) -> io::Result<Desktop> {
        Desktop::start_at(BEAT, command, connect, news)
    }

    fn start_at(
        beat: Duration,
        mut command: Command,
        connect: Connect,
        news: impl FnMut(News) + Send + 'static,
    ) -> io::Result<Desktop> {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let started = command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn();
        let mut child = started?;
        let (into, from) = (child.stdin.take(), child.stdout.take());
        let (Some(into), Some(from)) = (into, from) else {
            return Err(io::Error::other("no pipes"));
        };
        let process = Arc::new(Mutex::new(child));
        let (orders, waiting) = channel();
        // Counts up with each question and goes back to 0 with each answer.
        let missed = Arc::new(AtomicU32::new(0));
        let hears = (process.clone(), missed.clone());
        let parent = connect.parent;
        thread::spawn(move || hear(BufReader::new(from), hears.0, &hears.1, parent, news));
        let speaks = process.clone();
        thread::spawn(move || speak(into, connect, &waiting, beat, &speaks, &missed));
        Ok(Desktop { orders, process })
    }

    pub fn tell(&self, order: Order) {
        #[cfg(windows)]
        if order == Order::FullScreen {
            let_to_front(&self.process);
        }
        // Once it is over nobody listens, and the news say so.
        let _ = self.orders.send(order);
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        self.tell(Order::End);
        let process = self.process.clone();
        // Not left to the thread that speaks, which may be stuck speaking.
        thread::spawn(move || end(&process));
    }
}

/// Windows lets only the program in front put another one there. Full screen is a window of the
/// desktop's process, which would open behind Lux.
#[cfg(windows)]
#[allow(unsafe_code)]
fn let_to_front(process: &Process) {
    use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;
    let id = process.lock().unwrap_or_else(PoisonError::into_inner).id();
    // SAFETY: a plain call.
    let _ = unsafe { AllowSetForegroundWindow(id) };
}

/// Windows turns off Lux's window while Windows' control asks something, and it is the control that
/// turns it on again. One that was ended meanwhile never does.
#[cfg(windows)]
#[allow(unsafe_code)]
fn wake(parent: i64) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
    use windows::Win32::UI::WindowsAndMessaging::{GA_ROOT, GetAncestor};
    // SAFETY: plain calls, which do nothing for a window that is gone.
    unsafe {
        let top = GetAncestor(HWND(parent as isize as *mut _), GA_ROOT);
        let _ = EnableWindow(top, true);
    }
}

fn kill(process: &Process) {
    let mut child = process.lock().unwrap_or_else(PoisonError::into_inner);
    let _ = child.kill();
}

/// Waits for the process, and ends it when that takes too long.
fn end(process: &Process) {
    let begin = Instant::now();
    loop {
        {
            let mut child = process.lock().unwrap_or_else(PoisonError::into_inner);
            if !matches!(child.try_wait(), Ok(None)) {
                return;
            }
            if begin.elapsed() > GOODBYE {
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn speak(
    mut to: impl io::Write,
    connect: Connect,
    orders: &Receiver<Order>,
    beat: Duration,
    process: &Process,
    missed: &AtomicU32,
) {
    let mut order = Order::Connect(Box::new(connect));
    loop {
        if order.send(&mut to).is_err() {
            // It is gone, or the order can't be sent. Without it, there is nothing to wait for.
            return kill(process);
        }
        if order == Order::End {
            return;
        }
        order = match orders.recv_timeout(beat) {
            Ok(order) => order,
            Err(RecvTimeoutError::Timeout) => {
                if missed.fetch_add(1, Ordering::Relaxed) >= MISSED {
                    return kill(process);
                }
                Order::Ping
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
    }
}

fn hear(
    mut from: impl io::Read,
    process: Process,
    missed: &AtomicU32,
    #[cfg_attr(not(windows), allow(unused_variables))] parent: i64,
    mut news: impl FnMut(News),
) {
    let mut ended = false;
    let (mut second, mut count) = (Instant::now(), 0);
    // Whatever it says that makes no sense is the end of it.
    while let Ok(Some(new)) = News::read(&mut from) {
        if second.elapsed() > Duration::from_secs(1) {
            (second, count) = (Instant::now(), 0);
        }
        count += 1;
        if count > MOST_NEWS {
            break;
        }
        match new {
            News::Pong => missed.store(0, Ordering::Relaxed),
            _ if ended => {}
            new => {
                ended = matches!(new, News::Ended(_));
                news(new);
            }
        }
        if ended {
            break;
        }
    }
    if !ended {
        let words = match missed.load(Ordering::Relaxed) >= MISSED {
            true => t("Remote Desktop stopped responding"),
            false => t("Remote Desktop ended unexpectedly"),
        };
        news(News::Ended(End {
            code: 0,
            words: words.into(),
        }));
    }
    end(&process);
    #[cfg(windows)]
    wake(parent);
    news(News::Gone);
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// What is heard from a shell that stands in for the process, up to its end.
    fn heard(
        script: &str,
        beat: Duration,
        then: impl FnOnce(Desktop) -> Option<Desktop>,
    ) -> Vec<News> {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        let (tell, told) = channel();
        let news = move |new| tell.send(new).unwrap();
        let desktop = Desktop::start_at(beat, command, Connect::default(), news).unwrap();
        let desktop = then(desktop);
        let mut all = Vec::new();
        while let Ok(new) = told.recv_timeout(Duration::from_secs(20)) {
            all.push(new);
        }
        drop(desktop);
        assert_eq!(all.pop(), Some(News::Gone));
        all
    }

    fn unexpected(news: &[News]) -> bool {
        matches!(news, [.., News::Ended(End { code: 0, words })] if words.contains("unexpectedly"))
    }

    const LONG: Duration = Duration::from_secs(60);
    /// The start of a message with nothing but its kind, for `printf`.
    const PLAIN: &str = r"\001\000\000\000";

    #[test]
    fn the_end_comes_last_and_once() {
        let news = heard(&format!("printf '{PLAIN}\\000'; exit 3"), LONG, Some);
        assert_eq!(news[0], News::Connected);
        assert!(news.len() == 2 && unexpected(&news), "{news:?}");
    }

    #[test]
    fn nonsense_ends_it() {
        // It would go on for a minute.
        let news = heard(&format!("printf '{PLAIN}\\143'; sleep 60"), LONG, Some);
        assert!(news.len() == 1 && unexpected(&news), "{news:?}");
    }

    #[test]
    fn a_flood_ends_it() {
        let news = heard(
            &format!("while printf '{PLAIN}\\001'; do :; done"),
            LONG,
            Some,
        );
        assert!(unexpected(&news));
        assert!(news.len() < 5000);
    }

    #[test]
    fn one_that_hangs_is_ended() {
        let news = heard("exec sleep 60", Duration::from_millis(50), Some);
        let [News::Ended(end)] = news.as_slice() else {
            panic!("{news:?}");
        };
        assert!(end.words.contains("stopped responding"));
    }

    #[test]
    fn closing_it_ends_a_process_that_does_not_listen() {
        let begin = Instant::now();
        let news = heard("exec sleep 60", LONG, |desktop| {
            drop(desktop);
            None
        });
        assert!(unexpected(&news));
        assert!(begin.elapsed() < GOODBYE * 3);
    }
}
