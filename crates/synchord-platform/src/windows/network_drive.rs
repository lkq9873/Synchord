//! A temporary drive-letter working directory for Windows batch launchers.

use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::path::{Component, Path, PathBuf, Prefix};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::NO_ERROR;
use windows_sys::Win32::NetworkManagement::WNet::{
    CONNECT_LOCALDRIVE, CONNECT_REDIRECT, CONNECT_TEMPORARY, NETRESOURCEW, RESOURCETYPE_DISK,
    WNetCancelConnection2W, WNetUseConnectionW,
};

#[derive(Debug)]
pub struct NetworkDrive {
    directory: PathBuf,
    name: [u16; 3],
}

impl NetworkDrive {
    pub fn for_unc(workspace: &Path) -> io::Result<Option<Self>> {
        let mut parts = workspace.components();
        let Some(Component::Prefix(prefix)) = parts.next() else {
            return Ok(None);
        };
        let (host, share) = match prefix.kind() {
            Prefix::UNC(host, share) => (host, share),
            // The caller normalizes ordinary verbatim UNC spellings. Names
            // requiring verbatim semantics may resolve to another directory
            // through an ordinary drive-letter path.
            Prefix::VerbatimUNC(..) => {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "the workspace requires a verbatim path that cmd.exe cannot use",
                ));
            }
            _ => return Ok(None),
        };
        let mut remote = OsString::from(r"\\");
        remote.push(host);
        remote.push(r"\");
        remote.push(share);
        let mut remote = super::wide(&remote)?;
        let resource = NETRESOURCEW {
            dwType: RESOURCETYPE_DISK,
            lpRemoteName: remote.as_mut_ptr(),
            ..Default::default()
        };
        let mut access = vec![0u16; remote.len().max(4)];
        let mut length = access.len() as u32;
        let mut result = 0;
        // SAFETY: terminated remote name and valid output storage owned by this call.
        // Windows picks an unused drive, with no credentials supplied, UI, or persistence.
        let code = unsafe {
            WNetUseConnectionW(
                null_mut(),
                &resource,
                null(),
                null(),
                CONNECT_REDIRECT | CONNECT_TEMPORARY,
                access.as_mut_ptr(),
                &mut length,
                &mut result,
            )
        };
        if code != NO_ERROR {
            return Err(io::Error::from_raw_os_error(code as i32));
        }
        let name = [access[0], access[1], access[2]];
        if result & CONNECT_LOCALDRIVE == 0 || name[1..] != [u16::from(b':'), 0] {
            return Err(io::Error::other(
                "Windows did not allocate a network drive letter",
            ));
        }
        let mut directory = PathBuf::from(OsString::from_wide(&name[..2]));
        directory.push(r"\");
        for part in parts {
            directory.push(part.as_os_str());
        }
        Ok(Some(Self { directory, name }))
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }
}

impl Drop for NetworkDrive {
    fn drop(&mut self) {
        // SAFETY: name is the terminated, unused drive letter this guard allocated.
        // Its owner's Job has been terminated before dropping this guard.
        unsafe { WNetCancelConnection2W(self.name.as_ptr(), 0, 1) };
    }
}
