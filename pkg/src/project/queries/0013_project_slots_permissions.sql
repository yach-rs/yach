CREATE TABLE project_slot_definitions (
    project_id TEXT NOT NULL REFERENCES projects(id),
    name TEXT NOT NULL,
    schema_json TEXT NOT NULL,
    PRIMARY KEY (project_id, name)
);

CREATE TABLE project_permission_sets (
    project_id TEXT NOT NULL REFERENCES projects(id),
    id TEXT NOT NULL,
    name TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (project_id, id)
);
