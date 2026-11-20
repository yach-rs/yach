SELECT state, claim_baseline, claimed_text FROM ticket_reconciliation_briefs
WHERE ticket_id = ?1 AND stage_number = ?2 AND execution_id = ?3;
