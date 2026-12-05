//! Agent-namespace spelling, not host/WSL conversion or filesystem discovery.
use std::path::{Path, PathBuf};

pub(crate) fn normalize(value: String) -> String {
    #[cfg(windows)]
    {
        windows_spelling(value)
    }
    #[cfg(not(windows))]
    {
        value
    }
}

/// Compare Rust canonical paths and native Git paths in the same namespace.
/// Unix bytes and non-Unicode paths are preserved exactly.
pub fn native_path_identity(path: &Path) -> PathBuf {
    #[cfg(windows)]
    if let Some(value) = path.to_str() {
        return PathBuf::from(windows_spelling(value.to_owned()));
    }
    path.to_path_buf()
}

#[cfg(any(windows, test))]
fn windows_spelling(value: String) -> String {
    let mut value = value.replace('/', "\\");
    if let Some(rest) = value.strip_prefix("\\\\?\\") {
        // Verbatim-only names must not be reinterpreted as ordinary Win32
        // names (trailing dots/spaces, device names, ADS, or dot components).
        let conventional = rest.split('\\').all(|part| {
            let stem = part.split('.').next().unwrap_or(part).to_ascii_uppercase();
            let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                || (stem.len() == 4
                    && (stem.starts_with("COM") || stem.starts_with("LPT"))
                    && stem.as_bytes()[3].is_ascii_digit());
            part != "."
                && part != ".."
                && !part.ends_with(['.', ' '])
                && !device
                && (!part.contains(':') || (part.len() == 2 && part.as_bytes()[1] == b':'))
        });
        if conventional {
            if rest.len() > 2 && rest.as_bytes()[1] == b':' {
                value = rest.to_owned();
            } else if rest
                .get(..4)
                .is_some_and(|s| s.eq_ignore_ascii_case("UNC\\"))
            {
                value = format!("\\\\{}", &rest[4..]);
            }
        }
    }
    let drive = if value.starts_with("\\\\?\\") { 4 } else { 0 };
    if value
        .as_bytes()
        .get(drive)
        .is_some_and(u8::is_ascii_alphabetic)
        && value.as_bytes().get(drive + 1) == Some(&b':')
    {
        let upper = (value.as_bytes()[drive] as char)
            .to_ascii_uppercase()
            .to_string();
        value.replace_range(drive..drive + 1, &upper);
    }
    while value.ends_with('\\') && value.len() > 3 && !value.ends_with(":\\") {
        value.pop();
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_spelling_unifies_git_drive_and_conventional_verbatim_paths() {
        for value in [
            r"c:\repo\Agent 版本",
            "C:/repo/Agent 版本",
            r"\\?\c:\repo\Agent 版本",
            r"C:\repo\Agent 版本\",
        ] {
            assert_eq!(windows_spelling(value.into()), r"C:\repo\Agent 版本");
        }
        assert_eq!(
            windows_spelling(r"\\?\UNC\server\share\repo".into()),
            r"\\server\share\repo"
        );
        assert_eq!(windows_spelling("c:/".into()), r"C:\");
        // Folder case can be meaningful in a case-sensitive Windows directory.
        assert_ne!(
            windows_spelling(r"C:\Repo".into()),
            windows_spelling(r"C:\repo".into())
        );
    }

    #[test]
    fn verbatim_only_names_are_not_merged_into_different_win32_names() {
        for value in [
            r"\\?\C:\repo.",
            r"\\?\C:\repo ",
            r"\\?\C:\NUL",
            r"\\?\C:\repo\..\x",
            r"\\?\C:\file:stream",
        ] {
            assert_eq!(windows_spelling(value.into()), value);
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn unix_agent_identity_preserves_all_existing_bytes() {
        for value in [
            "//tmp/repo",
            "/tmp/A/../a",
            "/tmp/with space/",
            "/tmp/c:\\repo",
        ] {
            assert_eq!(normalize(value.into()), value);
            assert_eq!(native_path_identity(Path::new(value)), PathBuf::from(value));
        }
    }
}
