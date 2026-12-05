//! Claude's desktop app lists its Claude Code conversations in a folder of its
//! own, `claude-code-sessions/<account>/<organization>/local_<id>.json`, each
//! naming its transcript. Deleting a conversation there takes it off that list
//! and leaves the transcript on disk (of 39 transcripts
//! the app had started, it still listed 11).

use std::{collections::HashSet, fs, path::Path};

use serde_json::Value;

const MAX_ENTRIES: usize = 20_000;
const MAX_ENTRY_BYTES: u64 = 4 * 1024 * 1024;
/// The fields of an entry that name its transcripts.
const TRANSCRIPT_FIELDS: [&str; 2] = ["cliSessionId", "lastAssistantCliSessionId"];

/// The transcripts the app lists now. `None` when the list cannot be trusted
/// (moved, unreadable, in a form not known here): nothing is hidden for it.
pub(super) fn read(root: &Path) -> Option<HashSet<String>> {
    let mut listed = HashSet::new();
    let mut entries = 0;
    for account in fs::read_dir(root).ok()?.flatten() {
        let Ok(organizations) = fs::read_dir(account.path()) else {
            continue;
        };
        for organization in organizations.flatten() {
            let Ok(files) = fs::read_dir(organization.path()) else {
                continue;
            };
            for file in files.flatten() {
                let name = file.file_name();
                let name = name.to_string_lossy();
                if !name.starts_with("local_") || !name.ends_with(".json") {
                    continue;
                }
                entries += 1;
                if entries > MAX_ENTRIES || file.metadata().ok()?.len() > MAX_ENTRY_BYTES {
                    return None;
                }
                let entry: Value = serde_json::from_slice(&fs::read(file.path()).ok()?).ok()?;
                let named = TRANSCRIPT_FIELDS
                    .iter()
                    .filter_map(|field| entry[*field].as_str())
                    .map(|id| listed.insert(id.to_owned()))
                    .count();
                if named == 0 {
                    return None;
                }
            }
        }
    }
    (entries > 0).then_some(listed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(root: &Path, name: &str, body: &str) {
        let folder = root.join("account").join("organization");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join(name), body).unwrap();
    }

    #[test]
    fn reads_the_transcripts_the_app_lists_and_ignores_its_other_files() {
        let root = tempfile::tempdir().unwrap();
        entry(
            root.path(),
            "local_a.json",
            r#"{"cliSessionId":"one","lastAssistantCliSessionId":"two"}"#,
        );
        entry(root.path(), "local_b.json", r#"{"cliSessionId":"three"}"#);
        entry(root.path(), "deleted_c", "1795000000000");
        entry(root.path(), "scheduled-tasks.json", "{}");
        let listed = read(root.path()).unwrap();
        assert_eq!(
            listed,
            HashSet::from(["one".into(), "two".into(), "three".into()])
        );
    }

    #[test]
    fn a_list_it_cannot_trust_hides_nothing() {
        let missing = tempfile::tempdir().unwrap();
        assert!(read(&missing.path().join("absent")).is_none());
        let empty = tempfile::tempdir().unwrap();
        entry(empty.path(), "deleted_c", "1795000000000");
        assert!(read(empty.path()).is_none());
        let broken = tempfile::tempdir().unwrap();
        entry(broken.path(), "local_a.json", "{not json");
        assert!(read(broken.path()).is_none());
        let unknown = tempfile::tempdir().unwrap();
        entry(unknown.path(), "local_a.json", r#"{"renamed":"one"}"#);
        assert!(read(unknown.path()).is_none());
    }
}
