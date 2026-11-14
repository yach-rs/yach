CREATE TABLE IF NOT EXISTS ticket_landing_dispositions (
    execution_id TEXT PRIMARY KEY NOT NULL,
    ticket_id TEXT NOT NULL,
    stage_number INTEGER NOT NULL,
    flow_id TEXT NOT NULL,
    decision TEXT NOT NULL CHECK (decision IN ('accepted', 'discarded')),
    basis TEXT NOT NULL,
    landing_effect TEXT NOT NULL DEFAULT 'pending' CHECK (landing_effect IN ('pending', 'landed'))
);

-- Opening-effect commit-back state retires; ref creation folds into Project landExecution.
CREATE TABLE ticket_stage_sequence_state_next (
    ticket_id TEXT NOT NULL,
    stage_number INTEGER NOT NULL,
    flow_id TEXT NOT NULL,
    execution_id TEXT NOT NULL,
    landing TEXT NOT NULL,
    gate_state TEXT NOT NULL,
    PRIMARY KEY (ticket_id, stage_number),
    FOREIGN KEY (ticket_id, stage_number) REFERENCES ticket_stages(ticket_id, stage_number)
);

INSERT INTO ticket_stage_sequence_state_next (ticket_id, stage_number, flow_id, execution_id, landing, gate_state)
SELECT ticket_id, stage_number, flow_id, execution_id, landing, gate_state FROM ticket_stage_sequence_state;

DROP TABLE ticket_stage_sequence_state;

ALTER TABLE ticket_stage_sequence_state_next RENAME TO ticket_stage_sequence_state;
