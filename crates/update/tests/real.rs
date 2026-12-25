//! The real GitHub: `cargo test -p tty-update -- --ignored`

use tty_update::{Error, Github, Source, Version, WINDOWS};

#[test]
#[ignore = "needs the network"]
fn github_answers_without_a_sign_in() {
    let latest = |repository| {
        Github::new(Source::github(repository, &[], &WINDOWS)).newer(&Version::new(0, 0, 0))
    };
    // Releases, but none with our files.
    assert!(matches!(latest("rust-lang/rust"), Ok(None)));
    assert!(matches!(latest("rust-lang/not-there"), Err(Error::Gone)));
}
