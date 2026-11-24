SELECT instruction_state
FROM sonya_scope_sessions
WHERE scope_kind = 'ticket' AND ticket_id = ?1;
