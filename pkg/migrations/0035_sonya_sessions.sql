CREATE TABLE project_sonya_sessions (
    project_id TEXT NOT NULL REFERENCES projects(id),
    provider TEXT NOT NULL,
    purpose TEXT NOT NULL CHECK (purpose IN ('welcome', 'project')),
    session_id TEXT NOT NULL UNIQUE,
    PRIMARY KEY (project_id, provider, purpose)
);
