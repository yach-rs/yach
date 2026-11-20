UPDATE ticket_reconciliation_briefs
SET state = 'claimed', claim_baseline = ?4, claimed_text = ?5, updated_at = unixepoch()
WHERE ticket_id = ?1 AND stage_number = ?2 AND execution_id = ?3 AND state = 'ready';
