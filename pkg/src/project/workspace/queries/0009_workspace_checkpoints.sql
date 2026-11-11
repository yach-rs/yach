CREATE TABLE workspace_checkpoints (
    execution_id TEXT PRIMARY KEY NOT NULL,
    change_id TEXT NOT NULL,
    commit_id TEXT NOT NULL
);
