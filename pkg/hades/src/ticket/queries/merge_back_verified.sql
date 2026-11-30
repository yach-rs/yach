UPDATE ticket_merge_back SET returned_commit = ?4, returned_attempt_id = ?3, state = 'verified',
    terminal_evidence = CASE WHEN ?5 = 'failed-preserved' THEN 'manual-return' ELSE terminal_evidence END
WHERE ticket_id = ?1 AND stage_number = ?2 AND attempt_id = ?3 AND state = ?5
  AND cleanup_status = 'not-started' AND destination_pinned = 1;
