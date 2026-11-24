UPDATE ticket_stages SET execution_id = ?4, status = '"running"', launch_failure = NULL
WHERE ticket_id = ?1 AND stage_number = ?2 AND child_flow_id = ?3
  AND (execution_id IS NULL OR execution_id = ?4)
  AND status IN ('"upcoming"', '"running"', '"launchFailed"')
  AND EXISTS (SELECT 1 FROM tickets WHERE id = ?1 AND current_stage = ?2
      AND (state = '"active"' OR json_type(state, '$.cancelling') = 'object'));
