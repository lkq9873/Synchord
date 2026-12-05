//! Inspect open local files without changing their shares or stopping a process.

use std::{
    fs::OpenOptions,
    io,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS},
    Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_NAME_OPENED, GetFinalPathNameByHandleW, VOLUME_NAME_GUID,
    },
    System::RestartManager::{
        CCH_RM_SESSION_KEY, RM_PROCESS_INFO, RmEndSession, RmGetList, RmRebootReasonDetectedSelf,
        RmRegisterResources, RmStartSession,
    },
};

/// Confirm the store resolves to a local volume. Network shares have no
/// volume GUID path, and this machine cannot see a server's open handles.
pub fn require_local_directory(path: &Path) -> io::Result<()> {
    let directory = OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    // SAFETY: live directory handle. A zero-sized buffer requests the length.
    let size = unsafe {
        GetFinalPathNameByHandleW(
            directory.as_raw_handle(),
            null_mut(),
            0,
            FILE_NAME_OPENED | VOLUME_NAME_GUID,
        )
    };
    if size == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

struct Session(u32);

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: this session came from RmStartSession and is ended once.
        unsafe { RmEndSession(self.0) };
    }
}

/// PIDs observed using these local files. The caller needs to supply full
/// filenames. These PIDs are observations and confer no process ownership.
pub fn file_users(files: &[PathBuf]) -> io::Result<Vec<u32>> {
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let names = files
        .iter()
        .map(|path| super::wide(path.as_os_str()))
        .collect::<io::Result<Vec<_>>>()?;
    let paths: Vec<_> = names.iter().map(|name| name.as_ptr()).collect();
    let count = u32::try_from(paths.len()).map_err(io::Error::other)?;
    let mut session = 0;
    let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
    // SAFETY: writable handle and key buffer sized as required by RmStartSession.
    let status = unsafe { RmStartSession(&mut session, 0, key.as_mut_ptr()) };
    if status != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let session = Session(session);
    // SAFETY: the live session and every terminated filename stay in scope.
    let status =
        unsafe { RmRegisterResources(session.0, count, paths.as_ptr(), 0, null(), 0, null()) };
    if status != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let mut apps = vec![RM_PROCESS_INFO::default(); 8];
    for _ in 0..4 {
        let mut needed = 0;
        let mut count = apps.len() as u32;
        let mut reason = 0;
        // SAFETY: the output buffer has count initialized elements. The
        // supplied handle and all output parameters live through this call.
        let status = unsafe {
            RmGetList(
                session.0,
                &mut needed,
                &mut count,
                apps.as_mut_ptr(),
                &mut reason,
            )
        };
        match status {
            ERROR_SUCCESS => {
                // Restart Manager can flag that we ourselves use a file.
                // Other flags mean it cannot account for or clear every user.
                if reason & !(RmRebootReasonDetectedSelf as u32) != 0 {
                    return Err(io::Error::other(format!(
                        "Windows Restart Manager could not account for every process (reason 0x{reason:X})"
                    )));
                }
                let filled = apps.get(..count as usize).ok_or_else(|| {
                    io::Error::other("Windows Restart Manager returned an invalid process count")
                })?;
                return Ok(filled.iter().map(|app| app.Process.dwProcessId).collect());
            }
            ERROR_MORE_DATA if needed as usize > apps.len() && needed <= 4096 => {
                apps.resize(needed as usize, RM_PROCESS_INFO::default());
            }
            _ => return Err(io::Error::from_raw_os_error(status as i32)),
        }
    }
    Err(io::Error::other(
        "The Windows list of processes using these files kept changing",
    ))
}
