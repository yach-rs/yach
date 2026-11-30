UPDATE ticket_merge_back SET state = ?5, terminal_evidence = ?6, refusal_reason = ?7
WHERE ticket_id = ?1 AND stage_number = ?2 AND attempt_id = ?3 AND state = ?4
  AND ?5 IN ('pending', 'running', 'failed-preserved');
