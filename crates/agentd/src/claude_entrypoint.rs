//! The name Claude Code's requests go out under.
//!
//! Claude Code labels every request with an entrypoint name (the
//! `x-anthropic-billing-header`'s `cc_entrypoint`, and the User-Agent). In the
//! non-interactive mode Synchord runs it in (`claude -p` with stream-json) it
//! picks `sdk-cli`, and Anthropic currently counts `sdk-cli` at about twice
//! the interactive CLI's share of the five-hour allowance for the same
//! requests: measured on one account at one time on 2026-11-21, and named
//! `synchord` the same launch counted as the CLI does
//! (anthropics/claude-code#97074).
//!
//! Whether Synchord names itself is the person's choice, off unless chosen:
//! Anthropic has not said whether the weighting is intended, nor whether a
//! tool may name its requests. The choice is kept in its own file beside the
//! durable state, as the title choices are, so a launch reads it without the
//! store's lock.

use std::{io, path::Path};
use tokio::process::Command;

const FILE: &str = "claude-entrypoint.json";
/// What the requests are named when the person chose Synchord's own name.
pub(crate) const NAME: &str = "synchord";
const VARIABLE: &str = "CLAUDE_CODE_ENTRYPOINT";

#[derive(serde::Deserialize, serde::Serialize)]
struct Kept {
    synchord: bool,
}

/// `None` until one is made, and for a file that cannot
/// be read, which leaves Claude Code's own name.
pub(crate) fn choice(root: &Path) -> Option<bool> {
    let bytes = std::fs::read(root.join(FILE)).ok()?;
    // An object and nothing else: serde would also read the struct out of a
    // list, by position.
    serde_json::from_slice::<serde_json::Value>(&bytes)
        .ok()
        .filter(serde_json::Value::is_object)
        .and_then(|value| serde_json::from_value::<Kept>(value).ok())
        .map(|kept| kept.synchord)
}

pub(crate) fn set_choice(root: &Path, synchord: bool) -> io::Result<()> {
    if choice(root) == Some(synchord) {
        return Ok(());
    }
    let bytes = serde_json::to_vec(&Kept { synchord }).map_err(io::Error::other)?;
    crate::persistence::write_atomically(root, FILE, &bytes)
}

/// Names a Claude Code process's requests as chosen. Not chosen, or chosen
/// off, removes any name the service inherited, so a service started from
/// inside another Claude session never passes that session's name on and
/// Claude Code names the requests itself.
pub(crate) fn apply(command: &mut Command, root: &Path) {
    if choice(root) == Some(true) {
        command.env(VARIABLE, NAME);
    } else {
        command.env_remove(VARIABLE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_is_kept_and_an_unreadable_one_is_no_choice() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(choice(root.path()), None);
        set_choice(root.path(), true).unwrap();
        assert_eq!(choice(root.path()), Some(true));
        set_choice(root.path(), false).unwrap();
        assert_eq!(choice(root.path()), Some(false));
        std::fs::write(root.path().join(FILE), b"[true]").unwrap();
        assert_eq!(choice(root.path()), None);
    }

    #[test]
    fn the_name_is_set_only_when_chosen_and_an_inherited_one_never_passes() {
        let root = tempfile::tempdir().unwrap();
        let named = |command: &Command| {
            command
                .as_std()
                .get_envs()
                .find(|(key, _)| *key == VARIABLE)
                .map(|(_, value)| value.map(|value| value.to_string_lossy().into_owned()))
        };
        for (chosen, expected) in [(None, None), (Some(false), None), (Some(true), Some(NAME))] {
            if let Some(chosen) = chosen {
                set_choice(root.path(), chosen).unwrap();
            }
            let mut command = Command::new("claude");
            command.env(VARIABLE, "claude-desktop");
            apply(&mut command, root.path());
            // `Some(None)` is a removal: the child gets no inherited name.
            assert_eq!(named(&command), Some(expected.map(str::to_owned)));
        }
    }
}
