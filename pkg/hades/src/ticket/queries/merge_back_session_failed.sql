UPDATE ticket_merge_back SET session_failed = 1
WHERE session_id = ?1 AND state = 'running';
