DROP TABLE IF EXISTS project_caches;

CREATE TABLE workspace_setup_approvals (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    command TEXT NOT NULL,
    approved_at INTEGER NOT NULL,
    PRIMARY KEY (project_id, command)
);
