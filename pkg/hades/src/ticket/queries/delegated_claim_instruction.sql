UPDATE delegated_sessions SET instruction_state = 'claimed'
WHERE delegation_id = ?1 AND (instruction_state IS NULL OR instruction_state = 'ready')
