//! Prune only recognized, unused Synchord installs after successful activation.
use super::{
    ACTIVE_VERSION_FILE, ROLLBACK_VERSION_FILE, VERIFIED_SHA256_FILE, binary_name, checksum,
    known_pin_for, parse_version, read_sha256_marker, read_version_marker,
    validate_executable_header,
};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

const LEGACY_INSTALL_LOCK: &str = ".install.lock";

fn plain(metadata: &fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    true
}

fn directory(path: &Path) -> bool {
    path.ancestors()
        .all(|p| fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && plain(&m)))
}

/// Older installers also left an empty per-version installation lock.
/// Old reviewed installs predate the checksum marker and use pinned bytes.
fn recognized(path: &Path, version: &str) -> bool {
    if parse_version(version).is_none() || !directory(path) {
        return false;
    }
    let binary = path.join(binary_name(cfg!(windows)));
    let Ok(entries) = fs::read_dir(path) else {
        return false;
    };
    for entry in entries {
        let Ok(entry) = entry else {
            return false;
        };
        if !entry.file_name().eq(binary_name(cfg!(windows)))
            && entry.file_name() != VERIFIED_SHA256_FILE
            && entry.file_name() != LEGACY_INSTALL_LOCK
        {
            return false;
        }
        if entry.file_name() == LEGACY_INSTALL_LOCK && !entry.metadata().is_ok_and(|m| m.len() == 0)
        {
            return false;
        }
        if !entry
            .path()
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && plain(&m))
        {
            return false;
        }
    }
    let Ok(digest) = checksum(&binary) else {
        return false;
    };
    if validate_executable_header(&binary, std::env::consts::OS, std::env::consts::ARCH).is_err() {
        return false;
    }
    let marker = path.join(VERIFIED_SHA256_FILE);
    if marker.symlink_metadata().is_ok() {
        return fs::symlink_metadata(&marker).is_ok_and(|m| m.len() <= 128)
            && read_sha256_marker(&marker).as_deref() == Some(digest.as_str());
    }
    known_pin_for(std::env::consts::OS, std::env::consts::ARCH, version)
        .is_some_and(|pin| pin.binary_sha256 == digest)
}

#[cfg(target_os = "linux")]
fn in_use() -> Result<Vec<PathBuf>, String> {
    let mut paths = Vec::new();
    for entry in fs::read_dir("/proc").map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if !entry
            .file_name()
            .to_string_lossy()
            .bytes()
            .all(|b| b.is_ascii_digit())
        {
            continue;
        }
        let process = entry.path();
        match fs::read_link(process.join("exe")) {
            Ok(path) => paths.push(path),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                // Inspect every readable image, even if it changed its comm.
                // Other users may hide exe; a matching server whose path
                // cannot be proved prevents pruning.
                match fs::read_to_string(process.join("comm")) {
                    Ok(name) if name.trim() == binary_name(false) => return Err(error.to_string()),
                    Ok(_) => {}
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.to_string()),
                }
            }
        }
    }
    Ok(paths)
}

#[cfg(windows)]
fn in_use() -> Result<Vec<PathBuf>, String> {
    synchord_platform::executable_paths_named(binary_name(true)).map_err(|e| e.to_string())
}

#[cfg(not(any(target_os = "linux", windows)))]
fn in_use() -> Result<Vec<PathBuf>, String> {
    Err("Server process inspection is unavailable on this platform".into())
}

fn used(paths: &[PathBuf], directory: &Path) -> bool {
    paths.iter().any(|p| {
        #[cfg(windows)]
        {
            let normal = |p: &Path| {
                p.to_string_lossy()
                    .trim_start_matches(r"\\?\")
                    .replace('/', "\\")
                    .to_lowercase()
            };
            let p = normal(p);
            let dir = normal(directory);
            p.strip_prefix(&dir)
                .is_some_and(|rest| rest.starts_with('\\'))
        }
        #[cfg(not(windows))]
        {
            p.starts_with(directory)
        }
    })
}

fn prune(
    home: &Path,
    mut processes: impl FnMut() -> Result<Vec<PathBuf>, String>,
) -> Result<Vec<PathBuf>, String> {
    let root = home.join(".antigravity-server/bin");
    if !directory(&root) {
        return Err("Antigravity server install root is not a plain directory".into());
    }
    let marker = root.join(ACTIVE_VERSION_FILE);
    if !marker
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && plain(&m) && m.len() <= 64)
    {
        return Err("Antigravity server active version is unverified".into());
    }
    let active = read_version_marker(&marker).ok_or("Invalid Antigravity server active version")?;
    let rollback_marker = root.join(ROLLBACK_VERSION_FILE);
    let rollback = match rollback_marker.symlink_metadata() {
        Ok(m) if m.is_file() && plain(&m) && m.len() <= 64 => Some(
            read_version_marker(&rollback_marker).ok_or("Invalid Antigravity rollback version")?,
        ),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        _ => return Err("Antigravity rollback version is unverified".into()),
    };
    for kept in std::iter::once(&active).chain(rollback.iter()) {
        let path = root.join(kept);
        if !directory(&path)
            || !path
                .join(binary_name(cfg!(windows)))
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && plain(&m))
        {
            return Err("Antigravity server retained version is unavailable".into());
        }
    }
    let mut removed = Vec::new();
    for entry in fs::read_dir(&root).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == active || rollback.as_deref() == Some(&name) || !recognized(&entry.path(), &name)
        {
            continue;
        }
        // Pre-root-lock installers may still hold this version's own lock.
        // Open only an existing plain lock accepted above; never create one.
        let legacy_lock = match fs::OpenOptions::new()
            .write(true)
            .open(entry.path().join(LEGACY_INSTALL_LOCK))
        {
            Ok(lock) => {
                if fs2::FileExt::try_lock_exclusive(&lock).is_err() {
                    continue;
                }
                Some(lock)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(_) => continue,
        };
        // Inspect immediately before removing bytes, after hashing. A process
        // still holding a replaced version keeps it until a later maintenance.
        if used(&processes()?, &entry.path()) {
            continue;
        }
        // Never recurse or follow links, even if another file appears here.
        fs::remove_file(entry.path().join(binary_name(cfg!(windows))))
            .map_err(|e| e.to_string())?;
        match fs::remove_file(entry.path().join(VERIFIED_SHA256_FILE)) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
        if legacy_lock.is_some() {
            drop(legacy_lock);
            fs::remove_file(entry.path().join(LEGACY_INSTALL_LOCK)).map_err(|e| e.to_string())?;
        }
        fs::remove_dir(entry.path()).map_err(|e| e.to_string())?;
        removed.push(entry.path());
    }
    Ok(removed)
}

/// Called with the installation lock still held. Cleanup cannot turn a
/// successful upgrade/rollback into a failed activation.
fn prune_locked(
    home: &Path,
    _installation_lock: fs::File,
    processes: impl FnMut() -> Result<Vec<PathBuf>, String>,
) -> Result<Vec<PathBuf>, String> {
    prune(home, processes)
}

pub(super) async fn after_activation(home: &Path, lock: fs::File) {
    let home = home.to_owned();
    // The blocking worker owns the actual lock even if cancellation drops
    // the updater future while filesystem/process inspection is in flight.
    match tokio::task::spawn_blocking(move || prune_locked(&home, lock, in_use)).await {
        Ok(Ok(removed)) => {
            for path in removed {
                eprintln!(
                    "agentd removed unused Antigravity server version: {}",
                    path.display()
                );
            }
        }
        Ok(Err(e)) => eprintln!("agentd Antigravity server version cleanup incomplete: {e}"),
        Err(e) => eprintln!("agentd could not inspect Antigravity server versions: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::antigravity_server::install::record_active_and_rollback;

    fn install(home: &Path, version: &str) -> PathBuf {
        let path = home.join(".antigravity-server/bin").join(version);
        fs::create_dir_all(&path).unwrap();
        let mut header = vec![0; 128];
        if cfg!(windows) {
            header[..2].copy_from_slice(b"MZ");
            header[60..64].copy_from_slice(&64u32.to_le_bytes());
            header[64..70].copy_from_slice(b"PE\0\0\x64\x86");
        } else {
            header[..6].copy_from_slice(b"\x7fELF\x02\x01");
            let machine: u16 = if cfg!(target_arch = "aarch64") {
                183
            } else {
                62
            };
            header[18..20].copy_from_slice(&machine.to_le_bytes());
        }
        let binary = path.join(binary_name(cfg!(windows)));
        fs::write(&binary, header).unwrap();
        fs::write(path.join(VERIFIED_SHA256_FILE), checksum(&binary).unwrap()).unwrap();
        path
    }

    fn three(home: &Path) -> (PathBuf, PathBuf, PathBuf) {
        let old = install(home, "2.19.1");
        let previous = install(home, "2.22.0");
        let current = install(home, "2.26.0");
        (old, previous, current)
    }

    #[test]
    fn upgrade_keeps_current_and_rollback_and_rollback_swaps_the_pair() {
        for rollback in [false, true] {
            let home = tempfile::tempdir().unwrap();
            let (old, previous, current) = three(home.path());
            let bin = old.parent().unwrap();
            record_active_and_rollback(bin, "2.26.0", Some("2.22.0")).unwrap();
            if rollback {
                record_active_and_rollback(bin, "2.22.0", Some("2.26.0")).unwrap();
            }
            assert_eq!(
                prune(home.path(), || Ok(vec![])).unwrap(),
                vec![old.clone()]
            );
            assert!(!old.exists());
            assert!(previous.exists());
            assert!(current.exists());
            assert_eq!(
                read_version_marker(&bin.join(ACTIVE_VERSION_FILE)).unwrap(),
                if rollback { "2.22.0" } else { "2.26.0" }
            );
            assert_eq!(
                read_version_marker(&bin.join(ROLLBACK_VERSION_FILE)).unwrap(),
                if rollback { "2.26.0" } else { "2.22.0" }
            );
            assert!(prune(home.path(), || Ok(vec![])).unwrap().is_empty());
        }
    }

    #[test]
    fn legacy_layout_prunes_both_surplus_versions_after_upgrade_or_rollback() {
        for rollback in [false, true] {
            let home = tempfile::tempdir().unwrap();
            let (old, previous, current) = three(home.path());
            for path in [&old, &previous] {
                fs::write(path.join(LEGACY_INSTALL_LOCK), "").unwrap();
            }
            let latest = install(home.path(), "2.28.0");
            let bin = latest.parent().unwrap();
            record_active_and_rollback(bin, "2.28.0", Some("2.26.0")).unwrap();
            if rollback {
                record_active_and_rollback(bin, "2.26.0", Some("2.28.0")).unwrap();
            }
            let mut removed = prune(home.path(), || Ok(vec![])).unwrap();
            removed.sort();
            assert_eq!(removed, vec![old.clone(), previous.clone()]);
            assert!(!old.exists());
            assert!(!previous.exists());
            assert!(current.exists());
            assert!(latest.exists());
        }
    }

    #[test]
    fn legacy_lock_in_use_or_with_contents_is_kept() {
        let home = tempfile::tempdir().unwrap();
        let (old, previous, _) = three(home.path());
        record_active_and_rollback(old.parent().unwrap(), "2.26.0", Some("2.22.0")).unwrap();
        let lock_path = old.join(LEGACY_INSTALL_LOCK);
        fs::write(&lock_path, "").unwrap();
        let lock = fs::OpenOptions::new().write(true).open(&lock_path).unwrap();
        fs2::FileExt::try_lock_exclusive(&lock).unwrap();
        assert!(prune(home.path(), || Ok(vec![])).unwrap().is_empty());
        assert!(old.join(binary_name(cfg!(windows))).exists());
        // A concurrent fork can inherit the locked file description until exec.
        fs2::FileExt::unlock(&lock).unwrap();
        drop(lock);
        fs::write(&lock_path, "unrelated data").unwrap();
        assert!(prune(home.path(), || Ok(vec![])).unwrap().is_empty());
        fs::write(&lock_path, "").unwrap();
        assert_eq!(
            prune(home.path(), || Ok(vec![])).unwrap(),
            vec![old.clone()]
        );
        assert!(!old.exists());
        assert!(previous.exists());
    }

    #[test]
    fn unrecognized_contents_checksums_markers_and_inaccessible_processes_are_kept() {
        let home = tempfile::tempdir().unwrap();
        let (old, previous, current) = three(home.path());
        let bin = old.parent().unwrap();
        record_active_and_rollback(bin, "2.26.0", Some("2.22.0")).unwrap();
        assert!(
            prune(
                home.path(),
                || Err("Cannot inspect a running server".into())
            )
            .is_err()
        );
        assert!(old.exists());
        let unrelated = install(home.path(), "2.10.0");
        fs::write(unrelated.join("user-file"), "keep").unwrap();
        let changed = install(home.path(), "2.11.0");
        fs::write(changed.join(VERIFIED_SHA256_FILE), "0".repeat(64)).unwrap();
        let unmarked = install(home.path(), "2.12.0");
        fs::remove_file(unmarked.join(VERIFIED_SHA256_FILE)).unwrap();
        let stage = install(home.path(), ".download-2.9.0");
        assert_eq!(prune(home.path(), || Ok(vec![])).unwrap(), vec![old]);
        for p in [previous, current, unrelated, changed, unmarked, stage] {
            assert!(p.exists(), "{}", p.display());
        }
    }

    #[test]
    fn missing_retained_version_never_discards_the_last_install() {
        let home = tempfile::tempdir().unwrap();
        let old = install(home.path(), "2.19.1");
        record_active_and_rollback(old.parent().unwrap(), "2.26.0", Some("2.22.0")).unwrap();
        assert!(prune(home.path(), || Ok(vec![])).is_err());
        assert!(old.exists());
    }

    #[tokio::test]
    async fn cancelled_updater_keeps_the_installation_locked_until_cleanup_finishes() {
        let home = tempfile::tempdir().unwrap();
        let (old, _, _) = three(home.path());
        let bin = old.parent().unwrap();
        record_active_and_rollback(bin, "2.26.0", Some("2.22.0")).unwrap();
        let lock_path = bin.join(".install.lock");
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&lock_path)
            .unwrap();
        fs2::FileExt::try_lock_exclusive(&lock).unwrap();
        let (started, ready) = tokio::sync::oneshot::channel();
        let (release, resume) = std::sync::mpsc::channel();
        let path = home.path().to_owned();
        let worker = tokio::spawn(async move {
            tokio::task::spawn_blocking(move || {
                let mut started = Some(started);
                prune_locked(&path, lock, move || {
                    if let Some(started) = started.take() {
                        let _ = started.send(());
                    }
                    resume
                        .recv_timeout(std::time::Duration::from_secs(5))
                        .map_err(|e| e.to_string())?;
                    Ok(vec![])
                })
            })
            .await
        });
        tokio::time::timeout(std::time::Duration::from_secs(5), ready)
            .await
            .unwrap()
            .unwrap();
        worker.abort();
        assert!(worker.await.unwrap_err().is_cancelled());
        let next = fs::OpenOptions::new().write(true).open(lock_path).unwrap();
        assert!(fs2::FileExt::try_lock_exclusive(&next).is_err());
        release.send(()).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while fs2::FileExt::try_lock_exclusive(&next).is_err() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(!old.exists());
    }

    #[cfg(unix)]
    #[test]
    fn directory_binary_marker_and_install_root_links_are_never_followed() {
        use std::os::unix::fs::symlink;
        let home = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let (old, _, _) = three(home.path());
        let bin = old.parent().unwrap();
        record_active_and_rollback(bin, "2.26.0", Some("2.22.0")).unwrap();
        let target = install(outside.path(), "2.1.0");
        symlink(&target, bin.join("2.1.0")).unwrap();
        let linked_binary = install(home.path(), "2.2.0");
        fs::remove_file(linked_binary.join(binary_name(false))).unwrap();
        symlink(
            target.join(binary_name(false)),
            linked_binary.join(binary_name(false)),
        )
        .unwrap();
        let linked_lock = install(home.path(), "2.4.0");
        fs::write(target.join(LEGACY_INSTALL_LOCK), "").unwrap();
        symlink(
            target.join(LEGACY_INSTALL_LOCK),
            linked_lock.join(LEGACY_INSTALL_LOCK),
        )
        .unwrap();
        let linked_marker = install(home.path(), "2.3.0");
        fs::remove_file(linked_marker.join(VERIFIED_SHA256_FILE)).unwrap();
        symlink(
            target.join(VERIFIED_SHA256_FILE),
            linked_marker.join(VERIFIED_SHA256_FILE),
        )
        .unwrap();
        assert_eq!(prune(home.path(), || Ok(vec![])).unwrap(), vec![old]);
        assert!(target.join(binary_name(false)).exists());
        assert!(linked_binary.exists());
        assert!(linked_marker.exists());
        assert!(linked_lock.exists());
        let linked_home = tempfile::tempdir().unwrap();
        symlink(
            home.path().join(".antigravity-server"),
            linked_home.path().join(".antigravity-server"),
        )
        .unwrap();
        assert!(prune(linked_home.path(), || Ok(vec![])).is_err());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_junction_version_and_install_root_are_never_followed() {
        let home = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let (old, _, _) = three(home.path());
        let bin = old.parent().unwrap();
        record_active_and_rollback(bin, "2.26.0", Some("2.22.0")).unwrap();
        let target = install(outside.path(), "2.1.0");
        async fn junction(link: &Path, target: &Path) {
            let output = tokio::time::timeout(
                std::time::Duration::from_secs(10),
                tokio::process::Command::new("cmd.exe")
                    .args(["/D", "/C", "mklink", "/J"])
                    // mklink treats a slash in an unquoted short path as a
                    // switch; Rust paths may contain both separator forms.
                    .arg(link.to_string_lossy().replace('/', "\\"))
                    .arg(target.to_string_lossy().replace('/', "\\"))
                    .kill_on_drop(true)
                    .output(),
            )
            .await
            .unwrap()
            .unwrap();
            assert!(output.status.success(), "{output:?}");
        }
        junction(&bin.join("2.1.0"), &target).await;
        assert_eq!(prune(home.path(), || Ok(vec![])).unwrap(), vec![old]);
        assert!(target.join(binary_name(true)).exists());
        let linked_home = tempfile::tempdir().unwrap();
        junction(
            &linked_home.path().join(".antigravity-server"),
            &home.path().join(".antigravity-server"),
        )
        .await;
        assert!(prune(linked_home.path(), || Ok(vec![])).is_err());
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "child process used by a_running_server_version_is_kept_until_it_exits"]
    fn holding_server_process() {
        let ready = std::env::var_os("SYNCHORD_RETENTION_READY").expect("owned child only");
        fs::write(ready, "ready").unwrap();
        std::thread::sleep(std::time::Duration::from_secs(60));
    }

    #[test]
    fn a_running_server_version_is_kept_until_it_exits() {
        struct Child(std::process::Child);
        impl Drop for Child {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let home = tempfile::tempdir().unwrap();
        let (old, _, _) = three(home.path());
        record_active_and_rollback(old.parent().unwrap(), "2.26.0", Some("2.22.0")).unwrap();
        let binary = old.join(binary_name(cfg!(windows)));
        #[cfg(target_os = "linux")]
        fs::copy("/usr/bin/python3", &binary).unwrap();
        #[cfg(windows)]
        fs::copy(std::env::current_exe().unwrap(), &binary).unwrap();
        fs::write(old.join(VERIFIED_SHA256_FILE), checksum(&binary).unwrap()).unwrap();
        let mut command = std::process::Command::new(&binary);
        #[cfg(windows)]
        command
            .args([
                "--exact",
                "antigravity_server::install::retention::tests::holding_server_process",
                "--ignored",
            ])
            .env("SYNCHORD_RETENTION_READY", home.path().join("ready"));
        #[cfg(target_os = "linux")]
        {
            // A small native image that keeps running when renamed. This
            // machine's multicall coreutils exits under the server basename.
            command.args(["-c", "import time; time.sleep(60)"]);
        }
        let mut child = Child(
            command
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap(),
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !used(&in_use().unwrap(), &old) {
            assert!(
                child.0.try_wait().unwrap().is_none(),
                "owned server stand-in exited before inspection"
            );
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(child.0.try_wait().unwrap().is_none());
        assert!(prune(home.path(), in_use).unwrap().is_empty());
        assert!(binary.exists());
        child.0.kill().unwrap();
        child.0.wait().unwrap();
        assert_eq!(prune(home.path(), in_use).unwrap(), vec![old]);
    }
}
