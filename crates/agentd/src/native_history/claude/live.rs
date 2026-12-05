//! Whether another Claude Code has a conversation open now, from Claude
//! Code's own register of live sessions: `<config>/sessions/<pid>.json`
//! (2.1.30x), naming the session (`sessionId`), its process (`pid`), when
//! that process started (`procStart`) and in which system (`pidDomain`).
//! On Linux the start is /proc's start time and the domain
//! `linux:<machine id>:pid:[<pid namespace>]`; on Windows (2.1.329) the start is the process's creation time as a
//! FILETIME and the domain `win32:<host name>`.
//!
//! A file outlives its process, so an entry counts only while that very
//! process lives, in this system. Synchord's own Claude Code processes --
//! this service's children -- are not elsewhere. Without the register
//! (another version, another system) nothing can be said, and callers say
//! so as before. Before this History deleted a conversation
//! still being written on the person's word alone.

use std::collections::HashMap;
use std::path::Path;

/// Where the register says a conversation is open. Only a register reader
/// constructs these; elsewhere `holders` says nothing.
#[cfg_attr(not(any(target_os = "linux", windows)), allow(dead_code))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Place {
    DesktopApp,
    Terminal,
    OtherApp,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Holder {
    pub(crate) pid: u32,
    pub(crate) place: Place,
}

pub(crate) const OPEN_IN_DESKTOP_APP: &str = "This Claude Code conversation is open in the Claude desktop app (process {pid}); finish it there before continuing or deleting it here.";
pub(crate) const OPEN_IN_TERMINAL: &str = "This Claude Code conversation is open in a terminal (process {pid}); finish it there before continuing or deleting it here.";
pub(crate) const OPEN_IN_ANOTHER_APP: &str = "This Claude Code conversation is open in another app (process {pid}); finish it there before continuing or deleting it here.";

impl Holder {
    /// What History says of it, and what a delete is refused with.
    pub(crate) fn said(&self) -> String {
        match self.place {
            Place::DesktopApp => OPEN_IN_DESKTOP_APP,
            Place::Terminal => OPEN_IN_TERMINAL,
            Place::OtherApp => OPEN_IN_ANOTHER_APP,
        }
        .replace("{pid}", &self.pid.to_string())
    }
}

/// The conversations another Claude Code holds now, by session ID; `None`
/// where the register cannot say (none in `config`, or another system).
pub(crate) fn holders(config: &Path) -> Option<HashMap<String, Holder>> {
    #[cfg(target_os = "linux")]
    {
        linux::holders(config)
    }
    #[cfg(windows)]
    {
        windows::holders(config)
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = config;
        None
    }
}

#[cfg(any(target_os = "linux", windows))]
mod register {
    use super::{Holder, Place};
    use serde_json::Value;
    use std::collections::HashMap;
    use std::path::Path;

    /// Bounds on a register that keeps a file per process it ever ran.
    const MAX_ENTRIES: usize = 20_000;
    const MAX_FILE_BYTES: u64 = 64 * 1024;

    /// A process that lives now under an entry's number.
    pub(super) struct Live {
        /// This service started it.
        pub(super) ours: bool,
        /// Its start, as the register writes it; `None` when it cannot be
        /// read, and the entry then counts.
        pub(super) start: Option<String>,
    }

    pub(super) fn read(
        config: &Path,
        live: impl Fn(u32) -> Option<Live>,
        here: impl Fn(&str) -> bool,
    ) -> Option<HashMap<String, Holder>> {
        let entries = std::fs::read_dir(config.join("sessions")).ok()?;
        let mut found = HashMap::new();
        for entry in entries.flatten().take(MAX_ENTRIES) {
            let path = entry.path();
            let Some(pid) = path
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_suffix(".json"))
                .and_then(|stem| stem.parse::<u32>().ok())
            else {
                continue;
            };
            // Most files are of processes long gone: only a live one is read.
            let Some(process) = live(pid) else {
                continue;
            };
            if process.ours {
                continue;
            }
            let Ok(metadata) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
                continue;
            }
            let Some(value) = std::fs::read_to_string(&path)
                .ok()
                .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            else {
                continue;
            };
            if value.get("pid").and_then(Value::as_u64) != Some(u64::from(pid)) {
                continue;
            }
            let Some(session) = value.get("sessionId").and_then(Value::as_str) else {
                continue;
            };
            // The same number may since be another process's.
            if let Some(start) = process.start
                && value
                    .get("procStart")
                    .and_then(Value::as_str)
                    .is_some_and(|theirs| theirs != start)
            {
                continue;
            }
            if value
                .get("pidDomain")
                .and_then(Value::as_str)
                .is_some_and(|domain| !here(domain))
            {
                continue;
            }
            let place = match value.get("entrypoint").and_then(Value::as_str) {
                Some("claude-desktop") => Place::DesktopApp,
                Some("cli") => Place::Terminal,
                _ => Place::OtherApp,
            };
            found.insert(session.to_owned(), Holder { pid, place });
        }
        Some(found)
    }
}

#[cfg(windows)]
mod windows {
    use super::Holder;
    use super::register::{Live, read};
    use std::collections::HashMap;
    use std::path::Path;

    pub(super) fn holders(config: &Path) -> Option<HashMap<String, Holder>> {
        let own = std::process::id();
        read(
            config,
            |pid| match synchord_platform::process_start_time(pid) {
                Ok(None) => None,
                Ok(Some(start)) => Some(Live {
                    ours: synchord_platform::parent_process_id(pid)
                        .ok()
                        .flatten()
                        .is_some_and(|parent| parent == own),
                    start: Some(start.to_string()),
                }),
                // Not ours to open (elevated, or another user's): it may
                // hold the conversation.
                Err(_) => Some(Live {
                    ours: false,
                    start: None,
                }),
            },
            same_system,
        )
    }

    /// Another operating system's numbers are not this one's. The host
    /// name is not compared: the CLI writes the DNS host name, which the
    /// NetBIOS name may shorten, and reading another host's register here
    /// can only refuse more.
    pub(super) fn same_system(domain: &str) -> bool {
        domain.starts_with("win32:")
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::Holder;
    use super::register::{Live, read};
    use std::collections::HashMap;
    use std::path::Path;

    /// A process's parent and start time, from `/proc/<pid>/stat`.
    pub(super) struct Process {
        pub(super) parent: u32,
        pub(super) start: String,
    }

    pub(super) fn process(pid: u32) -> Option<Process> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        // The command name is in parentheses and may hold anything; the
        // fields after it are counted from its last closing one: the state
        // is field 3, the parent 4, the start time 22.
        let rest = stat.get(stat.rfind(')')? + 1..)?;
        let fields = rest.split_whitespace().collect::<Vec<_>>();
        Some(Process {
            parent: fields.get(1)?.parse().ok()?,
            start: (*fields.get(19)?).to_owned(),
        })
    }

    /// Whether an entry's `pidDomain` is this system: its machine and pid
    /// namespace. One that cannot be read is left to the process checks.
    pub(super) fn same_system(
        domain: &str,
        machine: Option<&str>,
        namespace: Option<&str>,
    ) -> bool {
        let Some(rest) = domain.strip_prefix("linux:") else {
            // Another operating system's numbers are not this one's.
            return false;
        };
        let Some((theirs, pid_namespace)) = rest.split_once(":pid:") else {
            return true;
        };
        machine.is_none_or(|ours| ours == theirs)
            && namespace.is_none_or(|ours| ours == format!("pid:{pid_namespace}"))
    }

    pub(super) fn holders(config: &Path) -> Option<HashMap<String, Holder>> {
        let own = std::process::id();
        let machine = std::fs::read_to_string("/etc/machine-id")
            .ok()
            .map(|text| text.trim().to_owned());
        let namespace = std::fs::read_link("/proc/self/ns/pid")
            .ok()
            .map(|link| link.to_string_lossy().into_owned());
        read(
            config,
            |pid| {
                process(pid).map(|process| Live {
                    ours: process.parent == own,
                    start: Some(process.start),
                })
            },
            |domain| same_system(domain, machine.as_deref(), namespace.as_deref()),
        )
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use serde_json::json;

    fn register(config: &Path, pid: u32, entry: serde_json::Value) {
        let sessions = config.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::write(sessions.join(format!("{pid}.json")), entry.to_string()).unwrap();
    }

    fn domain() -> String {
        let machine = std::fs::read_to_string("/etc/machine-id")
            .map(|text| text.trim().to_owned())
            .unwrap_or_default();
        let namespace = std::fs::read_link("/proc/self/ns/pid")
            .unwrap()
            .to_string_lossy()
            .into_owned();
        format!("linux:{machine}:{namespace}")
    }

    #[test]
    fn a_live_process_holds_its_conversation_and_says_where() {
        let config = tempfile::tempdir().unwrap();
        // This test's own process stands for another Claude Code: it lives,
        // and this service is not its parent.
        let pid = std::process::id();
        let start = linux::process(pid).unwrap().start;
        register(
            config.path(),
            pid,
            json!({"pid": pid, "sessionId": "open-one", "procStart": start, "pidDomain": domain(), "entrypoint": "claude-desktop"}),
        );
        let found = holders(config.path()).unwrap();
        let holder = &found["open-one"];
        assert_eq!(holder.place, Place::DesktopApp);
        assert_eq!(
            holder.said(),
            format!(
                "This Claude Code conversation is open in the Claude desktop app (process {pid}); finish it there before continuing or deleting it here."
            )
        );
        let terminal = Holder {
            pid: 7,
            place: Place::Terminal,
        }
        .said();
        assert!(terminal.contains("in a terminal (process 7)"), "{terminal}");
    }

    #[test]
    fn a_file_left_behind_another_start_or_another_system_holds_nothing() {
        let config = tempfile::tempdir().unwrap();
        let pid = std::process::id();
        let start = linux::process(pid).unwrap().start;
        // Its process has gone: no pid of Linux reaches this.
        register(
            config.path(),
            4_194_304,
            json!({"pid": 4_194_304u32, "sessionId": "gone", "entrypoint": "cli"}),
        );
        let config_two = tempfile::tempdir().unwrap();
        // The number lives, but it is another process now.
        register(
            config_two.path(),
            pid,
            json!({"pid": pid, "sessionId": "reused", "procStart": format!("{start}0"), "entrypoint": "cli"}),
        );
        let config_three = tempfile::tempdir().unwrap();
        // Another system's numbers.
        register(
            config_three.path(),
            pid,
            json!({"pid": pid, "sessionId": "far", "procStart": start, "pidDomain": "linux:another-machine:pid:[1]"}),
        );
        assert!(holders(config.path()).unwrap().is_empty());
        assert!(holders(config_two.path()).unwrap().is_empty());
        assert!(holders(config_three.path()).unwrap().is_empty());
        // No register at all cannot say.
        assert!(holders(tempfile::tempdir().unwrap().path()).is_none());
    }

    #[test]
    fn this_services_own_claude_code_is_not_elsewhere() {
        let config = tempfile::tempdir().unwrap();
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let pid = child.id();
        let start = linux::process(pid).unwrap().start;
        register(
            config.path(),
            pid,
            json!({"pid": pid, "sessionId": "ours", "procStart": start, "entrypoint": "sdk-cli"}),
        );
        let found = holders(config.path()).unwrap();
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(!found.contains_key("ours"));
    }

    #[test]
    fn a_domain_names_its_machine_and_pid_namespace() {
        assert!(linux::same_system(
            "linux:m:pid:[4]",
            Some("m"),
            Some("pid:[4]")
        ));
        assert!(!linux::same_system(
            "linux:m:pid:[4]",
            Some("n"),
            Some("pid:[4]")
        ));
        assert!(!linux::same_system(
            "linux:m:pid:[4]",
            Some("m"),
            Some("pid:[5]")
        ));
        assert!(!linux::same_system(
            "darwin:m:pid:[4]",
            Some("m"),
            Some("pid:[4]")
        ));
        assert!(linux::same_system(
            "linux:unreadable",
            Some("m"),
            Some("pid:[4]")
        ));
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use serde_json::json;

    fn register(config: &Path, pid: u32, entry: serde_json::Value) {
        let sessions = config.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::write(sessions.join(format!("{pid}.json")), entry.to_string()).unwrap();
    }

    /// The shape the Windows CLI (2.1.329) writes, measured 2026-11-24.
    #[test]
    fn a_live_windows_process_holds_its_conversation_unless_it_is_another() {
        // This test's process stands for another Claude Code: it lives, and
        // this service is not its parent.
        let pid = std::process::id();
        let start = synchord_platform::process_start_time(pid).unwrap().unwrap();
        let config = tempfile::tempdir().unwrap();
        register(
            config.path(),
            pid,
            json!({"pid": pid, "sessionId": "open-one", "procStart": start.to_string(),
                "pidDomain": "win32:some-host", "entrypoint": "cli", "kind": "interactive"}),
        );
        let found = holders(config.path()).unwrap();
        assert_eq!(found["open-one"].place, Place::Terminal);

        let reused = tempfile::tempdir().unwrap();
        register(
            reused.path(),
            pid,
            json!({"pid": pid, "sessionId": "reused", "procStart": (start + 1).to_string(),
                "pidDomain": "win32:some-host"}),
        );
        assert!(holders(reused.path()).unwrap().is_empty());

        let gone = tempfile::tempdir().unwrap();
        register(
            gone.path(),
            4_294_967_293,
            json!({"pid": 4_294_967_293u32, "sessionId": "gone", "pidDomain": "win32:some-host"}),
        );
        assert!(holders(gone.path()).unwrap().is_empty());

        let far = tempfile::tempdir().unwrap();
        register(
            far.path(),
            pid,
            json!({"pid": pid, "sessionId": "far", "procStart": start.to_string(),
                "pidDomain": "linux:another-machine:pid:[1]"}),
        );
        assert!(holders(far.path()).unwrap().is_empty());
        assert!(holders(tempfile::tempdir().unwrap().path()).is_none());
    }
}
