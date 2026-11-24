UPDATE ticket_stage_settle SET state = ?7
WHERE ticket_id = ?1 AND stage_number = ?2 AND flow_id = ?3 AND execution_id = ?4
  AND decision_id = ?5 AND state = ?6
  AND EXISTS (SELECT 1 FROM tickets t JOIN ticket_stages s ON s.ticket_id = t.id
    WHERE t.id = ?1 AND t.current_stage = ?2
      AND (t.state = '"active"' OR json_type(t.state, '$.cancelling') = 'object')
      AND s.stage_number = ?2 AND s.child_flow_id = ?3 AND s.execution_id = ?4 AND s.status = '"running"');
