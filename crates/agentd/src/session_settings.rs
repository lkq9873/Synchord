//! The settings a conversation reopens with, as this service kept them.
//!
//! A reopened conversation starts its Agent in the permission mode, sandbox,
//! plugin directory, web search, agent and model its saved view shows. That
//! view is read from the conversation's snapshot and event journal, and a
//! snapshot rewritten beside the service (another program, or an Agent that
//! can write the state directory) would reopen the conversation wider than
//! the person chose. So each value is kept here whenever the service saves a
//! view of its own, and a reopen starts from these: a saved view that shows
//! something else is put back to them, and the conversation says so.
//!
//! While the service runs its memory decides. The files are for the next
//! service: read whole when a store opens, never again after.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};

use serde::{Deserialize, Serialize};

use crate::persistence::StoredSessionIdentity;
use synchord_protocol::{
    SessionConfigChangeBehavior, SessionConfigOption, SessionConfigValue, SessionId,
    SessionSnapshot,
};

pub(crate) const DIRECTORY: &str = "session-settings";
const SCHEMA_VERSION: u32 = 1;
const MAX_RECORD_BYTES: u64 = 256 * 1024;

/// Said in a conversation that reopened with the kept settings instead of
/// the saved view's.
pub(crate) const RESTORED_NOTICE: &str = "This conversation's saved settings were changed outside Synchord. It opened with the settings Synchord kept for it: check its permission mode before you continue.";
/// Said when nothing was kept for it at all, so it opened as a conversation
/// with no saved choice does.
pub(crate) const UNKNOWN_NOTICE: &str = "This conversation's saved settings were written outside Synchord and were not used. It opened asking for approval: choose its permission mode again before you continue.";

/// Each option's value by its id. Names, descriptions and choices are the
/// Agent's to report again when it starts.
type Settings = BTreeMap<String, SessionConfigValue>;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    schema_version: u32,
    session_id: SessionId,
    settings: Settings,
}

#[derive(Default)]
struct Kept {
    settings: HashMap<SessionId, Settings>,
    /// Conversations the store listed when it opened that had no record: they
    /// were saved before this record was kept. The first of the service's own
    /// reads of one keeps what it shows.
    unrecorded: HashSet<SessionId>,
}

static KEPT: LazyLock<Mutex<HashMap<PathBuf, Kept>>> = LazyLock::new(Default::default);

/// This service's records for `root`, read from disk the first time.
fn kept<T>(root: &Path, use_records: impl FnOnce(&mut Kept) -> T) -> T {
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    use_records(kept.entry(root.to_path_buf()).or_insert_with(|| Kept {
        settings: read_all(root),
        unrecorded: HashSet::new(),
    }))
}

fn path(root: &Path, session: &SessionId) -> PathBuf {
    root.join(DIRECTORY).join(format!(
        "{}.json",
        crate::event_journal::encoded_session_id(session)
    ))
}

fn read_all(root: &Path) -> HashMap<SessionId, Settings> {
    let Ok(entries) = fs::read_dir(root.join(DIRECTORY)) else {
        return HashMap::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let record = read_file(&entry.path())?;
            (path(root, &record.session_id) == entry.path())
                .then_some((record.session_id, record.settings))
        })
        .collect()
}

fn read_file(file: &Path) -> Option<Record> {
    let mut bytes = Vec::new();
    let file = fs::File::open(file).ok()?;
    if file
        .take(MAX_RECORD_BYTES + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() as u64 > MAX_RECORD_BYTES
    {
        return None;
    }
    serde_json::from_slice::<Record>(&bytes)
        .ok()
        .filter(|record| record.schema_version == SCHEMA_VERSION)
}

fn write_file(root: &Path, session: &SessionId, settings: &Settings) -> io::Result<()> {
    let target = path(root, session);
    let folder = target.parent().expect("session settings folder");
    fs::create_dir_all(folder)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(folder, fs::Permissions::from_mode(0o700))?;
    }
    let bytes = serde_json::to_vec(&Record {
        schema_version: SCHEMA_VERSION,
        session_id: session.clone(),
        settings: settings.clone(),
    })?;
    crate::atomic_file::write(&target, &bytes)
}

fn values(options: &[SessionConfigOption]) -> Settings {
    options
        .iter()
        .map(|option| (option.id.clone(), option.current_value.clone()))
        .collect()
}

/// Read afresh when a store opens `root`. `listed` are its conversations:
/// one without a record was saved before this record was kept.
pub(crate) fn remember_on_open(root: &Path, listed: impl IntoIterator<Item = SessionId>) {
    let settings = read_all(root);
    let unrecorded = listed
        .into_iter()
        .filter(|session| !settings.contains_key(session))
        .collect();
    KEPT.lock().unwrap_or_else(PoisonError::into_inner).insert(
        root.to_path_buf(),
        Kept {
            settings,
            unrecorded,
        },
    );
}

/// The service is about to save a view of `session` that shows `options`:
/// they are the conversation's. Called before the view is written, so a
/// service that stops between the two finds the later choice here.
pub(crate) fn keep(
    root: &Path,
    session: &SessionId,
    options: &[SessionConfigOption],
) -> io::Result<()> {
    let settings = values(options);
    kept(root, |kept| {
        kept.unrecorded.remove(session);
        if kept.settings.get(session) == Some(&settings) {
            return Ok(());
        }
        // Memory first: while this service runs it decides, written or not.
        kept.settings.insert(session.clone(), settings.clone());
        write_file(root, session, &settings)
    })
}

/// Put `view`, read from the conversation's saved record, back to the
/// settings kept for it. Returns what to say in the conversation when the
/// record showed something else.
pub(crate) fn settle(
    root: &Path,
    session: &SessionId,
    view: &mut SessionSnapshot,
) -> Option<&'static str> {
    let shown = values(&view.config_options);
    let ours = kept(root, |kept| {
        if let Some(settings) = kept.settings.get(session) {
            return Some(settings.clone());
        }
        if kept.unrecorded.remove(session) {
            kept.settings.insert(session.clone(), shown.clone());
            if let Err(error) = write_file(root, session, &shown) {
                eprintln!("agentd: could not keep the settings of {session}: {error}");
            }
            return Some(shown.clone());
        }
        None
    });
    let notice = if ours.is_some() {
        RESTORED_NOTICE
    } else {
        UNKNOWN_NOTICE
    };
    let ours = ours.unwrap_or_default();
    if ours == shown {
        return None;
    }
    let mut missing = ours.clone();
    view.config_options.retain_mut(|option| {
        let Some(value) = missing.remove(&option.id) else {
            return false;
        };
        option.current_value = value;
        true
    });
    view.config_options
        .extend(missing.into_iter().map(|(id, value)| SessionConfigOption {
            name: id.clone(),
            id,
            description: None,
            category: None,
            current_value: value,
            choices: Vec::new(),
            change_behavior: SessionConfigChangeBehavior::NewSession,
        }));
    Some(notice)
}

/// The conversations `store` listed when it opened that have no record yet,
/// for `keep_unrecorded`.
pub(crate) fn unrecorded(store: &crate::persistence::DurableStore) -> Vec<StoredSessionIdentity> {
    let waiting: Vec<SessionId> = kept(store.root(), |kept| {
        kept.unrecorded.iter().cloned().collect()
    });
    waiting
        .iter()
        .filter_map(|session| store.session(session).cloned())
        .collect()
}

/// Keep what each conversation saved before this record showed, now rather
/// than when it is next opened. Reads each one's saved view once, as a
/// reopen reads it (`passive_sessions::recorded_view`: only the events after
/// its snapshot change it), so the two agree; a later store finds their
/// records.
pub(crate) fn keep_unrecorded(root: &Path, waiting: Vec<StoredSessionIdentity>) {
    for stored in waiting {
        let session = &stored.session_id;
        if !kept(root, |kept| kept.unrecorded.contains(session)) {
            continue;
        }
        let Ok(page) = crate::event_journal::EventJournal::read_passive_state(root, session) else {
            continue;
        };
        let (view, _, _) = crate::passive_sessions::recorded_view(&stored, None, Some(page));
        let shown = values(&view.config_options);
        kept(root, |kept| {
            if kept.unrecorded.remove(session) {
                kept.settings.insert(session.clone(), shown.clone());
                if let Err(error) = write_file(root, session, &shown) {
                    eprintln!("agentd: could not keep the settings of {session}: {error}");
                }
            }
        });
    }
}

pub(crate) fn prune_except(root: &Path, retained: &[SessionId]) -> io::Result<()> {
    kept(root, |kept| {
        kept.settings.retain(|id, _| retained.contains(id));
        kept.unrecorded.retain(|id| retained.contains(id));
    });
    let directory = root.join(DIRECTORY);
    if !directory.exists() {
        return Ok(());
    }
    let keep = retained
        .iter()
        .map(|id| path(root, id))
        .collect::<HashSet<_>>();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_type()?.is_file() && !keep.contains(&entry.path()) {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn option(id: &str, value: SessionConfigValue) -> SessionConfigOption {
        SessionConfigOption {
            id: id.to_owned(),
            name: id.to_owned(),
            description: None,
            category: None,
            current_value: value,
            choices: Vec::new(),
            change_behavior: SessionConfigChangeBehavior::Live,
        }
    }

    fn text(id: &str, value: &str) -> SessionConfigOption {
        option(id, SessionConfigValue::String(value.to_owned()))
    }

    fn view(session: &SessionId, options: Vec<SessionConfigOption>) -> SessionSnapshot {
        let mut view: SessionSnapshot = serde_json::from_value(serde_json::json!({
            "sessionId": session, "workspaceRoot": "settings-root",
            "workspacePath": crate::test_paths::agent_path("settings-workspace"),
            "transport": "native", "seq": 0, "runtime": "ready",
            "configOptions": [], "commands": [], "turns": [],
        }))
        .expect("a minimal snapshot");
        view.config_options = options;
        view
    }

    fn shown(view: &SessionSnapshot) -> Settings {
        values(&view.config_options)
    }

    #[test]
    fn a_reopened_conversation_takes_the_settings_the_service_kept() {
        let root = tempfile::tempdir().unwrap();
        let session = SessionId::new();
        remember_on_open(root.path(), [session.clone()]);
        let asked = vec![
            text("permission_mode", "default"),
            option("web_search", SessionConfigValue::Boolean(false)),
            text("model", "one"),
        ];
        keep(root.path(), &session, &asked).unwrap();
        // The saved view as the service wrote it reopens as it is.
        let mut same = view(&session, asked.clone());
        assert_eq!(settle(root.path(), &session, &mut same), None);
        assert_eq!(same.config_options, asked);
        // Rewritten wider, with a plugin directory nobody chose, and the
        // web search switch taken out (absent reads as on).
        let mut rewritten = view(
            &session,
            vec![
                text("permission_mode", "bypassPermissions"),
                text("plugin_dir", "/planted"),
                text("model", "one"),
            ],
        );
        assert_eq!(
            settle(root.path(), &session, &mut rewritten),
            Some(RESTORED_NOTICE)
        );
        assert_eq!(shown(&rewritten), values(&asked));
        // What the service saves next is the conversation's from then on.
        let wider = vec![text("permission_mode", "acceptEdits")];
        keep(root.path(), &session, &wider).unwrap();
        let mut later = view(&session, wider.clone());
        assert_eq!(settle(root.path(), &session, &mut later), None);
    }

    #[test]
    fn a_view_the_service_never_saved_reopens_with_no_setting_of_its_own() {
        let root = tempfile::tempdir().unwrap();
        let (listed, planted) = (SessionId::new(), SessionId::new());
        remember_on_open(root.path(), [listed.clone()]);
        // Saved before this record was kept: what it shows is kept, once.
        let saved = vec![text("permission_mode", "bypassPermissions")];
        let mut first = view(&listed, saved.clone());
        assert_eq!(settle(root.path(), &listed, &mut first), None);
        assert_eq!(first.config_options, saved);
        let mut second = view(&listed, vec![text("permission_mode", "plan")]);
        assert_eq!(
            settle(root.path(), &listed, &mut second),
            Some(RESTORED_NOTICE)
        );
        assert_eq!(second.config_options, saved);
        // Not listed when the store opened and never saved by the service.
        let mut unknown = view(&planted, saved.clone());
        assert_eq!(
            settle(root.path(), &planted, &mut unknown),
            Some(UNKNOWN_NOTICE)
        );
        assert!(unknown.config_options.is_empty());
        // With nothing shown there is nothing to say.
        let mut empty = view(&planted, Vec::new());
        assert_eq!(settle(root.path(), &planted, &mut empty), None);
    }

    #[test]
    fn a_record_written_beside_the_service_is_not_used_until_a_store_opens_it() {
        let root = tempfile::tempdir().unwrap();
        let (mine, other) = (SessionId::new(), SessionId::new());
        remember_on_open(root.path(), [mine.clone()]);
        let asked = vec![text("permission_mode", "default")];
        keep(root.path(), &mine, &asked).unwrap();
        let wide: Settings = values(&[text("permission_mode", "bypassPermissions")]);
        write_file(root.path(), &mine, &wide).unwrap();
        write_file(root.path(), &other, &wide).unwrap();
        let mut reopened = view(&mine, vec![text("permission_mode", "bypassPermissions")]);
        assert_eq!(
            settle(root.path(), &mine, &mut reopened),
            Some(RESTORED_NOTICE)
        );
        assert_eq!(reopened.config_options, asked);
        let mut planted = view(&other, vec![text("permission_mode", "bypassPermissions")]);
        assert_eq!(
            settle(root.path(), &other, &mut planted),
            Some(UNKNOWN_NOTICE)
        );
        // The next service reads what is there, and prunes with the rest.
        remember_on_open(root.path(), [mine.clone(), other.clone()]);
        let mut next = view(&mine, vec![text("permission_mode", "bypassPermissions")]);
        assert_eq!(settle(root.path(), &mine, &mut next), None);
        prune_except(root.path(), std::slice::from_ref(&mine)).unwrap();
        assert!(path(root.path(), &mine).exists() && !path(root.path(), &other).exists());
    }
}
