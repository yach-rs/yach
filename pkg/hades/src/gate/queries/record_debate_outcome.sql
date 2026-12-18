UPDATE gate_debate_bindings
SET outcome_kind = ?8, outcome_json = ?9, state = 'terminal', updated_at = unixepoch()
WHERE ticket_id = ?1 AND stage_number = ?2 AND execution_id = ?3
  AND flow_id = ?4 AND node_id = ?5
  AND child_flow_execution_id = ?6 AND child_node_execution_id = ?7
  AND state = 'bound' AND outcome_kind IS NULL AND outcome_json IS NULL
  AND ?8 IS NOT NULL AND ?9 IS NOT NULL;
