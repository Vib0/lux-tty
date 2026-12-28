//! Shells with administrator rights. Windows asks the user first (UAC), and shows the shell in a
//! window of its own: nothing in Lux gets those rights, or can type into such a shell.

use crate::Shell;

/// Whether this one can be opened with administrator rights.
pub fn can_be_admin(shell: &Shell) -> bool {
    cfg!(windows) && NAMES.contains(&shell.name.as_str())
}

/// Shells of Windows itself or in folders that only administrators can write to.
const NAMES: [&str; 3] = ["PowerShell", "Windows PowerShell", "Command Prompt"];

/// Opens a shell with administrator rights. Waits for the user's answer to Windows' question.
/// `Ok(false)` when they said no.
pub fn open_as_admin(name: &str) -> Result<bool, String> {
    #[cfg(windows)]
    return windows::open(name);
    #[cfg(not(windows))]
    Err(tty_lang::tf!(
        "{name} can't be opened as administrator here",
        name
    ))
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod windows {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::PathBuf;
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Foundation::{ERROR_CANCELLED, GetLastError};
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoTaskMemFree,
        CoUninitialize,
    };
    use windows_sys::Win32::UI::Shell::{
        FOLDERID_ProgramFiles, FOLDERID_System, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC,
        SHELLEXECUTEINFOW, SHGetKnownFolderPath, ShellExecuteExW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SW_SHOWNORMAL};
    use windows_sys::core::GUID;

    fn wide(text: impl Into<OsString>) -> Vec<u16> {
        text.into().encode_wide().chain([0]).collect()
    }

    /// A folder of Windows. Asked for, as another program may have started Lux with other ones in
    /// its environment.
    fn folder(which: &GUID) -> Option<PathBuf> {
        let mut path = null_mut();
        // SAFETY: on success the path ends with a zero. It is freed once, as its owner has to do in
        // any case.
        unsafe {
            let result = SHGetKnownFolderPath(which, 0, null_mut(), &mut path);
            let found = (result >= 0 && !path.is_null()).then(|| {
                let long = (0..).take_while(|i| *path.add(*i) != 0).count();
                OsString::from_wide(std::slice::from_raw_parts(path, long)).into()
            });
            CoTaskMemFree(path.cast());
            found
        }
    }

    pub fn open(name: &str) -> Result<bool, String> {
        let missing = || tty_lang::tf!("{name} was not found", name);
        let system = folder(&FOLDERID_System).ok_or_else(missing)?;
        let (program, args) = match name {
            "PowerShell" => {
                let programs = folder(&FOLDERID_ProgramFiles).ok_or_else(missing)?;
                (programs.join(r"PowerShell\7\pwsh.exe"), "-NoLogo")
            }
            "Windows PowerShell" => (
                system.join(r"WindowsPowerShell\v1.0\powershell.exe"),
                "-NoLogo",
            ),
            "Command Prompt" => (system.join("cmd.exe"), ""),
            _ => return Err(missing()),
        };
        if !program.exists() {
            return Err(missing());
        }
        let (verb, args) = (wide("runas"), wide(args));
        // Not the user's own folder, where any program could have put something to be loaded.
        let (program, system) = (wide(program), wide(system));
        // SAFETY: all texts end with a zero and outlive the call. COM is let go of only if it was
        // taken here.
        unsafe {
            let com = CoInitializeEx(
                null(),
                (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
            );
            let mut info = SHELLEXECUTEINFOW {
                cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
                fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
                // Without a window, the question may only blink in the taskbar.
                hwnd: GetForegroundWindow(),
                lpVerb: verb.as_ptr(),
                lpFile: program.as_ptr(),
                lpParameters: args.as_ptr(),
                lpDirectory: system.as_ptr(),
                nShow: SW_SHOWNORMAL,
                ..Default::default()
            };
            let opened = ShellExecuteExW(&mut info) != 0;
            let error = if opened { 0 } else { GetLastError() };
            if com >= 0 {
                CoUninitialize();
            }
            match error {
                0 if opened => Ok(true),
                ERROR_CANCELLED => Ok(false),
                code => Err(std::io::Error::from_raw_os_error(code as i32).to_string()),
            }
        }
    }
}
