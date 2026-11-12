ALTER TABLE ticket_stages ADD COLUMN just_do_it INTEGER NOT NULL DEFAULT 0;

CREATE TABLE ticket_reopen_sources (
    ticket_id TEXT NOT NULL,
    stage_number INTEGER NOT NULL,
    project_root TEXT NOT NULL,
    commit_id TEXT NOT NULL,
    reason TEXT NOT NULL,
    PRIMARY KEY (ticket_id, stage_number),
    FOREIGN KEY (ticket_id, stage_number) REFERENCES ticket_stages(ticket_id, stage_number)
);

CREATE TABLE ticket_shape_history (
    ticket_id TEXT NOT NULL REFERENCES tickets(id),
    revision INTEGER NOT NULL CHECK (revision >= 0),
    shape_path TEXT NOT NULL UNIQUE,
    PRIMARY KEY (ticket_id, revision)
);

INSERT INTO ticket_shape_history (ticket_id, revision, shape_path)
SELECT id, 0, shape_path FROM tickets;
