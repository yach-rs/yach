UPDATE ticket_merge_back SET cleanup_status = 'done', state = 'returned'
WHERE ticket_id = ?1 AND stage_number = ?2 AND attempt_id = ?3
  AND state = 'verified' AND cleanup_status = 'not-started'
  AND returned_commit IS NOT NULL AND returned_attempt_id = attempt_id;
