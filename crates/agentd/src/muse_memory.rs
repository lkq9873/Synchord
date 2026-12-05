//! `/memory` for Muse Code: the `AGENTS.md` files it reads, listed from
//! the filesystem as Grok Build's are (`acp_session/grok_memory.rs`),
//! because MSP names no way to ask Muse what it loaded.
//!
//! Measured on 1.4.24 in an isolated home (echo host, `--trust-workspace`;
//! the bootstrap trace's `rules.context_load` counts by class): the
//! person's `${XDG_CONFIG_HOME:-~/.config}/muse/AGENTS.md` loads as a
//! user source, the workspace's `AGENTS.md` and every ancestor's up to
//! the Git root load as project sources (two planted at once read as
//! two), and without a Git root no ancestor loads. Muse also reads
//! other names and places this does not list (a workspace `CLAUDE.md`,
//! the person's Claude Code and Codex instruction files as foreign
//! sources) and reports none of them; the listing says so rather than
//! pretending to be Muse's own account. An untrusted workspace's
//! project files are Muse's to skip; they are listed because they are
//! the person's to edit. `muse init` writes the workspace file this
//! lists, so the editor and `/init` meet on the same path.

use std::path::{Path, PathBuf};

use synchord_protocol::{
    AgentPath, AutoMemoryState, MemoryFile, MemoryFileKind, SessionId, SessionMemoryFiles,
};

/// Where Muse keeps its own configuration: `${XDG_CONFIG_HOME}/muse`,
/// else `~/.config/muse`.
pub(crate) fn config_home() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(base.join("muse"))
}

fn agent_path(path: &Path) -> Option<AgentPath> {
    AgentPath::new(path.to_string_lossy().into_owned()).ok()
}

/// The Git root at or above `folder`: the first ancestor (itself
/// included) holding a `.git`, as Muse's walk finds it.
fn git_root(folder: &Path) -> Option<PathBuf> {
    folder
        .ancestors()
        .find(|ancestor| ancestor.join(".git").exists())
        .map(Path::to_path_buf)
}

/// The `AGENTS.md` files Muse reads for a conversation in `workspace`:
/// the person's and the workspace's even before they exist, then each
/// existing ancestor's up to the Git root.
pub(crate) fn muse_memory_files(id: &SessionId, workspace: &Path) -> SessionMemoryFiles {
    let mut files = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut push = |kind: MemoryFileKind, path: PathBuf, label: String, always: bool| {
        let exists = path.is_file();
        if !(always || exists) {
            return;
        }
        let key = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if !seen.insert(key) {
            return;
        }
        if let Some(path) = agent_path(&path) {
            files.push(MemoryFile {
                kind,
                path,
                label,
                exists,
                imported: false,
            });
        }
    };
    let user_file = config_home().map(|home| home.join("AGENTS.md"));
    let user_exists = user_file.as_ref().is_some_and(|path| path.is_file());
    if let Some(user) = &user_file {
        push(
            MemoryFileKind::User,
            user.clone(),
            "~/.config/muse/AGENTS.md".to_owned(),
            true,
        );
    }
    push(
        MemoryFileKind::Project,
        workspace.join("AGENTS.md"),
        "AGENTS.md".to_owned(),
        true,
    );
    // A workspace that is itself the Git root has no ancestor of its own
    // to list: the walk would climb above the root Muse Code stops at.
    if let Some(root) = git_root(workspace)
        && root != workspace
    {
        let mut ancestor = workspace.parent();
        let mut depth = 1;
        while let Some(folder) = ancestor {
            push(
                MemoryFileKind::Other,
                folder.join("AGENTS.md"),
                format!("{}AGENTS.md", "../".repeat(depth)),
                false,
            );
            if folder == root {
                break;
            }
            ancestor = folder.parent();
            depth += 1;
        }
    }
    SessionMemoryFiles {
        session_id: id.clone(),
        files,
        auto_memory: AutoMemoryState {
            enabled: false,
            toggleable: false,
            status: "Muse Code keeps no auto memory, and it does not report which instruction files it loaded: this lists the AGENTS.md locations Muse Code 1.4.24 was measured to read.".to_owned(),
        },
        memory_folder: None,
        memories: Vec::new(),
        foreign_user_rules_note: foreign_user_rules_note(user_exists),
    }
}

fn non_empty_file(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|found| found.is_file() && found.len() > 0)
}

/// What creating the person's `AGENTS.md` does while Muse Code has none:
/// it is reading another Agent's personal rules instead -- Claude Code's
/// first, then Codex's (measured on 1.4.24, each announced as "Including
/// your ... personal rules"; a file of its own ends the foreign read at
/// once). The note names the file actually read and the replacement, in
/// words for the interface to show beside the not-yet-created file.
fn foreign_user_rules_note(user_exists: bool) -> Option<String> {
    if user_exists {
        return None;
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())?;
    let codex = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join(".codex"))
        .join("AGENTS.md");
    note_for(&home.join(".claude").join("CLAUDE.md"), &codex)
}

fn note_for(claude: &Path, codex: &Path) -> Option<String> {
    if non_empty_file(claude) {
        return Some(format!(
            "Muse Code has no AGENTS.md of its own yet, so it is reading Claude Code's personal rules ({}) as yours. Creating your AGENTS.md replaces them: Muse Code will read yours alone and no longer read that file.",
            claude.display()
        ));
    }
    if non_empty_file(codex) {
        return Some(format!(
            "Muse Code has no AGENTS.md of its own yet, so it is reading Codex's personal rules ({}) as yours. Creating your AGENTS.md replaces them: Muse Code will read yours alone and no longer read that file.",
            codex.display()
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_measured_agents_files_are_listed() {
        let root = tempfile::tempdir().unwrap();
        let repo = root.path().join("repo");
        let app = repo.join("app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::create_dir(repo.join(".git")).unwrap();
        std::fs::write(repo.join("AGENTS.md"), "root").unwrap();
        // A file above the Git root is not Muse's to read here.
        std::fs::write(root.path().join("AGENTS.md"), "above").unwrap();
        let listed = muse_memory_files(&SessionId::new(), &app);
        let paths: Vec<&str> = listed.files.iter().map(|file| file.path.as_str()).collect();
        assert!(
            // By components, so a Windows path's separators count too.
            paths
                .iter()
                .any(|path| std::path::Path::new(path).ends_with("app/AGENTS.md")),
            "{paths:?}"
        );
        assert!(
            // By components, so a Windows path's separators count too.
            paths
                .iter()
                .any(|path| std::path::Path::new(path).ends_with("repo/AGENTS.md")),
            "{paths:?}"
        );
        assert!(
            !paths
                .iter()
                .any(|path| *path == root.path().join("AGENTS.md").to_string_lossy()),
            "{paths:?}"
        );
        assert!(!listed.auto_memory.enabled && !listed.auto_memory.toggleable);
        assert!(listed.memories.is_empty());

        // Without a Git root, no ancestor is listed.
        let plain = root.path().join("plain");
        std::fs::create_dir(&plain).unwrap();
        let listed = muse_memory_files(&SessionId::new(), &plain);
        assert_eq!(
            listed
                .files
                .iter()
                .filter(|file| file.kind == MemoryFileKind::Other)
                .count(),
            0
        );
    }

    #[test]
    fn the_foreign_rules_in_read_are_the_ones_named() {
        let root = tempfile::tempdir().unwrap();
        let claude = root.path().join("CLAUDE.md");
        let codex = root.path().join("AGENTS.md");
        assert_eq!(note_for(&claude, &codex), None);
        std::fs::write(&codex, "# Codex rules\n").unwrap();
        let note = note_for(&claude, &codex).unwrap();
        assert!(note.contains("Codex's personal rules"), "{note}");
        assert!(note.contains("no longer read that file"), "{note}");
        // Claude Code's file is the one read when both are there.
        std::fs::write(&claude, "# Claude rules\n").unwrap();
        let note = note_for(&claude, &codex).unwrap();
        assert!(note.contains("Claude Code's personal rules"), "{note}");
        // An empty foreign file holds no rules to replace.
        std::fs::write(&claude, "").unwrap();
        std::fs::write(&codex, "").unwrap();
        assert_eq!(note_for(&claude, &codex), None);
        assert_eq!(foreign_user_rules_note(true), None);
    }

    /// Review round 14 (failing proof). The workspace is itself the Git
    /// root -- the usual case. Muse Code 1.4.24 then reads the
    /// workspace's file alone: measured in an isolated home, an
    /// `AGENTS.md` planted above the root left `rules.context_load` at
    /// `project_sources=1`, and at `sources=0` when only the one above
    /// existed. The walk here starts at the parent and only stops once it
    /// meets the root, so from the root it climbs to `/`.
    #[test]
    fn nothing_above_a_workspace_that_is_the_git_root_is_listed() {
        let root = tempfile::tempdir().unwrap();
        let repo = root.path().join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::write(repo.join("AGENTS.md"), "root").unwrap();
        std::fs::write(root.path().join("AGENTS.md"), "above").unwrap();
        let listed = muse_memory_files(&SessionId::new(), &repo);
        let above: Vec<(&str, &str)> = listed
            .files
            .iter()
            .filter(|file| file.kind == MemoryFileKind::Other)
            .map(|file| (file.label.as_str(), file.path.as_str()))
            .collect();
        assert!(
            above.is_empty(),
            "listed as a file Muse Code reads, though it lies above the Git root: {above:?}"
        );
    }
}
