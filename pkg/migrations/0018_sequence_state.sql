CREATE TABLE ticket_stage_sequence_state (
    ticket_id TEXT NOT NULL,
    stage_number INTEGER NOT NULL,
    flow_id TEXT NOT NULL,
    execution_id TEXT NOT NULL,
    landing TEXT NOT NULL,
    gate_state TEXT NOT NULL,
    effect_state TEXT NOT NULL,
    PRIMARY KEY (ticket_id, stage_number),
    FOREIGN KEY (ticket_id, stage_number) REFERENCES ticket_stages(ticket_id, stage_number)
);

CREATE TABLE ticket_decision_delivery (
    decision_id TEXT PRIMARY KEY NOT NULL,
    ticket_id TEXT NOT NULL,
    stage_number INTEGER NOT NULL
);

CREATE TABLE ticket_interrupted_runs (
    ticket_id TEXT NOT NULL,
    stage_number INTEGER NOT NULL,
    flow_id TEXT NOT NULL,
    execution_id TEXT NOT NULL,
    session_id TEXT,
    execution_root TEXT,
    failure_json TEXT,
    PRIMARY KEY (ticket_id, stage_number, execution_id)
);
