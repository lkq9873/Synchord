//! Project-supplied shell text uses the shell's syntax, including its quotes.
use tokio::process::Command;

pub(crate) fn command(script: &str) -> Command {
    #[cfg(unix)]
    {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        command
    }
    #[cfg(windows)]
    {
        let mut command = Command::new("cmd.exe");
        // cmd does not decode the C runtime's backslash-escaped arguments.
        // /S removes this outer pair, leaving the caller's quotes intact,
        // including a quoted executable at the start of the command.
        command.args(["/D", "/S", "/C"]);
        command.raw_arg(format!("\"{script}\""));
        command
    }
}
