//! Conversation-start options (`appendSystemPrompt`, `toolRestrictions`) wired
//! into Antigravity's per-turn `cascadeConfig` and `customAgentSpec`, plus the
//! protected write scope covering Antigravity's customization roots, registered
//! manifest directories, and Git configuration locations.
//!
//! - `appendSystemPrompt` maps to
//!   `plannerConfig.promptSectionCustomizationConfig.appendPromptSections` with
//!   a raw `PromptSection` (omitting `metadata.sourceType` so Go inline
//!   templates are never evaluated and the prompt is appended verbatim after
//!   Antigravity's own system prompt).
//! - `toolRestrictions.disableWrite` and `toolRestrictions.disableShell`, which
//!   only conversations started until 2026-11-29 can have, map to
//!   `plannerConfig.toolConfig.permissionConfig.effectiveGrants.deny`
//!   (`write_file(*)` blocks both `write_file` and `edit_file`; `command(*)`
//!   and `unsandboxed(*)` block `run_command` and `run_workflow`).
//! - `ProtectedWriteScope` names what a model writes into Antigravity's own
//!   customization and Git configuration, which `policy` asks about, and
//!   Synchord's state directory, which it denies.

use std::{
    collections::HashSet,
    ffi::OsStr,
    io::Read,
    path::{Component, Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use serde_json::{Map, Value, json};
use synchord_protocol::{AgentKind, SessionId, SessionLaunchOptions, SessionToolRestrictions};

use super::install;

pub(super) const APPEND_PROMPT_SECTION_TITLE: &str = "user_appended_instructions";

/// Minimum Antigravity language server version live-verified to enforce
/// `appendPromptSections`, `effectiveGrants.deny` (including path rules), and
/// `customizationDiscoveryConfig`.
const MIN_VERSION: [u64; 3] = [2, 32, 1];

pub(super) const UNSUPPORTED_TOOL_RESTRICTIONS_VERSION: &str =
    "Antigravity tool restrictions require Antigravity language server 2.32.1 or later";
pub(super) const UNSUPPORTED_APPEND_PROMPT_VERSION: &str =
    "Antigravity appended system instructions require Antigravity language server 2.32.1 or later";

/// Workspace customization root directory names scanned by Antigravity.
const CUSTOMIZATION_DOT_DIRS: [&str; 4] = [".agents", ".agent", "_agents", "_agent"];

/// JSON manifest files Antigravity honors in customization roots to register
/// additional directories outside the default dot-directories.
const CUSTOMIZATION_MANIFEST_FILES: [&str; 5] = [
    "plugins.json",
    "agents.json",
    "skills.json",
    "rules.json",
    "workflows.json",
];

/// Maximum parent directories walked while searching for an enclosing `.git`
/// root above a workspace or added folder.
const MAX_ANCESTOR_DEPTH: usize = 64;

/// Bounds for manifest file reads and `inherits` traversal.
const MAX_MANIFEST_BYTES: u64 = 256 * 1024;
const MAX_MANIFEST_DEPTH: usize = 16;
const MAX_MANIFEST_PATHS: usize = 256;
const MAX_GITLINKS: usize = 256;
const MAX_GITLINK_DEPTH: usize = 8;
const MAX_GIT_MARKER_BYTES: u64 = 4096;
const GIT_RESOLVE_TIMEOUT: Duration = Duration::from_secs(5);

/// Conversation paths needed when computing per-turn restriction and approval
/// grants.
#[derive(Clone, Copy, Debug)]
pub(super) struct TurnContext<'a> {
    pub(super) workspace: &'a Path,
    pub(super) directories: &'a [String],
    pub(super) home_folder: &'a Path,
    pub(super) config_folder: &'a Path,
    pub(super) builtin_folder: &'a Path,
    pub(super) state_folder: &'a Path,
}

/// Which category of protected configuration a write target belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ProtectedWriteKind {
    Customization,
    Git,
}

/// Resolved protected customization, Git, and Synchord state paths and
/// `write_file(...)` grant rules for one conversation turn or approval check.
#[derive(Clone, Debug, Default)]
pub(super) struct ProtectedWriteScope {
    customization_paths: Vec<PathBuf>,
    customization_grants: Vec<String>,
    git_paths: Vec<PathBuf>,
    git_grants: Vec<String>,
    state_paths: Vec<PathBuf>,
    state_grants: Vec<String>,
}

impl ProtectedWriteScope {
    /// Resolve all protected customization, Git (including repository gitlink
    /// submodule `.git` pointers), and state paths asynchronously, using
    /// `crate::git::own` for `rev-parse`, `ls-files --stage`, and
    /// `config --show-origin --includes`.
    pub(super) async fn resolve(context: TurnContext<'_>) -> Self {
        let mut resolved_git_dirs = Vec::new();
        for root in
            std::iter::once(context.workspace).chain(context.directories.iter().map(Path::new))
        {
            resolved_git_dirs.extend(resolve_git_dirs_async(root).await);
            resolved_git_dirs.extend(resolve_gitlink_paths_async(root).await);
        }
        let resolved_git_configs = resolve_git_config_paths_async(context).await;
        Self::build(context, resolved_git_dirs, resolved_git_configs)
    }

    /// Synchronous resolver used by unit tests; uses the same `git rev-parse`,
    /// `git ls-files --stage`, `git config --show-origin --includes`, and
    /// filesystem resolution logic.
    #[cfg(test)]
    pub(super) fn resolve_sync(context: TurnContext<'_>) -> Self {
        let mut resolved_git_dirs = Vec::new();
        for root in
            std::iter::once(context.workspace).chain(context.directories.iter().map(Path::new))
        {
            resolved_git_dirs.extend(resolve_git_dirs_sync(root));
            resolved_git_dirs.extend(resolve_gitlink_paths_sync(root));
        }
        let resolved_git_configs = resolve_git_config_paths_sync(context);
        Self::build(context, resolved_git_dirs, resolved_git_configs)
    }

    fn build(
        context: TurnContext<'_>,
        resolved_git_dirs: Vec<PathBuf>,
        resolved_git_configs: Vec<PathBuf>,
    ) -> Self {
        let customization_paths = collect_customization_paths(context);
        let mut customization_grants = Vec::new();
        // Relative dot-dirs are resolved by Antigravity's CoversPath against
        // every active workspace root, added directory, and swarm worktree.
        for dot_dir in CUSTOMIZATION_DOT_DIRS {
            push_unique_string(&mut customization_grants, format!("write_file({dot_dir})"));
        }
        for path in &customization_paths {
            if let Some(grant) = write_file_grant(path) {
                push_unique_string(&mut customization_grants, grant);
            }
        }

        let git_paths = collect_git_paths(context, resolved_git_dirs, resolved_git_configs);
        let mut git_grants = vec!["write_file(.git)".to_owned()];
        for path in &git_paths {
            if let Some(grant) = write_file_grant(path) {
                push_unique_string(&mut git_grants, grant);
            }
        }

        let state_paths = collect_state_paths(context);
        let mut state_grants = Vec::new();
        for path in &state_paths {
            if let Some(grant) = write_file_grant(path) {
                push_unique_string(&mut state_grants, grant);
            }
        }

        Self {
            customization_paths,
            customization_grants,
            git_paths,
            git_grants,
            state_paths,
            state_grants,
        }
    }

    pub(super) fn customization_paths(&self) -> &[PathBuf] {
        &self.customization_paths
    }

    pub(super) fn customization_grants(&self) -> &[String] {
        &self.customization_grants
    }

    pub(super) fn git_paths(&self) -> &[PathBuf] {
        &self.git_paths
    }

    pub(super) fn git_grants(&self) -> &[String] {
        &self.git_grants
    }

    pub(super) fn state_paths(&self) -> &[PathBuf] {
        &self.state_paths
    }

    pub(super) fn state_grants(&self) -> &[String] {
        &self.state_grants
    }

    /// Combined `write_file(...)` rules applied as `ask` in `accept-edits`,
    /// `always-approve`, and `auto`.
    pub(super) fn all_grants(&self) -> Vec<String> {
        let mut grants =
            Vec::with_capacity(self.customization_grants.len() + self.git_grants.len());
        for grant in self.customization_grants.iter().chain(&self.git_grants) {
            push_unique_string(&mut grants, grant.clone());
        }
        grants
    }
}

pub(super) fn read(root: &Path, id: &SessionId) -> Result<SessionLaunchOptions, String> {
    crate::session_tool_restrictions::read_launch_options(root, id, AgentKind::Antigravity)
}

pub(super) fn supports_version(version: Option<&str>) -> bool {
    version
        .and_then(install::parse_version)
        .is_some_and(|parsed| parsed >= MIN_VERSION)
}

pub(super) fn ensure_supported(
    options: &SessionLaunchOptions,
    version: Option<&str>,
) -> Result<(), String> {
    let has_restrictions = options.tool_restrictions != SessionToolRestrictions::default();
    let has_prompt = options
        .append_system_prompt
        .as_deref()
        .is_some_and(|text| !text.trim().is_empty());
    if !has_restrictions && !has_prompt {
        return Ok(());
    }
    if supports_version(version) {
        return Ok(());
    }
    if has_restrictions {
        Err(UNSUPPORTED_TOOL_RESTRICTIONS_VERSION.into())
    } else {
        Err(UNSUPPORTED_APPEND_PROMPT_VERSION.into())
    }
}

pub(super) fn apply_turn(options: &SessionLaunchOptions, cascade_config: &mut Value) {
    apply_append_system_prompt(options.append_system_prompt.as_deref(), cascade_config);
    apply_tool_restrictions(&options.tool_restrictions, cascade_config);
}

pub(super) fn apply_append_system_prompt(prompt: Option<&str>, cascade_config: &mut Value) {
    let Some(prompt) = prompt.filter(|text| !text.trim().is_empty()) else {
        return;
    };
    let section = json!({
        "title": APPEND_PROMPT_SECTION_TITLE,
        "content": prompt,
    });
    let slot = &mut cascade_config["plannerConfig"]["promptSectionCustomizationConfig"]["appendPromptSections"];
    match slot.as_array_mut() {
        Some(existing) => existing.push(section),
        None => *slot = Value::Array(vec![section]),
    }
}

/// A conversation started without commands or file writes (only until
/// 2026-11-29) keeps the server's own denial of them.
pub(super) fn apply_tool_restrictions(
    restrictions: &SessionToolRestrictions,
    cascade_config: &mut Value,
) {
    let grants = crate::session_tool_restrictions::antigravity_deny_grants(restrictions);
    if grants.is_empty() {
        return;
    }
    let slot = &mut cascade_config["plannerConfig"]["toolConfig"]["permissionConfig"]["effectiveGrants"]
        ["deny"];
    let list = match slot.as_array_mut() {
        Some(existing) => existing,
        None => {
            *slot = Value::Array(Vec::new());
            slot.as_array_mut().expect("array just assigned")
        }
    };
    for grant in grants {
        if !list.iter().any(|entry| entry.as_str() == Some(grant)) {
            list.push(Value::String(grant.to_owned()));
        }
    }
}

/// Concrete directory and manifest paths Antigravity scans for hooks, plugins,
/// custom agents, skills, rules, and global/built-in configuration.
fn collect_customization_paths(context: TurnContext<'_>) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let mut visited_manifests = HashSet::new();
    let mut manifest_budget = MAX_MANIFEST_PATHS;

    for root in std::iter::once(context.workspace).chain(context.directories.iter().map(Path::new))
    {
        let ancestors = enclosing_repo_ancestors(root);
        let repo_root = ancestors.last().map(PathBuf::as_path).unwrap_or(root);
        for base in std::iter::once(root.to_path_buf()).chain(ancestors.clone()) {
            for dot_dir in CUSTOMIZATION_DOT_DIRS {
                let config_root = clean_path(&base.join(dot_dir));
                push_path_and_canonical(&mut paths, config_root.clone());
                collect_manifests_in_root(
                    &config_root,
                    &base,
                    Some(repo_root),
                    context.home_folder,
                    &mut paths,
                    &mut visited_manifests,
                    &mut manifest_budget,
                );
            }
        }
    }
    for global_dir in [context.config_folder, context.builtin_folder] {
        let clean_global = clean_path(global_dir);
        push_path_and_canonical(&mut paths, clean_global.clone());
        collect_manifests_in_root(
            &clean_global,
            &clean_global,
            None,
            context.home_folder,
            &mut paths,
            &mut visited_manifests,
            &mut manifest_budget,
        );
    }
    // Global custom skills discovered from `~/.agents/skills` alongside `~/.gemini/config`.
    push_path_and_canonical(
        &mut paths,
        clean_path(&context.home_folder.join(".agents").join("skills")),
    );
    if let Some(app_data) = context.builtin_folder.parent() {
        push_path_and_canonical(&mut paths, clean_path(&app_data.join("browser")));
    }
    paths
}

fn collect_manifests_in_root(
    config_root: &Path,
    anchor_dir: &Path,
    repo_root: Option<&Path>,
    home_folder: &Path,
    out: &mut Vec<PathBuf>,
    visited: &mut HashSet<PathBuf>,
    budget: &mut usize,
) {
    if !config_root.is_dir() || *budget == 0 {
        return;
    }
    for name in CUSTOMIZATION_MANIFEST_FILES {
        let manifest_path = config_root.join(name);
        if manifest_path.is_file() {
            collect_manifest_file(
                &manifest_path,
                anchor_dir,
                repo_root,
                home_folder,
                0,
                out,
                visited,
                budget,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_manifest_file(
    manifest_path: &Path,
    anchor_dir: &Path,
    repo_root: Option<&Path>,
    home_folder: &Path,
    depth: usize,
    out: &mut Vec<PathBuf>,
    visited: &mut HashSet<PathBuf>,
    budget: &mut usize,
) {
    if depth >= MAX_MANIFEST_DEPTH || *budget == 0 {
        return;
    }
    let visit_key = canonical_clean(manifest_path).unwrap_or_else(|| clean_path(manifest_path));
    if !visited.insert(visit_key) {
        return;
    }
    let Some(parsed) = read_jsonc_object(manifest_path) else {
        return;
    };

    if let Some(entries) = parsed.get("entries").and_then(Value::as_array) {
        for entry in entries {
            if *budget == 0 {
                break;
            }
            let Some(raw) = manifest_entry_path(entry) else {
                continue;
            };
            for resolved in resolve_manifest_path(raw, anchor_dir, repo_root, home_folder) {
                if *budget == 0 {
                    break;
                }
                if push_path_and_canonical(out, resolved) {
                    *budget = budget.saturating_sub(1);
                }
            }
        }
    }

    if let Some(inherits) = parsed.get("inherits").and_then(Value::as_array) {
        for entry in inherits {
            if *budget == 0 {
                break;
            }
            let Some(raw) = manifest_entry_path(entry) else {
                continue;
            };
            for inherited_file in resolve_manifest_path(raw, anchor_dir, repo_root, home_folder) {
                if *budget == 0 {
                    break;
                }
                // Protect the inherited manifest file itself so writes outside
                // `.agents` cannot redirect discovery to a new directory.
                if push_path_and_canonical(out, inherited_file.clone()) {
                    *budget = budget.saturating_sub(1);
                }
                if inherited_file.is_file() {
                    let next_anchor = inherited_file.parent().unwrap_or(anchor_dir);
                    collect_manifest_file(
                        &inherited_file,
                        next_anchor,
                        repo_root,
                        home_folder,
                        depth + 1,
                        out,
                        visited,
                        budget,
                    );
                }
            }
        }
    }
}

fn manifest_entry_path(entry: &Value) -> Option<&str> {
    entry
        .get("path")
        .and_then(Value::as_str)
        .or_else(|| entry.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
}

/// Resolve a `path` entry from a JSON manifest following Antigravity's
/// documented rules: absolute path, `~/` home-relative path, or relative path
/// resolved against the declaring root's parent with fallback to the enclosing
/// repository root.
fn resolve_manifest_path(
    raw: &str,
    anchor_dir: &Path,
    repo_root: Option<&Path>,
    home_folder: &Path,
) -> Vec<PathBuf> {
    if raw == "~" {
        return vec![clean_path(home_folder)];
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        return vec![clean_path(&home_folder.join(rest))];
    }
    if is_absolute_agent_path(raw) {
        return vec![clean_path(Path::new(raw))];
    }
    let primary = clean_path(&anchor_dir.join(raw));
    if primary.exists() {
        return vec![primary];
    }
    let mut candidates = vec![primary];
    if let Some(repo) = repo_root {
        let fallback = clean_path(&repo.join(raw));
        if !candidates.contains(&fallback) {
            candidates.push(fallback);
        }
    }
    candidates
}

fn read_jsonc_object(path: &Path) -> Option<Map<String, Value>> {
    let file = std::fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return None;
    }
    let text = std::str::from_utf8(&bytes).ok()?;
    let cleaned = strip_jsonc(text);
    match serde_json::from_str::<Value>(&cleaned).ok()? {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

/// Strip `//` line comments, `/* ... */` block comments, and trailing commas
/// outside JSON strings so JSONC manifests parse cleanly.
fn strip_jsonc(input: &str) -> String {
    let mut no_comments = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    let mut in_string = false;
    let mut escape = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_string {
            no_comments.push(b as char);
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == b'"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        if b == b'"' {
            in_string = true;
            no_comments.push('"');
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'/' {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            if bytes[i + 1] == b'*' {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
                continue;
            }
        }
        // Preserve multi-byte UTF-8 characters intact.
        let ch = input[i..].chars().next().unwrap();
        no_comments.push(ch);
        i += ch.len_utf8();
    }

    let mut out = String::with_capacity(no_comments.len());
    let nb = no_comments.as_bytes();
    let mut j = 0;
    in_string = false;
    escape = false;
    while j < nb.len() {
        let b = nb[j];
        if in_string {
            out.push(b as char);
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == b'"' {
                in_string = false;
            }
            j += 1;
            continue;
        }
        if b == b'"' {
            in_string = true;
            out.push('"');
            j += 1;
            continue;
        }
        if b == b',' {
            let mut look = j + 1;
            while look < nb.len() && nb[look].is_ascii_whitespace() {
                look += 1;
            }
            if look < nb.len() && matches!(nb[look], b']' | b'}') {
                j += 1;
                continue;
            }
        }
        let ch = no_comments[j..].chars().next().unwrap();
        out.push(ch);
        j += ch.len_utf8();
    }
    out
}

/// Concrete Git directory and global/system Git configuration paths for this
/// conversation (workspace, added folders, every ancestor `.git` up to the
/// filesystem root, linked worktree common/git directories, and global/system
/// Git config files including `[include]` / `[includeIf]` targets).
fn collect_git_paths(
    context: TurnContext<'_>,
    resolved_git_dirs: Vec<PathBuf>,
    resolved_git_configs: Vec<PathBuf>,
) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for root in std::iter::once(context.workspace).chain(context.directories.iter().map(Path::new))
    {
        let mut starts = vec![clean_path(root)];
        if let Some(canon) = canonical_clean(root) {
            push_unique_path(&mut starts, canon);
        }
        for start in starts {
            for base in std::iter::once(start.clone()).chain(all_ancestors(&start)) {
                push_path_and_canonical(&mut paths, clean_path(&base.join(".git")));
            }
        }
    }
    for dir in resolved_git_dirs {
        push_path_and_canonical(&mut paths, dir);
    }
    for global_path in global_git_config_paths(context.home_folder) {
        push_path_and_canonical(&mut paths, global_path);
    }
    for config_path in resolved_git_configs {
        push_path_and_canonical(&mut paths, config_path);
    }
    paths
}

fn global_git_config_paths(home_folder: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if !home_folder.as_os_str().is_empty() {
        push_unique_path(&mut paths, clean_path(&home_folder.join(".gitconfig")));
        push_unique_path(
            &mut paths,
            clean_path(&home_folder.join(".config").join("git")),
        );
    }
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME")
        && let Some(text) = xdg.to_str()
        && is_absolute_agent_path(text)
    {
        push_unique_path(&mut paths, clean_path(&Path::new(text).join("git")));
    }
    for env_var in ["GIT_CONFIG_GLOBAL", "GIT_CONFIG_SYSTEM"] {
        if let Some(cfg_path) = std::env::var_os(env_var)
            && let Some(text) = cfg_path.to_str()
            && is_absolute_agent_path(text)
        {
            push_unique_path(&mut paths, clean_path(Path::new(text)));
        }
    }
    paths
}

fn collect_state_paths(context: TurnContext<'_>) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if !context.state_folder.as_os_str().is_empty() {
        push_path_and_canonical(&mut paths, clean_path(context.state_folder));
    }
    if let Some(configured) = crate::persistence::state_directory() {
        push_path_and_canonical(&mut paths, clean_path(&configured));
    }
    if !context.home_folder.as_os_str().is_empty() {
        push_path_and_canonical(
            &mut paths,
            clean_path(
                &context
                    .home_folder
                    .join(".local")
                    .join("state")
                    .join("synchord"),
            ),
        );
    }
    paths
}

fn git_config_probe_dirs(context: TurnContext<'_>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for root in std::iter::once(context.workspace).chain(context.directories.iter().map(Path::new))
    {
        if root.is_dir() {
            push_unique_path(&mut dirs, clean_path(root));
        }
    }
    dirs
}

fn git_config_fallback_dir(context: TurnContext<'_>) -> Option<PathBuf> {
    if context.home_folder.is_dir() && enclosing_git_marker(context.home_folder).is_none() {
        return Some(clean_path(context.home_folder));
    }
    let tmp = std::env::temp_dir();
    if tmp.is_dir() {
        return Some(clean_path(&tmp));
    }
    if context.home_folder.is_dir() {
        return Some(clean_path(context.home_folder));
    }
    None
}

async fn resolve_git_config_paths_async(context: TurnContext<'_>) -> Vec<PathBuf> {
    let mut env: Vec<(&str, &OsStr)> = vec![
        ("GIT_OPTIONAL_LOCKS", OsStr::new("0")),
        ("GIT_TERMINAL_PROMPT", OsStr::new("0")),
    ];
    if !context.home_folder.as_os_str().is_empty() {
        env.push(("HOME", context.home_folder.as_os_str()));
        #[cfg(windows)]
        env.push(("USERPROFILE", context.home_folder.as_os_str()));
    }
    let args = [
        "--no-optional-locks",
        "config",
        "--list",
        "--show-scope",
        "--show-origin",
        "--includes",
        "-z",
    ];
    let mut paths = Vec::new();
    let mut any_succeeded = false;
    for cwd in git_config_probe_dirs(context) {
        if let Ok(mut command) = crate::git::own::command_with(
            crate::git::own::program(),
            &cwd,
            &args,
            GIT_RESOLVE_TIMEOUT,
            &env,
        )
        .await
        {
            command.stdin(Stdio::null());
            if let Ok(Ok(output)) = tokio::time::timeout(
                GIT_RESOLVE_TIMEOUT,
                crate::process_tree::capture(&mut command),
            )
            .await
                && output.status.success()
            {
                any_succeeded = true;
                for path in parse_git_config_origin_paths(&output.stdout, &cwd, context.home_folder)
                {
                    push_path_and_canonical(&mut paths, path);
                }
            }
        }
    }
    if !any_succeeded
        && let Some(fallback) = git_config_fallback_dir(context)
        && let Ok(mut command) = crate::git::own::command_with(
            crate::git::own::program(),
            &fallback,
            &args,
            GIT_RESOLVE_TIMEOUT,
            &env,
        )
        .await
    {
        command.stdin(Stdio::null());
        if let Ok(Ok(output)) = tokio::time::timeout(
            GIT_RESOLVE_TIMEOUT,
            crate::process_tree::capture(&mut command),
        )
        .await
            && output.status.success()
        {
            for path in
                parse_git_config_origin_paths(&output.stdout, &fallback, context.home_folder)
            {
                push_path_and_canonical(&mut paths, path);
            }
        }
    }
    paths
}

#[cfg(test)]
fn resolve_git_config_paths_sync(context: TurnContext<'_>) -> Vec<PathBuf> {
    let run_in = |cwd: &Path| -> Option<Vec<u8>> {
        let mut command = std::process::Command::new(crate::git::own::program());
        command
            .arg("--no-pager")
            .arg("--no-optional-locks")
            .arg("-c")
            .arg("core.fsmonitor=false")
            .arg("-C")
            .arg(cwd)
            .args([
                "config",
                "--list",
                "--show-scope",
                "--show-origin",
                "--includes",
                "-z",
            ])
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null());
        if !context.home_folder.as_os_str().is_empty() {
            command.env("HOME", context.home_folder);
            #[cfg(windows)]
            command.env("USERPROFILE", context.home_folder);
        }
        let output = command.output().ok()?;
        output.status.success().then_some(output.stdout)
    };
    let mut paths = Vec::new();
    let mut any_succeeded = false;
    for cwd in git_config_probe_dirs(context) {
        if let Some(stdout) = run_in(&cwd) {
            any_succeeded = true;
            for path in parse_git_config_origin_paths(&stdout, &cwd, context.home_folder) {
                push_path_and_canonical(&mut paths, path);
            }
        }
    }
    if !any_succeeded
        && let Some(fallback) = git_config_fallback_dir(context)
        && let Some(stdout) = run_in(&fallback)
    {
        for path in parse_git_config_origin_paths(&stdout, &fallback, context.home_folder) {
            push_path_and_canonical(&mut paths, path);
        }
    }
    paths
}

fn parse_git_config_origin_paths(stdout: &[u8], cwd: &Path, home_folder: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let text = String::from_utf8_lossy(stdout);
    let mut parts = text.split('\0');
    while let (Some(scope), Some(origin), Some(item)) = (parts.next(), parts.next(), parts.next()) {
        if !matches!(scope, "global" | "system") {
            continue;
        }
        let origin_path = origin
            .strip_prefix("file:")
            .map(str::trim)
            .filter(|p| !p.is_empty() && !p.chars().any(char::is_control))
            .map(|raw| resolve_git_relative(cwd, raw));
        if let Some(path) = origin_path.as_ref() {
            push_path_and_canonical(&mut paths, path.clone());
        }
        let (key, value) = match item.split_once('\n') {
            Some((k, v)) => (k, Some(v)),
            None => (item, None),
        };
        let is_include =
            key == "include.path" || (key.starts_with("includeif.") && key.ends_with(".path"));
        if is_include
            && let Some(raw_target) = value
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
        {
            let base = origin_path
                .as_deref()
                .and_then(Path::parent)
                .unwrap_or(home_folder);
            if let Some(target) = resolve_git_include_path(raw_target, base, home_folder) {
                push_path_and_canonical(&mut paths, target);
            }
        }
    }
    paths
}

fn resolve_git_include_path(raw: &str, base: &Path, home_folder: &Path) -> Option<PathBuf> {
    if raw == "~" {
        return (!home_folder.as_os_str().is_empty()).then(|| clean_path(home_folder));
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        return (!home_folder.as_os_str().is_empty()).then(|| clean_path(&home_folder.join(rest)));
    }
    if is_absolute_agent_path(raw) {
        return Some(clean_path(Path::new(raw)));
    }
    (!base.as_os_str().is_empty()).then(|| clean_path(&base.join(raw)))
}

async fn resolve_git_dirs_async(root: &Path) -> Vec<PathBuf> {
    let Some(marker) = enclosing_git_marker(root) else {
        return Vec::new();
    };
    let mut dirs = parse_git_marker_dirs(&marker);
    // Through agentd's own git (`crate::git::own`), as every git it starts.
    let Ok(mut command) = crate::git::own::command(
        root,
        &[
            "--no-optional-locks",
            "rev-parse",
            "--git-common-dir",
            "--git-dir",
        ],
    )
    .await
    else {
        return dirs;
    };
    command
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null());
    if let Ok(Ok(output)) = tokio::time::timeout(
        GIT_RESOLVE_TIMEOUT,
        crate::process_tree::capture(&mut command),
    )
    .await
        && output.status.success()
    {
        append_rev_parse_dirs(root, &output.stdout, &mut dirs);
    }
    dirs
}

#[cfg(test)]
fn resolve_git_dirs_sync(root: &Path) -> Vec<PathBuf> {
    let Some(marker) = enclosing_git_marker(root) else {
        return Vec::new();
    };
    let mut dirs = parse_git_marker_dirs(&marker);
    if let Ok(output) = std::process::Command::new(crate::git::own::program())
        .arg("--no-pager")
        .arg("--no-optional-locks")
        .arg("-c")
        .arg("core.fsmonitor=false")
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "--git-common-dir", "--git-dir"])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .output()
        && output.status.success()
    {
        append_rev_parse_dirs(root, &output.stdout, &mut dirs);
    }
    dirs
}

/// Discover every gitlink (`160000`) entry in the repository enclosing `root`
/// (and recursively inside checked-out submodules, bounded by `MAX_GITLINKS`
/// and `MAX_GITLINK_DEPTH`) via `crate::git::own`, returning each `<path>/.git`
/// (even when the submodule is not checked out yet) plus any `gitdir:` target
/// it currently points to.
async fn resolve_gitlink_paths_async(root: &Path) -> Vec<PathBuf> {
    if enclosing_git_marker(root).is_none() {
        return Vec::new();
    }
    let mut found = Vec::new();
    let mut seen_folders = HashSet::new();
    let mut queue = vec![(clean_path(root), 0usize)];
    let mut count = 0usize;
    while let Some((folder, depth)) = queue.pop() {
        let key = canonical_clean(&folder).unwrap_or_else(|| folder.clone());
        if !seen_folders.insert(key) {
            continue;
        }
        let Ok(mut command) = crate::git::own::command(
            &folder,
            &[
                "--no-optional-locks",
                "ls-files",
                "-z",
                "--stage",
                "--",
                ":/",
            ],
        )
        .await
        else {
            continue;
        };
        command
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null());
        let Ok(Ok(output)) = tokio::time::timeout(
            GIT_RESOLVE_TIMEOUT,
            crate::process_tree::capture(&mut command),
        )
        .await
        else {
            continue;
        };
        if !output.status.success() {
            continue;
        }
        for sub_dir in parse_gitlink_dirs(&folder, &output.stdout) {
            if count >= MAX_GITLINKS {
                return found;
            }
            count += 1;
            let sub_git = clean_path(&sub_dir.join(".git"));
            push_path_and_canonical(&mut found, sub_git.clone());
            if std::fs::symlink_metadata(&sub_git).is_ok() {
                for dir in parse_git_marker_dirs(&sub_git) {
                    push_path_and_canonical(&mut found, dir);
                }
                if depth + 1 < MAX_GITLINK_DEPTH {
                    queue.push((sub_dir, depth + 1));
                }
            }
        }
    }
    found
}

#[cfg(test)]
fn resolve_gitlink_paths_sync(root: &Path) -> Vec<PathBuf> {
    if enclosing_git_marker(root).is_none() {
        return Vec::new();
    }
    let mut found = Vec::new();
    let mut seen_folders = HashSet::new();
    let mut queue = vec![(clean_path(root), 0usize)];
    let mut count = 0usize;
    while let Some((folder, depth)) = queue.pop() {
        let key = canonical_clean(&folder).unwrap_or_else(|| folder.clone());
        if !seen_folders.insert(key) {
            continue;
        }
        let Ok(output) = std::process::Command::new(crate::git::own::program())
            .arg("--no-pager")
            .arg("--no-optional-locks")
            .arg("-c")
            .arg("core.fsmonitor=false")
            .arg("-C")
            .arg(&folder)
            .args(["ls-files", "-z", "--stage", "--", ":/"])
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null())
            .output()
        else {
            continue;
        };
        if !output.status.success() {
            continue;
        }
        for sub_dir in parse_gitlink_dirs(&folder, &output.stdout) {
            if count >= MAX_GITLINKS {
                return found;
            }
            count += 1;
            let sub_git = clean_path(&sub_dir.join(".git"));
            push_path_and_canonical(&mut found, sub_git.clone());
            if std::fs::symlink_metadata(&sub_git).is_ok() {
                for dir in parse_git_marker_dirs(&sub_git) {
                    push_path_and_canonical(&mut found, dir);
                }
                if depth + 1 < MAX_GITLINK_DEPTH {
                    queue.push((sub_dir, depth + 1));
                }
            }
        }
    }
    found
}

fn parse_gitlink_dirs(folder: &Path, stdout: &[u8]) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for record in stdout.split(|byte| *byte == 0) {
        let Some(rest) = record.strip_prefix(b"160000 ") else {
            continue;
        };
        let Some(tab) = rest.iter().position(|byte| *byte == b'\t') else {
            continue;
        };
        let rel = String::from_utf8_lossy(&rest[tab + 1..]);
        if rel.is_empty() || rel.chars().any(char::is_control) {
            continue;
        }
        let sub_dir = clean_path(&folder.join(rel.as_ref()));
        push_unique_path(&mut dirs, sub_dir);
    }
    dirs
}

fn append_rev_parse_dirs(root: &Path, stdout: &[u8], out: &mut Vec<PathBuf>) {
    let text = String::from_utf8_lossy(stdout);
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let common = lines.next().map(|raw| resolve_git_relative(root, raw));
    let git_dir = lines.next().map(|raw| resolve_git_relative(root, raw));
    if let Some(common_dir) = common.as_ref() {
        push_path_and_canonical(out, common_dir.clone());
    }
    if let Some(dir) = git_dir {
        let covered_by_common = common
            .as_ref()
            .is_some_and(|common_dir| dir.starts_with(common_dir));
        if !covered_by_common {
            push_path_and_canonical(out, dir);
        }
    }
}

/// Pure-filesystem fallback for linked worktrees and submodules whose `.git`
/// marker is a `gitdir: <path>` pointer file with an optional `commondir`.
fn parse_git_marker_dirs(marker: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let Ok(meta) = std::fs::metadata(marker) else {
        return dirs;
    };
    if meta.is_dir() {
        if let Some(commondir) = read_commondir(marker) {
            push_path_and_canonical(&mut dirs, commondir);
        }
        return dirs;
    }
    if !meta.is_file() || meta.len() > MAX_GIT_MARKER_BYTES {
        return dirs;
    }
    let Ok(text) = std::fs::read_to_string(marker) else {
        return dirs;
    };
    let Some(raw_gitdir) = text
        .lines()
        .next()
        .and_then(|line| line.trim().strip_prefix("gitdir:"))
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return dirs;
    };
    let repo_root = marker.parent().unwrap_or(marker);
    let git_dir = resolve_git_relative(repo_root, raw_gitdir);
    let common_dir = read_commondir(&git_dir);
    if let Some(common) = common_dir.as_ref() {
        push_path_and_canonical(&mut dirs, common.clone());
    }
    let covered_by_common = common_dir
        .as_ref()
        .is_some_and(|common| git_dir.starts_with(common));
    if !covered_by_common {
        push_path_and_canonical(&mut dirs, git_dir);
    }
    dirs
}

fn read_commondir(git_dir: &Path) -> Option<PathBuf> {
    let path = git_dir.join("commondir");
    let meta = std::fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > MAX_GIT_MARKER_BYTES {
        return None;
    }
    let text = std::fs::read_to_string(&path).ok()?;
    let raw = text.lines().next()?.trim();
    if raw.is_empty() {
        return None;
    }
    Some(resolve_git_relative(git_dir, raw))
}

fn resolve_git_relative(base: &Path, raw: &str) -> PathBuf {
    let candidate = if is_absolute_agent_path(raw) {
        PathBuf::from(raw)
    } else {
        base.join(raw)
    };
    clean_path(&candidate)
}

fn enclosing_git_marker(root: &Path) -> Option<PathBuf> {
    if !root.is_dir() {
        return None;
    }
    let direct = root.join(".git");
    if direct.exists() {
        return Some(direct);
    }
    let mut current = root.parent();
    for _ in 0..MAX_ANCESTOR_DEPTH {
        let dir = current?;
        let candidate = dir.join(".git");
        if candidate.exists() {
            return Some(candidate);
        }
        current = dir.parent();
    }
    None
}

fn write_file_grant(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    if text.is_empty() || text.chars().any(char::is_control) {
        return None;
    }
    Some(format!("write_file({text})"))
}

pub(super) fn is_absolute_agent_path(path: &str) -> bool {
    path.starts_with('/')
        || super::policy::is_windows_drive(path)
        || path.starts_with(r"\\")
        || Path::new(path).is_absolute()
}

fn push_unique_string(list: &mut Vec<String>, item: String) {
    if !list.contains(&item) {
        list.push(item);
    }
}

fn push_unique_path(list: &mut Vec<PathBuf>, item: PathBuf) -> bool {
    if list.contains(&item) {
        false
    } else {
        list.push(item);
        true
    }
}

fn push_path_and_canonical(list: &mut Vec<PathBuf>, path: PathBuf) -> bool {
    let mut added = push_unique_path(list, path.clone());
    if let Some(canonical) = canonical_clean(&path) {
        added |= push_unique_path(list, canonical);
    }
    added
}

fn canonical_clean(path: &Path) -> Option<PathBuf> {
    let canon = std::fs::canonicalize(path).ok()?;
    Some(strip_windows_verbatim(canon))
}

/// Resolve symlinks along the deepest existing ancestor of `path` and re-attach
/// any non-existent trailing components, returning a cleaned canonical path.
pub(super) fn resolve_canonical_path(path: &Path) -> Option<PathBuf> {
    if let Some(canon) = canonical_clean(path) {
        return Some(clean_path(&canon));
    }
    let mut missing = Vec::new();
    let mut cursor = path;
    loop {
        let name = cursor.file_name()?;
        missing.push(name.to_os_string());
        let parent = cursor.parent()?;
        if let Some(mut resolved) = canonical_clean(parent) {
            for part in missing.into_iter().rev() {
                resolved.push(part);
            }
            return Some(clean_path(&resolved));
        }
        cursor = parent;
    }
}

fn strip_windows_verbatim(path: PathBuf) -> PathBuf {
    let Some(text) = path.to_str() else {
        return path;
    };
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path
}

fn clean_path(path: &Path) -> PathBuf {
    let mut parts: Vec<Component<'_>> = Vec::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match parts.last() {
                Some(Component::Normal(_)) => {
                    parts.pop();
                }
                Some(Component::RootDir | Component::Prefix(_)) => {}
                _ => parts.push(component),
            },
            other => parts.push(other),
        }
    }
    let mut out = PathBuf::new();
    for part in parts {
        out.push(part.as_os_str());
    }
    out
}

/// All ancestor directories above `root` up to the filesystem root, bounded by
/// `MAX_ANCESTOR_DEPTH`.
fn all_ancestors(root: &Path) -> Vec<PathBuf> {
    let mut walked = Vec::new();
    let mut current = root.parent();
    for _ in 0..MAX_ANCESTOR_DEPTH {
        let Some(dir) = current else {
            break;
        };
        walked.push(dir.to_path_buf());
        current = dir.parent();
    }
    walked
}

/// Ancestor directories between `root` (exclusive) and its enclosing `.git`
/// root (inclusive), matching Antigravity's upward workspace discovery walk.
fn enclosing_repo_ancestors(root: &Path) -> Vec<PathBuf> {
    if root.join(".git").exists() {
        return Vec::new();
    }
    let mut walked = Vec::new();
    let mut current = root.parent();
    for _ in 0..MAX_ANCESTOR_DEPTH {
        let Some(dir) = current else {
            return Vec::new();
        };
        walked.push(dir.to_path_buf());
        if dir.join(".git").exists() {
            return walked;
        }
        current = dir.parent();
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::antigravity_server::{orchestrator, session};

    fn test_context<'a>(
        workspace: &'a Path,
        directories: &'a [String],
        home_folder: &'a Path,
        config_folder: &'a Path,
        builtin_folder: &'a Path,
    ) -> TurnContext<'a> {
        TurnContext {
            workspace,
            directories,
            home_folder,
            config_folder,
            builtin_folder,
            state_folder: Path::new(""),
        }
    }

    #[test]
    fn default_launch_options_leave_cascade_config_untouched() {
        let mut cfg = session::config("MODEL_PLACEHOLDER_M320");
        let before = cfg.clone();
        apply_turn(&SessionLaunchOptions::default(), &mut cfg);
        assert_eq!(cfg, before);
    }

    #[test]
    fn append_prompt_and_tool_restrictions_merge_without_clobbering_sibling_config() {
        let mut cfg = session::config("MODEL_PLACEHOLDER_M320");
        let options = SessionLaunchOptions {
            tool_restrictions: SessionToolRestrictions {
                disable_write: Some(true),
                disable_shell: Some(true),
                ..Default::default()
            },
            append_system_prompt: Some("--Use {{literal}} braces.\nLine two.".into()),
        };
        cfg["plannerConfig"]["toolConfig"]["permissionConfig"]["effectiveGrants"]["ask"] =
            json!(["write_file(*)"]);
        cfg["plannerConfig"]["toolConfig"]["mcp"] = json!({"forceDisable": false});
        cfg["plannerConfig"]["toolConfig"]["notifyUser"]["artifactReviewMode"] =
            json!("ARTIFACT_REVIEW_MODE_AUTO");

        apply_turn(&options, &mut cfg);

        assert_eq!(
            cfg.pointer("/plannerConfig/promptSectionCustomizationConfig/appendPromptSections"),
            Some(&json!([{
                "title": APPEND_PROMPT_SECTION_TITLE,
                "content": "--Use {{literal}} braces.\nLine two.",
            }]))
        );
        assert_eq!(
            cfg.pointer("/plannerConfig/toolConfig/permissionConfig/effectiveGrants/ask"),
            Some(&json!(["write_file(*)"]))
        );
        assert_eq!(
            cfg.pointer("/plannerConfig/toolConfig/permissionConfig/effectiveGrants/deny"),
            Some(&json!(["write_file(*)", "command(*)", "unsandboxed(*)"]))
        );
        assert_eq!(
            cfg.pointer("/plannerConfig/toolConfig/mcp/forceDisable"),
            Some(&json!(false))
        );
        assert_eq!(
            cfg.pointer("/plannerConfig/toolConfig/notifyUser/artifactReviewMode"),
            Some(&json!("ARTIFACT_REVIEW_MODE_AUTO"))
        );

        // Calling apply_tool_restrictions twice does not duplicate deny entries.
        apply_tool_restrictions(&options.tool_restrictions, &mut cfg);
        assert_eq!(
            cfg.pointer("/plannerConfig/toolConfig/permissionConfig/effectiveGrants/deny"),
            Some(&json!(["write_file(*)", "command(*)", "unsandboxed(*)"]))
        );
    }

    /// Only a conversation started until 2026-11-29 has these limits: the
    /// server's own denial of what each names, and nothing else changed.
    #[test]
    fn an_earlier_conversations_limits_send_the_servers_own_denial_alone() {
        for (restrictions, deny) in [
            (
                SessionToolRestrictions {
                    disable_write: Some(true),
                    ..Default::default()
                },
                json!(["write_file(*)"]),
            ),
            (
                SessionToolRestrictions {
                    disable_shell: Some(true),
                    ..Default::default()
                },
                json!(["command(*)", "unsandboxed(*)"]),
            ),
        ] {
            let mut cfg = session::config("MODEL_PLACEHOLDER_M320");
            let mut expected = cfg.clone();
            expected["plannerConfig"]["toolConfig"]["permissionConfig"]["effectiveGrants"]["deny"] =
                deny;
            apply_turn(
                &SessionLaunchOptions {
                    tool_restrictions: restrictions,
                    append_system_prompt: None,
                },
                &mut cfg,
            );
            assert_eq!(cfg, expected);
        }
    }

    #[test]
    fn customization_git_and_manifest_paths_are_named_for_asking() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let repo = temp.path().join("repo");
        let sub = repo.join("packages").join("app");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join(".agents")).unwrap();
        std::fs::create_dir_all(&sub).unwrap();
        let config_dir = home.join(".gemini").join("config");
        let builtin_dir = home
            .join(".gemini")
            .join("antigravity-synchord")
            .join("builtin");
        std::fs::create_dir_all(&config_dir).unwrap();

        // Repository plugins.json (with JSONC comments) + inherited manifest + global skills.json.
        let shared_manifest = temp.path().join("shared-plugins.json");
        std::fs::write(
            &shared_manifest,
            r#"{ "entries": [ { "path": "../inherited-plugins" } ] }"#,
        )
        .unwrap();
        std::fs::write(
            repo.join(".agents/plugins.json"),
            format!(
                r#"{{
                    // Team plugins
                    "inherits": [{{ "path": "{}" }}],
                    "entries": [
                        {{ "path": "tools/agent-plugins" }},
                        {{ "path": "~/personal-plugins" }},
                    ],
                }}"#,
                shared_manifest.to_string_lossy().replace('\\', "\\\\")
            ),
        )
        .unwrap();
        std::fs::write(
            config_dir.join("agents.json"),
            r#"{"entries":[{"path":"~/custom-agents"}]}"#,
        )
        .unwrap();

        let ctx = test_context(&sub, &[], &home, &config_dir, &builtin_dir);
        let grants = ProtectedWriteScope::resolve_sync(ctx).all_grants();
        let has = |rule: &str| grants.iter().any(|entry| entry == rule);
        assert!(!has("write_file(*)"));
        for dot in CUSTOMIZATION_DOT_DIRS {
            assert!(has(&format!("write_file({dot})")));
            assert!(has(&format!(
                "write_file({})",
                repo.join("packages").join(dot).display()
            )));
            assert!(has(&format!("write_file({})", repo.join(dot).display())));
        }
        assert!(has("write_file(.git)"));
        assert!(has(&format!("write_file({})", repo.join(".git").display())));
        assert!(has(&format!(
            "write_file({})",
            home.join(".gitconfig").display()
        )));
        assert!(has(&format!(
            "write_file({})",
            home.join(".config").join("git").display()
        )));
        assert!(has(&format!(
            "write_file({})",
            repo.join("tools").join("agent-plugins").display()
        )));
        assert!(has(&format!(
            "write_file({})",
            home.join("personal-plugins").display()
        )));
        assert!(has(&format!("write_file({})", shared_manifest.display())));
        assert!(has(&format!(
            "write_file({})",
            clean_path(&temp.path().join("../inherited-plugins")).display()
        )));
        assert!(has(&format!(
            "write_file({})",
            home.join("custom-agents").display()
        )));
        assert!(has(&format!("write_file({})", config_dir.display())));
        assert!(has(&format!("write_file({})", builtin_dir.display())));
    }

    #[test]
    fn linked_worktree_resolves_main_repository_common_git_dir() {
        let temp = tempfile::tempdir().unwrap();
        let main_repo = temp.path().join("main");
        let worktree = temp.path().join("wt-member");
        let extra_wt = temp.path().join("wt-extra");
        std::fs::create_dir_all(&main_repo).unwrap();
        let run_git = |cwd: &Path, args: &[&str]| {
            let status = std::process::Command::new("git")
                .args(args)
                .current_dir(cwd)
                .env("HOME", temp.path())
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .stdin(Stdio::null())
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        };
        run_git(&main_repo, &["init", "-q", "."]);
        run_git(
            &main_repo,
            &[
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "user.name=t",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "init",
            ],
        );
        run_git(
            &main_repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "wt-branch",
                worktree.to_str().unwrap(),
            ],
        );
        run_git(
            &main_repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "wt-extra-branch",
                extra_wt.to_str().unwrap(),
            ],
        );

        let extra_dirs = vec![extra_wt.to_string_lossy().into_owned()];
        let home = temp.path().join("home");
        let config_dir = home.join(".gemini").join("config");
        let builtin_dir = home
            .join(".gemini")
            .join("antigravity-synchord")
            .join("builtin");
        let ctx = test_context(&worktree, &extra_dirs, &home, &config_dir, &builtin_dir);
        let protected = ProtectedWriteScope::resolve_sync(ctx);

        let main_git = clean_path(&main_repo.join(".git"));
        assert!(
            protected
                .git_paths()
                .iter()
                .any(|p| p == &main_git || canonical_clean(p) == canonical_clean(&main_git)),
            "expected main repo .git {} in {:?}",
            main_git.display(),
            protected.git_paths()
        );
        assert!(
            protected
                .git_grants()
                .iter()
                .any(|g| g == &format!("write_file({})", main_git.display())
                    || canonical_clean(&main_git)
                        .is_some_and(|c| g == &format!("write_file({})", c.display()))),
            "expected main repo .git grant in {:?}",
            protected.git_grants()
        );
        assert!(
            protected
                .git_paths()
                .contains(&clean_path(&worktree.join(".git")))
        );
        assert!(
            protected
                .git_paths()
                .contains(&clean_path(&extra_wt.join(".git")))
        );
    }

    #[test]
    fn manifest_inherits_cycle_terminates_cleanly() {
        let temp = tempfile::tempdir().unwrap();
        let ws = temp.path().join("ws");
        std::fs::create_dir_all(ws.join(".agents")).unwrap();
        let a = ws.join(".agents/plugins.json");
        let b = temp.path().join("other.json");
        std::fs::write(
            &a,
            format!(
                r#"{{"inherits":[{{"path":"{}"}}],"entries":[{{"path":"p1"}}]}}"#,
                b.to_string_lossy().replace('\\', "\\\\")
            ),
        )
        .unwrap();
        std::fs::write(
            &b,
            format!(
                r#"{{"inherits":[{{"path":"{}"}}],"entries":[{{"path":"p2"}}]}}"#,
                a.to_string_lossy().replace('\\', "\\\\")
            ),
        )
        .unwrap();
        let home = temp.path().join("home");
        let config_dir = home.join(".gemini").join("config");
        let builtin_dir = home
            .join(".gemini")
            .join("antigravity-synchord")
            .join("builtin");
        let ctx = test_context(&ws, &[], &home, &config_dir, &builtin_dir);
        let protected = ProtectedWriteScope::resolve_sync(ctx);
        assert!(
            protected
                .customization_paths()
                .contains(&clean_path(&ws.join("p1")))
        );
        assert!(
            protected
                .customization_paths()
                .contains(&clean_path(&temp.path().join("p2")))
        );
    }

    #[test]
    fn launch_options_apply_cleanly_to_orchestrator_config() {
        let mut cfg = orchestrator::cascade_config("MODEL_NEON", "MODEL_FLASH");
        let mut spec = None;
        orchestrator::apply_default_agent(&mut spec);
        let options = SessionLaunchOptions {
            tool_restrictions: SessionToolRestrictions {
                disable_shell: Some(true),
                ..Default::default()
            },
            append_system_prompt: Some("Reply briefly.".into()),
        };
        apply_turn(&options, &mut cfg);
        assert_eq!(
            cfg.pointer("/plannerConfig/planExecuteConfig/executionModel"),
            Some(&json!("MODEL_FLASH"))
        );
        assert_eq!(
            cfg.pointer(
                "/plannerConfig/promptSectionCustomizationConfig/appendPromptSections/0/content"
            ),
            Some(&json!("Reply briefly."))
        );
        assert_eq!(
            cfg.pointer("/plannerConfig/toolConfig/permissionConfig/effectiveGrants/deny"),
            Some(&json!(["command(*)", "unsandboxed(*)"]))
        );
        assert_eq!(
            spec.as_ref()
                .unwrap()
                .pointer("/builtinAgent/defaultAgent/planExecute"),
            Some(&json!(true))
        );
    }

    #[test]
    fn version_gate_requires_2_32_1_for_launch_options() {
        assert!(!supports_version(None));
        assert!(!supports_version(Some("2.27.0")));
        assert!(!supports_version(Some("2.32.0")));
        assert!(supports_version(Some("2.32.1")));
        assert!(supports_version(Some("2.33.0")));
        assert!(supports_version(Some("2.34.0")));

        // Default launch options remain allowed on older or unversioned servers.
        assert!(ensure_supported(&SessionLaunchOptions::default(), None).is_ok());
        assert!(ensure_supported(&SessionLaunchOptions::default(), Some("2.27.0")).is_ok());

        let with_limit = SessionLaunchOptions {
            tool_restrictions: SessionToolRestrictions {
                disable_shell: Some(true),
                ..Default::default()
            },
            append_system_prompt: None,
        };
        assert_eq!(
            ensure_supported(&with_limit, Some("2.32.0")).unwrap_err(),
            UNSUPPORTED_TOOL_RESTRICTIONS_VERSION
        );
        assert_eq!(
            ensure_supported(&with_limit, None).unwrap_err(),
            UNSUPPORTED_TOOL_RESTRICTIONS_VERSION
        );
        assert!(ensure_supported(&with_limit, Some("2.32.1")).is_ok());

        let with_prompt = SessionLaunchOptions {
            tool_restrictions: SessionToolRestrictions::default(),
            append_system_prompt: Some("Reply briefly.".into()),
        };
        assert_eq!(
            ensure_supported(&with_prompt, Some("2.32.0")).unwrap_err(),
            UNSUPPORTED_APPEND_PROMPT_VERSION
        );
        assert!(ensure_supported(&with_prompt, Some("2.32.1")).is_ok());
    }

    #[test]
    fn non_repo_workspace_collects_all_ancestor_git_paths_and_included_global_git_configs() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let parent = temp.path().join("outer");
        let workspace = parent.join("plain-folder");
        let state = temp.path().join("state");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(&state).unwrap();

        let existing_inc = home.join("extra.gitconfig");
        std::fs::write(
            &existing_inc,
            "[include]\n\tpath = nested/child.gitconfig\n[user]\n\tname = Probe\n",
        )
        .unwrap();
        std::fs::write(
            home.join(".gitconfig"),
            "[include]\n\tpath = ~/.gitconfig.local\n[include]\n\tpath = extra.gitconfig\n[includeIf \"gitdir:~/\"]\n\tpath = ~/.config/work.gitconfig\n",
        )
        .unwrap();

        let config_dir = home.join(".gemini").join("config");
        let builtin_dir = home
            .join(".gemini")
            .join("antigravity-synchord")
            .join("builtin");
        let ctx = TurnContext {
            workspace: &workspace,
            directories: &[],
            home_folder: &home,
            config_folder: &config_dir,
            builtin_folder: &builtin_dir,
            state_folder: &state,
        };
        let protected = ProtectedWriteScope::resolve_sync(ctx);

        let has_git_path = |target: PathBuf| {
            let clean = clean_path(&target);
            protected
                .git_paths()
                .iter()
                .any(|p| p == &clean || canonical_clean(p) == canonical_clean(&clean))
        };
        assert!(has_git_path(workspace.join(".git")));
        assert!(has_git_path(parent.join(".git")));
        assert!(has_git_path(temp.path().join(".git")));
        assert!(has_git_path(home.join(".gitconfig.local")));
        assert!(has_git_path(existing_inc));
        assert!(has_git_path(home.join("nested").join("child.gitconfig")));
        assert!(has_git_path(home.join(".config").join("work.gitconfig")));
        assert!(protected.state_paths().contains(&clean_path(&state)));
    }

    #[test]
    fn every_submodules_git_pointer_is_named_for_asking() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let lib = temp.path().join("lib");
        let inner = temp.path().join("inner");
        let repo = temp.path().join("repo");
        let extra = temp.path().join("extra");
        for dir in [&home, &lib, &inner, &repo, &extra] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let run_git = |cwd: &Path, args: &[&str]| {
            let output = std::process::Command::new("git")
                .args([
                    "-c",
                    "user.email=t@example.invalid",
                    "-c",
                    "user.name=t",
                    "-c",
                    "protocol.file.allow=always",
                ])
                .args(args)
                .current_dir(cwd)
                .env("HOME", &home)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .stdin(Stdio::null())
                .output()
                .unwrap();
            assert!(output.status.success(), "git {args:?}: {output:?}");
        };
        for r in [&inner, &lib, &repo, &extra] {
            run_git(r, &["init", "-q", "-b", "main", "."]);
            std::fs::write(r.join("a.txt"), "a\n").unwrap();
            run_git(r, &["add", "a.txt"]);
            run_git(r, &["commit", "-qm", "init"]);
        }
        run_git(
            &lib,
            &[
                "submodule",
                "--quiet",
                "add",
                inner.to_str().unwrap(),
                "nested",
            ],
        );
        run_git(&lib, &["commit", "-qm", "add nested"]);
        run_git(
            &repo,
            &["submodule", "--quiet", "add", lib.to_str().unwrap(), "sub"],
        );
        run_git(
            &repo,
            &["submodule", "--quiet", "update", "--init", "--recursive"],
        );
        run_git(&repo, &["commit", "-qm", "add sub"]);
        run_git(
            &extra,
            &[
                "submodule",
                "--quiet",
                "add",
                inner.to_str().unwrap(),
                "extsub",
            ],
        );
        run_git(&extra, &["commit", "-qm", "add extsub"]);
        // Clone without --recurse-submodules so `sub/` is empty and `sub/.git` does not exist yet.
        let uninit_clone = temp.path().join("clone");
        run_git(
            temp.path(),
            &[
                "clone",
                "-q",
                repo.to_str().unwrap(),
                uninit_clone.to_str().unwrap(),
            ],
        );
        assert!(!uninit_clone.join("sub").join(".git").exists());

        let config_dir = home.join(".gemini").join("config");
        let builtin_dir = home
            .join(".gemini")
            .join("antigravity-synchord")
            .join("builtin");
        let extra_dirs = vec![extra.to_string_lossy().into_owned()];

        // 1. Checked-out repo with nested submodule + added folder with submodule.
        let ctx_checked = test_context(&repo, &extra_dirs, &home, &config_dir, &builtin_dir);
        let protected_checked = ProtectedWriteScope::resolve_sync(ctx_checked);
        let checked = protected_checked.all_grants();
        for expected in [
            repo.join("sub").join(".git"),
            repo.join("sub").join("nested").join(".git"),
            extra.join("extsub").join(".git"),
        ] {
            let clean = clean_path(&expected);
            assert!(
                checked
                    .iter()
                    .any(|g| g == &format!("write_file({})", clean.display())),
                "missing gitlink grant for {}: {checked:?}",
                clean.display()
            );
        }

        // 2. Uninitialized clone: `sub/.git` does not exist yet, still named.
        let ctx_uninit = test_context(&uninit_clone, &extra_dirs, &home, &config_dir, &builtin_dir);
        let uninit = ProtectedWriteScope::resolve_sync(ctx_uninit).all_grants();
        assert!(
            uninit.iter().any(|g| {
                g == &format!(
                    "write_file({})",
                    clean_path(&uninit_clone.join("sub").join(".git")).display()
                )
            }),
            "missing uninitialized gitlink grant: {uninit:?}"
        );
    }

    #[test]
    fn global_home_agents_skills_and_gemini_config_are_both_protected() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let workspace = temp.path().join("ws");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&workspace).unwrap();
        let config_dir = home.join(".gemini").join("config");
        let builtin_dir = home
            .join(".gemini")
            .join("antigravity-synchord")
            .join("builtin");
        let home_skills = clean_path(&home.join(".agents").join("skills"));

        // Even before `~/.agents/skills` exists on disk, both global skill roots are named.
        let ctx = test_context(&workspace, &[], &home, &config_dir, &builtin_dir);
        let protected = ProtectedWriteScope::resolve_sync(ctx);
        assert!(
            protected.customization_paths().contains(&home_skills),
            "missing ~/.agents/skills path: {:?}",
            protected.customization_paths()
        );
        assert!(
            protected
                .customization_grants()
                .iter()
                .any(|g| g == &format!("write_file({})", home_skills.display())),
            "missing ~/.agents/skills grant: {:?}",
            protected.customization_grants()
        );
        assert!(
            protected
                .customization_grants()
                .iter()
                .any(|g| g == &format!("write_file({})", clean_path(&config_dir).display())),
            "missing ~/.gemini/config grant: {:?}",
            protected.customization_grants()
        );
    }
}
