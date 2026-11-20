CREATE TABLE ticket_arrangements (
    project_id TEXT NOT NULL,
    group_key TEXT NOT NULL CHECK (group_key IN ('needs_you', 'in_flight')),
    ticket_id TEXT NOT NULL,
    position INTEGER NOT NULL,
    PRIMARY KEY (project_id, group_key, ticket_id)
);

CREATE INDEX ticket_arrangements_position ON ticket_arrangements(project_id, group_key, position);
