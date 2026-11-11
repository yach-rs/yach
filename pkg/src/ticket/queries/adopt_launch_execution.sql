UPDATE ticket_stage_launches SET execution_id = ?4
WHERE ticket_id = ?1 AND stage_number = ?2 AND flow_id = ?3
  AND (execution_id IS NULL OR execution_id = ?4);
