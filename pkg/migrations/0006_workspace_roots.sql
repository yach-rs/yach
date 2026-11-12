CREATE TABLE workspace_roots (
    root_id TEXT PRIMARY KEY NOT NULL,
    execution_id TEXT NOT NULL,
    record_json TEXT NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE INDEX workspace_roots_by_execution ON workspace_roots (execution_id, root_id);
