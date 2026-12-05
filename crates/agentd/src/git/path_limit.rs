//! Git for Windows still rejects a long working directory even with
//! core.longpaths=true. File paths *inside* a shorter checkout are separate.
use std::path::Path;

pub(crate) fn preflight(directory: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        let path = synchord_protocol::native_path_identity(
            &std::fs::canonicalize(directory).unwrap_or_else(|_| directory.to_owned()),
        );
        validate(&path.to_string_lossy())?;
    }
    #[cfg(not(windows))]
    let _ = directory;
    Ok(())
}

#[cfg(any(windows, test))]
fn validate(path: &str) -> Result<(), String> {
    let units = path.encode_utf16().count();
    // Git 2.54.0.windows.1 rejects chdir at 259, including with -c
    // core.longpaths=true: its MAX_PATH buffer also needs a separator/NUL.
    if units >= 259 {
        return Err(format!(
            "Git for Windows cannot use the project/worktree directory \"{path}\": its path is {units} UTF-16 code units long and exceeds Git's working-directory MAX_PATH buffer (260 including separator/terminator). Choose a shorter directory before opening the project or creating a worktree. core.longpaths does not remove this Git working-directory limit."
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn directory_limit_counts_utf16_and_says_the_path_length_and_git_cause() {
        let path = format!(r"C:\{}", "a".repeat(255));
        assert!(validate(&path).is_ok());
        let long = format!("{path}界");
        let error = validate(&long).unwrap_err();
        assert!(error.contains(&long));
        assert!(error.contains("259 UTF-16"));
        assert!(error.contains("Git for Windows"));
        assert!(error.contains("MAX_PATH"));
        assert!(validate(&format!(r"C:\{}", "🦀".repeat(128))).is_err());
        // A long file below a short project is not passed to this guard.
        assert!(validate(r"C:\short project").is_ok());
    }
}
