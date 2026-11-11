CREATE TABLE tickets (
    id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL,
    title TEXT NOT NULL,
    state TEXT NOT NULL,
    current_stage INTEGER NOT NULL,
    shape_path TEXT NOT NULL
);

CREATE INDEX tickets_project_id ON tickets(project_id);

CREATE TABLE ticket_stages (
    ticket_id TEXT NOT NULL REFERENCES tickets(id),
    stage_number INTEGER NOT NULL CHECK (stage_number > 0),
    definition TEXT NOT NULL,
    status TEXT NOT NULL,
    child_flow_id TEXT,
    execution_id TEXT,
    PRIMARY KEY (ticket_id, stage_number)
);
