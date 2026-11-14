CREATE TABLE delegated_sessions (
    delegation_id TEXT PRIMARY KEY,
    flow_id TEXT NOT NULL UNIQUE,
    execution_id TEXT NOT NULL,
    discuss_session_id TEXT NOT NULL UNIQUE,
    execution_root TEXT NOT NULL,
    failure_json TEXT
);
