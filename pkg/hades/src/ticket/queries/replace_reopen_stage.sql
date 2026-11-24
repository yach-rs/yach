UPDATE ticket_stages SET definition = ?5, status = '"upcoming"', child_flow_id = NULL, execution_id = NULL, launch_failure = NULL
WHERE ticket_id = ?1 AND stage_number = ?2 AND status = ?3 AND definition = ?4
  AND child_flow_id IS ?6 AND execution_id IS NULL
  AND NOT EXISTS (SELECT 1 FROM ticket_interactive_sessions WHERE ticket_id = ?1 AND stage_number = ?2)
  AND NOT EXISTS (SELECT 1 FROM ticket_stage_sequence_state WHERE ticket_id = ?1 AND stage_number = ?2)
  AND NOT EXISTS (SELECT 1 FROM ticket_stage_settle WHERE ticket_id = ?1 AND stage_number = ?2)
  AND NOT EXISTS (SELECT 1 FROM ticket_interrupted_runs WHERE ticket_id = ?1 AND stage_number = ?2)
