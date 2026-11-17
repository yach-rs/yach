SELECT stage_number, execution_id FROM ticket_reconciliation_sessions
WHERE ticket_id = ?1 AND status = 'reserved';
