UPDATE ticket_stages SET status = ?3
WHERE ticket_id = ?1 AND stage_number = ?2 AND child_flow_id IS NULL AND execution_id IS NULL
  AND status IN ('"upcoming"', '"running"') AND definition = ?4
  AND EXISTS (SELECT 1 FROM tickets WHERE id = ?1 AND current_stage = ?2 AND state = '"active"');
