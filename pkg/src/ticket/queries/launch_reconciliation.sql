UPDATE ticket_reconciliation_sessions SET status = 'launched', updated_at = unixepoch()
WHERE ticket_id = ?1 AND stage_number = ?2 AND execution_id = ?3 AND status = 'reserved';
