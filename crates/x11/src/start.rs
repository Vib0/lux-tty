//! Starting the X server with as few rights as it can work with. All `unsafe` of this crate is
//! here.
//!
//! What a server sends is read by a large C program, so a hole in it has to be expected. The
//! program runs at low integrity, without privileges and in a job: it can't change the user's
//! files, reach into other programs or their windows, read or write the clipboard, start more than
//! a few programs, or outlive Lux.

use std::ffi::{OsStr, c_void};
use std::io::{self, BufRead, BufReader};
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::mpsc;
use std::time::Duration;
use tty_lang::t;

use windows_sys::Win32::Foundation::{
    HANDLE, HANDLE_FLAG_INHERIT, LocalFree, SetHandleInformation, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, ConvertStringSidToSidW, SDDL_REVISION_1,
    SE_FILE_OBJECT, SetNamedSecurityInfoW,
};
use windows_sys::Win32::Security::{
    CreateRestrictedToken, DISABLE_MAX_PRIVILEGE, GetSecurityDescriptorDacl,
    GetSecurityDescriptorSacl, GetTokenInformation, LABEL_SECURITY_INFORMATION, LUA_TOKEN,
    SID_AND_ATTRIBUTES, SetTokenInformation, TOKEN_ADJUST_DEFAULT, TOKEN_ASSIGN_PRIMARY,
    TOKEN_DEFAULT_DACL, TOKEN_DUPLICATE, TOKEN_MANDATORY_LABEL, TOKEN_OWNER, TOKEN_QUERY,
    TOKEN_USER, TokenDefaultDacl, TokenIntegrityLevel, TokenOwner, TokenUser,
};
use windows_sys::Win32::System::JobObjects::{
    CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION,
    JOB_OBJECT_LIMIT_JOB_MEMORY, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_UILIMIT_DESKTOP,
    JOB_OBJECT_UILIMIT_DISPLAYSETTINGS, JOB_OBJECT_UILIMIT_EXITWINDOWS,
    JOB_OBJECT_UILIMIT_GLOBALATOMS, JOB_OBJECT_UILIMIT_HANDLES, JOB_OBJECT_UILIMIT_READCLIPBOARD,
    JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS, JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
    JOBOBJECT_BASIC_UI_RESTRICTIONS, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicUIRestrictions, JobObjectExtendedLimitInformation, SetInformationJobObject,
    TerminateJobObject,
};
use windows_sys::Win32::System::SystemServices::SE_GROUP_INTEGRITY;
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessAsUserW,
    DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess,
    InitializeProcThreadAttributeList, OpenProcessToken, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
    PROC_THREAD_ATTRIBUTE_JOB_LIST, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW,
    UpdateProcThreadAttribute, WaitForSingleObject,
};

/// The first start also reads the keyboard's layout, with a program of its own.
const PATIENCE: Duration = Duration::from_secs(30);
/// The server, a shell and `xkbcomp`, and room for how Cygwin starts them.
const PROCESSES: u32 = 6;
const MEMORY: usize = 2 << 30;

fn done(result: i32) -> io::Result<()> {
    match result {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

/// Lets programs of low integrity write into a folder, and into what is made in it.
pub fn let_low_write(folder: &Path) -> io::Result<()> {
    let (text, folder) = (wide("S:(ML;OICI;NW;;;LW)"), wide(folder));
    let mut descriptor = null_mut();
    // SAFETY: zero-terminated texts, and a descriptor that is freed once, after its last use.
    unsafe {
        done(ConvertStringSecurityDescriptorToSecurityDescriptorW(
            text.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        ))?;
        let (mut present, mut list, mut default) = (0, null_mut(), 0);
        let read = done(GetSecurityDescriptorSacl(
            descriptor,
            &mut present,
            &mut list,
            &mut default,
        ));
        let set = read.map(|()| {
            SetNamedSecurityInfoW(
                folder.as_ptr(),
                SE_FILE_OBJECT,
                LABEL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                null(),
                list,
            )
        });
        LocalFree(descriptor.cast());
        match set? {
            0 => Ok(()),
            error => Err(io::Error::from_raw_os_error(error as i32)),
        }
    }
}

/// Makes the user, and not the administrators, the owner of what a program with these rights makes,
/// itself included. An administrator's program without their rights could not even reach itself, and
/// Cygwin's could not start another.
fn own_what_it_makes(rights: &OwnedHandle) -> io::Result<()> {
    let token = rights.as_raw_handle();
    // SAFETY: the buffer is as large as the system asks for and aligned. What points into it, and
    // what the system allocates, is used before either goes.
    unsafe {
        let mut size = 0;
        GetTokenInformation(token, TokenUser, null_mut(), 0, &mut size);
        let mut buffer = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
        let at = buffer.as_mut_ptr().cast::<c_void>();
        done(GetTokenInformation(token, TokenUser, at, size, &mut size))?;
        let user = (*at.cast::<TOKEN_USER>()).User.Sid;
        let owner = TOKEN_OWNER { Owner: user };
        done(SetTokenInformation(
            token,
            TokenOwner,
            (&raw const owner).cast(),
            size_of::<TOKEN_OWNER>() as u32,
        ))?;

        // The system and the owner, who is the user.
        let text = wide("D:(A;;GA;;;SY)(A;;GA;;;OW)");
        let mut descriptor = null_mut();
        done(ConvertStringSecurityDescriptorToSecurityDescriptorW(
            text.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        ))?;
        let (mut present, mut list, mut default) = (0, null_mut(), 0);
        let read = GetSecurityDescriptorDacl(descriptor, &mut present, &mut list, &mut default);
        let set = done(read).and_then(|()| {
            let list = TOKEN_DEFAULT_DACL { DefaultDacl: list };
            done(SetTokenInformation(
                token,
                TokenDefaultDacl,
                (&raw const list).cast(),
                size_of::<TOKEN_DEFAULT_DACL>() as u32,
            ))
        });
        LocalFree(descriptor.cast());
        set
    }
}

/// This program's own rights, without its privileges, those of an administrator if it has them, and at
/// low integrity.
fn few_rights() -> io::Result<OwnedHandle> {
    let low = wide("S-1-16-4096");
    // SAFETY: every handle is owned as soon as it exists, and the SID is freed once.
    unsafe {
        let mut own: HANDLE = null_mut();
        let access = TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY | TOKEN_QUERY | TOKEN_ADJUST_DEFAULT;
        done(OpenProcessToken(GetCurrentProcess(), access, &mut own))?;
        let own = OwnedHandle::from_raw_handle(own);
        let mut few: HANDLE = null_mut();
        done(CreateRestrictedToken(
            own.as_raw_handle(),
            DISABLE_MAX_PRIVILEGE | LUA_TOKEN,
            0,
            null(),
            0,
            null(),
            0,
            null(),
            &mut few,
        ))?;
        let few = OwnedHandle::from_raw_handle(few);
        own_what_it_makes(&few)?;
        let mut sid = null_mut();
        done(ConvertStringSidToSidW(low.as_ptr(), &mut sid))?;
        let label = TOKEN_MANDATORY_LABEL {
            Label: SID_AND_ATTRIBUTES {
                Sid: sid,
                Attributes: SE_GROUP_INTEGRITY as u32,
            },
        };
        let set = done(SetTokenInformation(
            few.as_raw_handle(),
            TokenIntegrityLevel,
            (&raw const label).cast(),
            size_of::<TOKEN_MANDATORY_LABEL>() as u32,
        ));
        LocalFree(sid);
        set.map(|()| few)
    }
}

/// Ends everything in it when its handle closes, so also if Lux crashes.
fn job() -> io::Result<OwnedHandle> {
    // SAFETY: plain structures, passed with their own size.
    unsafe {
        let job = CreateJobObjectW(null(), null());
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = OwnedHandle::from_raw_handle(job);
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION
            | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
            | JOB_OBJECT_LIMIT_JOB_MEMORY;
        limits.BasicLimitInformation.ActiveProcessLimit = PROCESSES;
        limits.JobMemoryLimit = MEMORY;
        done(SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        ))?;
        let screen = JOBOBJECT_BASIC_UI_RESTRICTIONS {
            UIRestrictionsClass: JOB_OBJECT_UILIMIT_READCLIPBOARD
                | JOB_OBJECT_UILIMIT_WRITECLIPBOARD
                | JOB_OBJECT_UILIMIT_DESKTOP
                | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
                | JOB_OBJECT_UILIMIT_EXITWINDOWS
                | JOB_OBJECT_UILIMIT_GLOBALATOMS
                | JOB_OBJECT_UILIMIT_HANDLES
                | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS,
        };
        done(SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectBasicUIRestrictions,
            (&raw const screen).cast(),
            size_of::<JOBOBJECT_BASIC_UI_RESTRICTIONS>() as u32,
        ))?;
        Ok(job)
    }
}

/// What a new process gets besides the usual: only the handles named here, and a job from its
/// first moment.
struct Extras {
    list: Vec<usize>,
    _handles: Box<[HANDLE; 1]>,
    _job: Box<[HANDLE; 1]>,
}

impl Extras {
    fn new(handle: HANDLE, job: HANDLE) -> io::Result<Extras> {
        let (handles, job) = (Box::new([handle]), Box::new([job]));
        let mut size = 0;
        // SAFETY: the list is as large as the system asks for, and the arrays live as long as it.
        unsafe {
            InitializeProcThreadAttributeList(null_mut(), 2, 0, &mut size);
            let mut list = vec![0usize; size.div_ceil(size_of::<usize>())];
            let at = list.as_mut_ptr().cast::<c_void>();
            done(InitializeProcThreadAttributeList(at, 2, 0, &mut size))?;
            let extras = Extras {
                list,
                _handles: handles,
                _job: job,
            };
            let parts = [
                (PROC_THREAD_ATTRIBUTE_HANDLE_LIST, extras._handles.as_ptr()),
                (PROC_THREAD_ATTRIBUTE_JOB_LIST, extras._job.as_ptr()),
            ];
            for (what, value) in parts {
                done(UpdateProcThreadAttribute(
                    at,
                    0,
                    what as usize,
                    value.cast(),
                    size_of::<HANDLE>(),
                    null_mut(),
                    null(),
                ))?;
            }
            Ok(extras)
        }
    }
}

impl Drop for Extras {
    fn drop(&mut self) {
        // SAFETY: it was initialized, or there would be no `Extras`.
        unsafe { DeleteProcThreadAttributeList(self.list.as_mut_ptr().cast()) };
    }
}

pub struct Process {
    process: OwnedHandle,
    job: OwnedHandle,
}

impl Process {
    /// Starts the X server in `root` and waits until it is ready. Returns the number of its display
    /// too. Its password is in `tmp/auth`, and it writes to `tmp/log`.
    pub fn start(root: &Path, host: &str) -> io::Result<(Process, u32)> {
        let (reader, writer) = io::pipe()?;
        let out = writer.as_raw_handle();
        // SAFETY: the handle is open.
        done(unsafe { SetHandleInformation(out, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) })?;
        let (rights, job) = (few_rights()?, job()?);
        let mut extras = Extras::new(out, job.as_raw_handle())?;

        let bin = root.join("bin");
        let program = bin.join("XWin.exe");
        // A display of its own for each server. It tells the number on its standard output.
        let mut line = wide(
            "XWin -displayfd 1 -auth /tmp/auth -nolisten tcp -multiwindow -noclipboard \
             -notrayicon -nowinkill -nounixkill -noreset -logfile /tmp/log",
        );
        let system = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        // Nothing of Lux's own environment. Sorted, as Windows wants it.
        let mut path = bin.clone().into_os_string();
        path.push(";");
        path.push(Path::new(&system).join("System32"));
        let mut environment = Vec::new();
        for (name, value) in [
            ("HOME", OsStr::new("/tmp")),
            ("LUX_HOST", OsStr::new(host)),
            ("PATH", &path),
            ("SystemRoot", &system),
            ("TMPDIR", OsStr::new("/tmp")),
        ] {
            environment.extend(OsStr::new(name).encode_wide());
            environment.push(u16::from(b'='));
            environment.extend(wide(value));
        }
        environment.push(0);
        let (program, folder) = (wide(program), wide(&bin));

        // SAFETY: every text is zero-terminated, `extras` outlives the call, and both handles that
        // come back are owned at once.
        let process = unsafe {
            let mut start: STARTUPINFOEXW = zeroed();
            start.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
            start.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            start.StartupInfo.hStdOutput = out;
            start.lpAttributeList = extras.list.as_mut_ptr().cast();
            let mut made: PROCESS_INFORMATION = zeroed();
            done(CreateProcessAsUserW(
                rights.as_raw_handle(),
                program.as_ptr(),
                line.as_mut_ptr(),
                null(),
                null(),
                1,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | CREATE_NO_WINDOW,
                environment.as_ptr().cast(),
                folder.as_ptr(),
                (&raw const start).cast(),
                &mut made,
            ))?;
            drop(OwnedHandle::from_raw_handle(made.hThread));
            OwnedHandle::from_raw_handle(made.hProcess)
        };
        // Now only the server can write, so its end is the end of the text.
        drop(writer);
        let process = Process { process, job };

        let (said, heard) = mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let read = BufReader::new(reader).read_line(&mut line);
            let _ = said.send(read.map(|_| line));
        });
        let line = heard
            .recv_timeout(PATIENCE)
            .map_err(|_| io::Error::other(t("The X server did not get ready in time")))??;
        let number = line.trim().parse();
        let number = number.map_err(|_| io::Error::other(t("The X server did not start")))?;
        Ok((process, number))
    }

    pub fn is_alive(&self) -> bool {
        // SAFETY: the handle is open.
        unsafe { WaitForSingleObject(self.process.as_raw_handle(), 0) == WAIT_TIMEOUT }
    }

    /// Ends it, and waits for that, so that its files can go.
    pub fn end(&self) {
        // SAFETY: both handles are open.
        unsafe {
            TerminateJobObject(self.job.as_raw_handle(), 0);
            WaitForSingleObject(self.process.as_raw_handle(), 2000);
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.end();
    }
}
