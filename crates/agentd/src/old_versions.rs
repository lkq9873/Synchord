//! Agent versions an update left behind.
//!
//! An update keeps the version it replaces only until the new one is
//! verified, to put the link back if verification fails; after that nothing
//! needs it, and each one is hundreds of megabytes. After a verified update
//! and when agentd starts, versions no process still runs from are removed,
//! keeping the one each entry resolves to:
//!
//! - Synchord's installs, `~/.local/lib/synchord/agents/<agent>/cli/<version>`,
//!   for `~/.local/bin/codex` and `~/.local/bin/claude`;
//! - Grok Build's downloads, `~/.grok/downloads/grok-*` (1.x) and
//!   `agent-host-*` (2.x), which its updater keeps for `~/.grok/bin/grok` and
//!   `~/.grok/bin/agent`;
//! - the ACP adapters Synchord installed for the routes it retired,
//!   `~/.local/lib/synchord/agents/<agent>/acp`, with their links in
//!   `~/.local/bin`.
//!
//! Nothing is removed while an entry resolves elsewhere, since which version
//! is current is then not known, or while a process's executable, working
//! directory or command line is inside it. Only Linux says which processes
//! run from where (`/proc`); elsewhere nothing is removed.
//!
//! A version still in use when it was replaced -- an open conversation's
//! process, a terminal of the user's -- would stay until agentd next started
//! (the user saw Grok Build's stay), so agentd looks again every
//! `PRUNE_EVERY`; that also tidies after an update made outside Synchord.

use std::path::{Path, PathBuf};

/// What was taken out, for agentd's log.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Removed(pub(crate) Vec<PathBuf>);

/// The Synchord-installed CLIs: their entry in `~/.local/bin` and their
/// directory under `~/.local/lib/synchord/agents`.
const MANAGED: [(&str, &str); 2] = [("codex", "codex"), ("claude", "claude")];
/// What Grok Build's downloads are called: 1.x's program, and 2.x's.
const GROK_DOWNLOADS: [&str; 2] = ["grok-", "agent-host-"];
/// The retired adapters' links in `~/.local/bin`.
const ADAPTER_LINKS: [&str; 4] = [
    "codex-acp",
    "claude-agent-acp",
    "agy-acp-server",
    "localharness_external",
];

/// A directory a version was installed under: `0.158.0`, `2.1.283`,
/// `1.0.0-beta.2`; never a staging directory or anything else found there.
fn version_like(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+' | '_'))
}

/// Every path a running process of this user is using: its executable, its
/// working directory and its arguments. `None` when that cannot be known.
fn in_use() -> Option<Vec<String>> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let mut paths = Vec::new();
    for entry in std::fs::read_dir("/proc").ok()?.flatten() {
        let name = entry.file_name();
        if !name.to_string_lossy().bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let process = entry.path();
        for link in ["exe", "cwd"] {
            if let Ok(target) = std::fs::read_link(process.join(link)) {
                paths.push(target.to_string_lossy().into_owned());
            }
        }
        if let Ok(arguments) = std::fs::read(process.join("cmdline")) {
            paths.extend(
                arguments
                    .split(|byte| *byte == 0)
                    .filter(|argument| !argument.is_empty())
                    .map(|argument| String::from_utf8_lossy(argument).into_owned()),
            );
        }
    }
    Some(paths)
}

fn used(paths: &[String], candidate: &Path) -> bool {
    let canonical = candidate.canonicalize().ok();
    [Some(candidate), canonical.as_deref()]
        .into_iter()
        .flatten()
        .any(|candidate| {
            let candidate = candidate.to_string_lossy();
            paths.iter().any(|path| {
                path.strip_prefix(candidate.as_ref())
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            })
        })
}

/// The one of `names` that `entry` resolves inside `root` to.
fn current(entry: &Path, root: &Path) -> Option<String> {
    let resolved = entry.canonicalize().ok()?;
    let root = root.canonicalize().ok()?;
    let first = resolved.strip_prefix(&root).ok()?.components().next()?;
    Some(first.as_os_str().to_string_lossy().into_owned())
}

/// Removes, under `home`, the versions and adapters nothing uses any more.
pub(crate) fn prune(home: &Path) -> Removed {
    let Some(paths) = in_use() else {
        return Removed::default();
    };
    // An update holds this lock while it installs and activates; its own
    // staging and the version it is about to link are left alone.
    let lock = std::fs::OpenOptions::new()
        .write(true)
        .open(home.join(".local/lib/synchord/agents/.update.lock"))
        .ok();
    let updating = lock
        .as_ref()
        .is_some_and(|lock| fs2::FileExt::try_lock_exclusive(lock).is_err());
    prune_with(home, &paths, !updating)
}

fn prune_with(home: &Path, paths: &[String], managed: bool) -> Removed {
    let mut removed = Removed::default();
    let bin = home.join(".local/bin");
    let agents = home.join(".local/lib/synchord/agents");
    for (entry, agent) in MANAGED.iter().filter(|_| managed) {
        let versions = agents.join(agent).join("cli");
        let Some(current) = current(&bin.join(entry), &versions) else {
            continue;
        };
        let Ok(listing) = std::fs::read_dir(&versions) else {
            continue;
        };
        for version in listing.flatten() {
            let name = version.file_name().to_string_lossy().into_owned();
            let path = version.path();
            if name == current
                || !version_like(&name)
                || !version.file_type().is_ok_and(|kind| kind.is_dir())
                || used(paths, &path)
            {
                continue;
            }
            // remove_dir_all does not follow the symlinks inside a package.
            if std::fs::remove_dir_all(&path).is_ok() {
                removed.0.push(path);
            }
        }
    }
    let grok = home.join(".grok");
    let downloads = grok.join("downloads");
    let kept: Vec<String> = ["grok", "agent"]
        .iter()
        .filter_map(|name| current(&grok.join("bin").join(name), &downloads))
        .collect();
    // Grok Build's own updater can be writing a newer one: only what is
    // older than every kept download goes.
    let oldest_kept = kept
        .iter()
        .filter_map(|name| downloads.join(name).metadata().ok()?.modified().ok())
        .min();
    if let Some(oldest_kept) = oldest_kept
        && let Ok(listing) = std::fs::read_dir(&downloads)
    {
        for download in listing.flatten() {
            let name = download.file_name().to_string_lossy().into_owned();
            let path = download.path();
            if kept.contains(&name)
                || !GROK_DOWNLOADS.iter().any(|prefix| name.starts_with(prefix))
                || !download.file_type().is_ok_and(|kind| kind.is_file())
                || !download
                    .metadata()
                    .and_then(|meta| meta.modified())
                    .is_ok_and(|modified| modified < oldest_kept)
                || used(paths, &path)
            {
                continue;
            }
            if std::fs::remove_file(&path).is_ok() {
                removed.0.push(path);
            }
        }
    }
    for agent in ["codex", "claude", "antigravity"]
        .iter()
        .filter(|_| managed)
    {
        let adapters = agents.join(agent).join("acp");
        if !adapters.is_dir() || used(paths, &adapters) {
            continue;
        }
        for link in ADAPTER_LINKS {
            let link = bin.join(link);
            if std::fs::read_link(&link).is_ok_and(|target| target.starts_with(&adapters)) {
                let _ = std::fs::remove_file(&link);
            }
        }
        if std::fs::remove_dir_all(&adapters).is_ok() {
            removed.0.push(adapters);
            let _ = std::fs::remove_dir(agents.join(agent));
        }
    }
    removed
}

/// How often agentd looks again for versions nothing uses any more.
const PRUNE_EVERY: std::time::Duration = std::time::Duration::from_secs(600);

/// Prunes now and then every `PRUNE_EVERY`, for as long as agentd runs.
pub(crate) async fn keep_pruning(home: Option<PathBuf>) {
    let mut every = tokio::time::interval(PRUNE_EVERY);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        every.tick().await;
        prune_and_log(home.clone()).await;
    }
}

/// Prunes on a blocking thread and says what went, if anything.
pub(crate) async fn prune_and_log(home: Option<PathBuf>) {
    let Some(home) = home.filter(|home| home.is_absolute()) else {
        return;
    };
    if let Ok(removed) = tokio::task::spawn_blocking(move || prune(&home)).await
        && !removed.0.is_empty()
    {
        let names: Vec<String> = removed
            .0
            .iter()
            .map(|path| path.display().to_string())
            .collect();
        eprintln!(
            "agentd removed Agent versions nothing uses: {}",
            names.join(", ")
        );
    }
}

/// The user's home, where updates install.
pub(crate) fn home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn file(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "x").unwrap();
    }

    /// A home as updates leave it: two versions of each managed CLI, three
    /// Grok Build downloads and the retired adapters.
    fn home() -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        let root = home.path();
        let agents = root.join(".local/lib/synchord/agents");
        for (agent, old, new) in [
            ("codex", "0.157.1", "0.158.0"),
            ("claude", "2.1.280", "2.1.283"),
        ] {
            for version in [old, new] {
                file(&agents.join(format!("{agent}/cli/{version}/node_modules/.bin/{agent}")));
            }
            std::fs::create_dir_all(root.join(".local/bin")).unwrap();
            symlink(
                agents.join(format!("{agent}/cli/{new}/node_modules/.bin/{agent}")),
                root.join(format!(".local/bin/{agent}")),
            )
            .unwrap();
        }
        std::fs::create_dir_all(agents.join("codex/cli/.staging-1234")).unwrap();
        std::fs::create_dir_all(agents.join("codex/cli/notes")).unwrap();
        // Oldest first, as Grok Build's updater downloads them.
        for (age, download) in [
            (300, "grok-linux-x86_64"),
            (200, "grok-1.0.40-linux-x86_64"),
            (100, "README"),
            (100, "grok-1.0.41-linux-x86_64"),
            (0, "grok-1.0.42-linux-x86_64"),
        ] {
            let path = root.join(".grok/downloads").join(download);
            file(&path);
            let when = std::time::SystemTime::now() - std::time::Duration::from_secs(age);
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(when)
                .unwrap();
        }
        std::fs::create_dir_all(root.join(".grok/bin")).unwrap();
        for name in ["grok", "agent"] {
            symlink(
                "../downloads/grok-1.0.41-linux-x86_64",
                root.join(".grok/bin").join(name),
            )
            .unwrap();
        }
        file(&agents.join("codex/acp/1.10.0/node_modules/codex-acp/index.js"));
        symlink(
            agents.join("codex/acp/1.10.0/node_modules/codex-acp/index.js"),
            root.join(".local/bin/codex-acp"),
        )
        .unwrap();
        // Someone else's adapter of the same name stays.
        file(&root.join("elsewhere/claude-agent-acp"));
        symlink(
            root.join("elsewhere/claude-agent-acp"),
            root.join(".local/bin/claude-agent-acp"),
        )
        .unwrap();
        home
    }

    fn names(removed: &Removed, home: &Path) -> Vec<String> {
        let mut names: Vec<String> = removed
            .0
            .iter()
            .map(|path| path.strip_prefix(home).unwrap().display().to_string())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn only_the_current_versions_stay() {
        let home = home();
        let root = home.path();
        let removed = prune_with(root, &[], true);
        assert_eq!(
            names(&removed, root),
            [
                ".grok/downloads/grok-1.0.40-linux-x86_64",
                ".grok/downloads/grok-linux-x86_64",
                ".local/lib/synchord/agents/claude/cli/2.1.280",
                ".local/lib/synchord/agents/codex/acp",
                ".local/lib/synchord/agents/codex/cli/0.157.1",
            ]
        );
        let agents = root.join(".local/lib/synchord/agents");
        assert!(agents.join("codex/cli/0.158.0").is_dir());
        assert!(agents.join("claude/cli/2.1.283").is_dir());
        // An update's staging and what is not a version are not ours to judge.
        assert!(agents.join("codex/cli/.staging-1234").is_dir());
        assert!(agents.join("codex/cli/notes").is_dir());
        assert!(root.join(".grok/downloads/README").is_file());
        // One being downloaded now is newer than the one linked.
        assert!(
            root.join(".grok/downloads/grok-1.0.42-linux-x86_64")
                .is_file()
        );
        assert!(root.join(".grok/bin/grok").canonicalize().is_ok());
        assert!(!root.join(".local/bin/codex-acp").exists());
        assert!(
            root.join(".local/bin/claude-agent-acp")
                .canonicalize()
                .is_ok()
        );
        assert!(root.join(".local/bin/codex").canonicalize().is_ok());
        // Nothing more the second time.
        assert!(prune_with(root, &[], true).0.is_empty());
    }

    /// 2.x's program is `agent-host-<version>`, behind a link of its own:
    /// 1.x's downloads and the 2.x ones before it go.
    #[test]
    fn a_2x_install_keeps_its_own_download() {
        let home = home();
        let root = home.path();
        let downloads = root.join(".grok/downloads");
        let bin = root.join(".grok/bin");
        for (age, name) in [
            (50, "agent-host-2.0.5-linux-x86_64"),
            (25, "agent-host-2.0.6-linux-x86_64"),
        ] {
            let path = downloads.join(name);
            file(&path);
            let when = std::time::SystemTime::now() - std::time::Duration::from_secs(age);
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(when)
                .unwrap();
        }
        symlink(
            "../downloads/agent-host-2.0.6-linux-x86_64",
            bin.join("agent-host"),
        )
        .unwrap();
        for name in ["grok", "agent"] {
            std::fs::remove_file(bin.join(name)).unwrap();
            symlink("agent-host", bin.join(name)).unwrap();
        }
        let removed: Vec<_> = names(&prune_with(root, &[], false), root);
        assert_eq!(
            removed,
            [
                ".grok/downloads/agent-host-2.0.5-linux-x86_64",
                ".grok/downloads/grok-1.0.40-linux-x86_64",
                ".grok/downloads/grok-1.0.41-linux-x86_64",
                ".grok/downloads/grok-linux-x86_64",
            ]
        );
        assert!(bin.join("grok").canonicalize().is_ok());
    }

    #[test]
    fn a_version_still_running_stays() {
        let home = home();
        let root = home.path();
        let agents = root.join(".local/lib/synchord/agents");
        let running = [
            agents
                .join("codex/cli/0.157.1/node_modules/.bin/codex")
                .display()
                .to_string(),
            root.join(".grok/downloads/grok-1.0.40-linux-x86_64")
                .display()
                .to_string(),
        ];
        let removed = prune_with(root, &running, true);
        assert!(agents.join("codex/cli/0.157.1").is_dir());
        assert!(
            root.join(".grok/downloads/grok-1.0.40-linux-x86_64")
                .is_file()
        );
        assert!(!agents.join("claude/cli/2.1.280").exists());
        assert_eq!(removed.0.len(), 3);
        // A prefix of another name is not the same directory.
        assert!(!used(
            &["/a/cli/0.157.10/x".to_owned()],
            Path::new("/a/cli/0.157.1")
        ));
    }

    #[test]
    fn nothing_goes_while_an_entry_points_elsewhere() {
        let home = home();
        let root = home.path();
        let bin = root.join(".local/bin");
        std::fs::remove_file(bin.join("codex")).unwrap();
        file(&root.join("own/codex"));
        symlink(root.join("own/codex"), bin.join("codex")).unwrap();
        std::fs::remove_file(root.join(".grok/bin/grok")).unwrap();
        std::fs::remove_file(root.join(".grok/bin/agent")).unwrap();
        let removed = names(&prune_with(root, &[], true), root);
        assert!(!removed.iter().any(|name| name.contains("codex/cli")));
        assert!(!removed.iter().any(|name| name.contains(".grok")));
        assert!(
            removed
                .iter()
                .any(|name| name.contains("claude/cli/2.1.280"))
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_update_in_progress_keeps_synchords_own_directories() {
        let home = home();
        let root = home.path();
        let removed = names(&prune_with(root, &[], false), root);
        assert_eq!(
            removed,
            [
                ".grok/downloads/grok-1.0.40-linux-x86_64",
                ".grok/downloads/grok-linux-x86_64"
            ]
        );
        // Taken through prune(), the updater's lock says so.
        let lock_path = root.join(".local/lib/synchord/agents/.update.lock");
        std::fs::write(&lock_path, "").unwrap();
        let lock = std::fs::OpenOptions::new()
            .write(true)
            .open(&lock_path)
            .unwrap();
        fs2::FileExt::lock_exclusive(&lock).unwrap();
        prune(root);
        assert!(
            root.join(".local/lib/synchord/agents/codex/cli/0.157.1")
                .is_dir()
        );
        fs2::FileExt::unlock(&lock).unwrap();
        prune(root);
        assert!(
            !root
                .join(".local/lib/synchord/agents/codex/cli/0.157.1")
                .exists()
        );
    }

    #[test]
    fn versions_are_told_from_other_directories() {
        for name in ["0.158.0", "2.1.283", "1.0.0-beta.2", "3"] {
            assert!(version_like(name), "{name}");
        }
        for name in [".staging-1", "notes", "", "../x", "1/2"] {
            assert!(!version_like(name), "{name}");
        }
    }
}

#[cfg(all(test, windows))]
#[test]
fn windows_keeps_legacy_installations_when_complete_process_usage_cannot_be_proved() {
    let home = tempfile::tempdir().unwrap();
    let old = home
        .path()
        .join(".local/lib/synchord/agents/codex/cli/0.1.0");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join("sentinel"), "keep").unwrap();
    assert_eq!(prune(home.path()), Removed::default());
    assert_eq!(
        std::fs::read_to_string(old.join("sentinel")).unwrap(),
        "keep"
    );
}
