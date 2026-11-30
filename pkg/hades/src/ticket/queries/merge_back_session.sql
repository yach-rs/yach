UPDATE ticket_merge_back SET session_id = ?4
WHERE ticket_id = ?1 AND stage_number = ?2 AND attempt_id = ?3 AND state = 'running'
  AND (session_id IS NULL OR session_id = ?4);
