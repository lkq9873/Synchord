use std::ffi::OsString;
use std::fmt;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[cfg(not(windows))]
use portable_pty::ChildKiller;
use portable_pty::{Child, CommandBuilder, MasterPty, PtyPair, PtySize, native_pty_system};
use synchord_protocol::{
    RpcClient, TerminalExitNotification, TerminalId, TerminalOutputNotification, TerminalProfile,
};
#[cfg(any(test, windows))]
mod initial_cursor;

const MAX_INPUT_BYTES: usize = 64 * 1024;
const OUTPUT_CHUNK_BYTES: usize = 8 * 1024;

type PendingPumps = (Box<dyn Read + Send>, Box<dyn Child + Send + Sync>);

#[derive(Clone)]
pub(crate) struct WorkspaceTerminal {
    master: Arc<Mutex<Box<dyn MasterPty + Send>>>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    #[cfg(not(windows))]
    killer: Arc<Mutex<Box<dyn ChildKiller + Send + Sync>>>,
    pending_pumps: Arc<Mutex<Option<PendingPumps>>>,
    active: Arc<AtomicBool>,
    #[cfg(windows)]
    plain_text_initial_cursor: Arc<AtomicBool>,
    #[cfg(windows)]
    exit_observed: Arc<AtomicBool>,
    #[cfg(windows)]
    job: Arc<synchord_platform::Job>,
    // Keep the named event alive until the helper can open it. Releasing and
    // immediately closing the last handle could delete it before helper main.
    #[cfg(windows)]
    _launch_gate: Arc<synchord_platform::LaunchGate>,
}

#[derive(Debug)]
pub(crate) struct TerminalError(String);

impl TerminalError {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for TerminalError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for TerminalError {}

impl WorkspaceTerminal {
    /// A phone's sign-in reads text rather than hosting a terminal emulator.
    /// Its new console has no inherited screen position; finish ConPTY's
    /// initial cursor handshake before the login program can print its link.
    pub(crate) fn prepare_plain_text_client(&self) {
        #[cfg(windows)]
        self.plain_text_initial_cursor
            .store(true, Ordering::Release);
    }
    pub(crate) fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    pub(crate) async fn open(
        workspace_root: PathBuf,
        cols: u16,
        rows: u16,
        profile: TerminalProfile,
    ) -> Result<(Self, String), TerminalError> {
        validate_size(cols, rows)?;
        tokio::task::spawn_blocking(move || Self::open_sync(workspace_root, cols, rows, profile))
            .await
            .map_err(|error| TerminalError::new(format!("terminal task failed: {error}")))?
    }

    pub(crate) async fn open_command(
        working_directory: PathBuf,
        program: OsString,
        args: Vec<OsString>,
        cols: u16,
        rows: u16,
    ) -> Result<Self, TerminalError> {
        validate_size(cols, rows)?;
        tokio::task::spawn_blocking(move || {
            Self::open_command_sync(working_directory, program, args, cols, rows)
        })
        .await
        .map_err(|error| TerminalError::new(format!("terminal task failed: {error}")))?
    }

    fn open_sync(
        workspace_root: PathBuf,
        cols: u16,
        rows: u16,
        profile: TerminalProfile,
    ) -> Result<(Self, String), TerminalError> {
        let workspace_root = terminal_directory(&workspace_root, "workspace")?;
        if !workspace_root.is_dir() {
            return Err(TerminalError::new("terminal workspace is not a directory"));
        }

        let pair = native_pty_system()
            .openpty(pty_size(cols, rows))
            .map_err(|error| TerminalError::new(format!("failed to open PTY: {error}")))?;
        let (program, title) = match profile {
            TerminalProfile::DefaultShell => (
                std::env::var_os("SYNCHORD_SHELL_PATH")
                    .or_else(default_shell)
                    .ok_or_else(|| {
                        TerminalError::new("No shell is installed on this Agent host")
                    })?,
                "Shell",
            ),
            TerminalProfile::Bash => (OsString::from("/bin/bash"), "Bash"),
            TerminalProfile::Sh => (OsString::from("/bin/sh"), "sh"),
            TerminalProfile::Zsh => (
                resolve_program("zsh", &["/bin/zsh", "/usr/bin/zsh"])?,
                "Zsh",
            ),
            TerminalProfile::Fish => (
                resolve_program("fish", &["/usr/bin/fish", "/usr/local/bin/fish"])?,
                "Fish",
            ),
            TerminalProfile::PowerShell => (resolve_powershell()?, "PowerShell"),
        };
        let mut command = CommandBuilder::new(program);
        if matches!(profile, TerminalProfile::PowerShell) {
            command.arg("-NoLogo");
        }
        command.cwd(&workspace_root);
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");
        Self::spawn(command, pair, "workspace terminal")
            .map(|terminal| (terminal, title.to_owned()))
    }

    fn open_command_sync(
        working_directory: PathBuf,
        program: OsString,
        args: Vec<OsString>,
        cols: u16,
        rows: u16,
    ) -> Result<Self, TerminalError> {
        let working_directory = terminal_directory(&working_directory, "working directory")?;
        if !working_directory.is_dir() {
            return Err(TerminalError::new(
                "terminal working directory is not a directory",
            ));
        }

        let pair = native_pty_system()
            .openpty(pty_size(cols, rows))
            .map_err(|error| TerminalError::new(format!("failed to open PTY: {error}")))?;
        let mut command = CommandBuilder::new(program);
        for arg in args {
            command.arg(arg);
        }
        command.cwd(&working_directory);
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");
        Self::spawn(command, pair, "authentication command")
    }

    fn spawn(
        command: CommandBuilder,
        pair: PtyPair,
        context: &'static str,
    ) -> Result<Self, TerminalError> {
        let reader = pair
            .master
            .try_clone_reader()
            .map_err(|error| TerminalError::new(format!("failed to clone PTY reader: {error}")))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|error| TerminalError::new(format!("failed to take PTY writer: {error}")))?;
        #[cfg(windows)]
        let mut command = command;
        #[cfg(windows)]
        let (job, gate) = {
            if let Some(program) = command.get_argv().first() {
                crate::process_tree::ensure_owned_windows_entry(
                    program,
                    std::env::var_os("PATH").as_deref(),
                )
                .map_err(|error| TerminalError::new(error.to_string()))?;
            }
            let job =
                synchord_platform::Job::new().map_err(|e| TerminalError::new(e.to_string()))?;
            let name = OsString::from(format!("Local\\Synchord-terminal-{}", uuid::Uuid::new_v4()));
            let gate = synchord_platform::LaunchGate::new(&name)
                .map_err(|e| TerminalError::new(e.to_string()))?;
            let worker = std::env::current_exe().map_err(|e| TerminalError::new(e.to_string()))?;
            // Preserve the builder's cwd/environment and each original argument.
            // The trusted worker waits at the gate before starting the shell.
            command.get_argv_mut().splice(
                0..0,
                [worker.into_os_string(), "--windows-pty-child".into(), name],
            );
            (job, gate)
        };
        let child = pair
            .slave
            .spawn_command(command)
            .map_err(|error| TerminalError::new(format!("failed to start {context}: {error}")))?;
        #[cfg(windows)]
        let mut child = child;
        #[cfg(windows)]
        if let Err(error) = child
            .process_id()
            .ok_or_else(|| std::io::Error::other("PTY child omitted PID"))
            .and_then(|pid| job.assign(pid))
            .and_then(|()| gate.release())
        {
            let _ = child.kill();
            return Err(TerminalError::new(format!(
                "cannot contain terminal: {error}"
            )));
        }
        #[cfg(not(windows))]
        let killer = child.clone_killer();
        drop(pair.slave);

        Ok(Self {
            master: Arc::new(Mutex::new(pair.master)),
            writer: Arc::new(Mutex::new(writer)),
            #[cfg(not(windows))]
            killer: Arc::new(Mutex::new(killer)),
            pending_pumps: Arc::new(Mutex::new(Some((reader, child)))),
            active: Arc::new(AtomicBool::new(true)),
            #[cfg(windows)]
            plain_text_initial_cursor: Arc::new(AtomicBool::new(false)),
            #[cfg(windows)]
            exit_observed: Arc::new(AtomicBool::new(false)),
            #[cfg(windows)]
            job: Arc::new(job),
            #[cfg(windows)]
            _launch_gate: Arc::new(gate),
        })
    }

    pub(crate) fn start_pumps(
        &self,
        client: RpcClient,
        terminal_id: TerminalId,
    ) -> Result<(), TerminalError> {
        let (mut reader, mut child) = self
            .pending_pumps
            .lock()
            .map_err(|_| TerminalError::new("terminal pump lock is poisoned"))?
            .take()
            .ok_or_else(|| TerminalError::new("terminal pumps already started"))?;
        let runtime = tokio::runtime::Handle::current();
        let output_runtime = runtime.clone();
        let output_client = client.clone();
        let output_id = terminal_id.clone();
        #[cfg(windows)]
        let mut cursor = initial_cursor::InitialCursor::new(
            self.plain_text_initial_cursor.swap(false, Ordering::AcqRel),
        );
        #[cfg(windows)]
        let writer = Arc::clone(&self.writer);
        std::thread::Builder::new()
            .name(format!("terminal-output-{terminal_id}"))
            .spawn(move || {
                let send = |data: Vec<u8>| {
                    if data.is_empty() {
                        return true;
                    }
                    let notification = TerminalOutputNotification {
                        terminal_id: output_id.clone(),
                        data,
                    };
                    serde_json::to_value(notification)
                        .map_err(|error| error.to_string())
                        .and_then(|params| {
                            output_runtime
                                .block_on(output_client.notify("terminal.output", params))
                                .map_err(|error| error.to_string())
                        })
                        .is_ok()
                };
                let mut buffer = vec![0; OUTPUT_CHUNK_BYTES];
                loop {
                    match reader.read(&mut buffer) {
                        Ok(0) | Err(_) => {
                            #[cfg(windows)]
                            send(cursor.finish());
                            break;
                        }
                        Ok(length) => {
                            #[cfg(windows)]
                            let (data, reply) = cursor.feed(&buffer[..length]);
                            #[cfg(windows)]
                            if reply
                                && writer.lock().map_or(true, |mut w| {
                                    w.write_all(initial_cursor::ANSWER)
                                        .and_then(|()| w.flush())
                                        .is_err()
                                })
                            {
                                break;
                            }
                            #[cfg(not(windows))]
                            let data = buffer[..length].to_vec();
                            if !send(data) {
                                break;
                            }
                        }
                    }
                }
            })
            .map_err(|error| TerminalError::new(format!("failed to start PTY reader: {error}")))?;

        let active = Arc::clone(&self.active);
        #[cfg(windows)]
        let exit_observed = Arc::clone(&self.exit_observed);
        #[cfg(windows)]
        let job = Arc::clone(&self.job);
        std::thread::Builder::new()
            .name(format!("terminal-exit-{terminal_id}"))
            .spawn(move || {
                let status = child.wait();
                // A shell can exit while background descendants still hold
                // the console. Finish the terminal's tree at that exit too.
                #[cfg(windows)]
                let _ = job.terminate();
                #[cfg(windows)]
                if status.is_ok() {
                    exit_observed.store(true, Ordering::Release);
                }
                active.store(false, Ordering::Release);
                if let Ok(status) = status {
                    let notification = TerminalExitNotification {
                        terminal_id,
                        exit_code: status.exit_code(),
                        signal: status.signal().map(str::to_owned),
                    };
                    if let Ok(params) = serde_json::to_value(notification) {
                        let _ = runtime.block_on(client.notify("terminal.exit", params));
                    }
                }
            })
            .map_err(|error| {
                TerminalError::new(format!("failed to monitor workspace shell: {error}"))
            })?;
        Ok(())
    }

    pub(crate) async fn write(&self, data: String) -> Result<bool, TerminalError> {
        if data.len() > MAX_INPUT_BYTES {
            return Err(TerminalError::new("terminal input exceeds 64 KiB"));
        }
        if !self.active.load(Ordering::Acquire) {
            return Ok(false);
        }
        let writer = Arc::clone(&self.writer);
        tokio::task::spawn_blocking(move || {
            let mut writer = writer
                .lock()
                .map_err(|_| TerminalError::new("terminal writer lock is poisoned"))?;
            writer
                .write_all(data.as_bytes())
                .and_then(|()| writer.flush())
                .map_err(|error| {
                    TerminalError::new(format!("failed to write terminal input: {error}"))
                })?;
            Ok(true)
        })
        .await
        .map_err(|error| TerminalError::new(format!("terminal task failed: {error}")))?
    }

    pub(crate) async fn resize(&self, cols: u16, rows: u16) -> Result<bool, TerminalError> {
        validate_size(cols, rows)?;
        if !self.active.load(Ordering::Acquire) {
            return Ok(false);
        }
        let master = Arc::clone(&self.master);
        tokio::task::spawn_blocking(move || {
            master
                .lock()
                .map_err(|_| TerminalError::new("terminal PTY lock is poisoned"))?
                .resize(pty_size(cols, rows))
                .map_err(|error| TerminalError::new(format!("failed to resize PTY: {error}")))?;
            Ok(true)
        })
        .await
        .map_err(|error| TerminalError::new(format!("terminal task failed: {error}")))?
    }

    pub(crate) async fn close(&self) -> Result<bool, TerminalError> {
        if !self.active.swap(false, Ordering::AcqRel) {
            return Ok(false);
        }
        #[cfg(not(windows))]
        let killer = Arc::clone(&self.killer);
        #[cfg(windows)]
        let terminal = self.clone();
        tokio::task::spawn_blocking(move || {
            #[cfg(not(windows))]
            let killed = killer
                .lock()
                .map_err(|_| TerminalError::new("terminal killer lock is poisoned"))?
                .kill();
            #[cfg(windows)]
            {
                let killed = terminal.job.terminate();
                if let Err(error) = &killed {
                    terminal.active.store(true, Ordering::Release);
                    return Err(TerminalError::new(format!(
                        "cannot terminate terminal Job: {error}"
                    )));
                }
                // Verify exit using the child handle/waiter, independently of
                // portable-pty's inverted WinChildKiller return value.
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
                loop {
                    if terminal.exit_observed.load(Ordering::Acquire) {
                        return Ok(true);
                    }
                    let mut pending = terminal
                        .pending_pumps
                        .lock()
                        .map_err(|_| TerminalError::new("terminal pumps lock is poisoned"))?;
                    if let Some((_, child)) = pending.as_mut()
                        && child.try_wait().ok().flatten().is_some()
                    {
                        terminal.exit_observed.store(true, Ordering::Release);
                        return Ok(true);
                    }
                    drop(pending);
                    if std::time::Instant::now() >= deadline {
                        terminal.active.store(true, Ordering::Release);
                        if terminal.exit_observed.load(Ordering::Acquire) {
                            terminal.active.store(false, Ordering::Release);
                            return Ok(true);
                        }
                        return Err(TerminalError::new(format!(
                            "Windows terminal exit was not confirmed after stop: {killed:?}"
                        )));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
            #[cfg(not(windows))]
            {
                killed.map_err(|error| {
                    TerminalError::new(format!("failed to close workspace shell: {error}"))
                })?;
                Ok(true)
            }
        })
        .await
        .map_err(|error| TerminalError::new(format!("terminal task failed: {error}")))?
    }
}

/// Internal PTY bootstrap. The helper inherits the console and exact argv,
/// but starts no child until the parent has made its whole tree job-owned.
#[cfg(windows)]
pub(crate) fn run_windows_pty_child() -> Result<i32, Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(2);
    let gate = args.next().ok_or("missing terminal launch gate")?;
    let program = args.next().ok_or("missing terminal program")?;
    synchord_platform::wait_for_launch(&gate, std::time::Duration::from_secs(30))
        .map_err(|error| format!("wait for terminal Job gate: {error}"))?;
    // portable-pty deliberately gives the initial process INVALID_HANDLE_VALUE
    // stdio to prevent inheriting agentd's RPC pipes. Reopen this helper's
    // attached ConPTY console before starting the real shell, rather than
    // forwarding those invalid handles to it.
    let input = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(r"\\.\CONIN$")
        .map_err(|error| format!("open ConPTY input: {error}"))?;
    let output = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(r"\\.\CONOUT$")
        .map_err(|error| format!("open ConPTY output: {error}"))?;
    let error = output.try_clone()?;
    let args: Vec<_> = args.collect();
    if synchord_platform::is_powershell_package_target(Path::new(&program)) {
        let job = synchord_platform::Job::new()?;
        let mut child = job
            .spawn_package_console_suspended(
                &program,
                &args,
                &std::env::current_dir()?,
                &std::env::vars_os().collect::<Vec<_>>(),
                [&input, &output, &error],
                false,
            )
            .map_err(|error| {
                format!("start Store PowerShell with native-child breakaway disabled: {error}")
            })?;
        child.resume()?;
        return child.wait().map(|code| code as i32).map_err(Into::into);
    }
    use std::os::windows::process::CommandExt;
    // The helper already belongs to the terminal Job. The shell inherits it
    // at creation, stays suspended until its additional owner Job is assigned,
    // and never enters the App Execution Alias broker.
    let job = synchord_platform::Job::new()?;
    let mut child = std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::from(input))
        .stdout(std::process::Stdio::from(output))
        .stderr(std::process::Stdio::from(error))
        .creation_flags(0x4) // CREATE_SUSPENDED, retaining the inherited ConPTY.
        .spawn()
        .map_err(|error| format!("start terminal program: {error}"))?;
    if let Err(error) = job
        .assign(child.id())
        .and_then(|()| synchord_platform::resume_suspended(child.id()))
    {
        let _ = job.terminate();
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!("own terminal program before resume: {error}").into());
    }
    let status = child.wait()?;
    Ok(status.code().unwrap_or(1))
}

fn resolve_program(name: &str, candidates: &[&str]) -> Result<OsString, TerminalError> {
    let env_key = format!("SYNCHORD_{}_PATH", name.to_ascii_uppercase());
    if let Some(path) = std::env::var_os(&env_key) {
        return Ok(path);
    }
    for candidate in candidates {
        if std::path::Path::new(candidate).is_file() {
            return Ok(OsString::from(candidate));
        }
    }
    Err(TerminalError::new(format!(
        "{name} is not installed on this Agent host"
    )))
}

fn resolve_powershell() -> Result<OsString, TerminalError> {
    if let Some(path) = std::env::var_os("SYNCHORD_POWERSHELL_PATH") {
        return Ok(path);
    }
    #[cfg(windows)]
    for name in ["pwsh.exe", "powershell.exe"] {
        // A WindowsApps alias can activate PowerShell outside the Job. Prefer
        // the first directly launchable installation, including a later PATH
        // entry, then the next shell. An explicit override is never replaced.
        for directory in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
            if let Some(path) =
                crate::agent_registry::resolve_executable_entry(directory.join(name).as_os_str())
            {
                if !synchord_platform::is_app_execution_alias(&path)
                    .map_err(|error| TerminalError::new(error.to_string()))?
                {
                    return Ok(path.into_os_string());
                }
                if name == "pwsh.exe"
                    && let Ok(Some(target)) = synchord_platform::powershell_alias_target(&path)
                    && can_start_package_shell(&target)
                {
                    return Ok(target.into_os_string());
                }
            }
        }
    }
    for candidate in [
        "/usr/bin/pwsh",
        "/usr/local/bin/pwsh",
        "/opt/microsoft/powershell/7/pwsh",
    ] {
        if std::path::Path::new(candidate).is_file() {
            return Ok(OsString::from(candidate));
        }
    }
    Err(TerminalError::new(
        "PowerShell is not installed on this Agent host. Desktop can supply Windows PowerShell through SYNCHORD_POWERSHELL_PATH.",
    ))
}

/// Probe package launch permission without running package code. An MSIX entry
/// Windows refuses falls through to the next direct shell, normally 5.1.
#[cfg(windows)]
fn can_start_package_shell(program: &Path) -> bool {
    let Ok(job) = synchord_platform::Job::new() else {
        return false;
    };
    let Ok(null) = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(r"\\.\NUL")
    else {
        return false;
    };
    let Ok(directory) = std::env::current_dir() else {
        return false;
    };
    let args = ["-NoLogo", "-NoProfile", "-NonInteractive", "-Version"].map(OsString::from);
    job.spawn_package_console_suspended(
        program.as_os_str(),
        &args,
        &directory,
        &std::env::vars_os().collect::<Vec<_>>(),
        [&null, &null, &null],
        true,
    )
    .is_ok()
}

fn default_shell() -> Option<OsString> {
    #[cfg(windows)]
    {
        resolve_powershell().ok()
    }
    #[cfg(not(windows))]
    {
        Some(std::env::var_os("SHELL").unwrap_or_else(|| OsString::from("/bin/bash")))
    }
}

/// A terminal's folder, canonical and in its plain spelling: Windows'
/// canonical form is verbatim (`\\?\C:\...`), which a shell shows in its
/// prompt and cmd.exe refuses as a working directory (seen in a build). A name only the verbatim form can hold keeps it.
fn terminal_directory(path: &Path, what: &str) -> Result<PathBuf, TerminalError> {
    std::fs::canonicalize(path)
        .map(|canonical| synchord_protocol::native_path_identity(&canonical))
        .map_err(|error| {
            TerminalError::new(format!(
                "cannot access terminal {what} {}: {error}",
                path.display()
            ))
        })
}

pub(crate) fn validate_size(cols: u16, rows: u16) -> Result<(), TerminalError> {
    if !(1..=1000).contains(&cols) || !(1..=500).contains(&rows) {
        return Err(TerminalError::new(
            "terminal size must be 1..1000 columns and 1..500 rows",
        ));
    }
    Ok(())
}

fn pty_size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_in_the_plain_spelling_of_its_folder() {
        let directory = tempfile::tempdir().unwrap();
        let folder = terminal_directory(directory.path(), "workspace").unwrap();
        assert!(folder.is_dir());
        assert!(
            !folder.to_string_lossy().starts_with(r"\\?\"),
            "{}",
            folder.display()
        );
        assert!(terminal_directory(&directory.path().join("absent"), "workspace").is_err());
    }

    #[test]
    fn rejects_zero_and_unbounded_terminal_sizes() {
        assert!(validate_size(80, 24).is_ok());
        assert!(validate_size(0, 24).is_err());
        assert!(validate_size(80, 0).is_err());
        assert!(validate_size(1001, 24).is_err());
        assert!(validate_size(80, 501).is_err());
    }

    // This particular program is available only on Unix.
    #[cfg(unix)]
    #[tokio::test]
    async fn opens_a_direct_program_without_a_shell_command_string() {
        let terminal = WorkspaceTerminal::open_command(
            std::env::current_dir().unwrap(),
            OsString::from("/bin/true"),
            Vec::new(),
            80,
            24,
        )
        .await
        .unwrap();
        let _ = terminal.close().await;
    }

    // The explicitly selected POSIX profile requires Unix.
    #[cfg(unix)]
    #[tokio::test]
    async fn opens_an_explicit_workspace_shell_profile() {
        let directory = tempfile::tempdir().unwrap();
        let (terminal, title) =
            WorkspaceTerminal::open(directory.path().to_path_buf(), 80, 24, TerminalProfile::Sh)
                .await
                .unwrap();
        assert_eq!(title, "sh");
        assert!(terminal.close().await.unwrap());
    }
}
