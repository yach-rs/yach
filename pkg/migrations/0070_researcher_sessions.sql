ALTER TABLE project_sonya_sessions RENAME TO project_agent_sessions_old;
CREATE TABLE project_sonya_sessions (
    project_id TEXT NOT NULL REFERENCES projects(id),
    provider TEXT NOT NULL,
    purpose TEXT NOT NULL,
    session_id TEXT NOT NULL UNIQUE,
    PRIMARY KEY (project_id, provider, purpose)
);
INSERT INTO project_sonya_sessions (project_id, provider, purpose, session_id)
SELECT project_id, provider, purpose, session_id FROM project_agent_sessions_old;
DROP TABLE project_agent_sessions_old;
