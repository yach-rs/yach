UPDATE tickets SET state = ?3
WHERE id = ?1 AND current_stage = ?2 AND state = '"active"'
  AND EXISTS (SELECT 1 FROM ticket_stages WHERE ticket_id = ?1 AND stage_number = ?2
    AND status = '"upcoming"' AND child_flow_id IS ?4 AND execution_id IS NULL AND definition = ?5);
