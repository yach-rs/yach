UPDATE ticket_stages SET status = '"upcoming"', execution_id = NULL, launch_failure = NULL
WHERE ticket_id = ?1 AND stage_number = ?2 AND child_flow_id = ?3
  AND execution_id = ?4 AND status = '"running"'
  AND EXISTS (SELECT 1 FROM tickets WHERE id = ?1 AND current_stage = ?2 AND state = '"active"')
  AND NOT EXISTS (SELECT 1 FROM flow_completions WHERE execution_id = ?4)
  AND NOT EXISTS (SELECT 1 FROM ticket_stage_sequence_state WHERE ticket_id = ?1 AND stage_number = ?2)
  AND NOT EXISTS (SELECT 1 FROM ticket_interactive_sessions WHERE ticket_id = ?1 AND stage_number = ?2 AND execution_id <> ?4);
