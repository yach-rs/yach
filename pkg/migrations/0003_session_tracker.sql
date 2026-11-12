CREATE TABLE session_tracker (
    session_id TEXT PRIMARY KEY NOT NULL,
    driver TEXT NOT NULL CHECK (driver IN ('yach', 'harness')),
    updated_at INTEGER NOT NULL
);

CREATE TABLE session_join_outcomes (
    session_id TEXT PRIMARY KEY NOT NULL,
    acp_session_id TEXT NOT NULL,
    session_directory TEXT NOT NULL,
    joined INTEGER NOT NULL CHECK (joined IN (0, 1)),
    outcome_recorded_at INTEGER NOT NULL
);
