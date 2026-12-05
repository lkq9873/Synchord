//! A Store PowerShell needs desktop-app child breakaway disabled at creation.
//! Assigning just pwsh to a Job leaves its ordinary native commands outside it.
use super::{Job, owned, wide};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io,
    mem::{size_of, size_of_val},
    os::windows::io::{AsRawHandle, OwnedHandle},
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, WAIT_OBJECT_0},
    Globalization::{CSTR_EQUAL, CompareStringOrdinal},
    System::Threading::{
        CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
        DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess,
        GetExitCodeProcess, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
        PROC_THREAD_ATTRIBUTE_DESKTOP_APP_POLICY, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
        PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess,
        UpdateProcThreadAttribute, WaitForSingleObject,
    },
};

struct Attributes<'a> {
    _memory: Vec<usize>,
    list: LPPROC_THREAD_ATTRIBUTE_LIST,
    _values: std::marker::PhantomData<&'a ()>,
}
impl<'a> Attributes<'a> {
    fn new() -> io::Result<Self> {
        let mut bytes = 0;
        // SAFETY: documented sizing call; no output buffer is supplied yet.
        unsafe {
            InitializeProcThreadAttributeList(null_mut(), 2, 0, &mut bytes);
        }
        if bytes == 0 {
            return Err(io::Error::last_os_error());
        }
        // usize storage supplies the native structure's pointer alignment.
        let mut memory = vec![0usize; bytes.div_ceil(size_of::<usize>())];
        let list = memory.as_mut_ptr().cast();
        // SAFETY: aligned, writable allocation of at least the reported size.
        if unsafe { InitializeProcThreadAttributeList(list, 2, 0, &mut bytes) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            _memory: memory,
            list,
            _values: std::marker::PhantomData,
        })
    }
    fn set<T>(&mut self, attribute: u32, value: &'a [T]) -> io::Result<()> {
        // SAFETY: the initialized list is owned. Both caller-provided values
        // remain live until this list is deleted, as documented by spawn below.
        if unsafe {
            UpdateProcThreadAttribute(
                self.list,
                0,
                attribute as usize,
                value.as_ptr().cast(),
                size_of_val(value),
                null_mut(),
                null(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}
impl Drop for Attributes<'_> {
    fn drop(&mut self) {
        // SAFETY: initialized list is deleted before its aligned backing memory.
        unsafe {
            DeleteProcThreadAttributeList(self.list);
        }
    }
}

fn inheritable(file: &File) -> io::Result<OwnedHandle> {
    let mut result = null_mut();
    // SAFETY: same-process duplication of a borrowed live console/file handle;
    // only the fresh duplicate is inheritable and retained across CreateProcess.
    if unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            file.as_raw_handle(),
            GetCurrentProcess(),
            &mut result,
            0,
            1,
            DUPLICATE_SAME_ACCESS,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    owned(result)
}

fn command_line(program: &OsStr, args: &[OsString]) -> io::Result<Vec<u16>> {
    let mut line = Vec::new();
    for value in std::iter::once(program).chain(args.iter().map(OsString::as_os_str)) {
        let value = wide(value)?;
        if !line.is_empty() {
            line.push(b' ' as u16);
        }
        line.push(b'"' as u16);
        let mut slashes = 0;
        for &unit in &value[..value.len() - 1] {
            if unit == b'\\' as u16 {
                slashes += 1;
                continue;
            }
            let count = if unit == b'"' as u16 {
                slashes * 2 + 1
            } else {
                slashes
            };
            line.extend(std::iter::repeat_n(b'\\' as u16, count));
            line.push(unit);
            slashes = 0;
        }
        line.extend(std::iter::repeat_n(b'\\' as u16, slashes * 2));
        line.push(b'"' as u16);
    }
    line.push(0);
    Ok(line)
}

fn environment(values: &[(OsString, OsString)]) -> io::Result<Vec<u16>> {
    let mut entries = Vec::with_capacity(values.len());
    for (key, value) in values {
        let key = wide(key)?;
        let value = wide(value)?;
        if key.len() < 2 || key.len() > i32::MAX as usize {
            return Err(io::Error::other("invalid environment key"));
        }
        entries.push((key, value));
    }
    entries.sort_by(|(a, _), (b, _)| {
        // SAFETY: both terminated UTF-16 strings have checked i32 lengths;
        // ordinal, case-insensitive sorting follows CreateProcess's contract.
        let order = unsafe {
            CompareStringOrdinal(
                a.as_ptr(),
                a.len() as i32 - 1,
                b.as_ptr(),
                b.len() as i32 - 1,
                1,
            )
        };
        order.cmp(&CSTR_EQUAL)
    });
    let mut block = Vec::new();
    for (key, value) in entries {
        block.extend_from_slice(&key[..key.len() - 1]);
        block.push(b'=' as u16);
        block.extend(value);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    Ok(block)
}

/// Retains both exact startup handles; Drop cleans a failed suspended launch.
pub struct SuspendedConsoleChild {
    process: OwnedHandle,
    thread: OwnedHandle,
    pid: u32,
    resumed: bool,
}
impl SuspendedConsoleChild {
    pub fn id(&self) -> u32 {
        self.pid
    }
    pub fn resume(&mut self) -> io::Result<()> {
        if self.resumed {
            return Err(io::Error::other("console child was already resumed"));
        }
        // SAFETY: the exact initial thread of our CREATE_SUSPENDED child.
        match unsafe { ResumeThread(self.thread.as_raw_handle()) } {
            1 => {}
            u32::MAX => return Err(io::Error::last_os_error()),
            _ => {
                return Err(io::Error::other(
                    "console child did not have exactly one startup suspension",
                ));
            }
        }
        self.resumed = true;
        Ok(())
    }
    pub fn wait(&mut self) -> io::Result<u32> {
        if !self.resumed {
            return Err(io::Error::other("console child has not been resumed"));
        }
        // SAFETY: live owned process; interactive lifetime ends on terminal Job
        // termination or shell exit. No caller-provided pointer crosses a wait.
        if unsafe { WaitForSingleObject(self.process.as_raw_handle(), u32::MAX) } != WAIT_OBJECT_0 {
            return Err(io::Error::last_os_error());
        }
        let mut code = 0;
        // SAFETY: process handle and initialized u32 output remain live.
        if unsafe { GetExitCodeProcess(self.process.as_raw_handle(), &mut code) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(code)
    }
}
impl Drop for SuspendedConsoleChild {
    fn drop(&mut self) {
        // SAFETY: clean only this exact child, including pre-resume failures.
        unsafe {
            TerminateProcess(self.process.as_raw_handle(), 1);
            WaitForSingleObject(self.process.as_raw_handle(), 5000);
        }
    }
}

impl Job {
    /// Preserve argv, explicit cwd/environment and only these three stdio
    /// handles. Disable MSIX's native-child breakaway before any code runs,
    /// create suspended, then assign this Job. Caller explicitly resumes it.
    pub fn spawn_package_console_suspended(
        &self,
        program: &OsStr,
        args: &[OsString],
        directory: &Path,
        values: &[(OsString, OsString)],
        stdio: [&File; 3],
        hide_window: bool,
    ) -> io::Result<SuspendedConsoleChild> {
        let mut command = command_line(program, args)?;
        let program = wide(program)?;
        let directory = wide(directory.as_os_str())?;
        let mut env = environment(values)?;
        let handles = [
            inheritable(stdio[0])?,
            inheritable(stdio[1])?,
            inheritable(stdio[2])?,
        ];
        let inherited = handles.each_ref().map(|handle| handle.as_raw_handle());
        let policy = 2u32; // PROCESS_CREATION_DESKTOP_APP_BREAKAWAY_DISABLE_PROCESS_TREE.
        let mut attributes = Attributes::new()?;
        attributes.set(
            PROC_THREAD_ATTRIBUTE_DESKTOP_APP_POLICY,
            std::slice::from_ref(&policy),
        )?;
        attributes.set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, &inherited)?;
        let mut startup = STARTUPINFOEXW::default();
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = inherited[0];
        startup.StartupInfo.hStdOutput = inherited[1];
        startup.StartupInfo.hStdError = inherited[2];
        startup.lpAttributeList = attributes.list;
        let mut info = PROCESS_INFORMATION::default();
        // SAFETY: every path, command line, environment, startup field and
        // attribute backing value remains live through this synchronous call.
        // Only the duplicated stdio handles are inherited; Job handles are not.
        if unsafe {
            CreateProcessW(
                program.as_ptr(),
                command.as_mut_ptr(),
                null(),
                null(),
                1,
                CREATE_SUSPENDED
                    | CREATE_UNICODE_ENVIRONMENT
                    | EXTENDED_STARTUPINFO_PRESENT
                    | if hide_window { CREATE_NO_WINDOW } else { 0 },
                env.as_mut_ptr().cast(),
                directory.as_ptr(),
                &startup.StartupInfo,
                &mut info,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let child = SuspendedConsoleChild {
            process: owned(info.hProcess)?,
            thread: owned(info.hThread)?,
            pid: info.dwProcessId,
            resumed: false,
        };
        self.assign_handle(child.process.as_raw_handle())?;
        // Delete the native list before any of its borrowed backing values.
        drop(attributes);
        Ok(child)
    }
}
