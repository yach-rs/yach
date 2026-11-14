CREATE TABLE gate_decisions_new (
    id TEXT PRIMARY KEY NOT NULL,
    ticket_id TEXT NOT NULL,
    stage_number INTEGER NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('approval', 'decline', 'override')),
    signer TEXT NOT NULL CHECK (signer IN ('user', 'agent')),
    basis_ticket_id TEXT,
    basis_stage_number INTEGER,
    basis_execution_id TEXT,
    recorded_at INTEGER NOT NULL,
    CHECK (
        (kind = 'approval' AND basis_ticket_id IS NOT NULL AND basis_stage_number IS NOT NULL AND basis_execution_id IS NOT NULL)
        OR (kind != 'approval' AND basis_ticket_id IS NULL AND basis_stage_number IS NULL AND basis_execution_id IS NULL)
    )
);
INSERT INTO gate_decisions_new (rowid, id, ticket_id, stage_number, kind, signer, basis_ticket_id, basis_stage_number, basis_execution_id, recorded_at)
SELECT rowid, id, ticket_id, stage_number, kind, CASE signer WHEN 'unsigned' THEN 'agent' ELSE signer END,
       basis_ticket_id, basis_stage_number, basis_execution_id, recorded_at FROM gate_decisions;
DROP TABLE gate_decisions;
ALTER TABLE gate_decisions_new RENAME TO gate_decisions;
CREATE INDEX gate_decisions_target ON gate_decisions(ticket_id, stage_number, recorded_at, id);
