SELECT session_id, status FROM ticket_reconciliation_sessions
WHERE ticket_id = ?1 AND stage_number = ?2 AND execution_id = ?3;
