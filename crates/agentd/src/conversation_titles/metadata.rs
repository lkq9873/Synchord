//! Optional title provenance/attempt markers beside the index. Old readers
//! keep reading the unchanged state schema; stale sidecars grant no authority.
use serde::{Deserialize, Serialize};
use std::{
    io,
    path::{Path, PathBuf},
};
use synchord_protocol::{SessionId, SessionTitleSource};

const DIRECTORY: &str = "conversation-titles";
#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    schema_version: u32,
    session_id: String,
    title_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source: Option<SessionTitleSource>,
    attempted: bool,
}
fn hash(title: &str) -> String {
    ring::digest::digest(&ring::digest::SHA256, title.as_bytes())
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn path(root: &Path, id: &SessionId) -> PathBuf {
    root.join(DIRECTORY).join(format!(
        "session-{}.json",
        crate::event_journal::encoded_session_id(id)
    ))
}
fn directory(root: &Path, create: bool) -> io::Result<std::path::PathBuf> {
    let dir = root.join(DIRECTORY);
    match std::fs::symlink_metadata(&dir) {
        Ok(m) if m.is_dir() && !m.file_type().is_symlink() => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if create {
                std::fs::create_dir(&dir)?;
            }
        }
        _ => return Err(io::Error::other("Invalid title metadata directory")),
    }
    Ok(dir)
}
fn read(root: &Path, id: &SessionId) -> io::Result<Option<Record>> {
    directory(root, false)?;
    let p = path(root, id);
    let meta = match std::fs::symlink_metadata(&p) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if !meta.is_file() || meta.file_type().is_symlink() || meta.len() > 4096 {
        return Err(io::Error::other("Invalid conversation title metadata"));
    }
    let record: Record = serde_json::from_slice(&std::fs::read(p)?).map_err(io::Error::other)?;
    if record.schema_version != 1 || record.session_id != id.as_str() {
        return Err(io::Error::other("Mismatched conversation title metadata"));
    }
    Ok(Some(record))
}
fn save(root: &Path, id: &SessionId, record: &Record) -> io::Result<()> {
    let dir = directory(root, true)?;
    let filename = path(root, id)
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    crate::persistence::write_atomically(
        &dir,
        &filename,
        &serde_json::to_vec(record).map_err(io::Error::other)?,
    )
}
pub(crate) fn source(root: &Path, id: &SessionId, title: &str) -> Option<SessionTitleSource> {
    read(root, id)
        .ok()
        .flatten()
        .filter(|r| r.title_hash == hash(title))
        .and_then(|r| r.source)
}
pub(crate) fn set_source(
    root: &Path,
    id: &SessionId,
    title: &str,
    source: SessionTitleSource,
) -> io::Result<()> {
    let attempted = match read(root, id) {
        Ok(record) => record.is_some_and(|r| r.attempted),
        Err(_) if source == SessionTitleSource::User => true,
        Err(error) => return Err(error),
    };
    save(
        root,
        id,
        &Record {
            schema_version: 1,
            session_id: id.as_str().into(),
            title_hash: hash(title),
            source: Some(source),
            attempted,
        },
    )
}
pub(crate) fn claim(root: &Path, id: &SessionId, title: &str) -> io::Result<bool> {
    let mut record = read(root, id)?.unwrap_or(Record {
        schema_version: 1,
        session_id: id.as_str().into(),
        title_hash: hash(title),
        ..Record::default()
    });
    if record.attempted || record.title_hash != hash(title) {
        return Ok(false);
    }
    record.attempted = true;
    save(root, id, &record)?;
    Ok(true)
}
/// What `settings.json` keeps: whether Codex is asked for a title (from
/// D-titles), whether Muse Code is, and which model and effort
/// each request uses. A choice that is not there has not been made: asking
/// reads that as on, and a model as automatic.
#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Choices {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    generate_session_titles: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    generate_muse_titles: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    title_models: Option<synchord_protocol::TitleModels>,
}

/// The settings file as it stands: `None` when there is none yet, and
/// `Some(None)` when what is there cannot be trusted, which reads as off.
fn choices(root: &Path) -> Option<Option<Choices>> {
    let Ok(dir) = directory(root, false) else {
        return Some(None);
    };
    let path = dir.join("settings.json");
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
        Ok(m) if m.is_file() && !m.file_type().is_symlink() && m.len() <= 4096 => {}
        _ => return Some(None),
    };
    // An object and nothing else: serde would also read a struct out of a
    // list, by position, and a list is no settings file of ours.
    Some(
        std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            .filter(serde_json::Value::is_object)
            .and_then(|value| serde_json::from_value::<Choices>(value).ok()),
    )
}
/// Codex's. A file that holds only another choice says nothing of this one:
/// that is unchosen, not off.
pub(crate) fn generation_choice(root: &Path) -> Option<bool> {
    match choices(root)? {
        None => Some(false),
        Some(kept) => kept.generate_session_titles,
    }
}
/// Muse Code's, the same.
pub(crate) fn muse_generation_choice(root: &Path) -> Option<bool> {
    match choices(root)? {
        None => Some(false),
        Some(kept) => kept.generate_muse_titles,
    }
}
/// The model and effort each request uses; automatic where nothing readable
/// says otherwise.
pub(crate) fn title_models(root: &Path) -> synchord_protocol::TitleModels {
    choices(root)
        .flatten()
        .and_then(|kept| kept.title_models)
        .unwrap_or_default()
}
pub(crate) fn protected(root: &Path, id: &SessionId, title: &str) -> bool {
    match read(root, id) {
        Ok(Some(record)) => {
            record.title_hash != hash(title) || record.source == Some(SessionTitleSource::User)
        }
        Ok(None) => !title.is_empty(),
        Err(_) => true,
    }
}
pub(crate) fn set_generation(root: &Path, enabled: bool) -> io::Result<()> {
    change(root, |kept| kept.generate_session_titles = Some(enabled))
}
pub(crate) fn set_muse_generation(root: &Path, enabled: bool) -> io::Result<()> {
    change(root, |kept| kept.generate_muse_titles = Some(enabled))
}
pub(crate) fn set_title_models(
    root: &Path,
    models: &synchord_protocol::TitleModels,
) -> io::Result<()> {
    // A choice of nothing is kept as no choice, so the file stays what an
    // older reader wrote where nobody chose a model.
    let chosen = |choice: &Option<synchord_protocol::TitleModelChoice>| {
        choice
            .clone()
            .filter(|choice| choice.model.is_some() || choice.effort.is_some())
    };
    let models = synchord_protocol::TitleModels {
        codex: chosen(&models.codex),
        muse: chosen(&models.muse),
    };
    let none = models == synchord_protocol::TitleModels::default();
    if none && title_models(root) == models {
        return Ok(());
    }
    change(root, |kept| kept.title_models = (!none).then_some(models))
}
/// One choice written, the others kept as they were. What could not be read
/// is not kept.
fn change(root: &Path, change: impl FnOnce(&mut Choices)) -> io::Result<()> {
    let mut kept = choices(root).flatten().unwrap_or_default();
    change(&mut kept);
    let dir = directory(root, true)?;
    crate::persistence::write_atomically(
        &dir,
        "settings.json",
        &serde_json::to_vec(&kept).map_err(io::Error::other)?,
    )
}
pub(crate) fn prune_except(root: &Path, retained: &[SessionId]) -> io::Result<()> {
    let dir = directory(root, false)?;
    if !dir.exists() {
        return Ok(());
    }
    let kept: std::collections::HashSet<_> = retained.iter().map(|id| path(root, id)).collect();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("session-")
            && name.ends_with(".json")
            && !kept.contains(&entry.path())
            && entry.file_type()?.is_file()
        {
            std::fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn provenance_is_hash_bound_and_attempts_are_never_reclaimed() {
        let dir = tempfile::tempdir().unwrap();
        let id = SessionId::new();
        assert!(claim(dir.path(), &id, "").unwrap());
        assert!(!claim(dir.path(), &id, "").unwrap());
        set_source(dir.path(), &id, "Topic", SessionTitleSource::Generated).unwrap();
        assert_eq!(
            source(dir.path(), &id, "Topic"),
            Some(SessionTitleSource::Generated)
        );
        assert_eq!(source(dir.path(), &id, "Edited by an older version"), None);
        assert!(!claim(dir.path(), &id, "Edited by an older version").unwrap());
        set_source(dir.path(), &id, "", SessionTitleSource::User).unwrap();
        assert_eq!(source(dir.path(), &id, ""), Some(SessionTitleSource::User));
        std::fs::write(path(dir.path(), &id), b"broken").unwrap();
        assert!(
            claim(dir.path(), &id, "").is_err(),
            "unreadable attempt evidence must not cause another model call"
        );
    }

    /// The model each request uses is kept beside the two switches and
    /// changes neither; no choice at all writes nothing.
    #[test]
    fn a_title_model_is_kept_beside_the_switches() {
        use synchord_protocol::{TitleModelChoice, TitleModels};
        let dir = tempfile::tempdir().unwrap();
        let settings = dir.path().join(DIRECTORY).join("settings.json");
        assert_eq!(title_models(dir.path()), TitleModels::default());
        // Automatic everywhere is no choice: nothing is written for it.
        set_title_models(dir.path(), &TitleModels::default()).unwrap();
        set_title_models(
            dir.path(),
            &TitleModels {
                codex: Some(TitleModelChoice::default()),
                muse: None,
            },
        )
        .unwrap();
        assert!(!settings.exists());

        set_muse_generation(dir.path(), false).unwrap();
        let chosen = TitleModels {
            codex: None,
            muse: Some(TitleModelChoice {
                model: Some("muse-spark-1.3".into()),
                effort: Some("low".into()),
            }),
        };
        set_title_models(dir.path(), &chosen).unwrap();
        assert_eq!(title_models(dir.path()), chosen);
        assert_eq!(muse_generation_choice(dir.path()), Some(false));
        assert_eq!(generation_choice(dir.path()), None);
        set_generation(dir.path(), true).unwrap();
        assert_eq!(title_models(dir.path()), chosen);
        // Back to automatic takes the choice out again.
        set_title_models(dir.path(), &TitleModels::default()).unwrap();
        assert_eq!(title_models(dir.path()), TitleModels::default());
        assert_eq!(
            std::fs::read(&settings).unwrap(),
            br#"{"generateSessionTitles":true,"generateMuseTitles":false}"#
        );
        // A file whose models cannot be read gives nobody leave to ask.
        std::fs::write(
            &settings,
            br#"{"generateSessionTitles":true,"titleModels":{"muse":{"model":7}}}"#,
        )
        .unwrap();
        assert_eq!(generation_choice(dir.path()), Some(false));
        assert_eq!(title_models(dir.path()), TitleModels::default());
    }

    /// Codex's choice and Muse Code's share a file and nothing else: one is
    /// written without the other being chosen for the person, and a file from
    /// before Muse's existed still says what it said of Codex.
    #[test]
    fn each_agents_choice_is_its_own() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(generation_choice(dir.path()), None);
        assert_eq!(muse_generation_choice(dir.path()), None);
        set_muse_generation(dir.path(), false).unwrap();
        assert_eq!(muse_generation_choice(dir.path()), Some(false));
        assert_eq!(
            generation_choice(dir.path()),
            None,
            "Codex's was never chosen"
        );
        set_generation(dir.path(), true).unwrap();
        assert_eq!(generation_choice(dir.path()), Some(true));
        assert_eq!(muse_generation_choice(dir.path()), Some(false));
        set_muse_generation(dir.path(), true).unwrap();
        assert_eq!(generation_choice(dir.path()), Some(true));
        assert_eq!(muse_generation_choice(dir.path()), Some(true));

        let settings = dir.path().join(DIRECTORY).join("settings.json");
        // As 1.0.0 wrote it.
        std::fs::write(&settings, br#"{"generateSessionTitles":false}"#).unwrap();
        assert_eq!(generation_choice(dir.path()), Some(false));
        assert_eq!(muse_generation_choice(dir.path()), None);
        // What cannot be read is nobody's leave to call a model.
        for broken in [
            &b"broken"[..],
            b"[true]",
            br#"{"generateSessionTitles":"yes","generateMuseTitles":1}"#,
        ] {
            std::fs::write(&settings, broken).unwrap();
            assert_eq!(generation_choice(dir.path()), Some(false));
            assert_eq!(muse_generation_choice(dir.path()), Some(false));
        }
        // Writing one over such a file keeps nothing of it.
        set_generation(dir.path(), true).unwrap();
        assert_eq!(
            std::fs::read(&settings).unwrap(),
            br#"{"generateSessionTitles":true}"#
        );
    }
}
