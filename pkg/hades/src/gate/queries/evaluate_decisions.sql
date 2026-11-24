SELECT kind, basis_ticket_id, basis_stage_number, basis_execution_id
FROM gate_decisions
WHERE ticket_id = ?1 AND stage_number = ?2
ORDER BY recorded_at, rowid;
