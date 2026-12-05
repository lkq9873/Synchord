//! Synchord's own git. Every git process agentd starts is built here, so
//! none of them runs a program that a repository's own configuration
//! names, as far as git lets a command line say so (what it cannot keep is
//! listed at the end).
//!
//! A model that may write a repository's `.git/config` can name a program
//! there, and git runs it the next time Synchord reads the changes -- the
//! desktop asks for them every few seconds -- outside any sandbox and
//! without any approval. So, for every git agentd runs:
//!
//! - `core.fsmonitor` is off and `core.hooksPath` is a folder of agentd's
//!   own, whichever configuration set them. Synchord's reads need no monitor
//!   to be right, and the hooks are the repository's rules for its person's
//!   own commits, not for what Synchord does (creating a worktree, merging a
//!   member back, committing from the changes panel). Agentd's folder holds
//!   one hook: a push still hands its Git LFS objects to `git lfs pre-push`,
//!   when Git LFS is set up in the system or global configuration. The
//!   person may choose otherwise ([`super::repository_hooks`]): then the
//!   commands with which Synchord changes the repository at their word
//!   ([`persons_action`]) keep the repository's own hooks, and a hook may
//!   take up to [`HOOKS_TIMEOUT`].
//! - Git's automatic maintenance is off (`gc.auto=0`,
//!   `maintenance.auto=false`): a commit, merge or fetch would otherwise
//!   start a `gc` whose `prune` runs each `gc.recentObjectsHook`, a list
//!   that no later value empties. Housekeeping the person's repository is
//!   the person's own git's to do.
//! - A setting that names a program -- a filter's clean, smudge or process
//!   command, a merge driver, a diff driver, the ssh command, a credential
//!   helper, a signing program, ... ([`restore`]) -- counts only from the
//!   system and global configuration. Defined in the repository's own
//!   (`.git/config`, `config.worktree` and the files they include), it is
//!   set back to what those say, or to git's own default. A filter
//!   installed globally, as `git lfs install` installs Git LFS's, keeps
//!   working: a repository that keeps files in Git LFS tells whether one
//!   changed by its clean filter, and without it every such file reads as
//!   modified (measured on Git 2.53 with a global filter in LFS's place).
//! - Three such settings keep the first value git reads, so the command
//!   line cannot set them back ([`Guards`]): `remote.<name>.uploadpack`
//!   and `remote.<name>.receivepack`, which a fetch or push from a local
//!   path runs here, and `core.gitProxy`. When the repository's own
//!   configuration names one, a push is given `--receive-pack` and a fetch
//!   `--upload-pack`; for the upload-pack, no command fetches a missing
//!   object by itself and none but these uses the `file` transport, and for
//!   the proxy no command uses `git://`.
//! - A partial clone fetches a missing object by itself, with the
//!   repository's settings. The commands that read no settings
//!   ([`reads_settings`]: refs and commits, which a partial clone has)
//!   fetch none (`GIT_NO_LAZY_FETCH`, Git 2.45 on) and may use no
//!   transport (`protocol.allow=never`, which older git honours too). The
//!   others may, with the programs set back as for Synchord's own fetch.
//! - Diffs are read with `--no-ext-diff --no-textconv`: Synchord parses
//!   them, and a converted or external diff is no patch.
//! - `ext::` remotes stay refused, and an editor git would open is `:`.
//! - A submodule's own configuration counts as the repository's: git reads
//!   it when it looks inside one (a status, a diff, a checkout that
//!   recurses) and passes this command line on to it, so its programs are
//!   set back too, and the three that keep the first value count as the
//!   repository's. That costs one `git ls-files` per command that reads
//!   the settings, and a `git config` and a `git ls-files` per checked-out
//!   submodule ([`submodule_settings`]).
//! - A submodule's git directory is named by a one-line `.git` file in the
//!   work tree, which a model that may write files there may point at a
//!   folder of its own. Where the index has a submodule, no command
//!   fetches a missing object by itself, and those that look inside one
//!   use no transport ([`Fetching::reaching`]; a partial clone's own
//!   checkouts still fetch). A checked-out submodule whose git directory
//!   is not where git keeps it (`modules/` in the superproject's) is not
//!   looked inside nor recursed into: the changes panel shows its commit
//!   moving, not its files changing.
//! - A push to a folder on this machine starts the receive-pack there with
//!   these settings and that repository's programs set back
//!   ([`local_receive_pack`]): git does not pass them on by itself, and
//!   that repository's hooks would run.
//!
//! What this does not cover: a program named in the person's global or
//! system configuration (`~/.gitconfig`) still runs -- that is where
//! `git lfs install` puts its filter, so a model that may write that file
//! is kept from it by the Agent's own limits, not here; a remote helper
//! the repository picks (`remote.<name>.vcs`, a `<helper>::` address)
//! among those installed as `git-remote-<helper>`.

use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::Stdio,
    sync::Mutex,
    time::Duration,
};

use tokio::process::Command;

/// How long reading the settings may take, at most; a caller with a
/// shorter limit of its own passes that one.
pub(crate) const SETTINGS_TIMEOUT: Duration = Duration::from_secs(10);

/// The git agentd runs: `SYNCHORD_GIT_PATH`, or `git` on the path.
pub(crate) fn program() -> OsString {
    std::env::var_os("SYNCHORD_GIT_PATH").unwrap_or_else(|| OsString::from("git"))
}

/// Git in `cwd` with `args` (its own options first, then the command), as
/// Synchord runs it. The caller adds its environment and pipes and runs it.
pub(crate) async fn command(cwd: &Path, args: &[&str]) -> Result<Command, String> {
    command_with(program(), cwd, args, SETTINGS_TIMEOUT, &[]).await
}

/// [`command`] with `program`, reading the settings within `limit`, and
/// with `env` set for both the reading and the command.
pub(crate) async fn command_with(
    program: OsString,
    cwd: &Path,
    args: &[&str],
    limit: Duration,
    env: &[(&str, &OsStr)],
) -> Result<Command, String> {
    command_hooked(program, cwd, args, limit, env, runs_repository_hooks(args)).await
}

/// [`command_with`], with the repository's own hooks when
/// `repository_hooks` and agentd's folder of them otherwise.
async fn command_hooked(
    program: OsString,
    cwd: &Path,
    args: &[&str],
    limit: Duration,
    env: &[(&str, &OsStr)],
    repository_hooks: bool,
) -> Result<Command, String> {
    let base = base_settings(repository_hooks)?;
    let (restored, fetching) = if reads_settings(args) {
        let restored = restored_settings(&program, cwd, &base, limit, env).await?;
        let fetching = Fetching::reaching(subcommand(args), &restored);
        (restored.settings, fetching)
    } else {
        (Vec::new(), Fetching::none())
    };
    // A push to a folder on this machine starts the receive-pack there,
    // which reads that repository's own configuration and runs its hooks:
    // Synchord's settings do not reach it by themselves.
    let far = if subcommand(args) == Some("push") {
        local_receive_pack(&program, cwd, args, &base, limit, env).await?
    } else {
        None
    };
    let mut command = Command::new(&program);
    command.current_dir(cwd).arg("--no-pager");
    let mut indirect = 0;
    for (key, value) in base.iter().chain(&restored).chain(&fetching.settings) {
        push_setting(&mut command, key, value.as_deref(), &mut indirect);
    }
    let far_option;
    let mut options: Vec<&str> = fetching.options.clone();
    if let Some(far) = far {
        options.retain(|option| !option.starts_with("--receive-pack="));
        far_option = format!("--receive-pack={}", far.command);
        options.push(&far_option);
        command.envs(far.env);
    }
    command.args(with_options(args, &options));
    if !fetching.lazy {
        command.env("GIT_NO_LAZY_FETCH", "1");
    }
    for (key, value) in env {
        command.env(key, value);
    }
    command
        .env("GIT_EDITOR", ":")
        .env("GIT_SEQUENCE_EDITOR", ":")
        .env_remove("GIT_EXTERNAL_DIFF")
        .kill_on_drop(true);
    Ok(command)
}

/// The same settings for a program that runs git itself (`gh`), as the
/// environment git reads them from (`GIT_CONFIG_COUNT`), which passes on to
/// every git it starts.
pub(crate) async fn environment(cwd: &Path) -> Result<Vec<(String, OsString)>, String> {
    let program = program();
    let base = base_settings(false)?;
    let restored = restored_settings(&program, cwd, &base, SETTINGS_TIMEOUT, &[]).await?;
    // The git a program runs for itself here reads; it fetches nothing.
    let fetching = Fetching::reaching(None, &restored);
    let first = std::env::var("GIT_CONFIG_COUNT")
        .ok()
        .and_then(|count| count.trim().parse::<usize>().ok())
        .unwrap_or(0);
    let mut variables = Vec::new();
    let mut index = first;
    for (key, value) in base
        .iter()
        .chain(&restored.settings)
        .chain(&fetching.settings)
    {
        variables.push((format!("GIT_CONFIG_KEY_{index}"), OsString::from(key)));
        // A setting without a value is true; the environment has no way to
        // leave the value out.
        let value = value.clone().unwrap_or_else(|| "true".to_owned());
        variables.push((format!("GIT_CONFIG_VALUE_{index}"), OsString::from(value)));
        index += 1;
    }
    variables.push(("GIT_CONFIG_COUNT".to_owned(), index.to_string().into()));
    variables.push(("GIT_EDITOR".to_owned(), ":".into()));
    variables.push(("GIT_SEQUENCE_EDITOR".to_owned(), ":".into()));
    variables.push(("GIT_NO_LAZY_FETCH".to_owned(), "1".into()));
    Ok(variables)
}

type Setting = (String, Option<String>);

fn push_setting(command: &mut Command, key: &str, value: Option<&str>, indirect: &mut usize) {
    match value {
        // `-c` splits at the first `=`; a key with one in its middle part
        // (a filter named `a=b`) goes by the environment instead.
        Some(value) if key.contains('=') => {
            let variable = format!("SYNCHORD_GIT_SETTING_{indirect}");
            *indirect += 1;
            command
                .arg(format!("--config-env={key}={variable}"))
                .env(variable, value);
        }
        Some(value) => {
            command.arg("-c").arg(format!("{key}={value}"));
        }
        None => {
            command.arg("-c").arg(key);
        }
    }
}

fn base_settings(repository_hooks: bool) -> Result<Vec<Setting>, String> {
    let mut settings = vec![("core.fsmonitor".to_owned(), Some("false".to_owned()))];
    if !repository_hooks {
        let hooks = hooks_folder()?;
        let hooks = hooks.to_string_lossy();
        // Git for Windows reads either separator; one kind avoids a doubt
        // about escapes in a value given with -c.
        #[cfg(windows)]
        let hooks = hooks.replace('\\', "/");
        settings.push(("core.hooksPath".to_owned(), Some(hooks.to_string())));
    }
    settings.extend([
        ("protocol.ext.allow".to_owned(), Some("never".to_owned())),
        ("gc.auto".to_owned(), Some("0".to_owned())),
        ("maintenance.auto".to_owned(), Some("false".to_owned())),
    ]);
    Ok(settings)
}

/// The commands with which Synchord changes a repository at the person's
/// word: a commit or a branch switch from the changes panel, a push, a
/// worktree made for a conversation or a team member, a member merged back.
/// Reads and Synchord's own bookkeeping (its refs, snapshots and fetches)
/// are none of them.
fn persons_action(args: &[&str]) -> bool {
    match subcommand_index(args) {
        Some(index) => match args[index] {
            "commit" | "merge" | "push" | "switch" => true,
            "worktree" => args.get(index + 1) == Some(&"add"),
            _ => false,
        },
        None => false,
    }
}

/// Whether `args` run the repository's own hooks: the person chose so, and
/// the command is one of theirs.
fn runs_repository_hooks(args: &[&str]) -> bool {
    persons_action(args) && super::repository_hooks::on()
}

/// How long a command that runs the repository's hooks may take: a hook may
/// lint or test (husky's pre-commit), where Synchord's own git takes
/// seconds.
pub(crate) const HOOKS_TIMEOUT: Duration = Duration::from_secs(300);

/// `normal`, or [`HOOKS_TIMEOUT`] for a command that runs the repository's
/// hooks.
pub(crate) fn limit(args: &[&str], normal: Duration) -> Duration {
    if runs_repository_hooks(args) {
        normal.max(HOOKS_TIMEOUT)
    } else {
        normal
    }
}

/// The command git is given: the first argument that is neither an option
/// of git's own nor the value of one.
fn subcommand_index(args: &[&str]) -> Option<usize> {
    let mut index = 0;
    while index < args.len() {
        let arg = args[index];
        match arg {
            "-c" | "-C" | "--git-dir" | "--work-tree" | "--namespace" | "--exec-path"
            | "--config-env" | "--super-prefix" => index += 2,
            _ if arg.starts_with('-') => index += 1,
            _ => return Some(index),
        }
    }
    None
}

fn subcommand<'a>(args: &[&'a str]) -> Option<&'a str> {
    subcommand_index(args).map(|index| args[index])
}

/// Commands that read no file through a filter, merge nothing, diff
/// nothing, reach no remote and need no object but refs and commits, which
/// a partial clone has; everything else -- and anything not known here --
/// reads the settings first. These run without any transport, so a
/// missing object stays missing rather than fetched with the repository's
/// programs.
fn reads_settings(args: &[&str]) -> bool {
    !matches!(
        subcommand(args),
        Some(
            "rev-parse"
                | "symbolic-ref"
                | "config"
                | "for-each-ref"
                | "show-ref"
                | "update-ref"
                | "merge-base"
                | "rev-list"
                | "check-ignore"
                | "check-attr"
                | "var"
                | "version"
                | "init"
                | "write-tree"
                | "mktree"
                | "name-rev"
                | "count-objects"
        )
    )
}

/// `args` with `options` and, for a diff, `--no-ext-diff --no-textconv`
/// right after the command's name.
fn with_options<'a>(args: &[&'a str], options: &[&'a str]) -> Vec<&'a str> {
    let mut out = args.to_vec();
    if let Some(index) = subcommand_index(args) {
        let mut added = options.to_vec();
        if matches!(
            args[index],
            "diff" | "diff-files" | "diff-index" | "diff-tree" | "log" | "show" | "whatchanged"
        ) {
            added.extend(["--no-ext-diff", "--no-textconv"]);
        }
        out.splice(index + 1..index + 1, added);
    }
    out
}

/// The repository's own settings that name a program and keep the first
/// value git reads, so that a later `-c` cannot set them back: the
/// system's and the person's, read before it, still win; the repository's
/// counts when they name none (measured on Git 2.53: "more than one
/// uploadpack given, using the first").
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Guards {
    /// `remote.<name>.uploadpack`, which a fetch from a local path runs here.
    upload_pack: bool,
    /// `remote.<name>.receivepack`, which a push to a local path runs here.
    receive_pack: bool,
    /// `core.gitProxy`: the first value whose domain matches.
    git_proxy: bool,
}

impl Guards {
    fn of(entries: &[Entry]) -> Self {
        let mut guards = Self::default();
        for entry in entries.iter().filter(|entry| !trusted(&entry.scope)) {
            // Only these are read before the repository's; the command
            // line comes after it and does not count here.
            let trusted_too = || {
                entries.iter().any(|other| {
                    matches!(other.scope.as_str(), "system" | "global") && other.key == entry.key
                })
            };
            match setting_parts(&entry.key) {
                Some(("remote", Some(_), "uploadpack")) if !trusted_too() => {
                    guards.upload_pack = true;
                }
                Some(("remote", Some(_), "receivepack")) if !trusted_too() => {
                    guards.receive_pack = true;
                }
                Some(("core", None, "gitproxy")) => guards.git_proxy = true,
                _ => {}
            }
        }
        guards
    }
}

/// What a command may reach to fetch or push.
struct Fetching {
    /// Settings that refuse a transport.
    settings: Vec<Setting>,
    /// Options for the command itself, given right after its name.
    options: Vec<&'static str>,
    /// Whether git may fetch a missing object by itself.
    lazy: bool,
}

impl Fetching {
    /// A command that reads no settings: no transport at all. Each name is
    /// set as well as the default, which a repository's own
    /// `protocol.<name>.allow` would otherwise outrank.
    fn none() -> Self {
        let settings = [
            "protocol.allow",
            "protocol.file.allow",
            "protocol.git.allow",
            "protocol.ssh.allow",
            "protocol.http.allow",
            "protocol.https.allow",
            "protocol.ext.allow",
        ]
        .into_iter()
        .map(|key| (key.to_owned(), Some("never".to_owned())))
        .collect();
        Self {
            settings,
            options: Vec::new(),
            lazy: false,
        }
    }

    /// A command whose settings were read, run as `command`.
    fn guarded(command: Option<&str>, guards: &Guards) -> Self {
        let mut fetching = Self {
            settings: Vec::new(),
            options: Vec::new(),
            lazy: !guards.upload_pack,
        };
        if guards.upload_pack {
            match command {
                Some("fetch" | "pull" | "ls-remote") => {
                    fetching.options.push("--upload-pack=git-upload-pack");
                }
                // A push runs no upload-pack; it still fetches nothing.
                Some("push") => {}
                _ => fetching
                    .settings
                    .push(("protocol.file.allow".to_owned(), Some("never".to_owned()))),
            }
        }
        if guards.receive_pack && command == Some("push") {
            fetching.options.push("--receive-pack=git-receive-pack");
        }
        if guards.git_proxy {
            fetching
                .settings
                .push(("protocol.git.allow".to_owned(), Some("never".to_owned())));
        }
        fetching
    }

    /// [`Fetching::guarded`] for a command in a work tree whose settings
    /// were read, submodules counted: a submodule's git directory is
    /// another repository's configuration and objects, which a model that
    /// may write the work tree may have written (its one-line `.git` file
    /// names any folder), and a git that looks inside one fetches an
    /// object missing there by itself with that repository's remote
    /// (measured on Git 2.53: a status ran the upload-pack a submodule's
    /// plain-file git directory named). `GIT_NO_LAZY_FETCH` passes on to
    /// the git that looks inside, so no command where submodules are
    /// fetches a missing object -- unless the work tree is a partial
    /// clone itself, whose commands that check out or read old files need
    /// what it fetches: there only the ones that look inside submodules
    /// fetch none. Those use no transport either, which keeps a git older
    /// than 2.45, which knows no `GIT_NO_LAZY_FETCH`, from fetching.
    fn reaching(command: Option<&str>, restored: &Restored) -> Self {
        let mut fetching = Self::guarded(command, &restored.guards);
        if restored.submodules.any {
            if looks_inside_submodules(command) {
                fetching.settings.extend(Self::none().settings);
                fetching.lazy = false;
            } else if !restored.submodules.partial {
                fetching.lazy = false;
            }
        }
        if restored.submodules.unvetted
            && matches!(
                command,
                Some("status" | "diff" | "diff-files" | "diff-index")
            )
        {
            // The command's own option outranks a submodule's `ignore`
            // in `.gitmodules`, which `diff.ignoreSubmodules` does not
            // (measured on Git 2.53).
            fetching.options.push("--ignore-submodules=dirty");
        }
        fetching
    }
}

/// The commands that look inside a checked-out submodule without being
/// asked to recurse -- they tell whether its files changed by running a
/// git there -- and need no transport of their own.
fn looks_inside_submodules(command: Option<&str>) -> bool {
    matches!(
        command,
        Some("status" | "diff" | "diff-files" | "diff-index" | "stash" | "describe")
    )
}

/// A key as `git config -l` prints it: section, middle part, name.
fn setting_parts(key: &str) -> Option<(&str, Option<&str>, &str)> {
    let (section, rest) = key.split_once('.')?;
    Some(match rest.rsplit_once('.') {
        Some((subsection, name)) => (section, Some(subsection), name),
        None => (section, None, rest),
    })
}

/// What a program-naming setting goes back to when only the repository's
/// own configuration defines it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Restore {
    /// No program: git runs none (a filter, a driver, a helper).
    Empty,
    /// Git's own default program.
    Default(&'static str),
    /// A credential helper: the list starts again from the trusted ones.
    CredentialHelper,
}

/// Whether `key` (as `git config -l` prints it: section and name in lower
/// case, the middle part as written) names a program, and what it goes
/// back to.
fn restore(key: &str) -> Option<Restore> {
    use Restore::{CredentialHelper, Default, Empty};
    Some(match setting_parts(key)? {
        ("core", None, "sshcommand") => Default("ssh"),
        ("core", None, "askpass" | "alternaterefscommand") => Empty,
        ("credential", _, "helper") => CredentialHelper,
        ("gpg", None, "program") | ("gpg", Some("openpgp"), "program") => Default("gpg"),
        ("gpg", Some("x509"), "program") => Default("gpgsm"),
        ("gpg", Some("ssh"), "program") => Default("ssh-keygen"),
        ("gpg", Some("ssh"), "defaultkeycommand") => Empty,
        ("diff", None, "external") => Empty,
        ("diff", Some(_), "textconv" | "command") => Empty,
        ("filter", Some(_), "clean" | "smudge" | "process") => Empty,
        // A required filter without its program fails instead of passing
        // the file through.
        ("filter", Some(_), "required") => Default("false"),
        ("merge", Some(_), "driver") => Empty,
        ("trailer", Some(_), "command" | "cmd") => Empty,
        ("lfs", None, "standalonetransferagent") => Empty,
        ("lfs", Some(sub), "clean" | "smudge") if sub.starts_with("extension.") => Empty,
        ("lfs", Some(sub), "path") if sub.starts_with("customtransfer.") => Empty,
        _ => return None,
    })
}

/// The scopes whose programs count: the person's and the machine's
/// configuration, and the command line (agentd's own and its
/// environment's). A repository's `local` and `worktree` configuration,
/// and any scope git may add, do not.
fn trusted(scope: &str) -> bool {
    matches!(scope, "system" | "global" | "command")
}

struct Entry {
    scope: String,
    key: String,
    value: Option<String>,
}

fn parse_entries(listing: &[u8]) -> Vec<Entry> {
    let text = String::from_utf8_lossy(listing);
    let mut parts = text.split('\0');
    let mut entries = Vec::new();
    while let (Some(scope), Some(item)) = (parts.next(), parts.next()) {
        let (key, value) = match item.split_once('\n') {
            Some((key, value)) => (key, Some(value.to_owned())),
            None => (item, None),
        };
        entries.push(Entry {
            scope: scope.to_owned(),
            key: key.to_owned(),
            value,
        });
    }
    entries
}

/// The settings that set the repository's program-naming ones back.
fn restoring(entries: &[Entry]) -> Vec<Setting> {
    let mut settings: Vec<Setting> = Vec::new();
    let mut credentials = false;
    for entry in entries.iter().filter(|entry| !trusted(&entry.scope)) {
        let Some(restore) = restore(&entry.key) else {
            continue;
        };
        if settings.iter().any(|(key, _)| *key == entry.key) {
            continue;
        }
        let kept = entries
            .iter()
            .rev()
            .find(|other| trusted(&other.scope) && other.key == entry.key)
            .map(|other| other.value.clone());
        match restore {
            Restore::CredentialHelper => credentials = true,
            Restore::Empty => settings.push((
                entry.key.clone(),
                kept.unwrap_or_else(|| Some(String::new())),
            )),
            Restore::Default(program) => settings.push((
                entry.key.clone(),
                kept.unwrap_or_else(|| Some(program.to_owned())),
            )),
        }
    }
    if credentials {
        // An empty helper empties the list; then the trusted helpers again,
        // in their order, each under its own key so its URL still matches.
        settings.push(("credential.helper".to_owned(), Some(String::new())));
        settings.extend(
            entries
                .iter()
                .filter(|entry| {
                    trusted(&entry.scope) && restore(&entry.key) == Some(Restore::CredentialHelper)
                })
                .map(|entry| (entry.key.clone(), entry.value.clone())),
        );
    }
    settings
}

/// What reading a repository's settings gives a command.
struct Restored {
    settings: Vec<Setting>,
    guards: Guards,
    submodules: Reach,
}

/// What a command may meet in the work tree's submodules.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Reach {
    /// The index has a submodule, checked out or not: a model may write
    /// its `.git` file at any time.
    any: bool,
    /// The repository itself is a partial clone.
    partial: bool,
    /// A checked-out submodule whose git directory is not one git keeps
    /// for it in the superproject's (`<git dir>/modules/`), or more of them
    /// than are read: it is not looked inside.
    unvetted: bool,
}

/// Git in `cwd` under `base` and no transport, its output captured within
/// `limit`: for reading settings, the index and remotes.
async fn read_only(
    program: &OsStr,
    cwd: &Path,
    base: &[Setting],
    args: &[&str],
    limit: Duration,
    env: &[(&str, &OsStr)],
) -> Result<std::process::Output, String> {
    let mut query = Command::new(program);
    query.current_dir(cwd).arg("--no-pager");
    let mut indirect = 0;
    for (key, value) in base.iter().chain(&Fetching::none().settings) {
        push_setting(&mut query, key, value.as_deref(), &mut indirect);
    }
    query
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for (key, value) in env {
        query.env(key, value);
    }
    tokio::time::timeout(limit, crate::process_tree::capture(&mut query))
        .await
        .map_err(|_| {
            format!(
                "git command timed out after {} seconds while reading the repository's settings",
                limit.as_secs()
            )
        })?
        .map_err(|error| format!("failed to run git: {error}"))
}

/// The settings of the repository at `cwd`, as `git config` lists them.
async fn listed_settings(
    program: &OsStr,
    cwd: &Path,
    base: &[Setting],
    limit: Duration,
    env: &[(&str, &OsStr)],
) -> Result<Vec<Entry>, String> {
    let output = read_only(
        program,
        cwd,
        base,
        &["config", "--show-scope", "-z", "--list"],
        limit,
        env,
    )
    .await?;
    if !output.status.success() {
        // A configuration git cannot read stops the command too; it would
        // fail on the same file.
        let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if message.is_empty() {
            format!("git config exited with status {}", output.status)
        } else {
            message
        });
    }
    Ok(parse_entries(&output.stdout))
}

async fn restored_settings(
    program: &OsStr,
    cwd: &Path,
    base: &[Setting],
    limit: Duration,
    env: &[(&str, &OsStr)],
) -> Result<Restored, String> {
    let mut entries = listed_settings(program, cwd, base, limit, env).await?;
    let partial = partial_clone(&entries);
    // A git that looks inside a submodule (a status, a diff, a checkout
    // that recurses) runs there with the submodule's own configuration
    // and this command line, which it inherits: its programs are set back
    // here as the repository's are (measured on Git 2.53: a filter only a
    // submodule defines ran on the superproject's status, and `-c` given
    // to that status kept it from running).
    let submodules = submodule_settings(program, cwd, base, limit, env).await?;
    entries.extend(submodules.entries);
    let mut settings = restoring(&entries);
    // A submodule's program git keeps the first of counts as the
    // repository's own: git looks inside it with this command line.
    let guards = Guards::of(&entries);
    let unvetted = submodules.unvetted || submodules.too_many;
    if submodules.guarded || unvetted {
        // A submodule naming a program git keeps the first of (its
        // upload-pack, receive-pack or proxy), or one not vetted, is not
        // fetched or pushed along, nor checked out along.
        for (key, value) in [
            ("submodule.recurse", "false"),
            ("fetch.recursesubmodules", "false"),
            ("push.recursesubmodules", "no"),
        ] {
            settings.push((key.to_owned(), Some(value.to_owned())));
        }
    }
    if unvetted {
        // None is looked inside, where the command's own option does not
        // reach (a git that looks inside a vetted one in turn).
        settings.push(("diff.ignoresubmodules".to_owned(), Some("dirty".to_owned())));
    }
    Ok(Restored {
        settings,
        guards,
        submodules: Reach {
            any: submodules.any,
            partial,
            unvetted,
        },
    })
}

/// Whether the repository whose settings `entries` are is a partial clone:
/// git fetches a missing object by itself from a promisor remote.
fn partial_clone(entries: &[Entry]) -> bool {
    entries.iter().any(|entry| match setting_parts(&entry.key) {
        Some(("extensions", None, "partialclone")) => entry
            .value
            .as_deref()
            .is_some_and(|value| !value.is_empty()),
        Some(("remote", Some(_), "promisor")) => entry.value.as_deref().is_none_or(|value| {
            matches!(
                value.to_ascii_lowercase().as_str(),
                "true" | "yes" | "on" | "1"
            )
        }),
        _ => false,
    })
}

/// The submodules' own configuration, nested ones included, as far as it
/// is not the person's or the machine's.
#[derive(Default)]
struct Submodules {
    entries: Vec<Entry>,
    /// Whether one names a program git keeps the first of ([`Guards`]).
    guarded: bool,
    /// More than [`MOST_SUBMODULES`]: they were not all read.
    too_many: bool,
    /// Whether the work tree's index has a submodule at all.
    any: bool,
    /// Whether a checked-out one's git directory is not where git keeps
    /// it ([`vetted`]).
    unvetted: bool,
}

/// The submodules read for one command, nested ones counted, and how deep.
const MOST_SUBMODULES: usize = 64;
const DEEPEST_SUBMODULE: usize = 8;

async fn submodule_settings(
    program: &OsStr,
    cwd: &Path,
    base: &[Setting],
    limit: Duration,
    env: &[(&str, &OsStr)],
) -> Result<Submodules, String> {
    let mut found = Submodules::default();
    let mut read = 0;
    // Each folder with the places its submodules' git directories belong
    // in; the work tree's are known once it has one checked out.
    let mut folders: Vec<(PathBuf, usize, Option<Vec<PathBuf>>)> =
        vec![(cwd.to_path_buf(), 0, None)];
    while let Some((folder, depth, homes)) = folders.pop() {
        let gitlinks = gitlinks(program, &folder, base, limit, env).await?;
        found.any |= gitlinks.any;
        if gitlinks.checked_out.is_empty() {
            continue;
        }
        let homes = match homes {
            Some(homes) => homes,
            None => module_homes(program, &folder, base, limit, env).await?,
        };
        for submodule in gitlinks.checked_out {
            read += 1;
            if read > MOST_SUBMODULES {
                found.too_many = true;
                return Ok(found);
            }
            let git_dir = vetted(&submodule, &homes);
            found.unvetted |= git_dir.is_none();
            let entries = listed_settings(program, &submodule, base, limit, env).await?;
            found.guarded |= Guards::of(&entries) != Guards::default();
            found
                .entries
                .extend(entries.into_iter().filter(|entry| !trusted(&entry.scope)));
            // One not vetted is not looked inside, nor its own submodules.
            if let Some(git_dir) = git_dir
                && depth + 1 < DEEPEST_SUBMODULE
            {
                folders.push((submodule, depth + 1, Some(vec![git_dir.join("modules")])));
            }
        }
    }
    Ok(found)
}

/// Where git keeps the git directories of the submodules of the work tree
/// `folder` is in: `modules/` in its git directory, and for a linked work
/// tree in the common one too (measured on Git 2.53: a linked work tree's
/// submodules are kept in `<common>/worktrees/<name>/modules/`, the main
/// one's in `<common>/modules/`). A model that may write the work tree may
/// not write there.
async fn module_homes(
    program: &OsStr,
    folder: &Path,
    base: &[Setting],
    limit: Duration,
    env: &[(&str, &OsStr)],
) -> Result<Vec<PathBuf>, String> {
    let output = read_only(
        program,
        folder,
        base,
        &["rev-parse", "--absolute-git-dir", "--git-common-dir"],
        limit,
        env,
    )
    .await?;
    if !output.status.success() {
        return Ok(Vec::new());
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| !line.is_empty())
        // The common directory may be given from `folder`.
        .filter_map(|line| std::fs::canonicalize(folder.join(line)).ok())
        .map(|dir| dir.join("modules"))
        .collect())
}

/// The git directory of the checked-out `submodule`, when it is in one of
/// `homes`; otherwise (a `.git` folder in the work tree, a `.git` file
/// naming any other folder, one git cannot read) none.
fn vetted(submodule: &Path, homes: &[PathBuf]) -> Option<PathBuf> {
    use std::io::Read;
    let dot_git = submodule.join(".git");
    if std::fs::metadata(&dot_git).ok()?.is_dir() {
        return None;
    }
    let mut text = String::new();
    std::fs::File::open(&dot_git)
        .ok()?
        .take(4096)
        .read_to_string(&mut text)
        .ok()?;
    let named = text.lines().next()?.strip_prefix("gitdir:")?.trim();
    let git_dir = std::fs::canonicalize(submodule.join(named)).ok()?;
    homes
        .iter()
        .any(|home| git_dir.starts_with(home))
        .then_some(git_dir)
}

/// The submodules of a work tree: whether its index has any, and the
/// ones checked out.
#[derive(Default)]
struct Gitlinks {
    any: bool,
    checked_out: Vec<PathBuf>,
}

/// The submodules of the work tree `folder` is in: the index's gitlinks,
/// and those with a `.git` in their folder, which is what git looks inside
/// (with or without a `.gitmodules` naming them). Outside a work tree,
/// none.
async fn gitlinks(
    program: &OsStr,
    folder: &Path,
    base: &[Setting],
    limit: Duration,
    env: &[(&str, &OsStr)],
) -> Result<Gitlinks, String> {
    // `:/`: the whole work tree, its paths given from `folder`.
    let output = read_only(
        program,
        folder,
        base,
        &["ls-files", "-z", "--stage", "--", ":/"],
        limit,
        env,
    )
    .await?;
    let mut found = Gitlinks::default();
    if !output.status.success() {
        return Ok(found);
    }
    for record in output.stdout.split(|byte| *byte == 0) {
        let Some(path) = record.strip_prefix(b"160000 ") else {
            continue;
        };
        let Some(tab) = path.iter().position(|byte| *byte == b'\t') else {
            continue;
        };
        found.any = true;
        let path = folder.join(String::from_utf8_lossy(&path[tab + 1..]).as_ref());
        if std::fs::symlink_metadata(path.join(".git")).is_ok()
            && !found.checked_out.contains(&path)
        {
            found.checked_out.push(path);
        }
    }
    Ok(found)
}

/// The receive-pack a push to a folder on this machine starts there, with
/// Synchord's own settings and that repository's programs set back, as a
/// command for git to run, and the variables it reads them from.
struct FarReceivePack {
    command: String,
    env: Vec<(String, String)>,
}

/// For a push whose remote is a folder on this machine (a path or a
/// `file://` address), the receive-pack to start there: otherwise git
/// starts that repository's `git-receive-pack`, which runs its hooks
/// (`pre-receive`, `update`, `post-receive`, ...), its `gc --auto` and,
/// pushed into a checked-out branch it updates, its filters (measured on
/// Git 2.53: the local transport does not pass this command line on).
async fn local_receive_pack(
    program: &OsStr,
    cwd: &Path,
    args: &[&str],
    base: &[Setting],
    limit: Duration,
    env: &[(&str, &OsStr)],
) -> Result<Option<FarReceivePack>, String> {
    let Some(repository) = push_repository(args) else {
        return Ok(None);
    };
    let listed = read_only(
        program,
        cwd,
        base,
        &["remote", "get-url", "--push", "--all", "--", repository],
        limit,
        env,
    )
    .await?;
    let urls: Vec<String> = if listed.status.success() {
        String::from_utf8_lossy(&listed.stdout)
            .lines()
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect()
    } else {
        // Not a remote's name: the push names the repository itself.
        vec![repository.to_owned()]
    };
    let folders: Vec<PathBuf> = urls.iter().filter_map(|url| local_folder(url)).collect();
    if folders.is_empty() {
        return Ok(None);
    }
    if folders.len() != urls.len() {
        return Err(format!(
            "Synchord does not push to {repository}: it names a folder on this machine and a server at once"
        ));
    }
    let mut settings: Vec<Setting> = base.to_vec();
    settings.push(("receive.autogc".to_owned(), Some("false".to_owned())));
    for folder in folders {
        let folder = cwd.join(folder);
        if !folder.is_dir() {
            continue;
        }
        let entries = listed_settings(program, &folder, base, limit, env).await?;
        for setting in restoring(&entries) {
            if !settings.iter().any(|(key, _)| *key == setting.0) {
                settings.push(setting);
            }
        }
    }
    let mut command = shell_word(&program.to_string_lossy());
    let mut far_env = Vec::new();
    for (key, value) in &settings {
        match value {
            Some(value) if key.contains('=') => {
                let variable = format!("SYNCHORD_GIT_FAR_SETTING_{}", far_env.len());
                command.push_str(&format!(
                    " {}",
                    shell_word(&format!("--config-env={key}={variable}"))
                ));
                far_env.push((variable, value.clone()));
            }
            Some(value) => {
                command.push_str(&format!(" -c {}", shell_word(&format!("{key}={value}"))))
            }
            None => command.push_str(&format!(" -c {}", shell_word(key))),
        }
    }
    command.push_str(" receive-pack");
    Ok(Some(FarReceivePack {
        command,
        env: far_env,
    }))
}

/// The repository a push names: its first argument that is not an option.
fn push_repository<'a>(args: &[&'a str]) -> Option<&'a str> {
    let mut rest = args.iter().skip(subcommand_index(args)? + 1);
    while let Some(arg) = rest.next() {
        match *arg {
            "--" => return rest.next().copied(),
            "--repo" => return rest.next().copied(),
            "-o" | "--push-option" | "--receive-pack" | "--exec" => {
                rest.next();
            }
            _ if arg.starts_with("--repo=") => return (*arg).strip_prefix("--repo="),
            _ if arg.starts_with('-') => {}
            _ => return Some(*arg),
        }
    }
    None
}

/// The folder a remote address names on this machine, as git tells one: a
/// `file://` address, or neither an address with a scheme or a helper
/// (`<scheme>://`, `<helper>::`) nor the `host:path` form of ssh.
fn local_folder(url: &str) -> Option<PathBuf> {
    if let Some(rest) = url.strip_prefix("file://") {
        // `file:///C:/x` on Windows names `C:/x`.
        let rest = match rest.strip_prefix('/') {
            Some(drive) if drive.as_bytes().get(1) == Some(&b':') => drive,
            _ => rest,
        };
        return Some(PathBuf::from(rest));
    }
    if url.contains("://") || url.contains("::") {
        return None;
    }
    let bytes = url.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if let Some(colon) = url.find(':')
        && !drive
        && url.find(['/', '\\']).is_none_or(|slash| colon < slash)
    {
        return None;
    }
    Some(PathBuf::from(url))
}

/// `text` as one word for git's `sh`.
fn shell_word(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// The hook Synchord's own push keeps: Git LFS's, when Git LFS is set up
/// where Synchord trusts its programs (a repository's own setup of it reads
/// empty here, as its filter does).
const PRE_PUSH: &str = "#!/bin/sh\n\
# Synchord's own git runs no repository's hooks. A push still hands its\n\
# Git LFS objects over when Git LFS is installed for this person.\n\
command -v git-lfs >/dev/null 2>&1 || exit 0\n\
test -n \"$(git config --get filter.lfs.process)$(git config --get filter.lfs.clean)\" || exit 0\n\
exec git lfs pre-push \"$@\"\n";

static PREPARING: Mutex<()> = Mutex::new(());

/// Agentd's own hook folder, put back as Synchord writes it before every
/// git it starts. It is in Synchord's state, which another program (or an
/// Agent that can write there) may write while the service runs, and git
/// runs whatever hook it finds there: nothing but Synchord's `pre-push` is
/// left in it.
fn hooks_folder() -> Result<PathBuf, String> {
    let folder = hooks_root().join("git-hooks");
    let _preparing = PREPARING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    write_hooks(&folder).map_err(|error| {
        format!(
            "cannot prepare Synchord's git hook folder {}: {error}",
            folder.display()
        )
    })?;
    Ok(folder)
}

fn write_hooks(folder: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(folder) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => std::fs::remove_file(folder)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    std::fs::create_dir_all(folder)?;
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name();
        // A staging copy of the hook is no hook git runs; another service
        // process may be writing its own.
        if name == "pre-push" || name.to_string_lossy().starts_with(".pre-push.") {
            continue;
        }
        if entry.file_type()?.is_dir() {
            std::fs::remove_dir_all(entry.path())?;
        } else {
            std::fs::remove_file(entry.path())?;
        }
    }
    let hook = folder.join("pre-push");
    let ours = std::fs::symlink_metadata(&hook).is_ok_and(|metadata| metadata.is_file())
        && std::fs::read(&hook).ok().as_deref() == Some(PRE_PUSH.as_bytes());
    if !ours {
        let partial = folder.join(format!(".pre-push.{}", std::process::id()));
        std::fs::write(&partial, PRE_PUSH)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o755))?;
        }
        std::fs::rename(&partial, &hook)?;
    }
    Ok(())
}

#[cfg(not(test))]
fn hooks_root() -> PathBuf {
    crate::persistence::state_directory()
        .unwrap_or_else(|| std::env::temp_dir().join("synchord-agentd"))
}

/// Unit tests keep away from the person's own state folder.
#[cfg(test)]
fn hooks_root() -> PathBuf {
    std::env::temp_dir().join(format!("synchord-agentd-test-{}", std::process::id()))
}

#[cfg(test)]
mod tests;
