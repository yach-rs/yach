UPDATE ticket_merge_back SET session_resolved_attempt_id = ?3, session_resolved_commit = ?4
WHERE ticket_id = ?1 AND stage_number = ?2 AND attempt_id = ?3 AND state = 'running' AND session_failed = 0
  AND (session_resolved_attempt_id IS NULL OR (session_resolved_attempt_id = ?3 AND session_resolved_commit = ?4));
