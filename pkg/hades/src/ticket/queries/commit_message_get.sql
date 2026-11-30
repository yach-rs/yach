SELECT state, message, fenced FROM ticket_commit_messages
WHERE ticket_id = ?1 AND stage_number = ?2 AND execution_id = ?3;
