use super::*;

const FIXTURE: &str = include_str!("../../tests/fixtures/antigravity-native-history.sql");

fn fixture(wal: bool) -> (tempfile::TempDir, PathBuf, Connection) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("conversation_summaries.db");
    let connection = Connection::open(&path).unwrap();
    if wal {
        connection
            .execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")
            .unwrap();
    }
    connection.execute_batch(FIXTURE).unwrap();
    (root, path, connection)
}

fn page(path: &Path, cursor: Option<&str>, query: Option<&str>) -> ListNativeSessionsResponse {
    list_blocking(path, Cursor::parse(cursor, query).unwrap()).unwrap()
}

fn ids(page: &ListNativeSessionsResponse) -> Vec<&str> {
    page.sessions
        .iter()
        .map(|row| row.identity.native_session_id.as_str())
        .collect()
}

#[test]
fn continuation_lookup_is_exact_fresh_and_independent_of_catalog_pagination() {
    let (_root, path, writer) = fixture(true);
    let identity = NativeSessionIdentity {
        agent: AgentKind::Antigravity,
        transport: SessionTransport::Native,
        native_session_id: "synthetic-alpha".into(),
    };
    let original = summary_blocking(&path, &identity).unwrap();
    assert!(!original.busy);
    writer.execute_batch("UPDATE conversation_summaries SET title='Updated title', not_fully_idle=1 WHERE conversation_id='synthetic-alpha'").unwrap();
    let current = summary_blocking(&path, &identity).unwrap();
    assert_eq!(current.identity, identity);
    assert_eq!(current.title, "Updated title");
    assert!(current.busy);
    writer.execute(
        "WITH RECURSIVE items(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM items WHERE n<?1)
         INSERT INTO conversation_summaries (conversation_id, workspace_uris, last_modified_time, last_user_input_time)
         SELECT 'synthetic-alpha-' || n, '[]', '', '' FROM items", [MAX_ROWS as i64],
    ).unwrap();
    assert!(list_blocking(&path, Cursor::parse(None, None).unwrap()).is_err());
    assert_eq!(summary_blocking(&path, &identity).unwrap(), current);
    for id in ["synthetic", "SYNTHETIC-ALPHA", "synthetic-alpha' OR 1=1 --"] {
        let other = NativeSessionIdentity {
            native_session_id: id.into(),
            ..identity.clone()
        };
        assert!(summary_blocking(&path, &other).is_err());
    }
    writer
        .execute(
            "DELETE FROM conversation_summaries WHERE conversation_id=?1",
            [&identity.native_session_id],
        )
        .unwrap();
    assert!(
        summary_blocking(&path, &identity)
            .unwrap_err()
            .contains("no longer lists")
    );
}

#[test]
fn a_catalog_row_without_its_conversation_file_is_not_listed() {
    let (root, path, _writer) = fixture(false);
    assert!(rows_with_conversation(&path, "").unwrap().is_empty());
    let conversations = root.path().join("conversations");
    std::fs::create_dir(&conversations).unwrap();
    assert!(rows_with_conversation(&path, "").unwrap().is_empty());
    std::fs::write(conversations.join("synthetic-alpha.db"), b"").unwrap();
    let rows = rows_with_conversation(&path, "").unwrap();
    let listed: Vec<_> = rows
        .iter()
        .map(|(_, row)| row.identity.native_session_id.as_str())
        .collect();
    assert_eq!(listed, ["synthetic-alpha"]);
    assert!(catalog_rows(&path, "").unwrap().len() > listed.len());
}

#[test]
fn maps_metadata_and_searches_all_workspaces_in_the_agent_namespace() {
    let (root, path, writer) = fixture(false);
    let workspace = root.path().join("My Project 修复");
    let second = root.path().join("Second Workspace");
    let uris = serde_json::json!([
        "https://example.invalid/not-a-workspace",
        42,
        reqwest::Url::from_file_path(&workspace).unwrap().as_str(),
        reqwest::Url::from_file_path(&second).unwrap().as_str(),
    ]);
    writer.execute("UPDATE conversation_summaries SET workspace_uris=?1 WHERE conversation_id='synthetic-alpha'", [uris.to_string()]).unwrap();
    let listed = page(&path, None, None);
    assert_eq!(
        ids(&listed),
        ["synthetic-beta", "synthetic-alpha", "synthetic-unknown"]
    );
    assert_eq!(listed.sessions[0].title, "Fallback preview");
    assert!(listed.sessions[0].busy);
    let alpha = &listed.sessions[1];
    assert_eq!(alpha.identity.agent, AgentKind::Antigravity);
    assert_eq!(alpha.identity.transport, SessionTransport::Native);
    assert_eq!(alpha.title, "Résumé 修复");
    assert_eq!(
        alpha.workspace_path.as_ref().unwrap().as_str(),
        workspace.to_str().unwrap()
    );
    assert_eq!(
        alpha.updated_at.as_deref(),
        Some("2026-09-25T00:00:00.123456789Z")
    );
    assert!(!alpha.busy);
    assert!(alpha.model.is_none());
    let unknown = &listed.sessions[2];
    assert_eq!(unknown.title, "synthetic-unknown");
    assert!(unknown.workspace_path.is_none());
    assert!(unknown.updated_at.is_none());
    assert!(unknown.busy);
    for query in [
        "RÉSUMÉ",
        "修复",
        "HIDDEN NEEDLE",
        "100%_safe",
        "my project",
        "second workspace",
        "  SYNTHETIC-ALPHA  ",
    ] {
        assert_eq!(
            ids(&page(&path, None, Some(query))),
            ["synthetic-alpha"],
            "{query}"
        );
    }
    assert!(page(&path, None, Some("%' OR 1=1 --")).sessions.is_empty());
    assert!(listed.next_cursor.is_none());
}

#[test]
fn paginates_filtered_results_and_rejects_cursors_for_another_query() {
    let (_root, path, writer) = fixture(false);
    for index in (0..105).rev() {
        writer.execute(
            "INSERT INTO conversation_summaries (conversation_id, title, workspace_uris, last_modified_time, last_user_input_time, status)
             VALUES (?1, 'Paged result', '[]', '2026-09-25T02:00:00Z', '0001-01-01T00:00:00Z', 'CASCADE_RUN_STATUS_IDLE')",
            [format!("page-{index:03}")],
        ).unwrap();
    }
    let first = page(&path, None, Some("PAGED"));
    let cursor = first.next_cursor.as_deref().unwrap();
    let second = page(&path, Some(cursor), Some("paged"));
    let last = page(&path, second.next_cursor.as_deref(), Some("paged"));
    let all: Vec<_> = [&first, &second, &last].into_iter().flat_map(ids).collect();
    assert_eq!(
        all,
        (0..105)
            .map(|index| format!("page-{index:03}"))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        (
            first.sessions.len(),
            second.sessions.len(),
            last.sessions.len()
        ),
        (50, 50, 5)
    );
    assert!(last.next_cursor.is_none());
    // The server finds a result beyond the first unfiltered page.
    assert_eq!(ids(&page(&path, None, Some("page-104"))), ["page-104"]);
    assert!(Cursor::parse(Some(cursor), None).is_err());
    assert!(Cursor::parse(Some(cursor), Some("different")).is_err());
    for bad in ["offset:50", "antigravity:v1:invalid", "antigravity:v1:e30"] {
        assert!(Cursor::parse(Some(bad), None).is_err());
    }
    let out_of_bounds = Cursor {
        offset: MAX_ROWS + 1,
        source: None,
        query: String::new(),
    }
    .encode()
    .unwrap();
    assert!(Cursor::parse(Some(&out_of_bounds), None).is_err());
    assert!(Cursor::parse(None, Some(&"x".repeat(MAX_QUERY_BYTES + 1))).is_err());
    assert!(Cursor::parse(None, Some("bad\0query")).is_err());
}

#[test]
fn live_wal_reads_committed_rows_without_writing_or_waiting_for_the_writer() {
    let (_root, path, writer) = fixture(true);
    let wal = path.with_extension("db-wal");
    let shm = path.with_extension("db-shm");
    let before_db = std::fs::read(&path).unwrap();
    let before_wal = std::fs::read(&wal).unwrap();
    assert!(!before_wal.is_empty());
    writer
        .execute_batch("BEGIN IMMEDIATE; UPDATE conversation_summaries SET title='uncommitted';")
        .unwrap();
    // Windows SQLite holds mandatory byte-range locks on SHM here: a raw
    // whole-file read fails with ERROR_LOCK_VIOLATION (33). Check its size
    // and modification time there, and DB/WAL bytes on both platforms.
    #[cfg(not(windows))]
    let before_shm = std::fs::read(&shm).unwrap();
    #[cfg(windows)]
    let before_shm = {
        let metadata = std::fs::metadata(&shm).unwrap();
        (metadata.len(), metadata.modified().unwrap())
    };
    assert_eq!(
        page(&path, None, None).sessions[0].title,
        "Fallback preview"
    );
    assert!(page(&path, None, Some("uncommitted")).sessions.is_empty());
    assert_eq!(std::fs::read(&path).unwrap(), before_db);
    assert_eq!(std::fs::read(&wal).unwrap(), before_wal);
    #[cfg(not(windows))]
    assert_eq!(std::fs::read(&shm).unwrap(), before_shm);
    #[cfg(windows)]
    {
        let metadata = std::fs::metadata(&shm).unwrap();
        assert_eq!((metadata.len(), metadata.modified().unwrap()), before_shm);
    }
    writer.execute_batch("COMMIT;").unwrap();
    assert_eq!(page(&path, None, Some("uncommitted")).sessions.len(), 3);
    let reader = open_reader(&path).unwrap();
    let denied = reader
        .execute("DELETE FROM conversation_summaries", [])
        .unwrap_err();
    assert_eq!(
        denied.sqlite_error_code(),
        Some(rusqlite::ErrorCode::ReadOnly)
    );
    drop(reader);
    writer
        .execute(
            "UPDATE conversation_summaries SET title='writer still works'",
            [],
        )
        .unwrap();
    assert_eq!(
        page(&path, None, Some("writer still works")).sessions.len(),
        3
    );
    // When a WAL-mode database is closed cleanly by the native writer so its
    // -wal and -shm files are gone, reading must not recreate -wal or -shm.
    drop(writer);
    assert!(!wal.exists());
    assert!(!shm.exists());
    assert_eq!(
        page(&path, None, Some("writer still works")).sessions.len(),
        3
    );
    assert!(!wal.exists());
    assert!(!shm.exists());
}

#[test]
fn missing_store_stays_absent_and_corrupt_or_unrecognized_stores_are_errors() {
    let root = tempfile::tempdir().unwrap();
    let missing = root.path().join("absent/conversation_summaries.db");
    assert!(page(&missing, None, None).sessions.is_empty());
    assert!(!missing.parent().unwrap().exists());
    assert!(open_reader(&missing).is_err());
    let path = root.path().join("conversation_summaries.db");
    std::fs::write(&path, b"not a SQLite database").unwrap();
    assert!(list_blocking(&path, Cursor::parse(None, None).unwrap()).is_err());
    std::fs::remove_file(&path).unwrap();
    let writer = Connection::open(&path).unwrap();
    writer
        .execute_batch("CREATE TABLE unrelated (value TEXT);")
        .unwrap();
    assert!(list_blocking(&path, Cursor::parse(None, None).unwrap()).is_err());
}

#[test]
fn corrupt_metadata_does_not_invent_an_identity_path_or_activity_time() {
    let (_root, path, writer) = fixture(false);
    writer.execute("UPDATE conversation_summaries SET conversation_id=?1 WHERE conversation_id='synthetic-beta'", ["invalid\0id"]).unwrap();
    writer
        .execute(
            "UPDATE conversation_summaries SET title=?1 WHERE conversation_id='synthetic-alpha'",
            ["界".repeat(300)],
        )
        .unwrap();
    let listed = page(&path, None, None);
    assert_eq!(listed.sessions.len(), 2);
    assert_eq!(listed.sessions[0].title.chars().count(), 256);
    assert!(workspace_paths(r#"["file://remote-host/share","relative/path","file:///tmp/null%00path","file:///tmp/path?query","file:///tmp/path#fragment"]"#).is_empty());
    for value in ["0001-01-01 00:00:00+00:00", "", "unknown", "2026-09-25"] {
        assert!(timestamp(value).is_none(), "{value}");
    }
    writer.execute_batch("UPDATE conversation_summaries SET last_modified_time='2026-09-25 01:00:00.000000001+00:00', last_user_input_time='2026-09-25 01:00:00.00000001+00:00' WHERE conversation_id='synthetic-alpha'").unwrap();
    assert_eq!(
        page(&path, None, None).sessions[0].updated_at.as_deref(),
        Some("2026-09-25T01:00:00.000000010Z")
    );
}

#[test]
fn oversized_catalog_and_locked_database_fail_instead_of_looking_empty() {
    let (_root, path, writer) = fixture(false);
    writer.execute_batch("BEGIN EXCLUSIVE;").unwrap();
    let started = Instant::now();
    assert!(list_blocking(&path, Cursor::parse(None, None).unwrap()).is_err());
    assert!(started.elapsed() < Duration::from_secs(3));
    writer.execute_batch("ROLLBACK;").unwrap();
    writer.execute(
        "WITH RECURSIVE items(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM items WHERE n<?1)
         INSERT INTO conversation_summaries (conversation_id, workspace_uris, last_modified_time, last_user_input_time)
         SELECT 'bulk-' || n, '[]', '', '' FROM items", [MAX_ROWS as i64],
    ).unwrap();
    let error = list_blocking(&path, Cursor::parse(None, None).unwrap()).unwrap_err();
    assert!(error.contains("catalog limit"), "{error}");
}

#[cfg(unix)]
#[test]
fn refuses_a_summary_database_link_to_another_file() {
    let root = tempfile::tempdir().unwrap();
    let token = root.path().join("antigravity-oauth-token");
    // An unreadable synthetic credential sentinel, never a real credential.
    use std::os::unix::fs::{PermissionsExt, symlink};
    std::fs::write(&token, "SYNTHETIC-CREDENTIAL-SENTINEL").unwrap();
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o000)).unwrap();
    let path = root.path().join("conversation_summaries.db");
    symlink(&token, &path).unwrap();
    let error = list_blocking(&path, Cursor::parse(None, None).unwrap()).unwrap_err();
    assert!(error.contains("not a link"));
    assert!(open_reader(&path).is_err());
}

#[test]
fn source_offers_and_identities_include_migrated_ide_store() {
    let ids: Vec<_> = offers()
        .into_iter()
        .map(|o| (o.id, o.name, o.resume, o.copy_to_continue))
        .collect();
    assert!(ids.contains(&("ide".into(), "Antigravity IDE".into(), false, true)));
    for (prefixed, folder, raw_id) in [
        ("abc", "antigravity-cli", "abc"),
        ("desktop:abc", "antigravity", "abc"),
        ("ide:abc", "antigravity-ide", "abc"),
        ("remote:abc", "antigravity", "abc"),
    ] {
        let (path, raw) = source(
            &NativeSessionIdentity {
                agent: AgentKind::Antigravity,
                transport: SessionTransport::Native,
                native_session_id: prefixed.into(),
            },
            None,
        )
        .unwrap();
        assert!(
            path.ends_with(
                Path::new(".gemini")
                    .join(folder)
                    .join("conversation_summaries.db")
            )
        );
        assert_eq!(raw.native_session_id, raw_id);
    }
}

/// Antigravity's desktop keeps a WSL connection's conversations in WSL's own
/// `~/.gemini/antigravity`, while the host names its Windows store as the
/// desktop store: this home's is listed beside it, as a store
/// of its own, and is still the desktop store where the host names none.
#[tokio::test]
async fn a_connected_desktops_store_is_listed_beside_the_hosts_desktop_store() {
    let home = tempfile::tempdir().unwrap();
    let own = home.path().join(".gemini/antigravity");
    let windows = tempfile::tempdir().unwrap();
    for store in [own.as_path(), windows.path()] {
        std::fs::create_dir_all(store.join("conversations")).unwrap();
        Connection::open(store.join("conversation_summaries.db"))
            .unwrap()
            .execute_batch(FIXTURE)
            .unwrap();
        std::fs::write(store.join("conversations/synthetic-alpha.db"), b"").unwrap();
    }
    let listed = |source: Option<&str>, desktop: Option<PathBuf>| {
        list_in(
            home.path().to_owned(),
            None,
            None,
            source.map(str::to_owned),
            desktop,
        )
    };
    let rows = |page: ListNativeSessionsResponse| -> Vec<(String, Option<String>)> {
        page.sessions
            .into_iter()
            .map(|row| (row.identity.native_session_id, row.source_id))
            .collect()
    };
    let both = rows(listed(None, Some(windows.path().to_owned())).await.unwrap());
    assert!(both.contains(&("desktop:synthetic-alpha".into(), Some("desktop".into()))));
    assert!(both.contains(&("remote:synthetic-alpha".into(), Some(REMOTE.into()))));
    let alone = rows(
        listed(Some(REMOTE), Some(windows.path().to_owned()))
            .await
            .unwrap(),
    );
    assert_eq!(
        alone,
        [("remote:synthetic-alpha".into(), Some(REMOTE.into()))]
    );
    // With no store named by the host, this home's is the desktop store, once.
    let own_only = rows(listed(None, None).await.unwrap());
    assert!(own_only.contains(&("desktop:synthetic-alpha".into(), Some("desktop".into()))));
    assert!(own_only.iter().all(|(id, _)| !id.starts_with("remote:")));
    assert!(
        listed(Some(REMOTE), None)
            .await
            .unwrap()
            .sessions
            .is_empty()
    );
    // A remote row is read from this home's store whatever the host names.
    let (path, raw) = source(
        &NativeSessionIdentity {
            agent: AgentKind::Antigravity,
            transport: SessionTransport::Native,
            native_session_id: "remote:synthetic-alpha".into(),
        },
        Some(windows.path()),
    )
    .unwrap();
    assert!(path.ends_with(Path::new(".gemini/antigravity/conversation_summaries.db")));
    assert!(!path.starts_with(windows.path()));
    assert_eq!(raw.native_session_id, "synthetic-alpha");
    assert_eq!(remote_offer().id, REMOTE);
    assert!(remote_offer().copy_to_continue && !remote_offer().resume);
}

#[test]
fn subagent_children_are_excluded_from_catalog_lists_and_direct_lookups() {
    let (_root, path, writer) = fixture(false);
    writer
        .execute_batch(
            "INSERT INTO conversation_summaries
                (conversation_id, title, workspace_uris, last_modified_time, last_user_input_time,
                 status, parent_conversation_id, nesting_depth, agent_name)
             VALUES
                ('subagent-by-parent', 'Browser child', '[]', '2026-09-25T03:00:00Z', '',
                 'CASCADE_RUN_STATUS_IDLE', 'synthetic-alpha', 1, 'browser'),
                ('subagent-by-depth', 'Nested child', '[]', '2026-09-25T03:00:00Z', '',
                 'CASCADE_RUN_STATUS_IDLE', '', 1, 'research');",
        )
        .unwrap();
    let listed = page(&path, None, None);
    assert_eq!(
        ids(&listed),
        ["synthetic-beta", "synthetic-alpha", "synthetic-unknown"]
    );
    for child in ["subagent-by-parent", "subagent-by-depth"] {
        let identity = NativeSessionIdentity {
            agent: AgentKind::Antigravity,
            transport: SessionTransport::Native,
            native_session_id: child.into(),
        };
        assert!(
            summary_blocking(&path, &identity)
                .unwrap_err()
                .contains("no longer lists"),
            "{child}"
        );
    }
}

fn push_varint(out: &mut Vec<u8>, mut value: u64) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            break;
        }
        out.push(byte | 0x80);
    }
}

fn push_bytes(out: &mut Vec<u8>, field: u32, payload: &[u8]) {
    push_varint(out, u64::from(field) << 3 | 2);
    push_varint(out, payload.len() as u64);
    out.extend_from_slice(payload);
}

fn raw_summary_blob(trajectory_type: Option<u64>, side_ids: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    if !side_ids.is_empty() {
        let mut annotations = Vec::new();
        for id in side_ids {
            push_bytes(&mut annotations, 17, id.as_bytes());
        }
        push_bytes(&mut out, 15, &annotations);
    }
    if let Some(kind) = trajectory_type {
        push_varint(&mut out, u64::from(22u32) << 3);
        push_varint(&mut out, kind);
    }
    out
}

#[test]
fn side_questions_are_excluded_by_raw_summary_type_and_parent_annotations() {
    let (_root, path, writer) = fixture(false);
    let parent_blob = raw_summary_blob(Some(4), &["side-by-annotation"]);
    let side_type_blob = raw_summary_blob(Some(22), &[]);
    let plain_blob = raw_summary_blob(Some(4), &[]);
    writer
        .execute(
            "UPDATE conversation_summaries SET raw_summary=?1 WHERE conversation_id='synthetic-alpha'",
            [parent_blob],
        )
        .unwrap();
    writer
        .execute(
            "INSERT INTO conversation_summaries
                (conversation_id, title, preview, workspace_uris, last_modified_time, last_user_input_time,
                 status, raw_summary)
             VALUES
                ('side-by-type', 'Side needle title', '', '[]', '2026-09-25T04:00:00Z', '',
                 'CASCADE_RUN_STATUS_IDLE', ?1),
                ('side-by-annotation', 'Side needle title', '', '[]', '2026-09-25T04:00:00Z', '',
                 'CASCADE_RUN_STATUS_IDLE', ?2)",
            [side_type_blob, plain_blob],
        )
        .unwrap();

    // Even a search matching ONLY the side question titles must not surface them,
    // and synthetic-alpha (invalid X'00FF' tested elsewhere) / normal parents stay listed.
    let all = page(&path, None, None);
    assert_eq!(
        ids(&all),
        ["synthetic-beta", "synthetic-alpha", "synthetic-unknown"]
    );
    let searched = page(&path, None, Some("Side needle title"));
    assert!(ids(&searched).is_empty(), "{:?}", ids(&searched));

    let side_identity = NativeSessionIdentity {
        agent: AgentKind::Antigravity,
        transport: SessionTransport::Native,
        native_session_id: "side-by-type".into(),
    };
    assert!(
        summary_blocking(&path, &side_identity)
            .unwrap_err()
            .contains("no longer lists")
    );
}
