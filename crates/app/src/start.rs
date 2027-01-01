//! What happens when the window can't open. Lux has no console on Windows, so an error that is only
//! printed is one that nobody sees.

use std::any::Any;
use std::ffi::OsString;
use std::panic::{AssertUnwindSafe, catch_unwind};

use rune::MessageDialog;
use tty_core::NAME;
use tty_lang::tf;

/// Lux starts itself with this first when a transparent window did not open.
const SOLID: &str = "--solid-window";

/// Whether this start is the second try, with a solid window. That one needs no DirectX.
#[cfg(windows)]
pub fn is_solid() -> bool {
    std::env::args_os().nth(1).is_some_and(|a| a == SOLID)
}

/// What the user started Lux with.
pub fn arguments() -> impl Iterator<Item = OsString> {
    let mut args = std::env::args_os().skip(1).peekable();
    args.next_if(|a| a == SOLID);
    args
}

/// Runs the app to its end, or says why that failed.
pub fn run(app: impl FnOnce() -> Result<(), String>) {
    match catch_unwind(AssertUnwindSafe(app)) {
        Ok(Ok(())) => {}
        Ok(Err(error)) => failed(&error),
        Err(panic) => end(tf!("{NAME} stopped working", NAME), &words(&*panic)),
    }
}

/// Tries once more with a solid window, or says why there is none. Called as soon as the window
/// fails, because a graphics driver that hangs can keep [`run`] from getting to its end.
pub fn failed(error: &str) -> ! {
    eprintln!("{error}");
    #[cfg(windows)]
    if crate::themes::can_show_through() && start_solid() {
        std::process::exit(1);
    }
    end(tf!("{NAME} could not start", NAME), error)
}

fn end(message: String, detail: &str) -> ! {
    let dialog = MessageDialog::error(message).title(NAME).detail(detail);
    let _ = dialog.try_show();
    std::process::exit(1);
}

/// Another event loop can't run in the same process, so this takes a new one.
#[cfg(windows)]
fn start_solid() -> bool {
    let program = std::env::current_exe();
    program.is_ok_and(|p| {
        let mut again = std::process::Command::new(p);
        again.arg(SOLID).args(arguments()).spawn().is_ok()
    })
}

/// What a panic said.
fn words(panic: &(dyn Any + Send)) -> String {
    let text = panic.downcast_ref::<String>().map(String::as_str);
    let text = text.or_else(|| panic.downcast_ref::<&str>().copied());
    text.unwrap_or_default().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_is_put_in_words() {
        let said = |f: fn()| words(&*catch_unwind(f).unwrap_err());
        assert_eq!(said(|| panic!("no threads")), "no threads");
        assert_eq!(said(|| panic!("no {}", 1 + 1)), "no 2");
        assert_eq!(said(|| std::panic::panic_any(7)), "");
    }

    #[test]
    fn an_app_that_ends_well_says_nothing() {
        run(|| Ok(()));
    }
}
