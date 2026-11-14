CREATE TABLE project_local_bindings (
    project_id TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    root_path TEXT,
    agent_root INTEGER NOT NULL DEFAULT 0
);
INSERT INTO project_local_bindings (project_id, root_path, agent_root)
SELECT id, root_path, CASE WHEN machine_kind = 'yach_agent' THEN 1 ELSE 0 END FROM projects;
CREATE UNIQUE INDEX project_bindings_agent_root ON project_local_bindings(root_path) WHERE agent_root = 1;
DROP INDEX projects_agent_root;
ALTER TABLE projects DROP COLUMN root_path;
