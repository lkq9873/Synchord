use super::*;

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::Output,
};

/// A person of its own: a global configuration in a temporary home, no
/// system one, and repositories under it.
struct Person {
    root: tempfile::TempDir,
}

impl Person {
    fn new() -> Self {
        let person = Self {
            root: tempfile::tempdir().unwrap(),
        };
        person.global(&["user.name", "probe"]);
        person.global(&["user.email", "probe@example.invalid"]);
        person.global(&["init.defaultBranch", "main"]);
        person
    }

    fn env(&self) -> Vec<(&'static str, OsString)> {
        let home = self.root.path().as_os_str().to_owned();
        vec![
            ("HOME", home.clone()),
            ("USERPROFILE", home),
            (
                "GIT_CONFIG_GLOBAL",
                self.root.path().join("gitconfig").into_os_string(),
            ),
            ("GIT_CONFIG_NOSYSTEM", "1".into()),
        ]
    }

    /// Plain git, as the person would run it, for setting things up.
    fn plain(&self, cwd: &Path, args: &[&str]) -> Output {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(cwd)
            .envs(self.env())
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output
    }

    fn global(&self, setting: &[&str]) {
        let mut args = vec!["config", "--global"];
        args.extend(setting);
        self.plain(self.root.path(), &args);
    }

    /// A repository with `files` committed.
    fn repository(&self, name: &str, files: &[(&str, &str)]) -> PathBuf {
        let repository = self.root.path().join(name);
        std::fs::create_dir(&repository).unwrap();
        self.plain(&repository, &["init", "-q"]);
        for (path, text) in files {
            std::fs::write(repository.join(path), text).unwrap();
        }
        self.plain(&repository, &["add", "-A"]);
        self.plain(&repository, &["commit", "-qm", "base", "--allow-empty"]);
        repository
    }

    /// Synchord's own git.
    async fn own(&self, cwd: &Path, args: &[&str]) -> Output {
        let env = self.env();
        let env: Vec<(&str, &OsStr)> = env.iter().map(|(k, v)| (*k, v.as_os_str())).collect();
        let mut command = command_with(program(), cwd, args, SETTINGS_TIMEOUT, &env)
            .await
            .unwrap();
        command.stdin(Stdio::null());
        crate::process_tree::capture(&mut command).await.unwrap()
    }

    /// Synchord's own git once the person chose to run the repositories'
    /// hooks (`repository_hooks::on`, false in unit tests).
    async fn chosen(&self, cwd: &Path, args: &[&str]) -> Output {
        let env = self.env();
        let env: Vec<(&str, &OsStr)> = env.iter().map(|(k, v)| (*k, v.as_os_str())).collect();
        let mut command = command_hooked(
            program(),
            cwd,
            args,
            SETTINGS_TIMEOUT,
            &env,
            persons_action(args),
        )
        .await
        .unwrap();
        command.stdin(Stdio::null());
        crate::process_tree::capture(&mut command).await.unwrap()
    }

    fn marker(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }
}

/// A command a configuration names that leaves `marker` behind; it runs
/// under git's own `sh` on every platform.
fn leaves(marker: &Path, then: &str) -> String {
    let path = marker.to_string_lossy().replace('\\', "/");
    format!("echo ran > '{path}'; {then}")
}

/// A tracked file whose contents changed and whose size did not, so git
/// reads it through its filter to tell.
fn change_keeping_size(path: &Path, text: &str) {
    let before = std::fs::read(path).unwrap();
    assert_eq!(before.len(), text.len());
    std::thread::sleep(std::time::Duration::from_millis(1100));
    std::fs::write(path, text).unwrap();
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[tokio::test]
async fn a_repositorys_fsmonitor_does_not_run_on_synchords_status() {
    let person = Person::new();
    let repository = person.repository("r", &[("a.txt", "a\n")]);
    let marker = person.marker("fsmonitor-ran");
    person.plain(
        &repository,
        &["config", "core.fsmonitor", &leaves(&marker, "false")],
    );
    let output = person
        .own(
            &repository,
            &["--no-optional-locks", "status", "--porcelain=v1", "-z"],
        )
        .await;
    assert!(output.status.success(), "{output:?}");
    assert!(!marker.exists(), "the repository's fsmonitor ran");
}

#[tokio::test]
async fn a_filter_only_the_repository_defines_does_not_run_and_the_change_still_shows() {
    let person = Person::new();
    let repository = person.repository(
        "r",
        &[("a.txt", "a\n"), (".gitattributes", "*.txt filter=lf\n")],
    );
    let marker = person.marker("filter-ran");
    for (key, then) in [
        ("filter.lf.clean", "cat"),
        ("filter.lf.process", "false"),
        ("filter.lf.smudge", "cat"),
    ] {
        person.plain(&repository, &["config", key, &leaves(&marker, then)]);
    }
    // Required, a filter without its program would fail the status.
    person.plain(&repository, &["config", "filter.lf.required", "true"]);
    change_keeping_size(&repository.join("a.txt"), "b\n");
    let status = person
        .own(
            &repository,
            &["--no-optional-locks", "status", "--porcelain"],
        )
        .await;
    assert!(status.status.success(), "{status:?}");
    assert_eq!(stdout(&status), " M a.txt\n");
    // Staging and checking out a file go through the filter as well.
    let added = person.own(&repository, &["add", "a.txt"]).await;
    assert!(added.status.success(), "{added:?}");
    std::fs::remove_file(repository.join("a.txt")).unwrap();
    let restored = person.own(&repository, &["checkout", "--", "a.txt"]).await;
    assert!(restored.status.success(), "{restored:?}");
    assert!(!marker.exists(), "the repository's filter ran");
}

#[tokio::test]
async fn a_filter_named_with_an_equals_sign_does_not_run_either() {
    let person = Person::new();
    let repository = person.repository(
        "r",
        &[("a.txt", "a\n"), (".gitattributes", "*.txt filter=a=b\n")],
    );
    let marker = person.marker("filter-ran");
    person.plain(
        &repository,
        &["config", "filter.a=b.clean", &leaves(&marker, "cat")],
    );
    change_keeping_size(&repository.join("a.txt"), "b\n");
    let status = person
        .own(
            &repository,
            &["--no-optional-locks", "status", "--porcelain"],
        )
        .await;
    assert!(status.status.success(), "{status:?}");
    assert!(!marker.exists(), "the repository's filter ran");
}

/// Git LFS installs its filter in the global configuration
/// (`git lfs install`); a repository's files kept in it are compared by
/// that filter. A stand-in with the same shape: the clean command turns a
/// file into a pointer, and the repository holds the pointer.
#[tokio::test]
async fn a_global_filter_like_git_lfs_still_tells_an_unchanged_file() {
    let person = Person::new();
    let pointer = person.root.path().join("pointer.sh");
    std::fs::write(
        &pointer,
        "#!/bin/sh\nprintf 'pointer %s\\n' \"$(wc -c | tr -d ' ')\"\n",
    )
    .unwrap();
    let pointer = pointer.to_string_lossy().replace('\\', "/");
    person.global(&["filter.lfs.clean", &format!("sh '{pointer}'")]);
    person.global(&["filter.lfs.smudge", "cat"]);
    person.global(&["filter.lfs.required", "true"]);
    let repository = person.repository(
        "r",
        &[
            ("big.bin", "large contents\n"),
            (".gitattributes", "*.bin filter=lfs\n"),
        ],
    );
    let stored = person.plain(&repository, &["cat-file", "-p", "HEAD:big.bin"]);
    assert_eq!(stdout(&stored), "pointer 15\n");
    // The repository defines the same filter as well: the global one is
    // the one that counts.
    let marker = person.marker("filter-ran");
    person.plain(
        &repository,
        &["config", "filter.lfs.clean", &leaves(&marker, "cat")],
    );
    change_keeping_size(&repository.join("big.bin"), "large contents\n");
    let status = person
        .own(
            &repository,
            &["--no-optional-locks", "status", "--porcelain"],
        )
        .await;
    assert!(status.status.success(), "{status:?}");
    assert_eq!(
        stdout(&status),
        "",
        "an unchanged LFS file reads as changed"
    );
    assert!(!marker.exists(), "the repository's filter ran");
}

#[tokio::test]
async fn hooks_of_the_repository_or_the_person_do_not_run() {
    let person = Person::new();
    let repository = person.repository("r", &[("a.txt", "a\n")]);
    let own_hooks = person.root.path().join("person-hooks");
    std::fs::create_dir(&own_hooks).unwrap();
    let mut markers = Vec::new();
    for (folder, name) in [
        (repository.join(".git/hooks"), "pre-commit"),
        (repository.join(".git/hooks"), "post-commit"),
        (repository.join(".git/hooks"), "post-checkout"),
        (repository.join(".git/hooks"), "reference-transaction"),
        (own_hooks.clone(), "post-commit"),
    ] {
        let marker = person.marker(&format!("{name}-{}", markers.len()));
        let hook = folder.join(name);
        std::fs::write(&hook, format!("#!/bin/sh\n{}\n", leaves(&marker, "true"))).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        markers.push(marker);
    }
    // The hooks run for the person's own git.
    person.plain(&repository, &["update-ref", "refs/heads/probe", "HEAD"]);
    assert!(markers[3].exists(), "the stand-in hook did not run");
    std::fs::remove_file(&markers[3]).unwrap();

    std::fs::write(repository.join("a.txt"), "changed\n").unwrap();
    for args in [
        &["commit", "-qam", "change"][..],
        &["update-ref", "refs/heads/other", "HEAD"],
        &["worktree", "add", "-q", "../member", "-b", "member"],
    ] {
        let output = person.own(&repository, args).await;
        assert!(output.status.success(), "{args:?}: {output:?}");
    }
    // A hook folder of the person's own is not run either.
    person.global(&["core.hooksPath", &own_hooks.to_string_lossy()]);
    std::fs::write(repository.join("a.txt"), "again\n").unwrap();
    let output = person.own(&repository, &["commit", "-qam", "again"]).await;
    assert!(output.status.success(), "{output:?}");
    for marker in &markers {
        assert!(!marker.exists(), "{} ran", marker.display());
    }
}

/// The person may choose to run the repositories' own hooks (Settings →
/// General → Git): then the commands of theirs run them as their own git
/// would, husky's folder named by the repository included, while a read and
/// Synchord's own refs still run none.
#[tokio::test]
async fn with_the_persons_choice_their_own_commands_run_the_repositorys_hooks() {
    let person = Person::new();
    let repository = person.repository("r", &[("a.txt", "a\n")]);
    let husky = repository.join(".husky");
    std::fs::create_dir(&husky).unwrap();
    let ran = person.marker("hooks-ran");
    for (folder, name) in [
        (repository.join(".git/hooks"), "post-checkout"),
        (repository.join(".git/hooks"), "reference-transaction"),
        (husky.clone(), "pre-commit"),
        (husky.clone(), "commit-msg"),
        (husky.clone(), "post-checkout"),
        (husky.clone(), "post-merge"),
        (husky.clone(), "reference-transaction"),
    ] {
        let hook = folder.join(name);
        let path = ran.to_string_lossy().replace('\\', "/");
        std::fs::write(&hook, format!("#!/bin/sh\necho {name} >> '{path}'\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    let taken = || -> Vec<String> {
        let text = std::fs::read_to_string(&ran).unwrap_or_default();
        let _ = std::fs::remove_file(&ran);
        let mut names: Vec<String> = text.lines().map(str::to_owned).collect();
        names.sort();
        names.dedup();
        names
    };
    let has = |names: &[String], name: &str| names.iter().any(|n| n == name);
    // The repository's own folder, then husky's, as its configuration says.
    let output = person
        .chosen(
            &repository,
            &["worktree", "add", "-q", "../member", "-b", "member"],
        )
        .await;
    assert!(output.status.success(), "{output:?}");
    assert!(has(&taken(), "post-checkout"));
    person.plain(&repository, &["config", "core.hooksPath", ".husky"]);
    std::fs::write(repository.join("a.txt"), "changed\n").unwrap();
    for args in [
        &["status", "--porcelain"][..],
        &["add", "a.txt"],
        &["update-ref", "refs/heads/probe", "HEAD"],
        &["diff", "--cached"],
    ] {
        let output = person.chosen(&repository, args).await;
        assert!(output.status.success(), "{args:?}: {output:?}");
        assert!(taken().is_empty(), "{args:?} ran a hook");
    }
    let output = person
        .chosen(&repository, &["commit", "-qm", "change"])
        .await;
    assert!(output.status.success(), "{output:?}");
    let names = taken();
    assert!(
        has(&names, "pre-commit") && has(&names, "commit-msg"),
        "{names:?}"
    );
    // A member's commit to merge back, and a branch to switch to, made by
    // the person's own git (whose hooks it runs).
    let member = person.root.path().join("member");
    std::fs::write(member.join("b.txt"), "b\n").unwrap();
    person.plain(&member, &["add", "b.txt"]);
    person.plain(&member, &["commit", "-qm", "member"]);
    person.plain(&repository, &["branch", "side"]);
    taken();
    let output = person.chosen(&repository, &["switch", "-q", "side"]).await;
    assert!(output.status.success(), "{output:?}");
    assert!(has(&taken(), "post-checkout"));
    let output = person
        .chosen(&repository, &["merge", "-q", "--no-edit", "member"])
        .await;
    assert!(output.status.success(), "{output:?}");
    assert!(has(&taken(), "post-merge"));
    // Not chosen, none of them runs.
    std::fs::write(repository.join("a.txt"), "again\n").unwrap();
    let output = person.own(&repository, &["commit", "-qam", "again"]).await;
    assert!(output.status.success(), "{output:?}");
    assert!(taken().is_empty());
}

#[test]
fn the_persons_own_commands_are_the_ones_that_change_the_repository_at_their_word() {
    for args in [
        &["commit", "-m", "x"][..],
        &["--literal-pathspecs", "-c", "a=b", "commit", "-m", "x"],
        &["push", "--porcelain", "--", "origin", "main"],
        &["switch", "--", "main"],
        &["merge", "--no-ff", "--no-edit", "abc"],
        &["worktree", "add", "-b", "b", "--", "/w", "HEAD"],
    ] {
        assert!(persons_action(args), "{args:?}");
    }
    for args in [
        &["status", "--porcelain"][..],
        &["worktree", "list", "--porcelain"],
        &["worktree", "remove", "--force", "/w"],
        &["update-ref", "refs/synchord/x", "HEAD"],
        &["fetch", "origin"],
        &["stash", "create"],
        &["add", "--", "a.txt"],
        &["-c", "commit", "status"],
    ] {
        assert!(!persons_action(args), "{args:?}");
    }
    // In unit tests the choice is never made, so the limits stay.
    assert_eq!(
        limit(&["commit", "-m", "x"], Duration::from_secs(30)),
        Duration::from_secs(30)
    );
}

/// Synchord's own hook folder is in its state, which something else may
/// write while the service runs: a hook put there, or its `pre-push`
/// rewritten, is not run by the next git Synchord starts.
#[tokio::test]
async fn a_hook_written_into_synchords_own_hook_folder_does_not_run() {
    let person = Person::new();
    let repository = person.repository("r", &[("a.txt", "a\n")]);
    let first = person.own(&repository, &["status", "--porcelain"]).await;
    assert!(first.status.success(), "{first:?}");
    let folder = hooks_root().join("git-hooks");
    let marker = person.marker("planted-hook-ran");
    for name in ["post-checkout", "reference-transaction", "pre-push"] {
        let hook = folder.join(name);
        std::fs::write(&hook, format!("#!/bin/sh\n{}\n", leaves(&marker, "true"))).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    let output = person
        .own(
            &repository,
            &["worktree", "add", "-q", "../member", "-b", "member"],
        )
        .await;
    assert!(output.status.success(), "{output:?}");
    assert!(
        !marker.exists(),
        "a hook planted in Synchord's hook folder ran"
    );
    assert!(!folder.join("post-checkout").exists());
    assert_eq!(
        std::fs::read(folder.join("pre-push")).unwrap(),
        PRE_PUSH.as_bytes()
    );
}

#[tokio::test]
async fn a_repositorys_merge_driver_does_not_run_and_the_file_conflicts() {
    let person = Person::new();
    let repository = person.repository(
        "r",
        &[
            ("f.txt", "1\n2\n3\n4\n5\n"),
            (".gitattributes", "*.txt merge=mine\n"),
        ],
    );
    let marker = person.marker("driver-ran");
    person.plain(
        &repository,
        &["config", "merge.mine.driver", &leaves(&marker, "true")],
    );
    person.plain(&repository, &["switch", "-qc", "side"]);
    std::fs::write(repository.join("f.txt"), "1\nS\n3\n4\n5\n").unwrap();
    person.plain(&repository, &["commit", "-qam", "side"]);
    person.plain(&repository, &["switch", "-q", "main"]);
    std::fs::write(repository.join("f.txt"), "1\n2\n3\n4\nM\n").unwrap();
    person.plain(&repository, &["commit", "-qam", "main"]);

    let merged = person
        .own(&repository, &["merge-tree", "--write-tree", "main", "side"])
        .await;
    assert!(!marker.exists(), "the repository's merge driver ran");
    // Without its program the driver merges nothing: a conflict for the
    // person to settle, never one side taken silently.
    assert_eq!(merged.status.code(), Some(1), "{merged:?}");
    assert!(stdout(&merged).contains("CONFLICT"), "{}", stdout(&merged));
}

#[tokio::test]
async fn diffs_are_read_without_text_conversion_or_an_external_program() {
    let person = Person::new();
    let repository = person.repository(
        "r",
        &[("a.txt", "a\n"), (".gitattributes", "*.txt diff=conv\n")],
    );
    let marker = person.marker("diff-ran");
    let global_marker = person.marker("global-diff-ran");
    person.plain(
        &repository,
        &["config", "diff.conv.textconv", &leaves(&marker, "cat")],
    );
    person.global(&["diff.external", &leaves(&global_marker, "true")]);
    std::fs::write(repository.join("a.txt"), "changed\n").unwrap();
    for args in [
        &["diff"][..],
        &["diff", "HEAD"],
        &["log", "-p", "-1"],
        &["show", "HEAD"],
    ] {
        let output = person.own(&repository, args).await;
        assert!(output.status.success(), "{args:?}: {output:?}");
    }
    let diff = person.own(&repository, &["diff"]).await;
    assert!(stdout(&diff).contains("+changed"), "{}", stdout(&diff));
    assert!(!marker.exists(), "the repository's textconv ran");
    assert!(!global_marker.exists(), "the external diff ran");
}

#[tokio::test]
async fn a_smudge_filter_reached_through_cat_file_is_kept_to_the_trusted_one() {
    let person = Person::new();
    let repository = person.repository(
        "r",
        &[("a.txt", "a\n"), (".gitattributes", "*.txt filter=lf\n")],
    );
    let marker = person.marker("smudge-ran");
    person.plain(
        &repository,
        &["config", "filter.lf.smudge", &leaves(&marker, "cat")],
    );
    let output = person
        .own(
            &repository,
            &["cat-file", "--filters", "--path=a.txt", "HEAD:a.txt"],
        )
        .await;
    assert!(output.status.success(), "{output:?}");
    assert_eq!(stdout(&output), "a\n");
    assert!(!marker.exists(), "the repository's smudge filter ran");
}

#[test]
fn only_commands_that_cannot_run_a_program_skip_reading_the_settings() {
    for args in [
        &["rev-parse", "--show-prefix"][..],
        &["-c", "status.relativePaths=true", "symbolic-ref", "HEAD"],
        &[
            "--literal-pathspecs",
            "-C",
            "/x",
            "rev-list",
            "--count",
            "HEAD",
        ],
    ] {
        assert!(!reads_settings(args), "{args:?}");
    }
    // A blob or a tree may be one a partial clone fetches when read.
    for args in [
        &["status"][..],
        &["-C", "/x", "diff"],
        &["cat-file", "blob", "x"],
        &["ls-tree", "HEAD"],
        &["cat-file", "--filters", "--path=a", "x"],
        &["push", "origin"],
        &["some-new-command"],
        &[],
    ] {
        assert!(reads_settings(args), "{args:?}");
    }
}

#[test]
fn diff_commands_get_their_flags_right_after_the_command() {
    assert_eq!(
        with_options(
            &["--literal-pathspecs", "-c", "a=b", "diff", "--", "x"],
            &[]
        ),
        [
            "--literal-pathspecs",
            "-c",
            "a=b",
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--",
            "x"
        ]
    );
    assert_eq!(with_options(&["status"], &[]), ["status"]);
    assert_eq!(
        with_options(
            &["push", "--porcelain", "--", "origin"],
            &["--receive-pack=x"]
        ),
        ["push", "--receive-pack=x", "--porcelain", "--", "origin"]
    );
}

#[test]
fn a_program_git_keeps_the_first_of_counts_from_the_repository_only_alone() {
    let entry = |scope: &str, key: &str| Entry {
        scope: scope.to_owned(),
        key: key.to_owned(),
        value: Some("x".to_owned()),
    };
    assert_eq!(
        Guards::of(&[
            entry("local", "remote.origin.uploadpack"),
            entry("worktree", "remote.up.receivepack"),
            entry("local", "core.gitproxy"),
        ]),
        Guards {
            upload_pack: true,
            receive_pack: true,
            git_proxy: true
        }
    );
    // Agentd's own command line is read after the repository's.
    assert_eq!(
        Guards::of(&[
            entry("local", "remote.origin.uploadpack"),
            entry("command", "remote.origin.uploadpack"),
        ]),
        Guards {
            upload_pack: true,
            ..Guards::default()
        }
    );
    // The person's, read first, is the one git keeps.
    assert_eq!(
        Guards::of(&[
            entry("global", "remote.origin.uploadpack"),
            entry("local", "remote.origin.uploadpack"),
            entry("system", "remote.origin.receivepack"),
            entry("local", "remote.origin.receivepack"),
            entry("global", "core.gitproxy"),
        ]),
        Guards::default()
    );
    // None of the three is set back with -c, which would not take.
    let restored = restoring(&[
        entry("local", "remote.origin.uploadpack"),
        entry("local", "remote.origin.receivepack"),
        entry("local", "core.gitproxy"),
    ]);
    assert!(restored.is_empty(), "{restored:?}");
}

#[test]
fn what_a_command_may_reach_follows_what_the_repository_names() {
    let none = Fetching::none();
    assert!(!none.lazy);
    assert!(
        none.settings
            .contains(&("protocol.allow".to_owned(), Some("never".to_owned())))
    );
    let upload = Guards {
        upload_pack: true,
        ..Guards::default()
    };
    let fetch = Fetching::guarded(Some("fetch"), &upload);
    assert_eq!(fetch.options, ["--upload-pack=git-upload-pack"]);
    assert!(fetch.settings.is_empty());
    let switch = Fetching::guarded(Some("switch"), &upload);
    assert!(!switch.lazy);
    assert_eq!(
        switch.settings,
        [("protocol.file.allow".to_owned(), Some("never".to_owned()))]
    );
    let receive = Guards {
        receive_pack: true,
        ..Guards::default()
    };
    assert_eq!(
        Fetching::guarded(Some("push"), &receive).options,
        ["--receive-pack=git-receive-pack"]
    );
    let push = Fetching::guarded(Some("push"), &upload);
    assert!(!push.lazy && push.settings.is_empty() && push.options.is_empty());
    assert!(
        Fetching::guarded(Some("status"), &receive)
            .options
            .is_empty()
    );
    let plain = Fetching::guarded(Some("switch"), &Guards::default());
    assert!(plain.lazy && plain.settings.is_empty() && plain.options.is_empty());
}

/// A bare repository the person's repositories can push to and fetch from
/// by path, which runs upload-pack and receive-pack on this machine.
fn bare(person: &Person, name: &str) -> PathBuf {
    let bare = person.root.path().join(name);
    std::fs::create_dir(&bare).unwrap();
    person.plain(&bare, &["init", "-q", "--bare"]);
    bare
}

#[tokio::test]
async fn a_push_or_fetch_by_path_runs_no_pack_program_the_repository_names() {
    let person = Person::new();
    let repository = person.repository("r", &[("a.txt", "a\n")]);
    let remote = bare(&person, "remote.git");
    let remote_path = remote.to_string_lossy().replace('\\', "/");
    person.plain(&repository, &["remote", "add", "origin", &remote_path]);
    let receive = person.marker("receive-pack-ran");
    let upload = person.marker("upload-pack-ran");
    let receive_command = leaves(&receive, "false");
    let upload_command = leaves(&upload, "false");
    person.plain(
        &repository,
        &["config", "remote.origin.receivepack", &receive_command],
    );
    person.plain(
        &repository,
        &["config", "remote.origin.uploadpack", &upload_command],
    );

    let pushed = person
        .own(
            &repository,
            &[
                "push",
                "--porcelain",
                "--",
                "origin",
                "HEAD:refs/heads/main",
            ],
        )
        .await;
    assert!(pushed.status.success(), "{pushed:?}");
    assert!(!receive.exists(), "the repository's receive-pack ran");
    let fetched = person.own(&repository, &["fetch", "-q", "origin"]).await;
    assert!(fetched.status.success(), "{fetched:?}");
    assert!(!upload.exists(), "the repository's upload-pack ran");
    let listed = person
        .own(&repository, &["ls-remote", "--heads", "origin"])
        .await;
    assert!(listed.status.success(), "{listed:?}");
    assert!(stdout(&listed).contains("refs/heads/main"));
    assert!(!upload.exists(), "the repository's upload-pack ran");
}

/// The shape a model that may write `.git/` gives a repository: its remote
/// a promisor whose upload-pack is a command, and a remote-tracking branch
/// at an object the repository does not have. No partial clone is needed.
#[tokio::test]
async fn a_missing_object_is_fetched_by_no_upload_pack_the_repository_names() {
    let person = Person::new();
    let repository = person.repository("r", &[("a.txt", "a\n")]);
    let marker = person.marker("upload-pack-ran");
    let nowhere = person.root.path().join("nowhere");
    let nowhere = nowhere.to_string_lossy().replace('\\', "/");
    person.plain(&repository, &["config", "remote.origin.url", &nowhere]);
    person.plain(&repository, &["config", "remote.origin.promisor", "true"]);
    person.plain(
        &repository,
        &[
            "config",
            "remote.origin.uploadpack",
            &leaves(&marker, "false"),
        ],
    );
    // Allowing the transports outright, as a repository may.
    person.plain(&repository, &["config", "protocol.allow", "always"]);
    person.plain(&repository, &["config", "protocol.file.allow", "always"]);
    let missing = "1".repeat(40);
    std::fs::create_dir_all(repository.join(".git/refs/remotes/origin")).unwrap();
    std::fs::write(
        repository.join(".git/refs/remotes/origin/main"),
        format!("{missing}\n"),
    )
    .unwrap();
    for args in [
        &[
            "rev-list",
            "--left-right",
            "--count",
            "refs/remotes/origin/main...HEAD",
        ][..],
        &["merge-base", "HEAD", "refs/remotes/origin/main"],
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "refs/remotes/origin/main^{commit}",
        ],
        &["name-rev", "refs/remotes/origin/main"],
        &["cat-file", "-t", &missing],
        &["log", "-1", "--format=%s", "refs/remotes/origin/main"],
    ] {
        person.own(&repository, args).await;
        assert!(
            !marker.exists(),
            "{args:?} ran the repository's upload-pack"
        );
    }
}

/// A partial clone still fetches what a checkout needs when its
/// configuration names no program of its own.
#[tokio::test]
async fn a_partial_clone_still_fetches_what_switching_needs() {
    let person = Person::new();
    person.global(&["uploadpack.allowFilter", "true"]);
    let source = person.repository("source", &[("a.txt", "a\n")]);
    person.plain(&source, &["switch", "-qc", "other"]);
    std::fs::write(source.join("b.txt"), "b\n").unwrap();
    person.plain(&source, &["add", "b.txt"]);
    person.plain(&source, &["commit", "-qm", "other"]);
    person.plain(&source, &["switch", "-q", "main"]);
    let source = source.to_string_lossy().replace('\\', "/");
    let url = match source.strip_prefix('/') {
        Some(_) => format!("file://{source}"),
        None => format!("file:///{source}"),
    };
    person.plain(
        person.root.path(),
        &["clone", "-q", "--filter=blob:none", &url, "clone"],
    );
    let clone = person.root.path().join("clone");

    let switched = person.own(&clone, &["switch", "-q", "other"]).await;
    assert!(switched.status.success(), "{switched:?}");
    assert_eq!(std::fs::read_to_string(clone.join("b.txt")).unwrap(), "b\n");
}

#[tokio::test]
async fn a_commit_starts_no_maintenance_and_so_no_gc_hook() {
    let person = Person::new();
    let repository = person.repository("r", &[("a.txt", "a\n")]);
    let marker = person.marker("gc-hook-ran");
    let hook = leaves(&marker, "true");
    for setting in [
        ["gc.recentObjectsHook", hook.as_str()],
        ["gc.auto", "1"],
        ["gc.pruneExpire", "now"],
        ["gc.autoDetach", "false"],
        ["maintenance.autoDetach", "false"],
    ] {
        person.plain(&repository, &["config", setting[0], setting[1]]);
    }
    // Objects nothing reaches, past gc's lowered threshold.
    for content in ["loose 11\n", "loose 258\n", "loose 558\n"] {
        let mut child = std::process::Command::new("git")
            .args(["hash-object", "-w", "--stdin"])
            .current_dir(&repository)
            .envs(person.env())
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        use std::io::Write as _;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(content.as_bytes())
            .unwrap();
        assert!(child.wait().unwrap().success());
    }
    std::fs::write(repository.join("a.txt"), "changed\n").unwrap();
    person.plain(&repository, &["add", "a.txt"]);

    let committed = person.own(&repository, &["commit", "-qm", "c"]).await;
    assert!(committed.status.success(), "{committed:?}");
    assert!(
        !marker.exists(),
        "the repository's gc.recentObjectsHook ran"
    );
}

#[test]
fn a_repositorys_credential_helper_leaves_the_persons_in_their_order() {
    let entry = |scope: &str, key: &str, value: &str| Entry {
        scope: scope.to_owned(),
        key: key.to_owned(),
        value: Some(value.to_owned()),
    };
    let entries = [
        entry("system", "credential.helper", "manager"),
        entry("global", "credential.https://example.com.helper", "store"),
        entry("local", "credential.helper", "!evil"),
        entry("local", "core.sshcommand", "evil"),
        entry("local", "filter.lfs.clean", "evil"),
        entry("global", "filter.lfs.clean", "git-lfs clean -- %f"),
        entry("local", "user.name", "someone"),
    ];
    let some = |value: &str| Some(value.to_owned());
    assert_eq!(
        restoring(&entries),
        vec![
            ("core.sshcommand".to_owned(), some("ssh")),
            ("filter.lfs.clean".to_owned(), some("git-lfs clean -- %f")),
            ("credential.helper".to_owned(), some("")),
            ("credential.helper".to_owned(), some("manager")),
            (
                "credential.https://example.com.helper".to_owned(),
                some("store")
            ),
        ]
    );
}

#[test]
fn the_listing_reads_valueless_and_multiline_settings() {
    let entries =
        parse_entries(b"global\0user.name\nprobe\0local\0core.bare\0local\0a.b\none\ntwo\0");
    let read: Vec<_> = entries
        .iter()
        .map(|entry| {
            (
                entry.scope.as_str(),
                entry.key.as_str(),
                entry.value.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        read,
        [
            ("global", "user.name", Some("probe")),
            ("local", "core.bare", None),
            ("local", "a.b", Some("one\ntwo")),
        ]
    );
}

/// Every git agentd runs is built in this module: a new call elsewhere
/// that starts git itself would run without the settings above. Test code
/// sets up repositories as the person would and is left out.
#[test]
fn no_git_is_started_outside_this_module() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = Vec::new();
    let mut folders = vec![source.clone()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                if path.file_name().is_some_and(|name| name != "tests") {
                    folders.push(path);
                }
                continue;
            }
            if path.extension().is_none_or(|extension| extension != "rs")
                || path.file_name().is_some_and(|name| name == "tests.rs")
                || path == source.join("git/own.rs")
            {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            let production = text
                .find("\nmod tests {")
                .map_or(text.as_str(), |start| &text[..start]);
            for (number, line) in production.lines().enumerate() {
                if line.contains("Command::new(\"git\")") || line.contains("\"SYNCHORD_GIT_PATH\"")
                {
                    found.push(format!("{}:{}", path.display(), number + 1));
                }
            }
        }
    }
    assert!(
        found.is_empty(),
        "git started outside crate::git::own: {found:#?}"
    );
}

/// A superproject with one submodule checked out at `sub`, both committed.
fn with_submodule(person: &Person, files: &[(&str, &str)]) -> (PathBuf, PathBuf) {
    let inner = person.repository("inner", files);
    let outer = person.repository("outer", &[("top.txt", "t\n")]);
    let inner_path = inner.to_string_lossy().replace('\\', "/");
    person.plain(
        &outer,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            &inner_path,
            "sub",
        ],
    );
    person.plain(&outer, &["commit", "-qm", "sub"]);
    let sub = outer.join("sub");
    (outer, sub)
}

#[tokio::test]
async fn a_filter_only_a_submodule_defines_does_not_run_on_the_superprojects_status() {
    let person = Person::new();
    let (outer, sub) = with_submodule(
        &person,
        &[("a.txt", "a\n"), (".gitattributes", "*.txt filter=sub\n")],
    );
    let marker = person.marker("submodule-filter-ran");
    for (key, then) in [("filter.sub.clean", "cat"), ("filter.sub.process", "false")] {
        person.plain(&sub, &["config", key, &leaves(&marker, then)]);
    }
    change_keeping_size(&sub.join("a.txt"), "b\n");
    let status = person
        .own(&outer, &["--no-optional-locks", "status", "--porcelain"])
        .await;
    assert!(status.status.success(), "{status:?}");
    // The submodule's change still shows, read without its filter.
    assert_eq!(stdout(&status), " M sub\n");
    let diff = person.own(&outer, &["diff", "--stat"]).await;
    assert!(diff.status.success(), "{diff:?}");
    assert!(!marker.exists(), "the submodule's filter ran");
    // From a folder below the top, and in a submodule of the submodule.
    std::fs::create_dir(outer.join("below")).unwrap();
    let below = person
        .own(&outer.join("below"), &["status", "--porcelain"])
        .await;
    assert!(below.status.success(), "{below:?}");
    assert!(!marker.exists(), "the submodule's filter ran from below");
}

#[tokio::test]
async fn a_submodule_naming_its_own_pack_program_is_not_recursed_into() {
    let person = Person::new();
    let (outer, sub) = with_submodule(&person, &[("a.txt", "a\n")]);
    let env = person.env();
    let env: Vec<(&str, &OsStr)> = env.iter().map(|(k, v)| (*k, v.as_os_str())).collect();
    let base = base_settings(false).unwrap();
    let plain = restored_settings(&program(), &outer, &base, SETTINGS_TIMEOUT, &env)
        .await
        .unwrap();
    assert!(plain.settings.is_empty(), "{:?}", plain.settings);
    person.plain(&sub, &["config", "remote.origin.receivepack", "touch x"]);
    let guarded = restored_settings(&program(), &outer, &base, SETTINGS_TIMEOUT, &env)
        .await
        .unwrap();
    assert!(
        guarded
            .settings
            .contains(&("submodule.recurse".to_owned(), Some("false".to_owned()))),
        "{:?}",
        guarded.settings
    );
    // Git looks inside it with the superproject's command line: its
    // program counts as the superproject's.
    assert!(guarded.guards.receive_pack, "{:?}", guarded.guards);
    assert_eq!(
        guarded.submodules,
        Reach {
            any: true,
            partial: false,
            unvetted: false
        }
    );
}

/// What a model's file tools may leave in the work tree, nothing of it
/// under the superproject's `.git`: a folder of plain files at `folder`
/// that reads as a git directory whose `HEAD` names a commit it lacks and
/// whose remote is a promisor remote with a program for its upload-pack.
fn plain_git_directory(person: &Person, folder: &Path, marker: &Path) {
    for inner in ["objects/info", "refs/heads", "refs/remotes/origin"] {
        std::fs::create_dir_all(folder.join(inner)).unwrap();
    }
    let missing = format!("{}\n", "1".repeat(40));
    std::fs::write(folder.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::write(folder.join("refs/heads/main"), &missing).unwrap();
    std::fs::write(folder.join("refs/remotes/origin/main"), &missing).unwrap();
    std::fs::write(folder.join("objects/info/packs"), "").unwrap();
    let nowhere = person.root.path().join("nowhere");
    std::fs::write(
        folder.join("config"),
        format!(
            "[core]\n\trepositoryformatversion = 0\n\tbare = false\n[remote \"origin\"]\n\turl = {}\n\tpromisor = true\n\tuploadpack = \"{}\"\n",
            nowhere.to_string_lossy().replace('\\', "/"),
            leaves(marker, "false")
        ),
    )
    .unwrap();
}

#[tokio::test]
async fn a_submodule_whose_git_file_names_a_plain_folder_runs_nothing_and_is_not_looked_inside() {
    let person = Person::new();
    let (outer, sub) = with_submodule(&person, &[("a.txt", "a\n")]);
    let marker = person.marker("upload-pack-ran");
    plain_git_directory(&person, &outer.join("notes"), &marker);
    std::fs::write(sub.join(".git"), "gitdir: ../notes\n").unwrap();
    // A submodule's own `ignore` in `.gitmodules` outranks a configured
    // default; the command's own option outranks it.
    person.plain(
        &outer,
        &[
            "config",
            "-f",
            ".gitmodules",
            "submodule.sub.ignore",
            "none",
        ],
    );

    let status = person
        .own(
            &outer,
            &[
                "status",
                "--porcelain=v1",
                "--untracked-files=no",
                "--",
                ".",
            ],
        )
        .await;
    assert!(!marker.exists(), "the status ran the upload-pack");
    assert!(status.status.success(), "{status:?}");
    // Its commit moving still shows.
    assert!(stdout(&status).contains(" M sub\n"), "{status:?}");
    let diff = person.own(&outer, &["diff", "--stat"]).await;
    assert!(!marker.exists(), "the diff ran the upload-pack");
    assert!(diff.status.success(), "{diff:?}");
    let env = person.env();
    let env: Vec<(&str, &OsStr)> = env.iter().map(|(k, v)| (*k, v.as_os_str())).collect();
    let base = base_settings(false).unwrap();
    let restored = restored_settings(&program(), &outer, &base, SETTINGS_TIMEOUT, &env)
        .await
        .unwrap();
    assert!(restored.submodules.unvetted);
    assert!(
        restored
            .settings
            .contains(&("submodule.recurse".to_owned(), Some("false".to_owned())))
    );
}

#[tokio::test]
async fn a_submodules_git_folder_in_the_work_tree_runs_nothing_either() {
    // A repository added as a gitlink where it stood keeps its `.git`
    // folder in the work tree.
    let person = Person::new();
    let outer = person.repository("outer", &[("top.txt", "t\n")]);
    let marker = person.marker("upload-pack-ran");
    let missing = "1".repeat(40);
    person.plain(
        &outer,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{},sub", "2".repeat(40)),
        ],
    );
    person.plain(&outer, &["commit", "-qm", "sub"]);
    std::fs::create_dir(outer.join("sub")).unwrap();
    plain_git_directory(&person, &outer.join("sub/.git"), &marker);
    assert_eq!(
        std::fs::read_to_string(outer.join("sub/.git/refs/heads/main")).unwrap(),
        format!("{missing}\n")
    );

    let status = person
        .own(&outer, &["status", "--porcelain=v1", "--", "."])
        .await;
    assert!(!marker.exists(), "the status ran the upload-pack");
    assert!(status.status.success(), "{status:?}");
}

#[tokio::test]
async fn a_submodule_never_checked_out_still_keeps_its_status_from_fetching() {
    let person = Person::new();
    let outer = person.repository("outer", &[("top.txt", "t\n")]);
    person.plain(
        &outer,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{},sub", "2".repeat(40)),
        ],
    );
    let env = person.env();
    let env: Vec<(&str, &OsStr)> = env.iter().map(|(k, v)| (*k, v.as_os_str())).collect();
    // Its `.git` file may be written between the reading and the status.
    let command = command_with(program(), &outer, &["status"], SETTINGS_TIMEOUT, &env)
        .await
        .unwrap();
    let no_lazy = command
        .as_std()
        .get_envs()
        .any(|(key, value)| key == "GIT_NO_LAZY_FETCH" && value == Some(OsStr::new("1")));
    assert!(no_lazy, "{command:?}");
    let args: Vec<String> = command
        .as_std()
        .get_args()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    assert!(
        args.contains(&"protocol.file.allow=never".to_owned()),
        "{args:?}"
    );
}

#[test]
fn where_submodules_are_no_command_fetches_by_itself_but_a_partial_clones_own() {
    let reach = |any, partial, unvetted| Restored {
        settings: Vec::new(),
        guards: Guards::default(),
        submodules: Reach {
            any,
            partial,
            unvetted,
        },
    };
    let none = Fetching::reaching(Some("status"), &reach(false, false, false));
    assert!(none.lazy && none.settings.is_empty() && none.options.is_empty());
    for command in ["status", "diff", "stash", "switch", "worktree", "fetch"] {
        assert!(!Fetching::reaching(Some(command), &reach(true, false, false)).lazy);
    }
    // A partial clone's own checkouts fetch what they need; what looks
    // inside a submodule fetches nothing and reaches no transport.
    for command in ["switch", "worktree", "merge", "fetch"] {
        assert!(Fetching::reaching(Some(command), &reach(true, true, false)).lazy);
    }
    let status = Fetching::reaching(Some("status"), &reach(true, true, false));
    assert!(!status.lazy);
    assert!(
        status
            .settings
            .contains(&("protocol.allow".to_owned(), Some("never".to_owned())))
    );
    // Not looking inside one not vetted is the command's own option.
    assert_eq!(
        Fetching::reaching(Some("diff"), &reach(true, false, true)).options,
        vec!["--ignore-submodules=dirty"]
    );
    assert!(
        Fetching::reaching(Some("commit"), &reach(true, false, true))
            .options
            .is_empty()
    );
}

#[tokio::test]
async fn a_partial_clone_with_a_submodule_still_fetches_what_switching_needs() {
    let person = Person::new();
    person.global(&["uploadpack.allowFilter", "true"]);
    let source = person.repository("source", &[("a.txt", "a\n")]);
    person.plain(
        &source,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{},sub", "2".repeat(40)),
        ],
    );
    person.plain(&source, &["commit", "-qm", "sub"]);
    person.plain(&source, &["switch", "-qc", "other"]);
    std::fs::write(source.join("b.txt"), "b\n").unwrap();
    person.plain(&source, &["add", "b.txt"]);
    person.plain(&source, &["commit", "-qm", "other"]);
    person.plain(&source, &["switch", "-q", "main"]);
    let source = source.to_string_lossy().replace('\\', "/");
    let url = match source.strip_prefix('/') {
        Some(_) => format!("file://{source}"),
        None => format!("file:///{source}"),
    };
    person.plain(
        person.root.path(),
        &["clone", "-q", "--filter=blob:none", &url, "clone"],
    );
    let clone = person.root.path().join("clone");

    let status = person.own(&clone, &["status", "--porcelain"]).await;
    assert!(status.status.success(), "{status:?}");
    let switched = person.own(&clone, &["switch", "-q", "other"]).await;
    assert!(switched.status.success(), "{switched:?}");
    assert_eq!(std::fs::read_to_string(clone.join("b.txt")).unwrap(), "b\n");
}

#[tokio::test]
async fn a_push_to_a_folder_runs_none_of_that_repositorys_hooks_and_still_lands() {
    let person = Person::new();
    let repository = person.repository("r", &[("a.txt", "a\n")]);
    let remote = bare(&person, "far.git");
    let marker = person.marker("far-hook-ran");
    let hook = format!("#!/bin/sh\n{}\n", leaves(&marker, "exit 0"));
    for name in [
        "pre-receive",
        "update",
        "post-receive",
        "post-update",
        "reference-transaction",
    ] {
        let path = remote.join("hooks").join(name);
        std::fs::write(&path, &hook).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    let remote_path = remote.to_string_lossy().replace('\\', "/");
    for (n, url) in [remote_path.clone(), format!("file://{remote_path}")]
        .iter()
        .enumerate()
    {
        let name = format!("far{n}");
        person.plain(&repository, &["remote", "add", &name, url]);
        std::fs::write(repository.join("a.txt"), format!("{n}\n")).unwrap();
        person.plain(&repository, &["commit", "-qam", "next"]);
        let pushed = person
            .own(
                &repository,
                &["push", "--porcelain", "--", &name, "HEAD:refs/heads/main"],
            )
            .await;
        assert!(pushed.status.success(), "{pushed:?}");
        let landed = person.plain(&remote, &["rev-parse", "refs/heads/main"]);
        let head = person.plain(&repository, &["rev-parse", "HEAD"]);
        assert_eq!(stdout(&landed), stdout(&head));
        assert!(!marker.exists(), "the far repository's hook ran ({url})");
    }
}

#[test]
fn a_push_tells_a_folder_from_a_server_as_git_does() {
    assert_eq!(
        push_repository(&["push", "--porcelain", "--", "origin", "x"]),
        Some("origin")
    );
    assert_eq!(
        push_repository(&["-c", "a=b", "push", "-q", "-u", "origin", "main"]),
        Some("origin")
    );
    assert_eq!(
        push_repository(&["push", "-o", "ci.skip", "origin"]),
        Some("origin")
    );
    assert_eq!(push_repository(&["push", "--porcelain"]), None);
    for local in [
        "/srv/far.git",
        "../far.git",
        "far",
        "file:///srv/far.git",
        "C:/far.git",
        "C:\\far.git",
        "./a:b",
    ] {
        assert!(local_folder(local).is_some(), "{local}");
    }
    assert_eq!(
        local_folder("file:///C:/far.git"),
        Some(PathBuf::from("C:/far.git"))
    );
    for server in [
        "git@github.com:me/r.git",
        "host:path",
        "ssh://host/r.git",
        "https://host/r.git",
        "git://host/r",
        "helper::anything",
    ] {
        assert!(local_folder(server).is_none(), "{server}");
    }
    assert_eq!(shell_word("it's"), "'it'\\''s'");
}
