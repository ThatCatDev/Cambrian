//! The sandbox of Windows, which confines a process as it is created.
//!
//! The process runs in an app container that has been granted nothing: it
//! has an identity of its own, which the user's files do not admit, and no
//! right to the network. It may start no other process. A job object ends
//! it when the browser ends.

use std::ffi::{OsStr, c_void};
use std::io;
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
use std::path::Path;
use std::process::ExitStatus;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU32, Ordering};

use local_socket::Stream;
use windows_sys::Win32::Foundation::{
    GENERIC_WRITE, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation,
    WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Isolation::{
    CreateAppContainerProfile, DeleteAppContainerProfile, DeriveAppContainerSidFromAppContainerName,
};
use windows_sys::Win32::Security::{
    FreeSid, GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, PSID,
    SECURITY_CAPABILITIES, SECURITY_MAX_SID_SIZE, TOKEN_INFORMATION_CLASS, TOKEN_MANDATORY_LABEL,
    TOKEN_QUERY, TokenIntegrityLevel, TokenIsAppContainer,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE};
use windows_sys::Win32::System::JobObjects::{
    CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_UILIMIT_DESKTOP, JOB_OBJECT_UILIMIT_EXITWINDOWS,
    JOB_OBJECT_UILIMIT_GLOBALATOMS, JOB_OBJECT_UILIMIT_HANDLES, JOB_OBJECT_UILIMIT_READCLIPBOARD,
    JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS, JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
    JOBOBJECT_BASIC_UI_RESTRICTIONS, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicUIRestrictions, JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows_sys::Win32::System::SystemServices::SECURITY_MANDATORY_UNTRUSTED_RID;
use windows_sys::Win32::System::Threading::{
    CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DETACHED_PROCESS,
    DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcessId,
    GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    OpenProcess, OpenProcessToken, PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_JOB_LIST,
    PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, PROCESS_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW,
    TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
};

use super::Error;

/// `ERROR_ALREADY_EXISTS`, as the calls for app containers return it.
const ALREADY_EXISTS: i32 = 0x8007_00B7_u32 as i32;
/// The child may start no process (`PROCESS_CREATION_CHILD_PROCESS_RESTRICTED`).
const NO_CHILDREN: u32 = 1;

/// A process, confined since it was created.
#[derive(Debug)]
pub struct Child {
    process: OwnedHandle,
    id: u32,
    /// The process ends when this closes.
    _job: OwnedHandle,
}

impl Child {
    pub fn id(&self) -> u32 {
        self.id
    }

    pub fn kill(&mut self) -> io::Result<()> {
        // SAFETY: the handle is this process's own and is open.
        check(unsafe { TerminateProcess(self.process.as_raw_handle(), 1) })
    }

    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        self.wait_for(INFINITE)?
            .ok_or_else(|| io::Error::from(io::ErrorKind::TimedOut))
    }

    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.wait_for(0)
    }

    fn wait_for(&mut self, milliseconds: u32) -> io::Result<Option<ExitStatus>> {
        let process = self.process.as_raw_handle();
        // SAFETY: the handle is open, and `code` is a valid place to write.
        unsafe {
            match WaitForSingleObject(process, milliseconds) {
                WAIT_OBJECT_0 => {}
                WAIT_TIMEOUT => return Ok(None),
                _ => return Err(io::Error::last_os_error()),
            }
            let mut code = 0;
            check(GetExitCodeProcess(process, &mut code))?;
            use std::os::windows::process::ExitStatusExt as _;
            Ok(Some(ExitStatus::from_raw(code)))
        }
    }
}

fn check(succeeded: i32) -> io::Result<()> {
    match succeeded {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

/// Text as Windows takes it: UTF-16 that ends with a zero.
fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

/// An identity for one app process, which no other process has. Windows
/// starts a process only under an identity that is registered, and with the
/// registration goes a directory the process may write to. Both are deleted
/// when this is dropped, which [`start`] does before the process runs.
struct Identity {
    name: Vec<u16>,
    sid: PSID,
}

impl Identity {
    fn new() -> io::Result<Self> {
        static MADE: AtomicU32 = AtomicU32::new(0);
        let number = MADE.fetch_add(1, Ordering::Relaxed);
        let name = wide(format!("Cambrian.App.{}.{number}", std::process::id()));
        let mut sid = null_mut();
        // SAFETY: the strings end with a zero and outlive the calls, and
        // `sid` is a valid place to write.
        let status = unsafe {
            let (name, no_rights) = (name.as_ptr(), null());
            match CreateAppContainerProfile(name, name, name, no_rights, 0, &mut sid) {
                // Left by a browser that had this one's number and was ended
                // between making it and deleting it.
                ALREADY_EXISTS => DeriveAppContainerSidFromAppContainerName(name, &mut sid),
                status => status,
            }
        };
        match status {
            0 => Ok(Self { name, sid }),
            status => Err(io::Error::from_raw_os_error(status)),
        }
    }
}

impl Drop for Identity {
    fn drop(&mut self) {
        // SAFETY: the name ends with a zero, and the identity was allocated
        // by the call that made it.
        unsafe {
            DeleteAppContainerProfile(self.name.as_ptr());
            FreeSid(self.sid);
        }
    }
}

/// A job that holds one process, and ends it when the job closes.
fn job() -> io::Result<OwnedHandle> {
    // SAFETY: each structure is one the call takes, with its size.
    unsafe {
        let job = CreateJobObjectW(null(), null());
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = OwnedHandle::from_raw_handle(job);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_ACTIVE_PROCESS
            | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
        limits.BasicLimitInformation.ActiveProcessLimit = 1;
        check(SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        ))?;
        // Nothing of the desktop's: no clipboard, no other program's windows.
        let desktop = JOBOBJECT_BASIC_UI_RESTRICTIONS {
            UIRestrictionsClass: JOB_OBJECT_UILIMIT_DESKTOP
                | JOB_OBJECT_UILIMIT_EXITWINDOWS
                | JOB_OBJECT_UILIMIT_GLOBALATOMS
                | JOB_OBJECT_UILIMIT_HANDLES
                | JOB_OBJECT_UILIMIT_READCLIPBOARD
                | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS
                | JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
        };
        check(SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectBasicUIRestrictions,
            (&raw const desktop).cast(),
            size_of_val(&desktop) as u32,
        ))?;
        Ok(job)
    }
}

/// The settings `CreateProcessW` takes beyond the ordinary ones. What each
/// points to has to outlive the list.
struct Attributes(Vec<usize>);

impl Attributes {
    fn new(count: u32) -> io::Result<Self> {
        let mut size = 0;
        // SAFETY: with no list the call only says how big one has to be.
        unsafe { InitializeProcThreadAttributeList(null_mut(), count, 0, &mut size) };
        let mut list = Self(vec![0; size.div_ceil(size_of::<usize>())]);
        // SAFETY: the list is as big as the call above asked for.
        check(unsafe { InitializeProcThreadAttributeList(list.list(), count, 0, &mut size) })?;
        Ok(list)
    }

    fn list(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.0.as_mut_ptr().cast()
    }

    /// # Safety
    ///
    /// `value` must be what Windows takes for `attribute`, and must outlive
    /// the list.
    unsafe fn set<T: ?Sized>(&mut self, attribute: u32, value: &T) -> io::Result<()> {
        let list = self.list();
        // SAFETY: the caller promises that the value fits the attribute.
        check(unsafe {
            UpdateProcThreadAttribute(
                list,
                0,
                attribute as usize,
                (&raw const *value).cast::<c_void>(),
                size_of_val(value),
                null_mut(),
                null(),
            )
        })
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: the list was initialised when it was made.
        unsafe { DeleteProcThreadAttributeList(self.list()) };
    }
}

/// A handle of this process's for its logs, or one that leads nowhere if it
/// has none, in a copy that a process started from here inherits.
fn log(which: u32) -> io::Result<OwnedHandle> {
    // SAFETY: the calls take plain values and strings that end with a zero,
    // and a handle is taken over only once it is known to be one.
    unsafe {
        let ours = GetStdHandle(which);
        let copy = if ours.is_null() || ours == INVALID_HANDLE_VALUE {
            let nowhere = CreateFileW(
                wide("NUL").as_ptr(),
                GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                null(),
                OPEN_EXISTING,
                0,
                null_mut(),
            );
            if nowhere == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            OwnedHandle::from_raw_handle(nowhere)
        } else {
            std::os::windows::io::BorrowedHandle::borrow_raw(ours).try_clone_to_owned()?
        };
        inheritable(&copy)?;
        Ok(copy)
    }
}

fn inheritable(handle: &OwnedHandle) -> io::Result<()> {
    // SAFETY: the handle is open.
    check(unsafe {
        SetHandleInformation(
            handle.as_raw_handle(),
            HANDLE_FLAG_INHERIT,
            HANDLE_FLAG_INHERIT,
        )
    })
}

/// A command line that the program will read back as these words.
fn command_line(program: &Path, arguments: &[&str]) -> Vec<u16> {
    let mut line = vec![u16::from(b'"')];
    line.extend(program.as_os_str().encode_wide());
    line.push(u16::from(b'"'));
    for argument in arguments {
        line.extend([u16::from(b' '), u16::from(b'"')]);
        let mut backslashes = 0;
        for unit in argument.encode_utf16() {
            match char::from_u32(unit.into()) {
                Some('\\') => backslashes += 1,
                Some('"') => {
                    // Those before a quotation mark are doubled, and one
                    // more keeps the mark from ending the word.
                    line.extend(std::iter::repeat_n(u16::from(b'\\'), backslashes + 1));
                    backslashes = 0;
                }
                _ => backslashes = 0,
            }
            line.push(unit);
        }
        line.extend(std::iter::repeat_n(u16::from(b'\\'), backslashes));
        line.push(u16::from(b'"'));
    }
    line.push(0);
    line
}

/// All that a confined process is told of its surroundings: where Windows
/// is, which its libraries look for, and whether errors are to be traced.
/// The rest of the browser's environment is the user's business. Windows
/// puts the directory it deletes with the [`Identity`] in place of
/// `LOCALAPPDATA`, and starts no process that lacks it.
fn environment() -> Vec<u16> {
    let mut block = Vec::new();
    // In the order of the alphabet, as Windows asks.
    for name in ["LOCALAPPDATA", "RUST_BACKTRACE", "SystemRoot"] {
        if let Some(value) = std::env::var_os(name) {
            block.extend(name.encode_utf16());
            block.push(u16::from(b'='));
            block.extend(wide(value));
        }
    }
    // Ends with an empty string, and has at least two zeros.
    block.extend([0, 0]);
    block
}

pub fn start(program: &Path, arguments: &[&str], connection: Stream) -> io::Result<Child> {
    let identity = Identity::new()?;
    let job = job()?;
    let connection = local_socket::stream_as_handle(connection)?;
    inheritable(&connection)?;
    let (output, errors) = (log(STD_OUTPUT_HANDLE)?, log(STD_ERROR_HANDLE)?);

    let nothing_granted = SECURITY_CAPABILITIES {
        AppContainerSid: identity.sid,
        ..Default::default()
    };
    // Everything else the browser has open stays with the browser.
    let kept: [HANDLE; 3] = [&connection, &output, &errors].map(|handle| handle.as_raw_handle());
    let jobs: [HANDLE; 1] = [job.as_raw_handle()];
    let mut attributes = Attributes::new(4)?;
    // SAFETY: each value is of the type Windows documents for its attribute
    // and is declared before the list, so it is dropped after it.
    unsafe {
        attributes.set(
            PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
            &nothing_granted,
        )?;
        attributes.set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, &kept)?;
        attributes.set(PROC_THREAD_ATTRIBUTE_JOB_LIST, &jobs)?;
        attributes.set(PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY, &NO_CHILDREN)?;
    }

    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = connection.as_raw_handle();
    startup.StartupInfo.hStdOutput = output.as_raw_handle();
    startup.StartupInfo.hStdError = errors.as_raw_handle();
    startup.lpAttributeList = attributes.list();

    let mut line = command_line(program, arguments);
    let mut started = PROCESS_INFORMATION::default();
    // SAFETY: the strings end with a zero, and everything the structures
    // point to outlives the call.
    check(unsafe {
        CreateProcessW(
            wide(program).as_ptr(),
            line.as_mut_ptr(),
            null(),
            null(),
            1,
            // With a console the process would need a second process, to
            // draw it.
            CREATE_SUSPENDED
                | CREATE_UNICODE_ENVIRONMENT
                | DETACHED_PROCESS
                | EXTENDED_STARTUPINFO_PRESENT,
            environment().as_ptr().cast(),
            null(),
            &startup.StartupInfo,
            &mut started,
        )
    })?;
    // SAFETY: the call above made both handles for this function to own.
    let (thread, process) = unsafe {
        (
            OwnedHandle::from_raw_handle(started.hThread),
            OwnedHandle::from_raw_handle(started.hProcess),
        )
    };
    // The process has not run yet, and never sees the directory it was given.
    drop(identity);
    // SAFETY: the handle is open.
    if unsafe { ResumeThread(thread.as_raw_handle()) } == u32::MAX {
        // The job ends the process as this returns.
        return Err(io::Error::last_os_error());
    }
    Ok(Child {
        process,
        id: started.dwProcessId,
        _job: job,
    })
}

/// A process is confined from its first instruction or never, so this only
/// makes sure of it.
pub fn enter() -> Result<(), Error> {
    // SAFETY: the call takes nothing.
    match token(unsafe { GetCurrentProcessId() }).and_then(|token| in_container(&token)) {
        Ok(true) => Ok(()),
        Ok(false) => Err(Error("it was started without a sandbox".into())),
        Err(error) => Err(Error(error.to_string())),
    }
}

/// Whether the process is in an app container, as apps' processes are, or
/// is one that Windows trusts with nothing, as Chromium's renderers are.
pub fn is_confined(process_id: u32) -> Option<bool> {
    let token = token(process_id).ok()?;
    Some(in_container(&token).ok()? || is_untrusted(&token).ok()?)
}

/// What a process may do.
fn token(process_id: u32) -> io::Result<OwnedHandle> {
    // SAFETY: every handle is checked before it is used and closed once.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process_id);
        if process.is_null() {
            return Err(io::Error::last_os_error());
        }
        let process = OwnedHandle::from_raw_handle(process);
        let mut token = null_mut();
        check(OpenProcessToken(
            process.as_raw_handle(),
            TOKEN_QUERY,
            &mut token,
        ))?;
        Ok(OwnedHandle::from_raw_handle(token))
    }
}

/// Fills `answer` with what Windows knows of a token under `question`.
///
/// # Safety
///
/// `T` must be a type that the answer to `question` may be written over.
unsafe fn ask<T>(
    token: &OwnedHandle,
    question: TOKEN_INFORMATION_CLASS,
    answer: &mut T,
) -> io::Result<()> {
    let mut written = 0;
    // SAFETY: the token is open, and Windows is told how big the answer may
    // be; the caller promises that it may be written there.
    check(unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            question,
            (&raw mut *answer).cast(),
            size_of::<T>() as u32,
            &mut written,
        )
    })
}

fn in_container(token: &OwnedHandle) -> io::Result<bool> {
    let mut contained = 0_u32;
    // SAFETY: the answer is a number of this size.
    unsafe { ask(token, TokenIsAppContainer, &mut contained) }?;
    Ok(contained != 0)
}

fn is_untrusted(token: &OwnedHandle) -> io::Result<bool> {
    /// The label, and room for the identity it points to.
    #[repr(C)]
    struct Label {
        label: TOKEN_MANDATORY_LABEL,
        identity: [u8; SECURITY_MAX_SID_SIZE as usize],
    }
    let mut answer = Label {
        label: TOKEN_MANDATORY_LABEL::default(),
        identity: [0; SECURITY_MAX_SID_SIZE as usize],
    };
    // SAFETY: Windows writes a label and, behind it, its identity. The level
    // is the last part of that identity, which the calls find.
    let level = unsafe {
        ask(token, TokenIntegrityLevel, &mut answer)?;
        let identity = answer.label.Label.Sid;
        let parts = *GetSidSubAuthorityCount(identity);
        *GetSidSubAuthority(identity, u32::from(parts) - 1)
    };
    Ok(level == SECURITY_MANDATORY_UNTRUSTED_RID as u32)
}
