CREATE TABLE workspace_cleanup (
    execution_id TEXT PRIMARY KEY NOT NULL,
    cleanup_id TEXT NOT NULL UNIQUE CHECK (cleanup_id <> execution_id),
    record_json TEXT NOT NULL
);
