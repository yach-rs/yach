ALTER TABLE projects ADD COLUMN machine_kind TEXT NOT NULL DEFAULT 'user_repository'
    CHECK (machine_kind IN ('user_repository', 'yach_agent'));
CREATE UNIQUE INDEX projects_agent_root ON projects(root_path) WHERE machine_kind = 'yach_agent';
