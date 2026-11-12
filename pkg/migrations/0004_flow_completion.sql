CREATE TABLE flow_completions (
    execution_id TEXT PRIMARY KEY NOT NULL,
    flow_id TEXT NOT NULL,
    status TEXT NOT NULL,
    completed_at INTEGER NOT NULL
);

CREATE INDEX flow_completions_by_flow ON flow_completions (flow_id, completed_at);
