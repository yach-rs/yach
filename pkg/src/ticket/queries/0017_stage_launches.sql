CREATE TABLE ticket_stage_launches (
    ticket_id TEXT NOT NULL,
    stage_number INTEGER NOT NULL,
    flow_id TEXT NOT NULL UNIQUE,
    execution_id TEXT UNIQUE,
    PRIMARY KEY (ticket_id, stage_number),
    FOREIGN KEY (ticket_id, stage_number) REFERENCES ticket_stages(ticket_id, stage_number)
);

ALTER TABLE ticket_stages ADD COLUMN launch_failure TEXT;
