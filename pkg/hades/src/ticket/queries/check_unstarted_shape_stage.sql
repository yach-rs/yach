SELECT 1 FROM ticket_stages
WHERE ticket_id = ?1 AND stage_number = ?2 AND status = ?3
  AND definition = ?4 AND child_flow_id IS NULL AND execution_id IS NULL
  AND NOT EXISTS (SELECT 1 FROM ticket_stage_launches WHERE ticket_id = ?1 AND stage_number = ?2)
  AND NOT EXISTS (SELECT 1 FROM ticket_interactive_sessions WHERE ticket_id = ?1 AND stage_number = ?2)
  AND NOT EXISTS (SELECT 1 FROM ticket_stage_sequence_state WHERE ticket_id = ?1 AND stage_number = ?2)
  AND NOT EXISTS (SELECT 1 FROM ticket_stage_settle WHERE ticket_id = ?1 AND stage_number = ?2)
  AND NOT EXISTS (SELECT 1 FROM ticket_interrupted_runs WHERE ticket_id = ?1 AND stage_number = ?2)
