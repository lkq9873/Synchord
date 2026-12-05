//! Absolute paths for tests, spelled the way the running platform spells one.
//!
//! `AgentPath::new` requires `Path::is_absolute`, and the two platforms disagree
//! about what that means: on Windows `/workspace` is *rooted* but not absolute,
//! because it names no volume. Thirty-one tests wrote the POSIX spelling as a
//! literal and had therefore never passed on Windows -- the platform this
//! project targets first -- while passing everywhere they were usually run.
//!
//! One definition rather than a literal per callsite, so the next test to need
//! a workspace path cannot reintroduce the assumption by copying a neighbour.

/// `/workspace` on Unix, `C:\workspace` on Windows.
///
/// The volume is taken from the current directory rather than hardcoded to `C:`,
/// because a checkout on `D:` is ordinary and a test path on a volume that does
/// not exist is a different failure with the same shape.
pub(crate) fn absolute(relative: &str) -> String {
    let relative = relative.trim_start_matches('/');
    if cfg!(windows) {
        format!("{}\\{}", volume(), relative.replace('/', "\\"))
    } else {
        format!("/{relative}")
    }
}

/// An `AgentPath` at [`absolute`], for the common case of building one directly.
pub(crate) fn agent_path(relative: &str) -> synchord_protocol::AgentPath {
    synchord_protocol::AgentPath::new(absolute(relative)).expect("test paths are absolute")
}

#[cfg(windows)]
fn volume() -> String {
    use std::path::Component;

    std::env::current_dir()
        .ok()
        .and_then(|directory| match directory.components().next() {
            Some(Component::Prefix(prefix)) => {
                Some(prefix.as_os_str().to_string_lossy().into_owned())
            }
            _ => None,
        })
        .unwrap_or_else(|| "C:".to_owned())
}

#[cfg(not(windows))]
fn volume() -> String {
    String::new()
}

/// An unprivileged directory redirect: a symlink on Unix, an NTFS junction
/// on Windows. No Developer Mode, elevated token or optional program needed.
pub(crate) fn directory_link(target: &std::path::Path, link: &std::path::Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        let (target, link) = (target.to_path_buf(), link.to_path_buf());
        std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async {
                    let output = tokio::time::timeout(
                        std::time::Duration::from_secs(15),
                        crate::process_tree::capture(
                            tokio::process::Command::new("cmd.exe")
                                .args(["/D", "/C", "mklink", "/J"])
                                .arg(link.to_string_lossy().replace('/', "\\"))
                                .arg(target.to_string_lossy().replace('/', "\\"))
                                .stdin(std::process::Stdio::null()),
                        ),
                    )
                    .await
                    .expect("bounded junction creation")
                    .unwrap();
                    assert!(
                        output.status.success(),
                        "{}",
                        String::from_utf8_lossy(&output.stderr)
                    );
                })
        })
        .join()
        .unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The property every callsite depends on, asserted on this platform rather
    /// than on an assumption about which platform this is.
    #[test]
    fn every_produced_path_is_absolute() {
        for relative in [
            "workspace",
            "/workspace",
            "workspace/src/main.rs",
            "w",
            "other",
        ] {
            let path = absolute(relative);
            assert!(
                std::path::Path::new(&path).is_absolute(),
                "{path} is not absolute on this platform"
            );
            assert!(synchord_protocol::AgentPath::new(path).is_ok());
        }
    }

    /// Distinct inputs must stay distinct: several tests assert that two
    /// workspaces are not the same workspace.
    #[test]
    fn distinct_inputs_stay_distinct() {
        assert_ne!(absolute("workspace"), absolute("other"));
        assert_eq!(absolute("workspace"), absolute("/workspace"));
    }
}
