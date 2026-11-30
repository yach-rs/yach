UPDATE ticket_merge_back SET execution_id = ?5
WHERE ticket_id = ?1 AND stage_number = ?2 AND attempt_id = ?3 AND state = 'running'
  AND flow_id = ?4 AND (execution_id IS NULL OR execution_id = ?5);
