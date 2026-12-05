//! The previous release's cache may be the only surviving evidence if a
//! native file was deleted before this service's very first reading.
use super::{FileUsage, SafetyCheck};
use crate::usage_stats::{Calls, ClaudeFile, MuseFile};
use crate::usage_stats::{disk::Disk, kept::Lines};
use serde::Deserialize;
use std::{
    path::{Path, PathBuf},
    time::SystemTime,
};
use synchord_protocol::AgentKind;

#[derive(Deserialize)]
struct LegacyGrok {
    session: Option<u64>,
    calls: Calls,
}

#[derive(Deserialize)]
struct Database {
    summary: Option<Resolved>,
    #[serde(default)]
    safety_checks: Vec<SafetyCheck>,
}

#[derive(Deserialize)]
struct Resolved {
    calls: Calls,
}

#[derive(Deserialize)]
struct Stamp {
    modified: SystemTime,
}

fn decode(agent: AgentKind, body: &str, mut visit: impl FnMut(FileUsage)) -> Option<()> {
    match agent {
        AgentKind::Claude => visit(FileUsage::new(
            &serde_json::from_str::<Lines<ClaudeFile>>(body)
                .ok()?
                .kept
                .calls,
        )),
        AgentKind::Muse => visit(FileUsage::new(
            &serde_json::from_str::<Lines<MuseFile>>(body)
                .ok()?
                .kept
                .calls,
        )),
        AgentKind::Grok => {
            let (_, file): (serde::de::IgnoredAny, LegacyGrok) = serde_json::from_str(body).ok()?;
            // A skipped duplicate was parsed and cached before the original
            // reader chose the session's winner. Only counted files got a summary.
            if super::lock(&file.calls.summary).is_none() {
                return Some(());
            }
            // The old cache had only a session identity, including for
            // itemized turns. Preserve that overlap and its dated calls.
            visit(FileUsage {
                group: file.session,
                cumulative: true,
                ..FileUsage::new(&file.calls)
            });
        }
        AgentKind::Antigravity => {
            let (stamps, mut file): (Vec<Option<Stamp>>, Database) =
                serde_json::from_str(body).ok()?;
            let fallback_ms = stamps
                .first()?
                .as_ref()?
                .modified
                .duration_since(SystemTime::UNIX_EPOCH)
                .ok()
                .and_then(|d| i64::try_from(d.as_millis()).ok());
            for check in &mut file.safety_checks {
                check.at = check.at.and_then(|at| at.checked_mul(1000));
            }
            visit(FileUsage {
                checks: &file.safety_checks,
                fallback_ms,
                ..FileUsage::new(&file.summary?.calls)
            });
        }
        AgentKind::Codex => unreachable!(),
    }
    Some(())
}

pub(super) struct Imported {
    pub(super) incomplete: bool,
    disk: Disk,
    namespace: &'static str,
    sources: Vec<PathBuf>,
}

impl Imported {
    /// Once committed, the obsolete parser continuation caches can be released.
    pub(super) fn retire(self) {
        for path in self.sources {
            self.disk.remove(self.namespace, &path);
        }
    }
}

pub(super) fn root_name(agent: AgentKind) -> &'static str {
    match agent {
        AgentKind::Claude => "projects",
        AgentKind::Grok | AgentKind::Muse => "sessions",
        AgentKind::Antigravity => ".gemini",
        AgentKind::Codex => unreachable!(),
    }
}

pub(super) fn visit(
    state: &Path,
    agent: AgentKind,
    roots: &[PathBuf],
    mut visit: impl FnMut(&Path, &Path, FileUsage),
) -> Imported {
    let namespace = match agent {
        AgentKind::Claude => "claude",
        AgentKind::Grok => "grok",
        AgentKind::Muse => "muse",
        AgentKind::Antigravity => "antigravity-v3",
        AgentKind::Codex => unreachable!(),
    };
    let disk = Disk {
        directory: Some(state.join("usage-cache")),
    };
    let mut incomplete = false;
    let mut sources = Vec::new();
    let result = disk.prior(namespace, |entry| {
        let Some((path, body)) = entry else {
            incomplete = true;
            return;
        };
        let root = roots
            .iter()
            .map(PathBuf::as_path)
            .find(|root| path.starts_with(root))
            .or_else(|| {
                path.ancestors()
                    .find(|dir| dir.file_name().is_some_and(|name| name == root_name(agent)))
            });
        if let Some(root) = root {
            if decode(agent, &body, |file| visit(root, &path, file)).is_some() {
                sources.push(path);
            } else {
                incomplete |= !path.exists();
            }
        }
    });
    Imported {
        incomplete: incomplete || result.is_err(),
        disk,
        namespace,
        sources,
    }
}
