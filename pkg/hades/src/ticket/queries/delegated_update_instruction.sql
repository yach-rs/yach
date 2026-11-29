UPDATE delegated_sessions SET instruction_state = ?2
WHERE delegation_id = ?1 AND instruction_state = 'claimed'
