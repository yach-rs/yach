CREATE TABLE publishing_profiles (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL UNIQUE,
    provider TEXT NOT NULL,
    settings TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE publishing_profile_projects (
    profile_id TEXT NOT NULL,
    project_id TEXT NOT NULL,
    PRIMARY KEY (profile_id, project_id),
    FOREIGN KEY (profile_id) REFERENCES publishing_profiles(id) ON DELETE CASCADE,
    FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
);
CREATE INDEX publishing_profile_projects_project ON publishing_profile_projects(project_id);

CREATE TABLE publishing_credential_projects (
    credential_id TEXT NOT NULL,
    project_id TEXT NOT NULL,
    granted_at INTEGER NOT NULL,
    PRIMARY KEY (credential_id, project_id),
    FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
);
CREATE INDEX publishing_credential_projects_project ON publishing_credential_projects(project_id);

CREATE TABLE publishing_operations (
    id TEXT PRIMARY KEY NOT NULL,
    flow_id TEXT NOT NULL,
    flow_node_id TEXT NOT NULL,
    flow_execution_id TEXT NOT NULL,
    project_id TEXT,
    ticket_id TEXT,
    provider TEXT NOT NULL,
    destination TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('running', 'succeeded', 'failed', 'cancelled', 'uncertain')),
    result TEXT,
    started_at INTEGER NOT NULL,
    finished_at INTEGER
);
CREATE INDEX publishing_operations_ticket ON publishing_operations(ticket_id, started_at, id);
CREATE INDEX publishing_operations_flow_execution ON publishing_operations(flow_execution_id);
