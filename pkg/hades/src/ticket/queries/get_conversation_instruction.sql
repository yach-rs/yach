SELECT instruction_state, instruction_claim_baseline, instruction_claimed_text
FROM sonya_scope_sessions
WHERE scope_kind = 'ticket' AND ticket_id = ?1 AND session_id = ?2;
