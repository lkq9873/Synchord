//! DACLs for Synchord-owned state only. No vendor account files are opened.
use super::{owned, wide};
use std::ffi::c_void;
use std::io;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SDDL_REVISION_1, SE_FILE_OBJECT, SetSecurityInfo,
};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, EqualSid, GetAce,
    GetSecurityDescriptorControl, GetSecurityDescriptorDacl, GetSecurityDescriptorOwner,
    GetTokenInformation, OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSID,
    SE_DACL_PROTECTED, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateDirectoryW, CreateFileW, FILE_ALL_ACCESS, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FILE_STANDARD_INFO, FileAttributeTagInfo, FileStandardInfo,
    GetFileInformationByHandleEx, OPEN_EXISTING, READ_CONTROL,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

struct Local(*mut c_void);
impl Drop for Local {
    fn drop(&mut self) {
        // SAFETY: only LocalAlloc-family results are put in this owner, once.
        unsafe {
            LocalFree(self.0);
        }
    }
}

fn user_sid_string() -> io::Result<String> {
    let mut token = null_mut();
    // SAFETY: process pseudo-handle is borrowed; token output becomes owned.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = owned(token)?;
    let mut needed = 0;
    // SAFETY: sizing query accepts a null buffer of length zero.
    unsafe {
        GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut needed);
    }
    if needed < size_of::<TOKEN_USER>() as u32 {
        return Err(io::Error::last_os_error());
    }
    // Word alignment is sufficient for TOKEN_USER and its embedded SID.
    let mut buffer = vec![0_usize; (needed as usize).div_ceil(size_of::<usize>())];
    // SAFETY: aligned, initialized buffer has at least the requested byte size.
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buffer.as_mut_ptr().cast(),
            needed,
            &mut needed,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful TokenUser filled this aligned TOKEN_USER and SID.
    let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
    let mut text = null_mut();
    // SAFETY: SID is borrowed from the live token-information buffer.
    if unsafe { ConvertSidToStringSidW(user.User.Sid, &mut text) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let _text = Local(text.cast());
    let mut len = 0;
    // SAFETY: the API returns a NUL-terminated, LocalAlloc-owned UTF-16 string.
    unsafe {
        while *text.add(len) != 0 {
            len += 1;
        }
        String::from_utf16(std::slice::from_raw_parts(text, len))
            .map_err(|_| io::Error::other("invalid Windows user SID"))
    }
}

struct Descriptor {
    _allocation: Local,
    owner: PSID,
    acl: *mut ACL,
}
impl Descriptor {
    fn current_user() -> io::Result<Self> {
        let sid = user_sid_string()?;
        let sddl = wide(format!("O:{sid}D:P(A;OICI;FA;;;{sid})").as_ref())?;
        let mut sd = null_mut();
        // SAFETY: terminated input; the successful result is LocalAlloc-owned.
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let allocation = Local(sd);
        let (mut owner, mut acl, mut present, mut defaulted) = (null_mut(), null_mut(), 0, 0);
        // SAFETY: the descriptor remains live while its borrowed fields are used.
        if unsafe {
            GetSecurityDescriptorOwner(sd, &mut owner, &mut defaulted) == 0
                || GetSecurityDescriptorDacl(sd, &mut present, &mut acl, &mut defaulted) == 0
        } || present == 0
            || acl.is_null()
            || owner.is_null()
        {
            return Err(io::Error::other("private state descriptor is incomplete"));
        }
        Ok(Self {
            _allocation: allocation,
            owner,
            acl,
        })
    }

    fn protect(&self, handle: HANDLE) -> io::Result<()> {
        let mut owner = null_mut();
        let mut sd = null_mut();
        // SAFETY: outputs are borrowed from the returned, owned descriptor.
        let error = unsafe {
            GetSecurityInfo(
                handle,
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION,
                &mut owner,
                null_mut(),
                null_mut(),
                null_mut(),
                &mut sd,
            )
        };
        if error != 0 {
            return Err(io::Error::from_raw_os_error(error as i32));
        }
        let _sd = Local(sd);
        // SAFETY: both SIDs are valid fields of their live descriptors.
        if owner.is_null() || unsafe { EqualSid(owner, self.owner) } == 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Synchord state is not owned by the current Windows user",
            ));
        }
        // SAFETY: live handle plus the non-null DACL owned by this descriptor.
        let error = unsafe {
            SetSecurityInfo(
                handle,
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                self.acl,
                null(),
            )
        };
        if error != 0 {
            return Err(io::Error::from_raw_os_error(error as i32));
        }
        if !private_handle(handle, self.owner, true)? {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "private state ACL readback failed",
            ));
        }
        Ok(())
    }
}

/// Win32 file APIs need an extended absolute name beyond MAX_PATH. Resolve
/// lexically, without canonicalize: following a reparse point before opening
/// it would defeat the ACL traversal's outside-target protection.
fn file_name(path: &Path) -> io::Result<Vec<u16>> {
    let absolute = std::path::absolute(path)?;
    let raw: Vec<u16> = absolute.as_os_str().encode_wide().collect();
    let prefix: Vec<u16> = "\\\\?\\".encode_utf16().collect();
    let mut name = if raw.starts_with(&prefix) {
        raw
    } else if raw.starts_with(&[92, 92]) {
        "\\\\?\\UNC\\"
            .encode_utf16()
            .chain(raw.into_iter().skip(2))
            .collect()
    } else {
        prefix.into_iter().chain(raw).collect()
    };
    if name.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path contains NUL",
        ));
    }
    name.push(0);
    Ok(name)
}

fn open_plain(path: &Path, write_acl: bool) -> io::Result<(OwnedHandle, bool)> {
    let name = file_name(path)?;
    // SAFETY: terminated path and valid flags. OPEN_REPARSE_POINT opens the
    // entry itself, never an outside symlink/junction target.
    let handle = owned(unsafe {
        CreateFileW(
            name.as_ptr(),
            // MAXIMUM_ALLOWED suppresses SetSecurityInfo's automatic recursive
            // propagation. We visit and validate each child ourselves, so an
            // old junction/hardlink cannot change an outside target's ACL.
            if write_acl {
                0x02000000
            } else {
                READ_CONTROL | FILE_READ_ATTRIBUTES
            },
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            null_mut(),
        )
    })?;
    let mut attributes = FILE_ATTRIBUTE_TAG_INFO::default();
    // SAFETY: live file handle and initialized, correctly sized output buffer.
    if unsafe {
        GetFileInformationByHandleEx(
            handle.as_raw_handle(),
            FileAttributeTagInfo,
            (&mut attributes as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
            size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if attributes.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "state ACL traversal refuses reparse points",
        ));
    }
    if write_acl && attributes.FileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
        let mut info = FILE_STANDARD_INFO::default();
        // SAFETY: initialized, correctly sized buffer and live file handle.
        if unsafe {
            GetFileInformationByHandleEx(
                handle.as_raw_handle(),
                FileStandardInfo,
                (&mut info as *mut FILE_STANDARD_INFO).cast(),
                size_of::<FILE_STANDARD_INFO>() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if info.NumberOfLinks > 1 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "state ACL traversal refuses hard links",
            ));
        }
    }
    Ok((
        handle,
        attributes.FileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0,
    ))
}

/// Create the root privately on its first instant, before writing a lock/index.
/// Existing roots must be current-user-owned regular directories.
pub fn ensure_private_directory(path: &Path) -> io::Result<()> {
    let descriptor = Descriptor::current_user()?;
    if !path.exists() {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let name = file_name(path)?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor._allocation.0,
            bInheritHandle: 0,
        };
        // SAFETY: path/security descriptor stay valid for the synchronous call.
        if unsafe { CreateDirectoryW(name.as_ptr(), &attributes) } == 0
            && io::Error::last_os_error().kind() != io::ErrorKind::AlreadyExists
        {
            return Err(io::Error::last_os_error());
        }
    }
    let (handle, directory) = open_plain(path, true)?;
    if !directory {
        return Err(io::Error::other("state root is not a directory"));
    }
    descriptor.protect(handle.as_raw_handle())
}

/// Tighten old descendants too: Windows traversal privileges make a private
/// parent alone insufficient if a legacy child has an explicit public ACE.
/// Read metadata only, and reject every reparse point without following it.
pub fn secure_state_tree(root: &Path) -> io::Result<()> {
    ensure_private_directory(root)?;
    let descriptor = Descriptor::current_user()?;
    let mut folders = vec![root.to_path_buf()];
    let mut count = 0_usize;
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder)? {
            count += 1;
            if count > 1_000_000 {
                return Err(io::Error::other(
                    "state ACL traversal exceeds one million entries",
                ));
            }
            let path = entry?.path();
            let (handle, directory) = open_plain(&path, true)?;
            descriptor.protect(handle.as_raw_handle())?;
            if directory {
                folders.push(path);
            }
        }
    }
    Ok(())
}

fn private_handle(handle: HANDLE, expected: PSID, protected: bool) -> io::Result<bool> {
    let (mut owner, mut acl, mut sd) = (null_mut(), null_mut(), null_mut());
    // SAFETY: valid outputs; the allocated descriptor owns the returned SID/ACL.
    let error = unsafe {
        GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut acl,
            null_mut(),
            &mut sd,
        )
    };
    if error != 0 {
        return Err(io::Error::from_raw_os_error(error as i32));
    }
    let _sd = Local(sd);
    let (mut control, mut revision) = (0, 0);
    if owner.is_null() || acl.is_null() {
        return Ok(false);
    }
    // SAFETY: descriptor and SIDs are live OS-validated security structures.
    let valid = unsafe {
        EqualSid(owner, expected) != 0
            && GetSecurityDescriptorControl(sd, &mut control, &mut revision) != 0
    };
    if !valid {
        return Ok(false);
    }
    // SAFETY: non-null ACL was returned by GetSecurityInfo and remains owned.
    let count = unsafe { (*acl).AceCount };
    if (protected && control & SE_DACL_PROTECTED == 0) || count != 1 {
        return Ok(false);
    }
    let mut ace = null_mut();
    // SAFETY: the one existing ACE is borrowed from the live ACL.
    if unsafe { GetAce(acl, 0, &mut ace) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: GetAce supplies an aligned ACE_HEADER within this descriptor.
    let header = unsafe { &*ace.cast::<ACE_HEADER>() };
    if header.AceType != 0 || usize::from(header.AceSize) < size_of::<ACCESS_ALLOWED_ACE>() {
        return Ok(false);
    }
    // SAFETY: type/size were checked; the SID begins at ACCESS_ALLOWED_ACE.SidStart.
    let allowed = unsafe { &*ace.cast::<ACCESS_ALLOWED_ACE>() };
    let sid = std::ptr::addr_of!(allowed.SidStart).cast_mut().cast();
    // SAFETY: valid SID inside the OS-provided allow ACE and live expected SID.
    Ok(
        allowed.Mask & FILE_ALL_ACCESS == FILE_ALL_ACCESS
            && unsafe { EqualSid(sid, expected) } != 0,
    )
}

/// Readback used by native tests and startup enforcement; no content is read.
pub fn is_user_private(path: &Path) -> io::Result<bool> {
    let descriptor = Descriptor::current_user()?;
    let (handle, _) = open_plain(path, false)?;
    private_handle(handle.as_raw_handle(), descriptor.owner, false)
}
