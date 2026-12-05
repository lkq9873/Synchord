//! Agent CLIs started as the leader of a process group of their own, so that
//! stopping one stops what it started.
//!
//! `codex` is an npm launcher: Node starts the native app-server with
//! inherited stdio and forwards only the signals it can catch. Killing the
//! launcher left the native process running, reparented, holding pipes agentd
//! still read -- about 150 MB for each discovery and each allowance read, until
//! agentd exited. The group is killed as a whole instead.

use std::io;
use std::process::{ExitStatus, Output};

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};

/// A child and whatever it started in its group. Dropping it kills them all.
#[derive(Debug)]
pub(crate) struct ProcessTree {
    child: Child,
    pub(crate) stdin: Option<ChildStdin>,
    pub(crate) stdout: Option<ChildStdout>,
    pub(crate) stderr: Option<ChildStderr>,
    #[cfg(windows)]
    job: std::sync::Arc<synchord_platform::Job>,
    #[cfg(windows)]
    working_directory_drive: Option<synchord_platform::NetworkDrive>,
    /// The group's id, which is the leader's process id. Kept only until the
    /// leader is reaped: that id is certain to name this group while the
    /// leader or any member lives, and could name a stranger's afterwards.
    #[cfg(unix)]
    group: Option<u32>,
}

impl ProcessTree {
    pub(crate) fn spawn(command: &mut Command) -> io::Result<Self> {
        #[cfg(windows)]
        let working_directory = {
            let inherited_path = std::env::var_os("PATH");
            let override_path = command
                .as_std()
                .get_envs()
                .find(|(key, _)| key.eq_ignore_ascii_case(std::ffi::OsStr::new("PATH")));
            let search_path = override_path.map_or(inherited_path.as_deref(), |(_, value)| value);
            let entry = owned_windows_entry(command.as_std().get_program(), search_path)?;
            let batch = entry
                .as_deref()
                .and_then(std::path::Path::extension)
                .is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat")
                });
            match command.as_std().get_current_dir().filter(|_| batch) {
                Some(workspace) => {
                    let path = synchord_protocol::native_path_identity(workspace);
                    let drive = synchord_platform::NetworkDrive::for_unc(&path).map_err(|error| {
                        io::Error::new(
                            error.kind(),
                            format!(
                                "cannot give the Windows batch launcher a working directory for {}: {error}",
                                workspace.display()
                            ),
                        )
                    })?;
                    drive.map(|drive| (workspace.to_owned(), drive))
                }
                None => None,
            }
        };
        #[cfg(unix)]
        command.process_group(0);
        #[cfg(windows)]
        command.creation_flags(0x08000004); // CREATE_NO_WINDOW | CREATE_SUSPENDED.
        #[cfg(windows)]
        let job = synchord_platform::Job::new()?;
        command.kill_on_drop(true);
        // cmd.exe replaces a UNC working directory with the Windows system
        // directory. Supply the same folder via a drive until the whole Job exits.
        #[cfg(windows)]
        if let Some((_, drive)) = &working_directory {
            command.current_dir(drive.directory());
        }
        let mut attempts = 0_u32;
        let child = loop {
            match command.spawn() {
                Ok(child) => break Ok(child),
                // Another test thread forking while a stand-in script was
                // written can hold the descriptor open until its child execs.
                Err(error)
                    if error.kind() == io::ErrorKind::ExecutableFileBusy && attempts < 50 =>
                {
                    attempts += 1;
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(error) => break Err(error),
            }
        };
        #[cfg(windows)]
        if let Some((workspace, _)) = &working_directory {
            command.current_dir(workspace);
        }
        let mut child = child?;
        let group = child.id();
        #[cfg(windows)]
        if let Err(error) = group
            .ok_or_else(|| io::Error::other("new child omitted its PID"))
            .and_then(|id| {
                job.assign(id)
                    .and_then(|()| synchord_platform::resume_suspended(id))
            })
        {
            let _ = job.terminate();
            let _ = child.start_kill();
            return Err(error);
        }
        Ok(Self {
            stdin: child.stdin.take(),
            stdout: child.stdout.take(),
            stderr: child.stderr.take(),
            child,
            #[cfg(unix)]
            group,
            #[cfg(windows)]
            job: std::sync::Arc::new(job),
            #[cfg(windows)]
            working_directory_drive: working_directory.map(|(_, drive)| drive),
        })
    }

    /// The leader's process id while it has not been reaped.
    pub(crate) fn id(&self) -> Option<u32> {
        self.child.id()
    }

    /// Allow holder checks without extending the lifetime of this Job.
    #[cfg(windows)]
    pub(crate) fn job(&self) -> std::sync::Weak<synchord_platform::Job> {
        std::sync::Arc::downgrade(&self.job)
    }

    pub(crate) fn stdin(&mut self) -> Option<ChildStdin> {
        self.stdin.take()
    }

    pub(crate) fn stdout(&mut self) -> Option<ChildStdout> {
        self.stdout.take()
    }

    pub(crate) fn stderr(&mut self) -> Option<ChildStderr> {
        self.stderr.take()
    }

    #[cfg(windows)]
    pub(crate) async fn kill(&mut self) -> io::Result<()> {
        self.terminate_job()?;
        self.child.wait().await.map(|_| ())
    }

    #[cfg(windows)]
    pub(crate) async fn wait_with_output(mut self) -> io::Result<Output> {
        drop(self.stdin.take());
        let (stdout, stderr) = (self.stdout.take(), self.stderr.take());
        let (status, stdout, stderr) =
            tokio::try_join!(self.wait(), read_all(stdout), read_all(stderr))?;
        Ok(Output {
            status,
            stdout,
            stderr,
        })
    }

    /// The leader's exit, if it has exited. What it left in its group is
    /// killed as the leader is reaped.
    pub(crate) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        let status = self.child.try_wait()?;
        if status.is_some() {
            self.reaped();
        }
        Ok(status)
    }

    /// Wait for the leader to exit; what it left in its group is then killed.
    pub(crate) async fn wait(&mut self) -> io::Result<ExitStatus> {
        drop(self.stdin.take());
        let status = self.child.wait().await?;
        self.reaped();
        Ok(status)
    }

    /// Kill the whole group, then the leader, without waiting for either.
    pub(crate) fn start_kill(&mut self) {
        self.kill_group();
        let _ = self.child.start_kill();
    }

    fn reaped(&mut self) {
        self.kill_group();
        #[cfg(unix)]
        {
            self.group = None;
        }
    }

    fn kill_group(&mut self) {
        #[cfg(windows)]
        let _ = self.terminate_job();
        #[cfg(unix)]
        if let Some(group) = self.group.and_then(|id| i32::try_from(id).ok()) {
            let _ = nix::sys::signal::killpg(
                nix::unistd::Pid::from_raw(group),
                nix::sys::signal::Signal::SIGKILL,
            );
        }
    }

    #[cfg(windows)]
    fn terminate_job(&mut self) -> io::Result<()> {
        self.job.terminate()?;
        // Release the drive even when an inbox task keeps the stopped tree
        // alive through service shutdown.
        self.working_directory_drive = None;
        Ok(())
    }
}

/// A broker activation is not a CreateProcess descendant and cannot be kept
/// in this owner's Job. Reject the entry before starting any vendor program.
#[cfg(windows)]
pub(crate) fn ensure_owned_windows_entry(
    program: &std::ffi::OsStr,
    path: Option<&std::ffi::OsStr>,
) -> io::Result<()> {
    owned_windows_entry(program, path).map(drop)
}

#[cfg(windows)]
fn owned_windows_entry(
    program: &std::ffi::OsStr,
    path: Option<&std::ffi::OsStr>,
) -> io::Result<Option<std::path::PathBuf>> {
    let entry = crate::agent_registry::resolve_executable_on_path(program, path);
    if let Some(entry) = &entry
        && synchord_platform::is_app_execution_alias(entry)?
    {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!(
                "Windows App Execution Alias {} activates through an external broker and cannot be owned by a Job; select the installed native executable",
                entry.display()
            ),
        ));
    }
    Ok(entry)
}

// Existing direct-child call sites retain their Unix behavior. On Windows all
// of them use the same suspended-start Job ownership as shared hosts.
#[cfg(windows)]
pub(crate) type OwnedChild = ProcessTree;
#[cfg(not(windows))]
pub(crate) type OwnedChild = Child;

pub(crate) fn spawn_child(command: &mut Command) -> io::Result<OwnedChild> {
    #[cfg(windows)]
    {
        ProcessTree::spawn(command)
    }
    #[cfg(not(windows))]
    {
        command.kill_on_drop(true).spawn()
    }
}

pub(crate) async fn capture(command: &mut Command) -> io::Result<Output> {
    #[cfg(windows)]
    {
        command
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        output(command).await
    }
    #[cfg(not(windows))]
    {
        command.output().await
    }
}

impl Drop for ProcessTree {
    fn drop(&mut self) {
        self.start_kill();
    }
}

/// `Command::output` for an Agent CLI: the command's output once it exits.
/// Dropped before that -- a timeout around it -- it kills the whole group.
pub(crate) async fn output(command: &mut Command) -> io::Result<Output> {
    let mut tree = ProcessTree::spawn(command)?;
    let (stdout, stderr) = (tree.stdout(), tree.stderr());
    let (status, stdout, stderr) =
        tokio::try_join!(tree.wait(), read_all(stdout), read_all(stderr))?;
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

async fn read_all(stream: Option<impl AsyncRead + Unpin>) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    if let Some(mut stream) = stream {
        stream.read_to_end(&mut bytes).await?;
    }
    Ok(bytes)
}

#[cfg(all(test, unix))]
pub(crate) mod testing {
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    /// `source` as an executable at `path`. Written by this process, a test
    /// thread forking meanwhile would hold it open for writing until its
    /// child execs, and running it then fails with ETXTBSY ("text file
    /// busy"), which made a health test fail now and then. `install` writes
    /// it from a process of its own instead.
    pub(crate) fn executable(path: &Path, source: &str) {
        let draft = path.with_extension("draft");
        std::fs::write(&draft, source).unwrap();
        let installed = std::process::Command::new("install")
            .args(["-m", "755"])
            .arg(&draft)
            .arg(path)
            .status()
            .unwrap();
        assert!(installed.success(), "install {}", path.display());
        std::fs::remove_file(&draft).unwrap();
    }

    /// `tests/fixtures/codex-launcher.py` as `codex` in a directory of its
    /// own, beside the `native.pids` it writes. The simulator it runs, if any,
    /// is `codex-native` in the same directory.
    pub(crate) fn codex_launcher(simulator: Option<&str>) -> (tempfile::TempDir, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let launcher = root.path().join("codex");
        executable(
            &launcher,
            include_str!("../tests/fixtures/codex-launcher.py"),
        );
        if let Some(simulator) = simulator {
            executable(&root.path().join("codex-native"), simulator);
        }
        (root, launcher)
    }

    /// The native processes the launcher in `root` started.
    pub(crate) fn natives(root: &Path) -> Vec<u32> {
        std::fs::read_to_string(root.join("native.pids"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| line.trim().parse().ok())
            .collect()
    }

    /// Whether `pid` still runs. A zombie has stopped: it waits only for
    /// whichever process adopted it to reap it.
    pub(crate) fn running(pid: u32) -> bool {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
            // The state follows the command name, which is in parentheses and
            // may itself contain them.
            stat.rsplit_once(')')
                .and_then(|(_, rest)| rest.split_whitespace().next())
                .is_some_and(|state| !matches!(state, "Z" | "X"))
        })
    }

    /// The native processes of `root` still running after `within`.
    pub(crate) async fn left_running(root: &Path, within: Duration) -> Vec<u32> {
        let deadline = Instant::now() + within;
        loop {
            let running: Vec<u32> = natives(root)
                .into_iter()
                .filter(|pid| running(*pid))
                .collect();
            if running.is_empty() || Instant::now() >= deadline {
                return running;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Stop what a failed test left running, so it does not outlive the test.
    pub(crate) fn stop(pids: &[u32]) {
        for pid in pids {
            let _ = nix::sys::signal::kill(
                nix::unistd::Pid::from_raw(*pid as i32),
                nix::sys::signal::Signal::SIGKILL,
            );
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::time::Duration;

    use tokio::process::Command;

    use super::testing::{codex_launcher, left_running, natives, running, stop};
    use super::*;

    /// A launcher's child in the same group goes with the launcher.
    #[tokio::test]
    async fn dropping_a_tree_kills_what_its_leader_started() {
        let (root, launcher) = codex_launcher(None);
        let mut command = Command::new(&launcher);
        command
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped());
        let mut tree = ProcessTree::spawn(&mut command).unwrap();
        let _input = tree.stdin();
        wait_for_native(root.path()).await;
        drop(tree);
        let running = left_running(root.path(), Duration::from_secs(5)).await;
        stop(&running);
        assert!(running.is_empty(), "still running: {running:?}");
    }

    /// A leader that exits on its own takes the rest of its group with it
    /// when it is reaped, and the group is not signalled again afterwards.
    #[tokio::test]
    async fn reaping_the_leader_kills_what_it_left() {
        let root = tempfile::tempdir().unwrap();
        let pid_file = root.path().join("native.pids");
        let mut command = Command::new("/bin/sh");
        command
            .arg("-c")
            .arg(format!(
                "sleep 60 & echo $! > '{}'; exit 3",
                pid_file.display()
            ))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null());
        let mut tree = ProcessTree::spawn(&mut command).unwrap();
        assert_eq!(tree.wait().await.unwrap().code(), Some(3));
        assert_eq!(tree.group, None);
        let orphan = natives(root.path());
        assert_eq!(orphan.len(), 1);
        let left = left_running(root.path(), Duration::from_secs(5)).await;
        stop(&left);
        assert!(left.is_empty(), "the sleep outlived its leader: {left:?}");
    }

    /// `output` returns what a command wrote, and a timeout around it stops
    /// the command's children too.
    #[tokio::test]
    async fn output_is_read_and_a_timeout_kills_the_group() {
        let piped = |command: &mut Command| {
            command
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped());
        };
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "echo out; echo err >&2"]);
        piped(&mut command);
        let said = output(&mut command).await.unwrap();
        assert!(said.status.success());
        assert_eq!(said.stdout, b"out\n");
        assert_eq!(said.stderr, b"err\n");

        let root = tempfile::tempdir().unwrap();
        let pid_file = root.path().join("native.pids");
        let mut command = Command::new("/bin/sh");
        command.arg("-c").arg(format!(
            "sleep 60 & echo $! > '{}'; wait",
            pid_file.display()
        ));
        piped(&mut command);
        let timed_out =
            tokio::time::timeout(Duration::from_millis(500), output(&mut command)).await;
        assert!(timed_out.is_err());
        let left = left_running(root.path(), Duration::from_secs(5)).await;
        stop(&left);
        assert!(left.is_empty(), "the sleep outlived its timeout: {left:?}");
    }

    async fn wait_for_native(root: &std::path::Path) {
        tokio::time::timeout(Duration::from_secs(10), async {
            while !natives(root).iter().any(|pid| running(*pid)) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the launcher started its native process");
    }
}
