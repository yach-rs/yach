ALTER TABLE reviews ADD COLUMN schema_snapshot_json TEXT;
ALTER TABLE reviews ADD COLUMN task_schema_revision INTEGER;
ALTER TABLE findings ADD COLUMN fields_json TEXT NOT NULL DEFAULT '{}';
ALTER TABLE findings ADD COLUMN tasks_json TEXT NOT NULL DEFAULT '[]';
ALTER TABLE findings ADD COLUMN created_tasks_json TEXT NOT NULL DEFAULT '[]';
ALTER TABLE todo_todos ADD COLUMN review_schema_snapshot TEXT;

CREATE TABLE review_schemas (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL COLLATE NOCASE UNIQUE,
    revision INTEGER NOT NULL CHECK (revision > 0),
    fields_json TEXT NOT NULL,
    task_schema_id TEXT
);
