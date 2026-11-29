UPDATE ticket_interactive_sessions SET instruction_state = 'claimed', initial_prompt = ?2
WHERE session_id = ?1 AND (instruction_state IS NULL OR instruction_state = 'ready')
