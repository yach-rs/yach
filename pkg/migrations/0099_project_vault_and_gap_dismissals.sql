ALTER TABLE projects ADD COLUMN vault_root TEXT;

CREATE TABLE project_gap_dismissals (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    target TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    dismissed_at INTEGER NOT NULL,
    UNIQUE (project_id, kind, target, fingerprint)
);
