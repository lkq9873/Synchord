//! Read a PowerShell package target without activating an App Execution Alias.
use super::{owned, wide};
use std::{
    io,
    os::windows::io::AsRawHandle,
    path::{Path, PathBuf},
    ptr::null,
};
use windows_sys::Win32::{
    Storage::FileSystem::{
        CreateFileW, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    },
    System::IO::DeviceIoControl,
};

/// Only the measured version-3 Microsoft PowerShell alias format is accepted.
/// Unknown versions/packages remain aliases and callers retain their fallback.
/// No package activation, manifest/configuration read or WindowsApps mutation.
pub fn powershell_alias_target(alias: &Path) -> io::Result<Option<PathBuf>> {
    if !super::is_app_execution_alias(alias)? {
        return Ok(None);
    }
    let name = wide(alias.as_os_str())?;
    // SAFETY: terminated path; OPEN_REPARSE_POINT reads the alias itself;
    // returned handle is freshly owned and cannot be inherited.
    let handle = owned(unsafe {
        CreateFileW(
            name.as_ptr(),
            FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        )
    })?;
    let mut buffer = [0u8; 16 * 1024];
    let mut length = 0;
    // SAFETY: live handle, correctly sized writable buffer and output length;
    // this synchronous metadata request retains no pointers after returning.
    if unsafe {
        DeviceIoControl(
            handle.as_raw_handle(),
            0x900a8,
            null(),
            0,
            buffer.as_mut_ptr().cast(),
            buffer.len() as u32,
            &mut length,
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(parse(&buffer[..length as usize]).filter(|target| {
        target.is_file() && super::is_app_execution_alias(target).is_ok_and(|alias| !alias)
    }))
}

fn parse(buffer: &[u8]) -> Option<PathBuf> {
    if buffer.len() < 12 || u32::from_le_bytes(buffer[..4].try_into().ok()?) != 0x8000001b {
        return None;
    }
    let length = u16::from_le_bytes(buffer[4..6].try_into().ok()?) as usize;
    let data = buffer.get(8..8 + length)?;
    if data.len() < 4
        || !data.len().is_multiple_of(2)
        || u32::from_le_bytes(data[..4].try_into().ok()?) != 3
    {
        return None;
    }
    let units: Vec<_> = data[4..]
        .chunks_exact(2)
        .map(|v| u16::from_le_bytes([v[0], v[1]]))
        .collect();
    if units.last() != Some(&0) {
        return None;
    }
    let strings: Vec<_> = units
        .split(|&v| v == 0)
        .map(String::from_utf16)
        .collect::<Result<_, _>>()
        .ok()?;
    if strings.len() != 5
        || strings[0] != "Microsoft.PowerShell_8wekyb3d8bbwe"
        || strings[1] != "Microsoft.PowerShell_8wekyb3d8bbwe!App"
        || strings[3] != "0"
        || !strings[4].is_empty()
    {
        return None;
    }
    let target = PathBuf::from(&strings[2]);
    is_powershell_package_target(&target).then_some(target)
}

/// The measured package executable shape, used only to choose its dedicated
/// startup policy. This never grants an alias an exception to Job ownership.
pub fn is_powershell_package_target(target: &Path) -> bool {
    let Some(package) = target
        .parent()
        .and_then(Path::file_name)
        .and_then(|s| s.to_str())
    else {
        return false;
    };
    target.is_absolute()
        && target.file_name().is_some_and(|name| name == "pwsh.exe")
        && package.starts_with("Microsoft.PowerShell_")
        && package.ends_with("__8wekyb3d8bbwe")
        && target
            .parent()
            .and_then(Path::parent)
            .and_then(Path::file_name)
            .is_some_and(|name| name == "WindowsApps")
        && !target
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn data(version: u32, package: &str, target: &str) -> Vec<u8> {
        let mut payload = version.to_le_bytes().to_vec();
        for value in [
            package,
            "Microsoft.PowerShell_8wekyb3d8bbwe!App",
            target,
            "0",
        ] {
            payload.extend(value.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
        }
        let mut buffer = 0x8000001bu32.to_le_bytes().to_vec();
        buffer.extend((payload.len() as u16).to_le_bytes());
        buffer.extend([0, 0]);
        buffer.extend(payload);
        buffer
    }
    #[test]
    fn only_the_complete_measured_powershell_package_format_is_accepted() {
        let path = r"C:\Program Files\WindowsApps\Microsoft.PowerShell_7.6.8.0_x64__8wekyb3d8bbwe\pwsh.exe";
        let package = "Microsoft.PowerShell_8wekyb3d8bbwe";
        let buffer = data(3, package, path);
        assert_eq!(parse(&buffer), Some(PathBuf::from(path)));
        for length in 0..buffer.len() {
            assert!(parse(&buffer[..length]).is_none());
        }
        for buffer in [
            data(4, package, path),
            data(3, "Other.App_123", path),
            data(3, package, r"C:\somewhere\pwsh.exe"),
            data(3, package, r"pwsh.exe"),
            data(3, package, &path.replace("pwsh.exe", "other.exe")),
        ] {
            assert!(parse(&buffer).is_none());
        }
    }
}
