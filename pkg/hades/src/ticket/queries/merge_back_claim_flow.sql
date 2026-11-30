UPDATE ticket_merge_back SET flow_id = ?4, state = 'running'
WHERE ticket_id = ?1 AND stage_number = ?2 AND attempt_id = ?3 AND state = 'pending' AND flow_id IS NULL
  AND EXISTS (SELECT 1 FROM tickets WHERE id = ?1 AND state = '"active"');
