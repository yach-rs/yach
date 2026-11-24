UPDATE ticket_stage_settle SET state = 'completed'
WHERE ticket_id = ?1 AND stage_number = ?2 AND flow_id = ?3 AND execution_id = ?4
  AND decision_id = ?5 AND state IN ('pending', 'dispatched', 'missing');
