CREATE TABLE project_tasks (
    flow_id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects(id),
    name TEXT NOT NULL,
    schedule TEXT NOT NULL,
    trigger_id TEXT NOT NULL UNIQUE
);
