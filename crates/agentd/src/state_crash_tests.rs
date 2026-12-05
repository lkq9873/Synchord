//! Kill the test process at real production publication boundaries. On Unix
//! Child::kill is SIGKILL; on Windows it is TerminateProcess. Every child is
//! owned, bounded and reaped before its parent test ends.
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

pub(crate) fn serial() -> std::sync::MutexGuard<'static, ()> {
    static PARENTS: std::sync::Mutex<()> = std::sync::Mutex::new(());
    PARENTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(crate) fn checkpoint(phase: &str, destination: &Path) {
    if std::env::var_os("SYNCHORD_CRASH_PHASE").as_deref() != Some(phase.as_ref())
        || std::env::var_os("SYNCHORD_CRASH_TARGET").as_deref() != Some(destination.as_os_str())
    {
        return;
    }
    let marker = PathBuf::from(std::env::var_os("SYNCHORD_CRASH_MARKER").unwrap());
    fs::write(marker, phase).unwrap();
    std::thread::sleep(Duration::from_secs(30));
    panic!("parent did not kill the crash-test child within 30 seconds");
}

struct OwnedChild(Child);
impl Drop for OwnedChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub(crate) fn kill_at(root: &Path, target: &Path, phase: &str, test: &str) {
    let marker = root.join("kill-ready");
    let _ = fs::remove_file(&marker);
    let mut child = OwnedChild(
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test, "--nocapture"])
            .env("SYNCHORD_CRASH_TEST", test)
            .env("SYNCHORD_CRASH_ROOT", root)
            .env("SYNCHORD_CRASH_TARGET", target)
            .env("SYNCHORD_CRASH_PHASE", phase)
            .env("SYNCHORD_CRASH_MARKER", &marker)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(20);
    while !marker.exists() {
        assert!(
            child.0.try_wait().unwrap().is_none(),
            "child exited before {phase}"
        );
        assert!(Instant::now() < deadline, "child did not reach {phase}");
        std::thread::sleep(Duration::from_millis(2));
    }
    child.0.kill().unwrap();
    assert!(!child.0.wait().unwrap().success());
}

pub(crate) fn child_root(test: &str) -> Option<PathBuf> {
    (std::env::var("SYNCHORD_CRASH_TEST").as_deref() == Ok(test))
        .then(|| PathBuf::from(std::env::var_os("SYNCHORD_CRASH_ROOT").unwrap()))
}

/// The callback goes through an owner's real serializer and save routine;
/// the expected destination is compared byte for byte, never just parsed.
pub(crate) fn file(writer: impl Fn(&Path, &str) -> PathBuf) {
    let current = std::thread::current();
    let test = current.name().unwrap();
    if let Some(root) = child_root(test) {
        writer(&root, "new");
        panic!("writer never reached its crash checkpoint");
    }
    // Keep hundreds of kill-test forks from bursting alongside the suite's
    // other process tests. Each child still executes the real writer.
    let _serial = serial();
    let root = tempfile::tempdir().unwrap();
    let target = writer(root.path(), "new");
    let after = fs::read(&target).unwrap();
    writer(root.path(), "old");
    let before = fs::read(&target).unwrap();
    assert_ne!(before, after);
    for _ in 0..4 {
        for phase in ["half_written", "before_replace", "after_replace"] {
            writer(root.path(), "old");
            kill_at(root.path(), &target, phase, test);
            let expected = if phase == "after_replace" {
                &after
            } else {
                &before
            };
            assert_eq!(&fs::read(&target).unwrap(), expected, "{test}: {phase}");
        }
    }
    // A first creation has no old file. An incomplete staging write must
    // leave it absent rather than publishing half of the first version.
    fs::remove_file(&target).unwrap();
    kill_at(root.path(), &target, "half_written", test);
    assert!(!target.exists());
    writer(root.path(), "new");
    assert_eq!(fs::read(&target).unwrap(), after);
    eprintln!(
        "{test}: 13 kills, 8 old / 4 new / 1 absent; root {}",
        root.path().display()
    );
}

#[test]
fn state_index_replacement_survives_process_kills() {
    file(|root, generation| {
        let value =
            serde_json::json!({"generation":generation,"rows":vec![generation.repeat(1024);256]});
        crate::persistence::write_atomically(
            root,
            "state.json",
            &serde_json::to_vec(&value).unwrap(),
        )
        .unwrap();
        root.join("state.json")
    });
}
