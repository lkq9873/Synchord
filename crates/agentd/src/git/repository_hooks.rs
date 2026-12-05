//! Whether the commands with which Synchord changes a repository at the
//! person's word run that repository's own Git hooks: the person's choice
//! (Settings → General → Git), off unless chosen.
//!
//! Off, agentd's git runs none of them ([`super::own`]): a model that may
//! write a repository's `.git` could put a hook there, which Synchord would
//! then run outside every sandbox and without any approval. On, a commit
//! or a branch switch from the changes panel, a push, a worktree made for a
//! conversation or a team member and a member merged back run them as the
//! person's own git would (husky's pre-commit and commit-msg, a pre-push,
//! Git LFS's); a read (the status the desktop asks for every few seconds, a
//! diff, a log) and Synchord's own bookkeeping (its refs, snapshots and
//! fetches) still run none.
//!
//! The choice is kept in its own file beside the durable state, as Claude
//! Code's request name is, and as the service first read it or last wrote
//! it: while the service runs, another program writing the file does not
//! turn the hooks on.

use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex, MutexGuard, PoisonError},
};

const FILE: &str = "git-hooks.json";

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Kept {
    repository: bool,
}

type Known = HashMap<PathBuf, Option<bool>>;
static KNOWN: LazyLock<Mutex<Known>> = LazyLock::new(Default::default);

fn known() -> MutexGuard<'static, Known> {
    KNOWN.lock().unwrap_or_else(PoisonError::into_inner)
}

fn read(root: &Path) -> Option<bool> {
    let bytes = std::fs::read(root.join(FILE)).ok()?;
    // An object and nothing else: serde would also read the struct out of a
    // list, by position.
    serde_json::from_slice::<serde_json::Value>(&bytes)
        .ok()
        .filter(serde_json::Value::is_object)
        .and_then(|value| serde_json::from_value::<Kept>(value).ok())
        .map(|kept| kept.repository)
}

/// The person's choice for the state folder `root`: `None` until one is
/// made, and for a file that cannot be read, which runs no hooks.
pub(crate) fn choice(root: &Path) -> Option<bool> {
    let mut known = known();
    if let Some(choice) = known.get(root) {
        return *choice;
    }
    let choice = read(root);
    known.insert(root.to_owned(), choice);
    choice
}

pub(crate) fn set_choice(root: &Path, repository: bool) -> io::Result<()> {
    if choice(root) == Some(repository) {
        return Ok(());
    }
    let bytes = serde_json::to_vec(&Kept { repository }).map_err(io::Error::other)?;
    crate::persistence::write_atomically(root, FILE, &bytes)?;
    known().insert(root.to_owned(), Some(repository));
    Ok(())
}

/// Whether this service's person chose to run the repositories' hooks.
#[cfg(not(test))]
pub(crate) fn on() -> bool {
    crate::persistence::state_directory().is_some_and(|root| choice(&root) == Some(true))
}

/// Unit tests keep away from the person's own state folder; a test of the
/// hooks says which way it runs them.
#[cfg(test)]
pub(crate) fn on() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_choice_is_kept_as_the_service_wrote_it() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(choice(root.path()), None);
        set_choice(root.path(), true).unwrap();
        assert_eq!(choice(root.path()), Some(true));
        assert_eq!(read(root.path()), Some(true));
        // Another program turning them off or on while the service runs
        // changes nothing until it starts again.
        std::fs::write(root.path().join(FILE), br#"{"repository":false}"#).unwrap();
        assert_eq!(choice(root.path()), Some(true));
        set_choice(root.path(), false).unwrap();
        std::fs::write(root.path().join(FILE), br#"{"repository":true}"#).unwrap();
        assert_eq!(choice(root.path()), Some(false));
    }

    #[test]
    fn an_unreadable_choice_runs_no_hooks() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join(FILE), b"[true]").unwrap();
        assert_eq!(choice(root.path()), None);
    }
}
