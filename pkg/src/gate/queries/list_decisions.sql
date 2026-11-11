SELECT id, ticket_id, stage_number, kind, signer,
       basis_ticket_id, basis_stage_number, basis_execution_id, recorded_at
FROM gate_decisions
WHERE ticket_id = ?1 AND stage_number = ?2
ORDER BY recorded_at, rowid;
