//! The whole way with the real Remote Desktop of Windows, as far as it goes without a server: a
//! process of its own, a window in another's window, and an answer when nobody is there.
//!
//! Without the usual test runner, because the process starts this same file again.

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    if std::env::args().nth(1).as_deref() == Some(tty_rdp::ARGUMENT) {
        return tty_rdp::run();
    }
    windows::nobody_is_there();
    windows::closing_it_ends_it();
    println!("both passed");
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod windows {
    use std::net::TcpListener;
    use std::process::Command;
    use std::sync::mpsc::{Receiver, channel};
    use std::time::{Duration, Instant};

    use tty_rdp::{ARGUMENT, Connect, Desktop, News};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, DispatchMessageW, GW_CHILD, GetForegroundWindow, GetWindow,
        MSG, PM_REMOVE, PeekMessageW, WINDOW_EX_STYLE, WS_POPUP,
    };
    use windows::core::w;

    /// Hidden, so that the test can run while somebody uses the computer.
    fn window() -> HWND {
        // SAFETY: a plain call.
        unsafe {
            let (style, class) = (WINDOW_EX_STYLE(0), w!("Static"));
            let name = w!("test");
            CreateWindowExW(
                style, class, name, WS_POPUP, 0, 0, 800, 600, None, None, None, None,
            )
        }
        .expect("a window")
    }

    fn start(window: HWND, port: u16) -> (Desktop, Receiver<News>) {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.arg(ARGUMENT);
        let connect = Connect {
            parent: window.0 as i64,
            width: 800,
            height: 600,
            scale: 100,
            address: "127.0.0.2".into(),
            port,
            user: "nobody".into(),
            password: "nothing".to_owned().into(),
            ..Connect::default()
        };
        let (tell, told) = channel();
        let news = move |new| drop(tell.send(new));
        (Desktop::start(command, connect, news).unwrap(), told)
    }

    /// The window's messages have to go on all the time, as the other process waits for them.
    fn pump() {
        let mut message = MSG::default();
        // SAFETY: the usual loop.
        while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
            // SAFETY: as above.
            unsafe { DispatchMessageW(&message) };
        }
    }

    fn next(told: &Receiver<News>) -> News {
        let begin = Instant::now();
        loop {
            pump();
            if let Ok(new) = told.recv_timeout(Duration::from_millis(20)) {
                return new;
            }
            assert!(begin.elapsed() < Duration::from_secs(60), "no news");
        }
    }

    pub fn nobody_is_there() {
        let window = window();
        // A port that was free a moment ago.
        let free = TcpListener::bind("127.0.0.2:0").unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        let (_desktop, told) = start(window, port);
        match next(&told) {
            News::Ended(end) => {
                assert_eq!(end.code, 516, "{}", end.words);
                assert!(!end.words.is_empty());
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(next(&told), News::Gone);
        // SAFETY: the window is this thread's.
        unsafe { DestroyWindow(window).unwrap() };
    }

    pub fn closing_it_ends_it() {
        let window = window();
        // Takes the connection and never answers.
        let silent = TcpListener::bind("127.0.0.2:0").unwrap();
        let (desktop, told) = start(window, silent.local_addr().unwrap().port());
        let begin = Instant::now();
        // SAFETY: a plain call.
        while unsafe { GetWindow(window, GW_CHILD) }.is_err() {
            pump();
            assert!(begin.elapsed() < Duration::from_secs(30), "no window");
            std::thread::sleep(Duration::from_millis(20));
        }
        silent.set_nonblocking(true).unwrap();
        let _program = loop {
            // The window's messages have to go on here as well.
            pump();
            if let Ok(program) = silent.accept() {
                break program;
            }
            if let Ok(new) = told.try_recv() {
                panic!("over before it connected: {new:?}");
            }
            assert!(begin.elapsed() < Duration::from_secs(30), "no connection");
            std::thread::sleep(Duration::from_millis(20));
        };
        drop(desktop);
        assert!(matches!(next(&told), News::Ended(_)));
        // SAFETY: a plain call.
        assert_ne!(
            unsafe { GetForegroundWindow() },
            window,
            "it came to the front"
        );
        assert_eq!(next(&told), News::Gone);
        // SAFETY: as above.
        unsafe { DestroyWindow(window).unwrap() };
    }
}
