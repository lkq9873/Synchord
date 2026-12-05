//! Codex stores executable policy in *.rules files. The app-server supplies
//! its configuration layers and their trust decisions. The installed CLI is
//! the policy evaluator and validates the staged bytes before any edit.

mod source;

use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use serde::Deserialize;
use synchord_protocol::{
    AgentKind, AgentPath, ChangePermissionRuleParams, CheckPermissionRulesParams,
    CodexPermissionRule, CodexPermissionRuleFile, PermissionBehavior, PermissionRuleCheck,
    PermissionRuleFile, PermissionRuleMatch, PermissionRuleScope, PermissionRules, RpcClient,
    RpcRequest, TrustedPermissionRuleCheck, native_path_identity,
};
use tokio::{process::Command, sync::Mutex, time::timeout};

use crate::{
    codex_project_trust::{self, ConfigLayerName, ConfigLayers, PENDING_RULES},
    process_tree,
};

const CALL_LIMIT: Duration = Duration::from_secs(12);
const DEFAULT_FILE: &str = "default.rules";
const MAX_FILE_BYTES: u64 = 1024 * 1024;
/// When a rewritten rule starts to hold. Measured with 0.171.0 (a real app-server against a loopback model, a user-scope forbidden
/// `touch` written at measured moments): a rule in place before the second
/// command of one turn was not honored by that command or by the next turn
/// of the same conversation; a conversation started after it, and the same
/// thread reopened after an agentd restart, refused the command.
const NOTE: &str = "Codex 0.171.0 reads these rules when a thread starts or resumes. A change does not hold in a conversation that is already open -- not for its next command and not for its next turn -- until that conversation is reopened.";
const STALE: &str = "This Codex rules file changed. Reload it before editing.";
const BAD_RULE: &str =
    "Enter one Codex prefix_rule(...) with the selected decision: allow, prompt, or forbidden.";
static EDIT: Mutex<()> = Mutex::const_new(());

struct Folder {
    path: PathBuf,
    scope: Option<PermissionRuleScope>,
    inactive: Option<String>,
    pending_trust: bool,
}

struct RuleFile {
    path: PathBuf,
    exists: bool,
    scope: Option<PermissionRuleScope>,
    inactive: Option<String>,
    pending_trust: bool,
}

async fn files(workspace: &AgentPath) -> Result<Vec<RuleFile>, String> {
    let root = Path::new(workspace.as_str());
    if !root.is_absolute() || !root.is_dir() {
        return Err("Choose an existing absolute workspace folder for Codex's rules.".into());
    }
    let hold = codex_project_trust::acquire().await?;
    let config = codex_project_trust::config_layers(&hold.host().rpc, workspace).await;
    hold.release().await;
    let config = config?;
    files_in(&folders(config, root))
}

fn folders(config: ConfigLayers, root: &Path) -> Vec<Folder> {
    // config/read returns layers from highest to lowest. Exec policy reads
    // them in the other order (including for host_executable declarations).
    let mut folders: Vec<_> = config
        .layers
        .into_iter()
        .rev()
        .filter_map(|layer| {
            let pending_trust = layer.pending_project().is_some();
            let (base, scope) = match layer.name {
                ConfigLayerName::User { file, .. } => {
                    (file.parent()?.to_owned(), Some(PermissionRuleScope::User))
                }
                ConfigLayerName::Project { dot_codex_folder } => {
                    (dot_codex_folder, Some(PermissionRuleScope::Project))
                }
                ConfigLayerName::System { file }
                | ConfigLayerName::LegacyManagedConfigTomlFromFile { file } => {
                    (file.parent()?.to_owned(), None)
                }
                ConfigLayerName::Other => return None,
            };
            Some(Folder {
                path: base.join("rules"),
                scope,
                inactive: layer.disabled_reason,
                pending_trust,
            })
        })
        .collect();
    let current = native_path_identity(root).join(".codex/rules");
    if !folders
        .iter()
        .any(|folder| native_path_identity(&folder.path) == current)
    {
        folders.push(Folder {
            path: current,
            scope: Some(PermissionRuleScope::Project),
            pending_trust: false,
            inactive: Some(
                "Codex will determine the trust of this project layer after it is created.".into(),
            ),
        });
    }
    folders
}

fn files_in(folders: &[Folder]) -> Result<Vec<RuleFile>, String> {
    let mut files = Vec::new();
    for folder in folders {
        let mut paths = Vec::new();
        match fs::read_dir(&folder.path) {
            Ok(entries) => {
                for entry in entries {
                    let entry = entry.map_err(|error| file_error(&folder.path, error))?;
                    let path = entry.path();
                    if path.extension().is_some_and(|ext| ext == "rules")
                        && entry
                            .file_type()
                            .map_err(|error| file_error(&path, error))?
                            .is_file()
                    {
                        paths.push((path, true));
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(file_error(&folder.path, error)),
        }
        let default = folder.path.join(DEFAULT_FILE);
        if folder.scope.is_some() && !paths.iter().any(|(path, _)| *path == default) {
            paths.push((default, false));
        }
        paths.sort();
        files.extend(paths.into_iter().map(|(path, exists)| RuleFile {
            path,
            exists,
            scope: folder.scope,
            inactive: folder.inactive.clone(),
            pending_trust: folder.pending_trust,
        }));
    }
    Ok(files)
}

fn file_error(path: &Path, error: io::Error) -> String {
    format!("Codex rules file {}: {error}", path.display())
}

fn read_source(path: &Path) -> Result<Option<String>, String> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => metadata,
        Ok(_) => return Err("Codex rules must be regular files.".into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(file_error(path, error)),
    };
    let too_large = "This Codex rules file is too large to edit.";
    if metadata.len() > MAX_FILE_BYTES {
        return Err(too_large.into());
    }
    let mut source = String::new();
    File::open(path)
        .and_then(|file| file.take(MAX_FILE_BYTES + 1).read_to_string(&mut source))
        .map_err(|error| file_error(path, error))?;
    if source.len() as u64 > MAX_FILE_BYTES {
        return Err(too_large.into());
    }
    Ok(Some(source))
}

fn revision(text: Option<&str>) -> String {
    if let Some(text) = text {
        use std::fmt::Write;
        let hash = ring::digest::digest(&ring::digest::SHA256, text.as_bytes());
        let mut encoded = String::with_capacity(64);
        for byte in hash.as_ref() {
            let _ = write!(encoded, "{byte:02x}");
        }
        encoded
    } else {
        "missing".into()
    }
}

fn editable_path(file: &RuleFile) -> Result<(), String> {
    let rules = file.path.parent().expect("a rules file has a folder");
    let config = rules.parent().expect("a rules folder has a config folder");
    let parents = if file.scope == Some(PermissionRuleScope::Project) {
        &[rules, config][..]
    } else {
        &[rules][..]
    };
    for path in parents {
        match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => return Err("Codex rules cannot be edited through a linked or non-directory project or rules folder.".into()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(file_error(path, error)),
        }
    }
    Ok(())
}

fn wire_path(path: &Path) -> Result<AgentPath, String> {
    AgentPath::new(path.to_string_lossy().into_owned()).map_err(|error| error.to_string())
}

/// The rules files Codex fails to load, each with its error: Codex then
/// applies no rule of any file it loads (0.171.0, `load_exec_policy_with_warning`:
/// one file's parse error replaces the whole policy with an empty one, so a
/// forbidden command runs). `codex execpolicy check` stops at the first file
/// that fails and names it -- "failed to parse policy at <path>" -- so the
/// check runs again without it until the rest load. Empty when they load,
/// or when the check could not say.
async fn load_failures(files: &[RuleFile]) -> Vec<(PathBuf, String)> {
    let validation = ["synchord-rules-validation".to_owned()];
    let mut paths: Vec<&Path> = active_files(files).collect();
    let mut failures = Vec::new();
    while !paths.is_empty() {
        let Err(message) = evaluate(&paths, &validation).await else {
            break;
        };
        // Not run, or not in time: nothing is known about the files.
        let Some(error) = load_error(&message) else {
            break;
        };
        let mut failed = failed_file(&message, &paths).map(|at| (at, error));
        if failed.is_none() {
            // Named in a form other than the one given: each file alone.
            for (at, path) in paths.iter().enumerate() {
                if let Err(message) = evaluate(&[*path], &validation).await
                    && let Some(error) = load_error(&message)
                {
                    failed = Some((at, error));
                    break;
                }
            }
        }
        let Some((at, error)) = failed else {
            break;
        };
        failures.push((paths.remove(at).to_owned(), error));
    }
    failures
}

const LOAD_FAILED: &str = "failed to parse policy at ";

/// Codex's error from a failed `codex execpolicy check`, from the line that
/// says which file failed on.
fn load_error(message: &str) -> Option<String> {
    let start = message.find(LOAD_FAILED)?;
    Some(message[start..].trim().chars().take(2000).collect())
}

/// Which of `paths` a failed `codex execpolicy check` names.
fn failed_file(message: &str, paths: &[&Path]) -> Option<usize> {
    let start = message.find(LOAD_FAILED)?;
    let named = message[start + LOAD_FAILED.len()..]
        .lines()
        .next()?
        .trim_end();
    paths
        .iter()
        .position(|path| path.as_os_str() == std::ffi::OsStr::new(named))
}

/// Why Codex applies no rule of a file that loads: the files that fail.
fn not_applied(failures: &[(PathBuf, String)]) -> Option<String> {
    let (first, _) = failures.first()?;
    let first = first.display();
    let failing = match failures.len() {
        1 => format!("{first} fails"),
        2 => format!("{first} and one other rules file fail"),
        n => format!("{first} and {} other rules files fail", n - 1),
    };
    Some(format!(
        "Codex applies no rule of any rules file right now: {failing} to load, and Codex then drops them all."
    ))
}

fn describe(
    workspace: &AgentPath,
    files: &[RuleFile],
    failures: &[(PathBuf, String)],
) -> Result<PermissionRules, String> {
    let not_applied = not_applied(failures);
    let mut result = Vec::new();
    for file in files {
        let Some(scope) = file.scope else { continue };
        let mut wire = PermissionRuleFile {
            scope,
            path: wire_path(&file.path)?,
            exists: file.exists,
            allow: Vec::new(),
            ask: Vec::new(),
            deny: Vec::new(),
            dropped_rules: Vec::new(),
            additional_directories: Vec::new(),
            unreadable: None,
            ignored_by_git: None,
            codex: None,
            rules: None,
            applied: None,
        };
        match editable_path(file).and_then(|()| read_source(&file.path)) {
            Ok(source) => {
                wire.exists = source.is_some();
                let text = source.as_deref().unwrap_or_default();
                let rules = source::rules(text)
                    .into_iter()
                    .map(|rule| {
                        let statement = text[rule.span].to_owned();
                        if let Some(behavior) = rule.behavior {
                            let list = match behavior {
                                PermissionBehavior::Allow => &mut wire.allow,
                                PermissionBehavior::Ask => &mut wire.ask,
                                PermissionBehavior::Deny => &mut wire.deny,
                            };
                            list.push(statement.clone());
                        }
                        CodexPermissionRule {
                            line: rule.line,
                            rule: statement,
                            behavior: rule.behavior,
                        }
                    })
                    .collect();
                let loaded = file.exists && file.inactive.is_none();
                wire.codex = Some(CodexPermissionRuleFile {
                    revision: revision(source.as_deref()),
                    rules,
                    inactive_reason: if file.pending_trust {
                        None
                    } else {
                        file.inactive.clone()
                    },
                    pending_trust_reason: file.pending_trust.then(|| PENDING_RULES.to_owned()),
                    load_error: failures
                        .iter()
                        .find(|(path, _)| *path == file.path)
                        .map(|(_, error)| error.clone()),
                    not_applied_reason: not_applied.clone().filter(|_| loaded),
                });
            }
            Err(message) => wire.unreadable = Some(message),
        }
        result.push(wire);
    }
    Ok(PermissionRules {
        agent: AgentKind::Codex,
        workspace_path: workspace.clone(),
        files: result,
        note: Some(NOTE.to_owned()),
    })
}

pub(crate) async fn read(workspace: &AgentPath) -> Result<PermissionRules, String> {
    let files = files(workspace).await?;
    let failures = load_failures(&files).await;
    describe(workspace, &files, &failures)
}

fn active_files(files: &[RuleFile]) -> impl Iterator<Item = &Path> {
    files
        .iter()
        .filter(|file| file.exists && file.inactive.is_none())
        .map(|file| file.path.as_path())
}

pub(crate) async fn change(params: ChangePermissionRuleParams) -> Result<PermissionRules, String> {
    let edit = params
        .codex
        .ok_or("Select the Codex rules file and its current revision before editing.")?;
    let _guard = EDIT.lock().await;
    let current_files = files(&params.workspace_path).await?;
    let file = current_files
        .iter()
        .find(|file| {
            file.scope == Some(params.scope) && file.path == Path::new(edit.file_path.as_str())
        })
        .ok_or("Select a Codex .rules file in this workspace's User or Project layers.")?;
    editable_path(file)?;
    let before = read_source(&file.path)?;
    if revision(before.as_deref()) != edit.revision {
        return Err(STALE.into());
    }
    let text = before.as_deref().unwrap_or_default();
    let existing = edit
        .line
        .map(|line| {
            source::rules(text)
                .into_iter()
                .find(|rule| rule.line == line)
                .ok_or(STALE)
        })
        .transpose()?;
    let added = if params.remove {
        if existing.is_none() {
            return Err("Select a Codex rule to remove.".into());
        }
        ""
    } else {
        let text = params.rule.trim();
        let rules = source::rules(text);
        if !matches!(rules.as_slice(), [rule] if rule.span == (0..text.len()) && rule.behavior == Some(params.behavior))
        {
            return Err(BAD_RULE.into());
        }
        text
    };
    let after = source::edit(text, existing, added);
    if after.len() as u64 > MAX_FILE_BYTES {
        return Err("This Codex rules file is too large to edit.".into());
    }
    if after != text {
        validate(&current_files, file, &after).await?;
        editable_path(file)?;
        if read_source(&file.path)? != before {
            return Err(STALE.into());
        }
        let written = if before.is_some() {
            crate::claude_settings::replace_file(&file.path, after.as_bytes())
        } else {
            fs::create_dir_all(file.path.parent().expect("rules folder"))
                .and_then(|()| crate::atomic_file::write_new(&file.path, after.as_bytes()))
        };
        written.map_err(|error| file_error(&file.path, error))?;
        if read_source(&file.path)?.as_deref() != Some(after.as_str()) {
            return Err(
                "Reading the Codex rules file back did not match the requested edit.".into(),
            );
        }
    }
    read(&params.workspace_path).await
}

struct StagedFile(PathBuf);

impl Drop for StagedFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

async fn validate(files: &[RuleFile], file: &RuleFile, text: &str) -> Result<(), String> {
    let stage =
        StagedFile(std::env::temp_dir().join(format!("synchord-{}.rules", uuid::Uuid::new_v4())));
    crate::atomic_file::write_new(&stage.0, text.as_bytes())
        .map_err(|error| file_error(&stage.0, error))?;
    let mut replaced = false;
    let mut paths: Vec<_> = files
        .iter()
        .filter_map(|item| {
            if item.path == file.path && item.scope == file.scope {
                replaced = true;
                Some(stage.0.as_path())
            } else if item.exists && item.inactive.is_none() {
                Some(item.path.as_path())
            } else {
                None
            }
        })
        .collect();
    if !replaced {
        paths.push(&stage.0);
    }
    evaluate(&paths, &["synchord-rules-validation".into()])
        .await
        .map_err(|message| {
            message.replace(
                stage.0.to_string_lossy().as_ref(),
                file.path.to_string_lossy().as_ref(),
            )
        })?;
    Ok(())
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Evaluation {
    decision: Option<Decision>,
    matched_rules: Vec<NativeMatch>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum NativeMatch {
    PrefixRuleMatch {
        #[serde(rename = "matchedPrefix")]
        matched_prefix: Vec<String>,
        decision: Decision,
        #[serde(rename = "resolvedProgram")]
        resolved_program: Option<String>,
        justification: Option<String>,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Decision {
    Allow,
    Prompt,
    Forbidden,
}

impl From<Decision> for PermissionBehavior {
    fn from(decision: Decision) -> Self {
        match decision {
            Decision::Allow => Self::Allow,
            Decision::Prompt => Self::Ask,
            Decision::Forbidden => Self::Deny,
        }
    }
}

async fn evaluate(paths: &[&Path], args: &[String]) -> Result<Evaluation, String> {
    if paths.is_empty() {
        return Ok(Evaluation::default());
    }
    let launch = crate::agent_registry::launch_for(AgentKind::Codex);
    let mut command = Command::new(launch.command);
    command.args(["execpolicy", "check", "--resolve-host-executables"]);
    for path in paths {
        command.arg("--rules").arg(path);
    }
    command
        .arg("--")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = timeout(CALL_LIMIT, process_tree::output(&mut command))
        .await
        .map_err(|_| "Codex execpolicy check took too long.")?
        .map_err(|error| format!("Could not run Codex execpolicy check: {error}"))?;
    if !output.status.success() {
        let details: String = String::from_utf8_lossy(&output.stderr)
            .trim()
            .chars()
            .take(4000)
            .collect();
        return Err(format!("Codex execpolicy check failed: {details}"));
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|_| "Codex execpolicy check returned an unexpected result.".into())
}

async fn check(params: CheckPermissionRulesParams) -> Result<PermissionRuleCheck, String> {
    if params.agent != AgentKind::Codex {
        return Err("Command rule previews are available for Codex.".into());
    }
    if params
        .command
        .first()
        .is_none_or(|program| program.trim().is_empty())
        || params.command.iter().any(|arg| arg.contains('\0'))
    {
        return Err("Enter a program and its arguments to check against Codex's rules.".into());
    }
    let files = files(&params.workspace_path).await?;
    let paths: Vec<_> = active_files(&files).collect();
    let evaluation = evaluate(&paths, &params.command).await?;
    let if_trusted = if files.iter().any(|file| file.pending_trust) {
        let paths: Vec<_> = files
            .iter()
            .filter(|file| file.exists && (file.inactive.is_none() || file.pending_trust))
            .map(|file| file.path.as_path())
            .collect();
        let (trusted, error) = match evaluate(&paths, &params.command).await {
            Ok(evaluation) => (evaluation, None),
            Err(error) => (Evaluation::default(), Some(error)),
        };
        let (behavior, matched_rules) = trusted.into_result();
        Some(TrustedPermissionRuleCheck {
            files: paths.into_iter().map(wire_path).collect::<Result<_, _>>()?,
            behavior,
            matched_rules,
            error,
        })
    } else {
        None
    };
    let (behavior, matched_rules) = evaluation.into_result();
    Ok(PermissionRuleCheck {
        files: paths.into_iter().map(wire_path).collect::<Result<_, _>>()?,
        behavior,
        matched_rules,
        if_trusted,
    })
}

impl Evaluation {
    fn into_result(self) -> (Option<PermissionBehavior>, Vec<PermissionRuleMatch>) {
        let matches = self
            .matched_rules
            .into_iter()
            .map(|rule| {
                let NativeMatch::PrefixRuleMatch {
                    matched_prefix,
                    decision,
                    resolved_program,
                    justification,
                } = rule;
                PermissionRuleMatch {
                    matched_prefix,
                    behavior: decision.into(),
                    resolved_program,
                    justification,
                }
            })
            .collect();
        (self.decision.map(Into::into), matches)
    }
}

pub(crate) async fn handle_check(
    client: &RpcClient,
    request: RpcRequest,
) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    let result = match serde_json::from_value::<CheckPermissionRulesParams>(request.params) {
        Ok(params) => check(params).await,
        Err(error) => Err(format!("invalid params: {error}")),
    };
    match result {
        Ok(result) => {
            client
                .respond_success(request.id, serde_json::to_value(result)?)
                .await?
        }
        Err(message) => client.respond_error(request.id, -32602, message).await?,
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule_file(path: PathBuf, inactive: Option<&str>) -> RuleFile {
        RuleFile {
            exists: path.exists(),
            path,
            scope: Some(PermissionRuleScope::User),
            inactive: inactive.map(str::to_owned),
            pending_trust: false,
        }
    }

    #[test]
    fn the_file_codex_fails_to_load_is_the_one_it_names() {
        let good = Path::new("/home/me/.codex/rules/default.rules");
        let bad = Path::new("/home/me/.codex/rules/default.rules.d.rules");
        let message = format!(
            "Codex execpolicy check failed: Error: failed to parse policy at {}\n\nCaused by:\n    starlark error: error: Parse error",
            bad.display()
        );
        assert_eq!(failed_file(&message, &[good, bad]), Some(1));
        assert_eq!(failed_file(&message, &[good]), None);
        assert!(load_error(&message).unwrap().starts_with(
            "failed to parse policy at /home/me/.codex/rules/default.rules.d.rules\n"
        ));
        // The check not run, or not in time: nothing said about the files.
        assert_eq!(load_error("Codex execpolicy check took too long."), None);
    }

    #[test]
    fn every_file_codex_loads_says_none_of_its_rules_hold_while_one_fails() {
        let folder = tempfile::tempdir().unwrap();
        let good = folder.path().join("default.rules");
        let bad = folder.path().join("broken.rules");
        let off = folder.path().join("off.rules");
        fs::write(
            &good,
            "prefix_rule(pattern=['touch'], decision='forbidden')\n",
        )
        .unwrap();
        fs::write(&bad, "prefix_rule(pattern=['ls']\n").unwrap();
        fs::write(&off, "prefix_rule(pattern=['rm'], decision='forbidden')\n").unwrap();
        let files = [
            rule_file(good.clone(), None),
            rule_file(bad.clone(), None),
            rule_file(off.clone(), Some("This project is not trusted.")),
        ];
        let workspace = AgentPath::new(folder.path().to_string_lossy().into_owned()).unwrap();
        let failures = [(bad.clone(), "failed to parse policy at …".to_owned())];
        let listing = describe(&workspace, &files, &failures).unwrap();
        let codex = |path: &Path| {
            listing
                .files
                .iter()
                .find(|file| Path::new(file.path.as_str()) == path)
                .and_then(|file| file.codex.clone())
                .unwrap()
        };
        let reason = codex(&good).not_applied_reason.unwrap();
        assert!(
            reason.contains(&format!("{} fails to load", bad.display())),
            "{reason}"
        );
        assert_eq!(codex(&good).load_error, None);
        assert_eq!(
            codex(&bad).load_error.as_deref(),
            Some("failed to parse policy at …")
        );
        assert!(codex(&bad).not_applied_reason.is_some());
        // A layer that is not in force says so already, and only that.
        assert_eq!(codex(&off).not_applied_reason, None);
        // They load: nothing more is said.
        let listing = describe(&workspace, &files, &[]).unwrap();
        assert!(listing.files.iter().all(|file| {
            file.codex.as_ref().is_some_and(|codex| {
                codex.not_applied_reason.is_none() && codex.load_error.is_none()
            })
        }));
        let three = not_applied(&[
            (bad.clone(), String::new()),
            (good, String::new()),
            (off, String::new()),
        ])
        .unwrap();
        assert!(
            three.contains(&format!(
                "{} and 2 other rules files fail to load",
                bad.display()
            )),
            "{three}"
        );
    }

    #[test]
    fn the_rules_list_says_when_a_change_takes_effect() {
        // A folder of this machine's own spelling: `/tmp` is not absolute on Windows.
        let folder = tempfile::tempdir().unwrap();
        let workspace = AgentPath::new(folder.path().to_string_lossy().into_owned()).unwrap();
        let rules = describe(&workspace, &[], &[]).unwrap();
        assert_eq!(rules.note.as_deref(), Some(NOTE));
    }
}
