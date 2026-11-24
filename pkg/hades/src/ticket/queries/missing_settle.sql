UPDATE ticket_stages SET launch_failure = ?6
WHERE ticket_id = ?1 AND stage_number = ?2 AND child_flow_id = ?3 AND execution_id = ?4
  AND status = '"running"' AND EXISTS (SELECT 1 FROM ticket_stage_settle
    WHERE ticket_id = ?1 AND stage_number = ?2 AND flow_id = ?3 AND execution_id = ?4
      AND decision_id = ?5 AND state = 'missing');
