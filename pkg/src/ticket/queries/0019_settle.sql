CREATE TABLE ticket_stage_settle (
    ticket_id TEXT NOT NULL,
    stage_number INTEGER NOT NULL,
    flow_id TEXT NOT NULL,
    execution_id TEXT NOT NULL,
    decision_id TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('pending', 'dispatched', 'completed', 'missing')),
    PRIMARY KEY (ticket_id, stage_number, flow_id, execution_id)
);
