UPDATE ticket_interactive_sessions SET instruction_state = ?2
WHERE session_id = ?1 AND instruction_state = 'claimed'
