CREATE TABLE todo_schema_capture_fields (
    schema_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    field_name TEXT NOT NULL,
    PRIMARY KEY (schema_id, revision)
);

CREATE TABLE task_captures (
    task_id TEXT PRIMARY KEY NOT NULL,
    execution_id TEXT NOT NULL,
    ticket_id TEXT NOT NULL,
    stage_number INTEGER NOT NULL,
    capture_index INTEGER NOT NULL,
    capture_commit_id TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    UNIQUE (execution_id, capture_index)
);

CREATE INDEX task_captures_execution ON task_captures(execution_id);
CREATE INDEX task_captures_ticket ON task_captures(ticket_id);

CREATE TABLE task_capture_closes (
    execution_id TEXT PRIMARY KEY NOT NULL,
    head_commit_id TEXT,
    closed_at INTEGER NOT NULL
);

CREATE TABLE task_capture_associations (
    ticket_id TEXT NOT NULL,
    stage_number INTEGER NOT NULL,
    execution_id TEXT NOT NULL,
    landed_commit_id TEXT NOT NULL,
    head_commit_id TEXT,
    base_commit_id TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (ticket_id, stage_number)
);

ALTER TABLE project_delegations ADD COLUMN result_task_capture_json TEXT;
