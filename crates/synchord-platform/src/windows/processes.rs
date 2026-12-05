//! Bounded process-image inspection for pruning unused owned installations.
use super::owned;
use std::{
    ffi::OsString,
    io,
    mem::size_of,
    os::windows::{ffi::OsStringExt, io::AsRawHandle},
    path::PathBuf,
};
use windows_sys::Win32::{
    Foundation::{ERROR_INVALID_PARAMETER, ERROR_NO_MORE_FILES, FILETIME},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
        Threading::{
            GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
    },
};

/// A point-in-time parent PID, for inspection only. It is not an owned
/// process handle and must never authorize termination of that PID.
pub fn parent_process_id(pid: u32) -> io::Result<Option<u32>> {
    // SAFETY: a fresh non-inherited process snapshot, closed by owned.
    let snapshot = owned(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) })?;
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: live snapshot and correctly sized writable output structure.
    let mut found = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) };
    while found != 0 {
        if entry.th32ProcessID == pid {
            return Ok(Some(entry.th32ParentProcessID));
        }
        // SAFETY: same snapshot and output structure.
        found = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) };
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
        Ok(None)
    } else {
        Err(error)
    }
}

/// When the live process with this PID was created: 100 ns since 1601, a
/// FILETIME as `GetProcessTimes` gives it. `None` when no process has this
/// PID now. A point-in-time reading for matching a record to a process; it
/// never authorizes acting on that PID.
pub fn process_start_time(pid: u32) -> io::Result<Option<u64>> {
    // SAFETY: query-only, non-inherited handle, owned for this call.
    let process = match owned(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) }) {
        Ok(process) => process,
        Err(e) if e.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut exit = 0;
    // SAFETY: live query handle and initialized output word.
    if unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut exit) } != 0 && exit != 259 {
        // Exited; only a handle somewhere keeps its object.
        return Ok(None);
    }
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: live query handle and four writable FILETIME structures.
    if unsafe {
        GetProcessTimes(
            process.as_raw_handle(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(Some(
        (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime),
    ))
}

/// Returns Win32 image paths for every matching basename. An inaccessible
/// matching process is an error: callers cannot assume its version is unused.
pub fn executable_paths_named(name: &str) -> io::Result<Vec<PathBuf>> {
    // SAFETY: no pointers; owned closes the fresh, non-inherited snapshot.
    let snapshot = owned(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) })?;
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut paths = Vec::new();
    // SAFETY: live snapshot, initialized correctly sized output structure.
    let mut found = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) };
    loop {
        if found == 0 {
            let error = io::Error::last_os_error();
            return if error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
                Ok(paths)
            } else {
                Err(error)
            };
        }
        let end = entry
            .szExeFile
            .iter()
            .position(|c| *c == 0)
            .unwrap_or(entry.szExeFile.len());
        if String::from_utf16_lossy(&entry.szExeFile[..end]).eq_ignore_ascii_case(name) {
            // SAFETY: query-only, non-inherited handle to this snapshot's PID.
            let process = match owned(unsafe {
                OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.th32ProcessID)
            }) {
                Ok(process) => Some(process),
                // The process exited between the snapshot and OpenProcess.
                Err(e) if e.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) => None,
                Err(e) => return Err(e),
            };
            if let Some(process) = process {
                let mut buffer = vec![0u16; 32768];
                let mut length = buffer.len() as u32;
                // SAFETY: live query handle and writable buffer of length characters.
                if unsafe {
                    QueryFullProcessImageNameW(
                        process.as_raw_handle(),
                        0,
                        buffer.as_mut_ptr(),
                        &mut length,
                    )
                } != 0
                {
                    paths.push(PathBuf::from(OsString::from_wide(
                        &buffer[..length as usize],
                    )));
                } else {
                    let error = io::Error::last_os_error();
                    let mut exit = 0;
                    // SAFETY: live query handle and initialized output word.
                    if unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut exit) } == 0
                        || exit == 259
                    {
                        return Err(error);
                    }
                }
            }
        }
        // SAFETY: same live snapshot and initialized output structure.
        found = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) };
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn native_image_snapshot_contains_this_process_and_handles_no_matches() {
        assert!(
            super::parent_process_id(std::process::id())
                .unwrap()
                .is_some_and(|pid| pid != 0)
        );
        let exe = std::env::current_exe().unwrap();
        let paths =
            super::executable_paths_named(exe.file_name().unwrap().to_str().unwrap()).unwrap();
        assert!(
            paths
                .iter()
                .any(|p| p.canonicalize().unwrap() == exe.canonicalize().unwrap())
        );
        let start = super::process_start_time(std::process::id())
            .unwrap()
            .unwrap();
        assert_eq!(
            super::process_start_time(std::process::id()).unwrap(),
            Some(start)
        );
        // Windows PIDs are multiples of four: this one names no process.
        assert_eq!(super::process_start_time(4_294_967_293).unwrap(), None);
        assert!(
            super::executable_paths_named("synchord-no-such-process-63b0.exe")
                .unwrap()
                .is_empty()
        );
    }
}
