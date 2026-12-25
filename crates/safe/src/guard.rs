//! Keeping the key out of the reach of other programs and off the disk, as far as the system
//! allows. All `unsafe` of this crate is here, and each part only asks the system for something.

use zeroize::Zeroize;

/// The key has a memory page to itself, so that locking the page affects nothing else.
#[cfg_attr(not(target_os = "macos"), repr(C, align(4096)))]
#[cfg_attr(target_os = "macos", repr(C, align(16384)))]
struct Page([u8; PAGE]);

/// Macs with Apple's processors have larger pages.
const PAGE: usize = if cfg!(target_os = "macos") {
    16384
} else {
    4096
};

/// The key of an open safe. Its page stays out of the page file, and is wiped at the end.
pub struct Key(Box<Page>);

impl Key {
    pub fn empty() -> Key {
        let mut page = Box::new(Page([0; PAGE]));
        // Best effort: the safe works without, it is just one guard less.
        system::keep_in_memory(page.0.as_mut_ptr(), page.0.len());
        Key(page)
    }

    pub fn bytes(&self) -> &[u8; 32] {
        self.0.0.first_chunk().expect("a page is longer")
    }

    pub fn bytes_mut(&mut self) -> &mut [u8; 32] {
        self.0.0.first_chunk_mut().expect("a page is longer")
    }

    /// Takes the same time wherever they differ.
    pub fn same(&self, other: &Key) -> bool {
        let pairs = self.bytes().iter().zip(other.bytes());
        std::hint::black_box(pairs.fold(0, |all, (a, b)| all | (a ^ b))) == 0
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        self.0.0.zeroize();
        system::let_go(self.0.0.as_mut_ptr(), self.0.0.len());
    }
}

/// Call once at the start. Keeps other programs of the same user from reading this one's memory,
/// and its memory out of crash reports. Someone with administrator rights still can.
pub fn shield_process() -> bool {
    system::shield_process()
}

/// The user locked the computer or left the session.
pub fn session_locked() -> bool {
    system::session_locked()
}

#[cfg(windows)]
mod system {
    use std::ptr::null_mut;

    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree};
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{
        DACL_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, SetKernelObjectSecurity,
    };
    use windows_sys::Win32::System::ErrorReporting::{
        WER_FAULT_REPORTING_FLAG_NOHEAP, WerSetFlags,
    };
    use windows_sys::Win32::System::Memory::{VirtualLock, VirtualUnlock};
    use windows_sys::Win32::System::RemoteDesktop::{
        WTS_CURRENT_SESSION, WTSActive, WTSFreeMemory, WTSINFOEXW, WTSQuerySessionInformationW,
        WTSSessionInfoEx,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcessId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    pub fn keep_in_memory(at: *mut u8, size: usize) {
        // SAFETY: the range is one live allocation.
        unsafe { VirtualLock(at.cast(), size) };
    }

    pub fn let_go(at: *mut u8, size: usize) {
        // SAFETY: the same range as was locked, still allocated.
        unsafe { VirtualUnlock(at.cast(), size) };
    }

    /// SYNCHRONIZE, PROCESS_QUERY_LIMITED_INFORMATION and, for the first two, PROCESS_TERMINATE.
    /// `OW` is whoever owns the process: naming it takes away the owner's usual right to
    /// change this very list. Reading memory is not in it for anyone but the system itself.
    const WHO_MAY: &str = "D:P(A;;0x101001;;;OW)(A;;0x101001;;;BA)(A;;0x101000;;;IU)(A;;GA;;;SY)";

    pub fn shield_process() -> bool {
        let text: Vec<u16> = WHO_MAY.encode_utf16().chain([0]).collect();
        let mut descriptor = null_mut();
        // SAFETY: plain calls with a zero-terminated text and a result that is freed once.
        unsafe {
            WerSetFlags(WER_FAULT_REPORTING_FLAG_NOHEAP);
            let made = ConvertStringSecurityDescriptorToSecurityDescriptorW(
                text.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            );
            if made == 0 {
                return false;
            }
            let what = DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION;
            let this = windows_sys::Win32::System::Threading::GetCurrentProcess();
            let set = SetKernelObjectSecurity(this, what, descriptor);
            LocalFree(descriptor.cast());
            set != 0
        }
    }

    pub fn session_locked() -> bool {
        const LOCKED: i32 = 0;
        let (mut info, mut size) = (null_mut(), 0);
        // SAFETY: the system allocates the answer, which is read within its size and freed once.
        unsafe {
            let asked = WTSQuerySessionInformationW(
                null_mut(),
                WTS_CURRENT_SESSION,
                WTSSessionInfoEx,
                &mut info,
                &mut size,
            );
            if asked == 0 || info.is_null() {
                return false;
            }
            let mut away = false;
            if size as usize >= size_of::<WTSINFOEXW>() {
                let info = &*info.cast::<WTSINFOEXW>();
                let level = info.Data.WTSInfoExLevel1;
                away = info.Level == 1
                    && (level.SessionFlags == LOCKED || level.SessionState != WTSActive);
            }
            WTSFreeMemory(info.cast());
            away
        }
    }

    /// Whether this process could be opened for reading its memory, as another program would.
    pub fn is_readable() -> bool {
        const PROCESS_VM_READ: u32 = 0x10;
        // SAFETY: a handle that is closed when there is one.
        unsafe {
            let access = PROCESS_VM_READ | PROCESS_QUERY_LIMITED_INFORMATION;
            let handle = OpenProcess(access, 0, GetCurrentProcessId());
            !handle.is_null() && CloseHandle(handle) != 0
        }
    }
}

#[cfg(unix)]
mod system {
    pub fn keep_in_memory(at: *mut u8, size: usize) {
        // SAFETY: the range is one live allocation.
        unsafe {
            libc::mlock(at.cast(), size);
            #[cfg(target_os = "linux")]
            libc::madvise(at.cast(), size, libc::MADV_DONTDUMP);
        }
    }

    pub fn let_go(at: *mut u8, size: usize) {
        // SAFETY: the same range as was locked, still allocated.
        unsafe {
            #[cfg(target_os = "linux")]
            libc::madvise(at.cast(), size, libc::MADV_DODUMP);
            libc::munlock(at.cast(), size);
        }
    }

    pub fn shield_process() -> bool {
        #[cfg(target_os = "linux")]
        // SAFETY: a plain call.
        return unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0) } == 0;
        #[cfg(target_os = "macos")]
        return super::mac::shield_process();
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        false
    }

    pub fn session_locked() -> bool {
        #[cfg(target_os = "macos")]
        return super::mac::session_locked();
        #[cfg(not(target_os = "macos"))]
        false
    }

    /// Whether another program of the same user could read this one's memory.
    pub fn is_readable() -> bool {
        #[cfg(target_os = "linux")]
        // SAFETY: a plain call.
        return unsafe { libc::prctl(libc::PR_GET_DUMPABLE) } != 0;
        #[cfg(target_os = "macos")]
        return !super::mac::is_shielded();
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        true
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::{CStr, c_char, c_void};
    use std::ptr::null;

    const UTF8: u32 = 0x0800_0100;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithCString(
            allocator: *const c_void,
            text: *const c_char,
            encoding: u32,
        ) -> *const c_void;
        fn CFDictionaryGetValue(dictionary: *const c_void, key: *const c_void) -> *const c_void;
        fn CFGetTypeID(of: *const c_void) -> usize;
        fn CFBooleanGetTypeID() -> usize;
        fn CFBooleanGetValue(boolean: *const c_void) -> u8;
        fn CFRelease(what: *const c_void);
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGSessionCopyCurrentDictionary() -> *const c_void;
    }

    /// No debugger can attach, and nothing is written to the disk after a crash. What keeps other
    /// programs of the user from the memory is macOS itself, for a program signed with the hardened
    /// runtime. `scripts/mac-package.sh` signs Lux so.
    pub fn shield_process() -> bool {
        let none = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: plain calls; the limit is only read.
        unsafe {
            let no_dump = libc::setrlimit(libc::RLIMIT_CORE, &none) == 0;
            libc::ptrace(libc::PT_DENY_ATTACH, 0, std::ptr::null_mut(), 0) == 0 && no_dump
        }
    }

    /// Whether [`shield_process`] was here.
    pub fn is_shielded() -> bool {
        // SAFETY: the limit is a plain structure for which all zeros are valid.
        unsafe {
            let mut core: libc::rlimit = std::mem::zeroed();
            libc::getrlimit(libc::RLIMIT_CORE, &mut core) == 0 && core.rlim_max == 0
        }
    }

    /// The screen is locked, or another user has it.
    pub fn session_locked() -> bool {
        // SAFETY: the dictionary and the key are checked and released once. What is in the
        // dictionary belongs to it, and is only read while it is there.
        unsafe {
            let session = CGSessionCopyCurrentDictionary();
            if session.is_null() {
                // Nobody is signed in to a screen, as on a computer for tests.
                return false;
            }
            let is = |name: &CStr| {
                let key = CFStringCreateWithCString(null(), name.as_ptr(), UTF8);
                if key.is_null() {
                    return None;
                }
                let value = CFDictionaryGetValue(session, key);
                CFRelease(key);
                let known = !value.is_null() && CFGetTypeID(value) == CFBooleanGetTypeID();
                known.then(|| CFBooleanGetValue(value) != 0)
            };
            let locked = is(c"CGSSessionScreenIsLocked") == Some(true)
                || is(c"kCGSSessionOnConsoleKey") == Some(false);
            CFRelease(session);
            locked
        }
    }
}

/// Whether other programs of the user can read this one's memory. For tests, and to know.
pub fn is_readable() -> bool {
    system::is_readable()
}
