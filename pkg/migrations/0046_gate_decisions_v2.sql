-- Gate-owned Sonya authority: one durable general grant plus scoped revocations.
-- Absent general grant row means denied. Existing gate_decisions rows are untouched.

CREATE TABLE gate_sonya_general_authority (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    granted INTEGER NOT NULL CHECK (granted IN (0, 1)),
    updated_at INTEGER NOT NULL
);

CREATE TABLE gate_sonya_denials (
    scope TEXT NOT NULL CHECK (scope IN ('project', 'ticket', 'flow')),
    project_id TEXT NOT NULL DEFAULT '',
    ticket_id TEXT NOT NULL DEFAULT '',
    stage_number INTEGER NOT NULL DEFAULT 0 CHECK (stage_number >= 0),
    recorded_at INTEGER NOT NULL,
    PRIMARY KEY (scope, project_id, ticket_id, stage_number),
    CHECK (
        (scope = 'project' AND project_id <> '' AND ticket_id = '' AND stage_number = 0)
        OR (scope = 'ticket' AND project_id = '' AND ticket_id <> '' AND stage_number = 0)
        OR (scope = 'flow' AND project_id = '' AND ticket_id <> '' AND stage_number > 0)
    )
);
