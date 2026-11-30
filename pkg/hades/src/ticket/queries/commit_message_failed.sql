UPDATE ticket_commit_messages SET state = 'failed'
WHERE ticket_id = ?1 AND stage_number = ?2 AND execution_id = ?3
  AND flow_id = ?4 AND state = 'preparing' AND fenced = 0;
