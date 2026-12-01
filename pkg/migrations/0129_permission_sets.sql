CREATE TABLE workshop_permission_definitions (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    harness TEXT NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE TABLE workshop_permission_versions (
    set_id TEXT NOT NULL REFERENCES workshop_permission_definitions(id),
    revision INTEGER NOT NULL CHECK (revision > 0),
    payload TEXT NOT NULL CHECK (json_valid(payload)),
    created_at INTEGER NOT NULL,
    PRIMARY KEY (set_id, revision)
);

CREATE TABLE workshop_permission_assignments (
    id TEXT PRIMARY KEY NOT NULL,
    level TEXT NOT NULL CHECK (level IN ('team', 'agent_global', 'agent_project')),
    team_id TEXT,
    agent_id TEXT,
    project_id TEXT,
    harness TEXT NOT NULL,
    set_id TEXT NOT NULL REFERENCES workshop_permission_definitions(id),
    approved_revision INTEGER NOT NULL,
    position INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    FOREIGN KEY (set_id, approved_revision) REFERENCES workshop_permission_versions(set_id, revision),
    CHECK ((level = 'team' AND team_id IS NOT NULL AND agent_id IS NULL AND project_id IS NULL)
        OR (level = 'agent_global' AND team_id IS NULL AND agent_id IS NOT NULL AND project_id IS NULL)
        OR (level = 'agent_project' AND team_id IS NULL AND agent_id IS NOT NULL AND project_id IS NOT NULL))
);
CREATE UNIQUE INDEX workshop_permission_team_unique ON workshop_permission_assignments(team_id, set_id) WHERE level = 'team';
CREATE UNIQUE INDEX workshop_permission_agent_unique ON workshop_permission_assignments(agent_id, set_id) WHERE level = 'agent_global';
CREATE UNIQUE INDEX workshop_permission_project_unique ON workshop_permission_assignments(agent_id, project_id, set_id) WHERE level = 'agent_project';
