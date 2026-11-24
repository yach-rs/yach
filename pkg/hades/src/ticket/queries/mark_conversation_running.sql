UPDATE ticket_stages SET status = '"running"', launch_failure = NULL
WHERE ticket_id = ?1 AND stage_number = ?2 AND child_flow_id IS NULL AND execution_id IS NULL
  AND status IN ('"upcoming"', '"running"') AND definition = ?3 AND placement_machine IS NULL
  AND EXISTS (SELECT 1 FROM tickets WHERE id = ?1 AND current_stage = ?2 AND state = '"active"');
