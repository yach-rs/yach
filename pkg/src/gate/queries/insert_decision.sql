INSERT INTO gate_decisions (
    id, ticket_id, stage_number, kind, signer,
    basis_ticket_id, basis_stage_number, basis_execution_id, recorded_at
) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9);
