CREATE TABLE gate_decisions (
    id TEXT PRIMARY KEY NOT NULL,
    ticket_id TEXT NOT NULL,
    stage_number INTEGER NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('approval', 'decline', 'override')),
    signer TEXT NOT NULL CHECK (signer IN ('user', 'unsigned')),
    basis_ticket_id TEXT,
    basis_stage_number INTEGER,
    basis_execution_id TEXT,
    recorded_at INTEGER NOT NULL,
    CHECK (
        (kind = 'approval' AND basis_ticket_id IS NOT NULL AND basis_stage_number IS NOT NULL AND basis_execution_id IS NOT NULL)
        OR (kind != 'approval' AND basis_ticket_id IS NULL AND basis_stage_number IS NULL AND basis_execution_id IS NULL)
    )
);
CREATE INDEX gate_decisions_target ON gate_decisions(ticket_id, stage_number, recorded_at, id);
