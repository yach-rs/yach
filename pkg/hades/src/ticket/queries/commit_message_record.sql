UPDATE ticket_commit_messages SET state = 'ready', message = ?6, prep_execution_id = ?5
WHERE ticket_id = ?1 AND stage_number = ?2 AND execution_id = ?3
  AND flow_id = ?4 AND (prep_execution_id IS NULL OR prep_execution_id = ?5)
  AND state = 'preparing' AND fenced = 0
