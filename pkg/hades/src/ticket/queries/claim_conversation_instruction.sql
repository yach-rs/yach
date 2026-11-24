UPDATE sonya_scope_sessions
SET instruction_state = 'claimed', instruction_claim_baseline = ?3,
    instruction_claimed_text = ?4, updated_at = unixepoch()
WHERE scope_kind = 'ticket' AND ticket_id = ?1 AND session_id = ?2
    AND (instruction_state IS NULL OR instruction_state = 'ready');
