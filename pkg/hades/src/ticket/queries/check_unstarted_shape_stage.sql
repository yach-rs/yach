SELECT 1 FROM ticket_stages
WHERE ticket_id = ?1 AND stage_number = ?2 AND status = ?3
  AND (CASE WHEN json_valid(definition) THEN json_remove(definition, '$.stage.stage.permissionSetIds') ELSE definition END) = (CASE WHEN json_valid(?4) THEN json_remove(?4, '$.stage.stage.permissionSetIds') ELSE ?4 END) AND child_flow_id IS NULL AND execution_id IS NULL
  AND NOT EXISTS (SELECT 1 FROM ticket_stage_launches WHERE ticket_id = ?1 AND stage_number = ?2)
  AND NOT EXISTS (SELECT 1 FROM ticket_interactive_sessions WHERE ticket_id = ?1 AND stage_number = ?2)
  AND NOT EXISTS (SELECT 1 FROM ticket_stage_sequence_state WHERE ticket_id = ?1 AND stage_number = ?2)
  AND NOT EXISTS (SELECT 1 FROM ticket_stage_settle WHERE ticket_id = ?1 AND stage_number = ?2)
  AND NOT EXISTS (SELECT 1 FROM ticket_interrupted_runs WHERE ticket_id = ?1 AND stage_number = ?2)
