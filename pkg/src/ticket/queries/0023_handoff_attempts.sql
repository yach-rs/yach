CREATE TABLE session_handoff_attempts (
    id INTEGER PRIMARY KEY,
    session_id TEXT NOT NULL,
    acp_session_id TEXT,
    session_directory TEXT,
    attempted_at INTEGER NOT NULL
);
