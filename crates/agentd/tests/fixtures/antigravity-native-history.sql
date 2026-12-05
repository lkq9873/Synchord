-- Synthetic metadata only. The table shape was inspected read-only on agy
-- 1.2.10 (2026-09-25); none of these rows came from a user's conversation.
CREATE TABLE conversation_summaries (
    conversation_id TEXT PRIMARY KEY,
    title TEXT NOT NULL DEFAULT '',
    preview TEXT NOT NULL DEFAULT '',
    step_count INTEGER NOT NULL DEFAULT 0,
    last_modified_time DATETIME NOT NULL,
    workspace_uris TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT '',
    source TEXT NOT NULL DEFAULT '',
    project_id TEXT NOT NULL DEFAULT '',
    agent_name TEXT NOT NULL DEFAULT '',
    parent_conversation_id TEXT NOT NULL DEFAULT '',
    nesting_depth INTEGER NOT NULL DEFAULT 0,
    battle_id TEXT NOT NULL DEFAULT '',
    winning_conversation_id TEXT NOT NULL DEFAULT '',
    not_fully_idle NUMERIC NOT NULL DEFAULT false,
    killed NUMERIC NOT NULL DEFAULT false,
    last_user_input_time DATETIME NOT NULL,
    last_user_input_step_index INTEGER NOT NULL DEFAULT -1,
    app_data_dir TEXT NOT NULL DEFAULT '',
    raw_summary BLOB,
    group_id TEXT NOT NULL DEFAULT ''
);

INSERT INTO conversation_summaries
    (conversation_id, title, preview, workspace_uris, last_modified_time,
     last_user_input_time, status, not_fully_idle, raw_summary)
VALUES
    ('synthetic-alpha', 'Résumé 修复', 'Literal 100%_safe and hidden needle', '[]',
     '0001-01-01 00:00:00+00:00', '2026-09-25 09:00:00.123456789+09:00',
     'CASCADE_RUN_STATUS_IDLE', 0, X'00FF'),
    ('synthetic-beta', '  ', 'Fallback preview', '[]',
     '2026-09-25 01:00:00+00:00', '0001-01-01 00:00:00+00:00',
     'CASCADE_RUN_STATUS_RUNNING', 1, NULL),
    ('synthetic-unknown', '', '', '{bad json',
     '0001-01-01 00:00:00+00:00', 'invalid time', '', 0, NULL);
