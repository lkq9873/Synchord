//! Offline acceptance helper. Nothing in this module runs in the service.
//! The ignored entry point requires a marked, independent state-directory copy
//! and opens only storage there, never a native Agent or daemon.
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use synchord_protocol::{SessionEvent, SessionId};

use crate::event_journal::{EVENTS_DIRECTORY, EventJournal, ReplayPage, encoded_session_id};
use crate::session_snapshot::{self, SNAPSHOTS_DIRECTORY};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const MARKER: &str = "history-migration-copy.json";
const REPORT: &str = "history-migration-verification.json";
const SOURCE_MANIFEST: &str = "history-migration-source-manifest.json";

fn hash(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CopyMarker {
    format_version: u32,
    source_path: PathBuf,
    source_manifest_sha256: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
struct FileProof {
    bytes: u64,
    sha256: String,
}

fn credential_name(name: &str) -> bool {
    name == ".env"
        || name
            .to_ascii_lowercase()
            .split(['.', '_', '-'])
            .any(|part| {
                matches!(
                    part,
                    "auth"
                        | "oauth"
                        | "credential"
                        | "credentials"
                        | "token"
                        | "tokens"
                        | "secret"
                        | "secrets"
                        | "password"
                        | "passwords"
                        | "keyring"
                        | "keyrings"
                )
            })
}

fn inventory(root: &Path) -> Result<BTreeMap<String, FileProof>> {
    fn walk(root: &Path, dir: &Path, result: &mut BTreeMap<String, FileProof>) -> Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let name = entry.file_name();
            if credential_name(&name.to_string_lossy()) {
                return Err(format!("refusing possible credential path {}", path.display()).into());
            }
            let metadata = fs::symlink_metadata(&path)?;
            if crate::path_guard::is_redirect(&metadata) {
                return Err(
                    format!("copy contains a link or reparse point: {}", path.display()).into(),
                );
            }
            if metadata.file_type().is_dir() {
                walk(root, &path, result)?;
            } else {
                if !metadata.file_type().is_file() {
                    return Err(format!(
                        "copy contains a link or special file: {}",
                        path.display()
                    )
                    .into());
                }
                crate::path_guard::single_link(&path, &metadata)?;
                let relative = path
                    .strip_prefix(root)?
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/");
                if [MARKER, REPORT, SOURCE_MANIFEST].contains(&relative.as_str()) {
                    continue;
                }
                let bytes = fs::read(&path)?;
                result.insert(
                    relative,
                    FileProof {
                        bytes: bytes.len() as u64,
                        sha256: hash(&bytes),
                    },
                );
            }
        }
        Ok(())
    }
    let metadata = fs::symlink_metadata(root)?;
    if !metadata.is_dir() || crate::path_guard::is_redirect(&metadata) {
        return Err("verification root must be a plain directory".into());
    }
    let mut result = BTreeMap::new();
    walk(root, root, &mut result)?;
    Ok(result)
}

fn validate_copy(root: &Path) -> Result<CopyMarker> {
    let marker_path = root.join(MARKER);
    if !fs::symlink_metadata(&marker_path)?.file_type().is_file() {
        return Err("copy marker is not a regular file".into());
    }
    let marker: CopyMarker = serde_json::from_slice(&fs::read(marker_path)?)?;
    let source = fs::canonicalize(&marker.source_path)?;
    let copy = fs::canonicalize(root)?;
    if marker.format_version != 1 || copy.starts_with(&source) || source.starts_with(&copy) {
        return Err(
            "verification requires an independent copy outside the source directory".into(),
        );
    }
    let manifest = root.join(SOURCE_MANIFEST);
    if !fs::symlink_metadata(&manifest)?.file_type().is_file()
        || hash(&fs::read(&manifest)?) != marker.source_manifest_sha256
    {
        return Err("copy source manifest is missing or changed".into());
    }
    Ok(marker)
}

fn session_ids(root: &Path) -> Result<BTreeSet<String>> {
    let mut ids = BTreeSet::new();
    for (dir, extension) in [(SNAPSHOTS_DIRECTORY, "json"), (EVENTS_DIRECTORY, "jsonl")] {
        let directory = root.join(dir);
        if !directory.exists() {
            continue;
        }
        for entry in fs::read_dir(directory)? {
            let path = entry?.path();
            if path.extension().and_then(|e| e.to_str()) != Some(extension) {
                continue;
            }
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .ok_or("non-UTF-8 history filename")?;
            // Unpublished .next files and corrupt backups are not live heads.
            if stem.contains('.') {
                continue;
            }
            let id =
                String::from_utf8(base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(stem)?)?;
            let parsed = SessionId::parse(id.clone())?;
            if encoded_session_id(&parsed) != stem {
                return Err("noncanonical history filename".into());
            }
            ids.insert(id);
        }
    }
    for name in ["state.json", "removed-agent-sessions.json"] {
        let path = root.join(name);
        if !path.exists() {
            continue;
        }
        let value: serde_json::Value = serde_json::from_slice(&fs::read(path)?)?;
        let sessions = value
            .as_array()
            .or_else(|| value.get("sessions").and_then(|v| v.as_array()));
        if let Some(sessions) = sessions {
            for session in sessions {
                let id = session
                    .get("sessionId")
                    .and_then(|v| v.as_str())
                    .ok_or("catalog session lacks an id")?;
                SessionId::parse(id)?;
                ids.insert(id.to_owned());
            }
        }
    }
    Ok(ids)
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct EventProof {
    seq: u64,
    turn_id: Option<String>,
    content_sha256: String,
    event_sha256: String,
}

fn event_proof(e: &SessionEvent) -> Result<EventProof> {
    Ok(EventProof {
        seq: e.seq,
        turn_id: e.turn_id.as_ref().map(|t| t.as_str().to_owned()),
        content_sha256: hash(&serde_json::to_vec(&e.event)?),
        event_sha256: hash(&serde_json::to_vec(e)?),
    })
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct RecordProof {
    events: Vec<EventProof>,
    snapshot_seq: u64,
    last_seq: u64,
    gaps: Vec<[u64; 2]>,
    compacted_prefix_omitted: bool,
    snapshot_sha256: Option<String>,
}

fn record_proof(page: ReplayPage) -> Result<RecordProof> {
    if page.has_more {
        return Err("full replay was unexpectedly bounded".into());
    }
    let events = page
        .events
        .iter()
        .map(event_proof)
        .collect::<Result<Vec<_>>>()?;
    let mut last = 0;
    let mut gaps = Vec::new();
    for event in &events {
        if event.seq <= last {
            return Err("full replay is not strictly ordered".into());
        }
        if event.seq > last + 1 {
            gaps.push([last + 1, event.seq - 1]);
        }
        last = event.seq;
    }
    let last_seq = last.max(page.snapshot_seq);
    if last < last_seq {
        gaps.push([last + 1, last_seq]);
    }
    Ok(RecordProof {
        events,
        snapshot_seq: page.snapshot_seq,
        last_seq,
        gaps,
        compacted_prefix_omitted: page.compacted_prefix_omitted,
        snapshot_sha256: page
            .snapshot
            .as_ref()
            .map(serde_json::to_vec)
            .transpose()?
            .as_deref()
            .map(hash),
    })
}

fn compare(id: &SessionId, before: &RecordProof, after: &RecordProof) -> Result<()> {
    for i in 0..before.events.len().max(after.events.len()) {
        if before.events.get(i) != after.events.get(i) {
            return Err(format!(
                "session {id}, event index {i}: before={:?}; after={:?}; event counts {} -> {}",
                before.events.get(i),
                after.events.get(i),
                before.events.len(),
                after.events.len()
            )
            .into());
        }
    }
    if before != after {
        return Err(format!("session {id}: checkpoint/state/gaps changed: seq {} -> {}, last {} -> {}, gaps {:?} -> {:?}, prefix {} -> {}, state hash {:?} -> {:?}",
            before.snapshot_seq, after.snapshot_seq, before.last_seq, after.last_seq, before.gaps, after.gaps,
            before.compacted_prefix_omitted, after.compacted_prefix_omitted, before.snapshot_sha256, after.snapshot_sha256).into());
    }
    Ok(())
}

fn verify_pages(root: &Path, id: &SessionId, expected: &RecordProof) -> Result<usize> {
    let mut actual = Vec::new();
    let mut after = 0;
    let mut pages = 0;
    loop {
        let page = EventJournal::read_passive(root, id, after)?;
        pages += 1;
        let covered = expected
            .events
            .iter()
            .filter(|e| e.seq > after && e.seq <= expected.snapshot_seq)
            .count() as u64;
        let omitted = expected.snapshot_seq > after && covered != expected.snapshot_seq - after;
        if page.compacted_prefix_omitted != omitted {
            return Err(format!(
                "session {id}: page after {after} changed its existing gap notice"
            )
            .into());
        }
        for e in &page.events {
            if e.seq <= after {
                return Err(format!("session {id}: page repeated seq {}", e.seq).into());
            }
            after = e.seq;
            actual.push(event_proof(e)?);
        }
        if !page.has_more {
            break;
        }
        if page.events.is_empty() {
            return Err(format!("session {id}: empty page hasMore").into());
        }
    }
    for i in 0..actual.len().max(expected.events.len()) {
        if actual.get(i) != expected.events.get(i) {
            return Err(format!(
                "session {id}: paged event index {i}: expected={:?}, actual={:?}",
                expected.events.get(i),
                actual.get(i)
            )
            .into());
        }
    }
    Ok(pages)
}

fn head_proof(root: &Path, id: &SessionId) -> Result<(Option<u64>, Option<String>)> {
    let path = session_snapshot::snapshot_path(root, id);
    if !path.exists() {
        return Ok((None, None));
    }
    let bytes = fs::read(path)?;
    let value: serde_json::Value = serde_json::from_slice(&bytes)?;
    Ok((
        Some(
            value
                .get("schemaVersion")
                .and_then(|v| v.as_u64())
                .unwrap_or(0),
        ),
        Some(hash(&bytes)),
    ))
}

fn verified_backup(
    root: &Path,
    id: &SessionId,
    head_hash: &str,
    journal_hash: Option<&str>,
) -> Result<String> {
    let directory = root
        .join(SNAPSHOTS_DIRECTORY)
        .join(format!("{}.segments", encoded_session_id(id)));
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if !path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("pre-migration-schema-")
        {
            continue;
        }
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(path.join("manifest.json"))?)?;
        if manifest["snapshotSha256"].as_str() != Some(head_hash)
            || manifest["journalSha256"].as_str() != journal_hash
        {
            continue;
        }
        if manifest["sessionId"].as_str() != Some(id.as_str())
            || hash(&fs::read(path.join("snapshot.json"))?) != head_hash
        {
            return Err(format!("session {id}: legacy backup identity or bytes changed").into());
        }
        let saved_journal = path.join("journal.jsonl");
        match journal_hash {
            Some(expected) if hash(&fs::read(&saved_journal)?) == expected => {}
            None if !saved_journal.exists() => {}
            _ => return Err(format!("session {id}: legacy journal backup changed").into()),
        }
        return Ok(path.strip_prefix(root)?.to_string_lossy().into_owned());
    }
    Err(format!("session {id}: no exact pre-migration backup").into())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SessionReport {
    session_id: SessionId,
    schema_before: Option<u64>,
    schema_after: Option<u64>,
    head_sha256_before: Option<String>,
    head_sha256_after: Option<String>,
    backup: Option<String>,
    pages_verified: usize,
    sequence_sha256_before: String,
    sequence_sha256_after: String,
    record: RecordProof,
}

fn verify_session(root: &Path, id: SessionId) -> Result<SessionReport> {
    let (schema_before, head_sha256_before) = head_proof(root, &id)?;
    let before = record_proof(EventJournal::read_passive_all(root, &id)?)?;
    let journal_path = crate::event_journal::journal_path(&root.join(EVENTS_DIRECTORY), &id);
    let journal_hash = journal_path
        .exists()
        .then(|| fs::read(&journal_path).map(|b| hash(&b)))
        .transpose()?;
    // Exactly the service's active open, including legacy snapshot load and
    // ordinary journal validation. An unreadable passive record never opens.
    drop(EventJournal::open(root, id.clone())?);
    let after = record_proof(EventJournal::read_passive_all(root, &id)?)?;
    compare(&id, &before, &after)?;
    let pages_verified = verify_pages(root, &id, &before)?;
    let (schema_after, head_sha256_after) = head_proof(root, &id)?;
    let backup = if schema_before.is_some_and(|s| s < 2) {
        if schema_after != Some(2) {
            return Err(format!("session {id}: did not publish schema 2").into());
        }
        Some(verified_backup(
            root,
            &id,
            head_sha256_before.as_deref().unwrap(),
            journal_hash.as_deref(),
        )?)
    } else {
        None
    };
    Ok(SessionReport {
        session_id: id,
        schema_before,
        schema_after,
        head_sha256_before,
        head_sha256_after,
        backup,
        pages_verified,
        sequence_sha256_before: hash(&serde_json::to_vec(&before.events)?),
        sequence_sha256_after: hash(&serde_json::to_vec(&after.events)?),
        record: before,
    })
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct SizeReport {
    files: usize,
    total_bytes: u64,
    head_bytes: u64,
    journal_bytes: u64,
    segment_bytes: u64,
    backup_bytes: u64,
}

fn sizes(files: &BTreeMap<String, FileProof>) -> SizeReport {
    let mut size = SizeReport {
        files: files.len(),
        ..Default::default()
    };
    for (path, file) in files {
        size.total_bytes += file.bytes;
        if path.starts_with("events/") {
            size.journal_bytes += file.bytes;
        }
        if path.starts_with("snapshots/") {
            if path.contains("/pre-migration-schema-") {
                size.backup_bytes += file.bytes;
            } else if path.contains(".segments/") {
                size.segment_bytes += file.bytes;
            } else {
                size.head_bytes += file.bytes;
            }
        }
    }
    size
}

fn verify_copy(root: &Path) -> Result<serde_json::Value> {
    let marker = validate_copy(root)?;
    let before = inventory(root)?;
    let ids = session_ids(root)?;
    if ids.is_empty() {
        return Err("copy has no sessions to verify".into());
    }
    let mut sessions = Vec::new();
    let mut failures = Vec::new();
    for raw_id in &ids {
        let id = SessionId::parse(raw_id)?;
        match verify_session(root, id) {
            Ok(report) => sessions.push(report),
            Err(error) => failures.push(format!("session {raw_id}: {error}")),
        }
    }
    let after = inventory(root)?;
    let unrelated =
        |path: &&String| !path.starts_with("snapshots/") && !path.starts_with("events/");
    let unchanged = before
        .iter()
        .filter(|(path, _)| unrelated(path))
        .all(|(path, proof)| after.get(path) == Some(proof))
        && after
            .keys()
            .filter(unrelated)
            .all(|path| before.contains_key(path));
    if !unchanged {
        failures.push("unrelated state files changed".into());
    }
    let report = serde_json::json!({
        "formatVersion":1, "sourceManifestSha256":marker.source_manifest_sha256,
        "sessionsFound":ids.len(), "sessionsVerified":sessions.len(),
        "eventsVerified":sessions.iter().map(|s| s.record.events.len()).sum::<usize>(),
        "sizeBefore":sizes(&before), "sizeAfter":sizes(&after),
        "unrelatedFilesUnchanged":unchanged, "failures":failures, "sessions":sessions,
    });
    fs::write(root.join(REPORT), serde_json::to_vec_pretty(&report)?)?;
    if !failures.is_empty() {
        return Err(failures.join("\n").into());
    }
    Ok(report)
}

#[test]
#[ignore = "Migrates only an explicitly marked, independent state copy; see SESSION_HISTORY_SEGMENTS.md"]
fn verify_copied_state_history() {
    let copy = std::env::var_os("SYNCHORD_HISTORY_MIGRATION_COPY_DIR")
        .expect("set SYNCHORD_HISTORY_MIGRATION_COPY_DIR to a marked disposable copy");
    let report = verify_copy(Path::new(&copy))
        .unwrap_or_else(|e| panic!("history migration verification failed: {e}"));
    // Full per-event hashes and turn ids stay in the private copy's report.
    println!(
        "Verified {} sessions, {} events; state bytes {} -> {}; no mismatches. Report: {}",
        report["sessionsVerified"],
        report["eventsVerified"],
        report["sizeBefore"]["totalBytes"],
        report["sizeAfter"]["totalBytes"],
        Path::new(&copy).join(REPORT).display()
    );
}

#[test]
#[ignore = "Measures latestTurns only on an explicitly marked independent state copy"]
fn verify_copied_state_turn_windows() {
    use crate::session_snapshot::{
        clear_turn_index_cache, read_metrics, rebuild_turn_indexes_for_verification,
    };
    use std::time::Instant;
    let copy = std::env::var_os("SYNCHORD_HISTORY_MIGRATION_COPY_DIR")
        .expect("set the marked disposable copy directory");
    let root = Path::new(&copy);
    validate_copy(root).unwrap();
    let original = inventory(root).unwrap();
    let mut rows = Vec::new();
    for raw_id in session_ids(root).unwrap() {
        let id = SessionId::parse(raw_id).unwrap();
        clear_turn_index_cache(root, &id);
        read_metrics::reset();
        let begun = Instant::now();
        let full = EventJournal::read_passive_all(root, &id).unwrap();
        let full_ms = begun.elapsed().as_secs_f64() * 1000.0;
        let full_io = read_metrics::take();
        let starts = full
            .events
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                matches!(
                    e.event,
                    synchord_protocol::SessionEventKind::TurnStarted { .. }
                )
            })
            .map(|(i, _)| i)
            .collect::<Vec<_>>();
        // Existing schema 2 copies have no indices until a new checkpoint.
        // Exercise that first lookup, then explicitly rebuild optional disk
        // metadata in this copy, without rewriting any head/journal/block.
        let mut samples = Vec::new();
        for phase in ["existing", "rebuilt"] {
            if phase == "rebuilt" && head_proof(root, &id).unwrap().0 == Some(2) {
                rebuild_turn_indexes_for_verification(root, &id).unwrap();
            }
            for latest in [0, 1, 2, 30, u64::MAX] {
                clear_turn_index_cache(root, &id);
                read_metrics::reset();
                let begun = Instant::now();
                let (first, omitted) =
                    EventJournal::read_passive_with_turn_limit(root, &id, 0, Some(latest)).unwrap();
                let mut actual = first.events;
                let mut more = first.has_more;
                while more {
                    let after = actual.last().expect("nonempty page cursor").seq;
                    let (next, _) =
                        EventJournal::read_passive_with_turn_limit(root, &id, after, Some(latest))
                            .unwrap();
                    more = next.has_more;
                    assert!(!more || !next.events.is_empty());
                    actual.extend(next.events);
                }
                let milliseconds = begun.elapsed().as_secs_f64() * 1000.0;
                let io = read_metrics::take();
                let left = (starts.len() as u64).saturating_sub(latest);
                let expected = if latest == 0 {
                    &full.events[0..0]
                } else if left == 0 {
                    &full.events[..]
                } else {
                    &full.events[starts[left as usize]..]
                };
                assert_eq!(omitted, Some(left), "{id} omitted count");
                let before = expected
                    .iter()
                    .map(event_proof)
                    .collect::<Result<Vec<_>>>()
                    .unwrap();
                let after = actual
                    .iter()
                    .map(event_proof)
                    .collect::<Result<Vec<_>>>()
                    .unwrap();
                assert_eq!(before, after, "{id} latestTurns={latest}, phase={phase}");
                samples.push(serde_json::json!({"phase":phase,"latestTurns":latest,"earlierTurnsOmitted":left,"events":actual.len(),
                    "milliseconds":milliseconds,"io":io,"sequenceSha256":hash(&serde_json::to_vec(&before).unwrap())}));
            }
        }
        rows.push(serde_json::json!({"sessionId":id,"schema":head_proof(root,&id).unwrap().0,"events":full.events.len(),"turns":starts.len(),
            "fullMilliseconds":full_ms,"fullIo":full_io,"samples":samples}));
    }
    let after = inventory(root).unwrap();
    for (path, proof) in &original {
        assert_eq!(
            after.get(path),
            Some(proof),
            "authoritative/unrelated file changed: {path}"
        );
    }
    assert!(
        after
            .keys()
            .filter(|p| !original.contains_key(*p))
            .all(|p| p.ends_with(".turns.json")),
        "unexpected new storage file"
    );
    let report = serde_json::json!({"formatVersion":1,"sessions":rows,"originalFilesUnchanged":true,"mismatches":0});
    fs::write(
        root.join("history-turn-window-verification.json"),
        serde_json::to_vec_pretty(&report).unwrap(),
    )
    .unwrap();
    println!(
        "Verified {} copied conversations: every latestTurns window and all original file hashes agree; report: {}",
        rows.len(),
        root.join("history-turn-window-verification.json").display()
    );
}

#[test]
fn mismatch_diagnostics_identify_the_session_sequence_turn_and_content() {
    let id = SessionId::parse("acceptance-session").unwrap();
    let events = vec![SessionEvent {
        session_id: id.clone(),
        turn_id: Some(synchord_protocol::TurnId::parse("native-turn").unwrap()),
        seq: 3,
        event: synchord_protocol::SessionEventKind::AgentMessageChunk {
            text: "before".into(),
        },
    }];
    let page = || ReplayPage {
        events: events.clone(),
        has_more: false,
        snapshot_seq: 5,
        compacted_prefix_omitted: true,
        snapshot: None,
    };
    let before = record_proof(page()).unwrap();
    assert_eq!(before.gaps, [[1, 2], [4, 5]]);
    let mut after = record_proof(page()).unwrap();
    after.events[0].content_sha256 = "changed".into();
    let error = compare(&id, &before, &after).unwrap_err().to_string();
    assert!(
        error.contains("acceptance-session")
            && error.contains("seq: 3")
            && error.contains("native-turn")
            && error.contains("content_sha256")
    );
    after = record_proof(page()).unwrap();
    after.events.clear();
    assert!(
        compare(&id, &before, &after)
            .unwrap_err()
            .to_string()
            .contains("event counts 1 -> 0")
    );
    after = record_proof(page()).unwrap();
    after.gaps.clear();
    assert!(
        compare(&id, &before, &after)
            .unwrap_err()
            .to_string()
            .contains("gaps")
    );
}

#[test]
fn an_unmarked_directory_or_possible_credentials_are_never_opened() {
    let root = tempfile::tempdir().unwrap();
    assert!(validate_copy(root.path()).is_err());
    fs::write(root.path().join("auth.json"), b"not read").unwrap();
    assert!(
        inventory(root.path())
            .unwrap_err()
            .to_string()
            .contains("credential")
    );
}

#[test]
fn copied_records_include_orphans_gaps_and_tail_and_never_claim_a_damaged_record_passed() {
    use synchord_protocol::{SessionEventKind, SessionSnapshot, TurnId, TurnStatus};
    let source = tempfile::tempdir().unwrap();
    let copy = tempfile::tempdir().unwrap();
    let id = SessionId::parse("indexed-archived-session").unwrap();
    let orphan = SessionId::parse("orphan-head").unwrap();
    let view = |id: &SessionId, seq| -> SessionSnapshot {
        serde_json::from_value(serde_json::json!({
            "sessionId":id, "workspaceRoot":"acceptance-root", "workspacePath":crate::test_paths::agent_path("migration"),
            "transport":"native", "seq":seq, "runtime":"ready", "configOptions":[], "commands":[],
            "acceptsImagePrompts":false, "acceptsTurnSteering":false, "rewindsConversation":false, "turns":[],
        })).unwrap()
    };
    let events: Vec<SessionEvent> = [1, 2, 5, 6, 7]
        .into_iter()
        .map(|seq| SessionEvent {
            session_id: id.clone(),
            turn_id: Some(TurnId::parse(format!("native-{}", seq / 7)).unwrap()),
            seq,
            event: if seq == 6 {
                SessionEventKind::TurnCompleted {
                    status: TurnStatus::Completed,
                    stop_reason: "end_turn".into(),
                }
            } else {
                SessionEventKind::AgentMessageChunk {
                    text: format!("evidence-{seq}"),
                }
            },
        })
        .collect();
    for (which, seq, prefix) in [(&id, 6, &events[..4]), (&orphan, 0, &events[..0])] {
        fs::create_dir_all(source.path().join(SNAPSHOTS_DIRECTORY)).unwrap();
        fs::write(session_snapshot::snapshot_path(source.path(), which), serde_json::to_vec_pretty(&serde_json::json!({
            "schemaVersion":1,"sessionId":which,"seq":seq,"snapshot":view(which, seq),"events":prefix,
        })).unwrap()).unwrap();
    }
    fs::create_dir_all(source.path().join(EVENTS_DIRECTORY)).unwrap();
    let journal = crate::event_journal::journal_path(&source.path().join(EVENTS_DIRECTORY), &id);
    fs::write(
        journal,
        format!(
            "{{\"schemaVersion\":1,\"sessionId\":\"{id}\",\"compactedThrough\":6}}\n{}\n",
            serde_json::to_string(&events[4]).unwrap()
        ),
    )
    .unwrap();
    fs::write(
        source.path().join("state.json"),
        serde_json::to_vec(&serde_json::json!({"sessions":[{"sessionId":id,"archived":true}]}))
            .unwrap(),
    )
    .unwrap();
    fs::create_dir_all(source.path().join("tool-outputs")).unwrap();
    fs::write(
        source.path().join("tool-outputs/evidence.txt"),
        b"referenced artifact",
    )
    .unwrap();
    let original = inventory(source.path()).unwrap();
    for relative in original.keys() {
        let destination = copy.path().join(relative);
        fs::create_dir_all(destination.parent().unwrap()).unwrap();
        fs::copy(source.path().join(relative), destination).unwrap();
    }
    let raw = serde_json::to_vec(&original).unwrap();
    fs::write(copy.path().join(SOURCE_MANIFEST), &raw).unwrap();
    fs::write(
        copy.path().join(MARKER),
        serde_json::to_vec(&serde_json::json!({
            "formatVersion":1,"sourcePath":source.path(),"sourceManifestSha256":hash(&raw),
        }))
        .unwrap(),
    )
    .unwrap();
    let report = verify_copy(copy.path()).unwrap();
    assert_eq!(report["sessionsFound"], 2);
    assert_eq!(report["sessionsVerified"], 2);
    assert_eq!(report["eventsVerified"], 5);
    assert_eq!(
        report["sessions"][0]["record"]["gaps"],
        serde_json::json!([[3, 4]])
    );
    assert_eq!(inventory(source.path()).unwrap(), original);
    // A repeat only verifies existing schema 2; it does not create backups.
    let repeated = verify_copy(copy.path()).unwrap();
    assert_eq!(repeated["sizeBefore"], repeated["sizeAfter"]);
    let head = session_snapshot::snapshot_path(copy.path(), &id);
    let bytes = fs::read(&head).unwrap();
    let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let block = copy
        .path()
        .join(SNAPSHOTS_DIRECTORY)
        .join(format!("{}.segments", encoded_session_id(&id)))
        .join(format!(
            "{}.json",
            value["segments"][0]["sha256"].as_str().unwrap()
        ));
    fs::write(block, b"damaged").unwrap();
    assert!(
        verify_copy(copy.path())
            .unwrap_err()
            .to_string()
            .contains(id.as_str())
    );
    let failed: serde_json::Value =
        serde_json::from_slice(&fs::read(copy.path().join(REPORT)).unwrap()).unwrap();
    assert_eq!(failed["sessionsFound"], 2);
    assert_eq!(failed["sessionsVerified"], 1);
    assert_eq!(failed["failures"].as_array().unwrap().len(), 1);
    assert_eq!(fs::read(head).unwrap(), bytes);
    assert_eq!(inventory(source.path()).unwrap(), original);
}

#[test]
fn linked_files_cannot_make_a_copy_write_into_the_source() {
    let source = tempfile::tempdir().unwrap();
    let copy = tempfile::tempdir().unwrap();
    let original = source.path().join("state.json");
    fs::write(&original, b"original").unwrap();
    fs::hard_link(&original, copy.path().join("state.json")).unwrap();
    assert!(
        inventory(copy.path())
            .unwrap_err()
            .to_string()
            .contains("hard link")
    );
    fs::remove_file(copy.path().join("state.json")).unwrap();
    crate::test_paths::directory_link(source.path(), &copy.path().join("redirect"));
    assert!(inventory(copy.path()).is_err());
    assert_eq!(fs::read(original).unwrap(), b"original");
}
