//! In a process of its own, because it can't be undone.

#[test]
fn other_programs_can_not_read_the_memory() {
    #[cfg(windows)]
    give_up_rights();
    assert!(tty_safe::is_readable());
    assert!(tty_safe::shield_process());
    assert!(!tty_safe::is_readable());
    // A Mac may well be locked while the tests run, so there it only has to answer.
    let locked = tty_safe::session_locked();
    assert!(!locked || cfg!(target_os = "macos"));
}

/// An administrator can turn on the right to debug every program, which no shield holds up against,
/// as `SECURITY.md` says. GitHub's machines have it on from the start.
#[cfg(windows)]
#[allow(unsafe_code)]
fn give_up_rights() {
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::Security::{AdjustTokenPrivileges, TOKEN_ADJUST_PRIVILEGES};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut token = null_mut();
    // SAFETY: the token is only used after it was opened, and closed once.
    unsafe {
        let opened = OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES, &mut token);
        assert_ne!(opened, 0);
        let done = AdjustTokenPrivileges(token, 1, null(), 0, null_mut(), null_mut());
        CloseHandle(token);
        assert_ne!(done, 0);
    }
}
