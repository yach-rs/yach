UPDATE sonya_scope_sessions
SET instruction_state = 'sent', updated_at = unixepoch()
WHERE scope_kind = 'ticket' AND ticket_id = ?1 AND session_id = ?2
    AND instruction_state = 'claimed';
