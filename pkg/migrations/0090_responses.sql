CREATE TABLE saved_responses (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    message TEXT NOT NULL,
    source_session_id TEXT,
    source_session_title TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
