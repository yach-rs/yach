SELECT kind FROM gate_decisions
WHERE ticket_id = ?1 AND stage_number = ?2
  AND (basis_execution_id = ?3 OR (basis_execution_id IS NULL AND ?3 IS NULL))
ORDER BY recorded_at DESC, rowid DESC LIMIT 1;
