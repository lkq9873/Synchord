use std::ffi::OsStr;
use std::io;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr::null;
use std::sync::OnceLock;
use std::time::Duration;

mod acl;
mod app_alias;
mod console;
mod filesystem;
mod network_drive;
mod processes;
mod restart_manager;
pub use acl::{ensure_private_directory, is_user_private, secure_state_tree};
pub use app_alias::{is_powershell_package_target, powershell_alias_target};
pub use console::SuspendedConsoleChild;
pub use filesystem::file_link_count;
pub use network_drive::NetworkDrive;
pub use processes::{executable_paths_named, parent_process_id, process_start_time};
pub use restart_manager::{file_users, require_local_directory};

use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, OpenEventW, OpenProcess, OpenThread, PROCESS_SET_QUOTA,
    PROCESS_TERMINATE, ResumeThread, SYNCHRONIZATION_SYNCHRONIZE, SetEvent, THREAD_SUSPEND_RESUME,
    WaitForSingleObject,
};

/// App Execution Aliases ask a system broker to activate another process.
/// That process need not inherit our Job, even if its apparent parent does.
/// Read only reparse metadata; ordinary version-switching symlinks remain usable.
pub fn is_app_execution_alias(path: &Path) -> io::Result<bool> {
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileAttributeTagInfo,
        GetFileInformationByHandleEx, OPEN_EXISTING,
    };
    let mut path = path.to_path_buf();
    for _ in 0..16 {
        let metadata = std::fs::symlink_metadata(&path)?;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
            return Ok(false);
        }
        let name = wide(path.as_os_str())?;
        // SAFETY: terminated path; inspect this entry without activating or
        // following its reparse target. This fresh handle is not inherited.
        let handle = owned(unsafe {
            CreateFileW(
                name.as_ptr(),
                FILE_READ_ATTRIBUTES,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                std::ptr::null_mut(),
            )
        })?;
        let mut info = FILE_ATTRIBUTE_TAG_INFO::default();
        // SAFETY: live handle and initialized, correctly sized ABI output.
        if unsafe {
            GetFileInformationByHandleEx(
                handle.as_raw_handle(),
                FileAttributeTagInfo,
                (&mut info as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
                size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        // IO_REPARSE_TAG_APPEXECLINK from winnt.h.
        if info.ReparseTag == 0x8000001b {
            return Ok(true);
        }
        if metadata.file_type().is_symlink() {
            let target = std::fs::read_link(&path)?;
            path = if target.is_absolute() {
                target
            } else {
                path.parent().unwrap_or(Path::new(".")).join(target)
            };
            continue;
        }
        return Ok(false);
    }
    Err(io::Error::other("too many executable symlinks"))
}

/// Observer retaining an exact process handle, not a reusable PID.
pub struct ProcessObserver {
    handle: OwnedHandle,
    terminate_on_drop: bool,
}
impl ProcessObserver {
    pub fn open(pid: u32) -> io::Result<Self> {
        // SAFETY: synchronization-only access; the returned handle is owned.
        owned(unsafe { OpenProcess(SYNCHRONIZATION_SYNCHRONIZE, 0, pid) }).map(|handle| Self {
            handle,
            terminate_on_drop: false,
        })
    }
    /// Only for a process the caller launched and identified. Retain cleanup
    /// rights before testing ownership, so a failed probe cannot orphan its
    /// own brokered payload. Drop never reopens a potentially reused PID.
    pub fn open_owned(pid: u32) -> io::Result<Self> {
        // SAFETY: explicit owned-process cleanup rights, fresh retained handle.
        owned(unsafe { OpenProcess(SYNCHRONIZATION_SYNCHRONIZE | PROCESS_TERMINATE, 0, pid) }).map(
            |handle| Self {
                handle,
                terminate_on_drop: true,
            },
        )
    }
    pub fn exited(&self) -> io::Result<bool> {
        // SAFETY: live retained process handle and a non-blocking wait.
        match unsafe { WaitForSingleObject(self.handle.as_raw_handle(), 0) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            _ => Err(io::Error::last_os_error()),
        }
    }
}

impl Drop for ProcessObserver {
    fn drop(&mut self) {
        if self.terminate_on_drop {
            use windows_sys::Win32::System::Threading::TerminateProcess;
            // SAFETY: this exact process handle was opened with cleanup rights
            // only for a caller-owned process; no PID lookup or process sweep.
            unsafe {
                TerminateProcess(self.handle.as_raw_handle(), 1);
                WaitForSingleObject(self.handle.as_raw_handle(), 5000);
            }
        }
    }
}

fn owned(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: every caller transfers a fresh, non-inherited kernel handle;
    // null/INVALID_HANDLE_VALUE were rejected and exactly this owner closes it.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

fn wide(value: &OsStr) -> io::Result<Vec<u16>> {
    let mut units: Vec<u16> = value.encode_wide().collect();
    if units.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "NUL in native name",
        ));
    }
    units.push(0);
    Ok(units)
}

/// An unnamed, non-inherited Job. Closing its last handle kills its members,
/// including descendants whose launcher has already exited. No breakaway flags.
#[derive(Debug)]
pub struct Job(OwnedHandle);

impl Job {
    pub fn new() -> io::Result<Self> {
        // SAFETY: null name/security create an unnamed non-inherited handle.
        let handle = owned(unsafe { CreateJobObjectW(null(), null()) })?;
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: the live handle and fully initialized ABI structure have the
        // advertised size; the API borrows them only for this synchronous call.
        if unsafe {
            SetInformationJobObject(
                handle.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(handle))
    }

    /// Attach an owned child before releasing its suspended/gated startup.
    /// Callers retain their child handle, so its PID cannot name a new process.
    pub fn assign(&self, pid: u32) -> io::Result<()> {
        // SAFETY: OpenProcess validates the PID/rights; its new handle is owned.
        let process = owned(unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid) })?;
        self.assign_handle(process.as_raw_handle())
    }

    /// Inspect membership through the exact retained job, including nested
    /// descendants, without inferring ownership from parent PIDs.
    pub fn contains(&self, pid: u32) -> io::Result<bool> {
        use windows_sys::Win32::System::JobObjects::IsProcessInJob;
        use windows_sys::Win32::System::Threading::PROCESS_QUERY_LIMITED_INFORMATION;
        // SAFETY: query-only process handle, owned for this synchronous call.
        let process = owned(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) })?;
        let mut member = 0;
        // SAFETY: both handles are live, and member is valid output storage.
        if unsafe { IsProcessInJob(process.as_raw_handle(), self.0.as_raw_handle(), &mut member) }
            == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(member != 0)
    }

    fn assign_handle(&self, process: HANDLE) -> io::Result<()> {
        // SAFETY: both handles are live kernel handles held across the call.
        if unsafe { AssignProcessToJobObject(self.0.as_raw_handle(), process) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn terminate(&self) -> io::Result<()> {
        // SAFETY: this is the owned job, never a process enumerated by name.
        if unsafe { TerminateJobObject(self.0.as_raw_handle(), 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

/// The service is in an outer Job before starting any children. The static
/// handle stays alive until OS process teardown (including ExitProcess/crash),
/// covering a crash during a child's CreateProcess/assignment window too.
pub fn contain_service() -> io::Result<()> {
    static OWNER: OnceLock<io::Result<Job>> = OnceLock::new();
    match OWNER.get_or_init(|| {
        let job = Job::new()?;
        // SAFETY: GetCurrentProcess returns the documented borrowed pseudo-handle.
        job.assign_handle(unsafe { GetCurrentProcess() })?;
        Ok(job)
    }) {
        Ok(_) => Ok(()),
        Err(error) => Err(io::Error::new(
            error.kind(),
            format!("cannot contain service: {error}"),
        )),
    }
}

/// Resume only the primary thread of a child created with CREATE_SUSPENDED.
/// No undocumented NT calls, and no interval in which vendor code runs unowned.
pub fn resume_suspended(pid: u32) -> io::Result<()> {
    // SAFETY: a read-only thread snapshot returns a separately owned handle.
    let snapshot = owned(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) })?;
    let mut entry = THREADENTRY32 {
        dwSize: size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    // SAFETY: the initialized ABI structure lives across each synchronous call.
    let mut found = unsafe { Thread32First(snapshot.as_raw_handle(), &mut entry) } != 0;
    while found {
        if entry.th32OwnerProcessID == pid {
            // SAFETY: only the retained, suspended child's thread is opened.
            let thread =
                owned(unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) })?;
            // SAFETY: this live handle has THREAD_SUSPEND_RESUME rights.
            let previous = unsafe { ResumeThread(thread.as_raw_handle()) };
            return match previous {
                1 => Ok(()),
                u32::MAX => Err(io::Error::last_os_error()),
                _ => Err(io::Error::other(
                    "child did not have exactly one startup suspension",
                )),
            };
        }
        // SAFETY: same initialized ABI buffer and live snapshot as above.
        found = unsafe { Thread32Next(snapshot.as_raw_handle(), &mut entry) } != 0;
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "suspended child's primary thread missing",
    ))
}

/// Startup gate for the PTY helper: it cannot start the real shell until its
/// parent has assigned it to the terminal Job. Its handle is never inherited.
pub struct LaunchGate(OwnedHandle);
impl LaunchGate {
    pub fn new(name: &OsStr) -> io::Result<Self> {
        let name = wide(name)?;
        // SAFETY: terminated UTF-16 name; non-inherited manual-reset event.
        let event = owned(unsafe { CreateEventW(null(), 1, 0, name.as_ptr()) })?;
        // SAFETY: read this thread's last error immediately after CreateEventW.
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "terminal gate already exists",
            ));
        }
        Ok(Self(event))
    }
    pub fn release(&self) -> io::Result<()> {
        // SAFETY: live event handle, owned exclusively by the launching parent.
        if unsafe { SetEvent(self.0.as_raw_handle()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

pub fn wait_for_launch(name: &OsStr, timeout: Duration) -> io::Result<()> {
    let name = wide(name)?;
    // SAFETY: terminated UTF-16 string; only synchronization rights, no inheritance.
    let event = owned(unsafe { OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, 0, name.as_ptr()) })?;
    let milliseconds = timeout.as_millis().min(u128::from(u32::MAX - 1)) as u32;
    // SAFETY: event stays live for this bounded wait.
    match unsafe { WaitForSingleObject(event.as_raw_handle(), milliseconds) } {
        WAIT_OBJECT_0 => Ok(()),
        WAIT_TIMEOUT => Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "terminal startup gate timed out",
        )),
        _ => Err(io::Error::last_os_error()),
    }
}
