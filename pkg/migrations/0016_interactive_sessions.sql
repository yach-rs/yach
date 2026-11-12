CREATE TABLE ticket_interactive_sessions (
    ticket_id TEXT NOT NULL,
    stage_number INTEGER NOT NULL,
    session_id TEXT NOT NULL,
    execution_id TEXT NOT NULL,
    execution_root TEXT NOT NULL,
    failure_json TEXT,
    PRIMARY KEY (ticket_id, stage_number),
    FOREIGN KEY (ticket_id, stage_number) REFERENCES ticket_stages(ticket_id, stage_number)
);
