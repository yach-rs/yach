UPDATE ticket_merge_back SET session_id = CASE WHEN ?5 = 0 THEN ?4 ELSE session_id END,
    automated_session_id = CASE WHEN ?5 = 1 THEN ?4 ELSE automated_session_id END
WHERE ticket_id = ?1 AND stage_number = ?2 AND attempt_id = ?3 AND state = 'running'
   AND ((?5 = 0 AND (session_id IS NULL OR session_id = ?4))
     OR (?5 = 1 AND (automated_session_id IS NULL OR automated_session_id = ?4)));
