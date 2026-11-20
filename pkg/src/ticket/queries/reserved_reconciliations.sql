SELECT stage_number, execution_id FROM ticket_reconciliation_briefs
WHERE ticket_id = ?1 AND state IN ('ready', 'claimed');
