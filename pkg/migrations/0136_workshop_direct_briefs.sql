CREATE TABLE workshop_direct_briefs (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    target_session_id TEXT NOT NULL,
    text TEXT NOT NULL,
    delivered INTEGER NOT NULL DEFAULT 0 CHECK (delivered IN (0, 1))
);

CREATE INDEX workshop_direct_briefs_pending
    ON workshop_direct_briefs (target_session_id, delivered, sequence);
