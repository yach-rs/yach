UPDATE ticket_stages
SET placement_machine = ?, known_base_commit = ?
WHERE ticket_id = ? AND stage_number = ?
  AND (CASE WHEN json_valid(definition) THEN json_remove(definition, '$.stage.stage.permissionSetIds') ELSE definition END) = ?
  AND status = '"upcoming"'
  AND child_flow_id IS NULL
  AND (?6 = 0 OR placement_machine = ?7)
  AND EXISTS (SELECT 1 FROM tickets WHERE id = ticket_stages.ticket_id AND state = '"active"')
  AND NOT EXISTS (
    SELECT 1 FROM ticket_stage_launches l
    WHERE l.ticket_id = ticket_stages.ticket_id AND l.stage_number = ticket_stages.stage_number
  );
