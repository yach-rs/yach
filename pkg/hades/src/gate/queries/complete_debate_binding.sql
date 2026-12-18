UPDATE gate_debate_bindings
SET child_flow_execution_id = ?6, child_node_execution_id = ?7,
    room_id = ?8, participants_json = ?9, state = 'bound', updated_at = unixepoch()
WHERE ticket_id = ?1 AND stage_number = ?2 AND execution_id = ?3
  AND flow_id = ?4 AND node_id = ?5
  AND room_id IS NULL AND child_flow_execution_id IS NULL AND child_node_execution_id IS NULL
  AND participants_json IS NULL AND state IN ('reserved', 'started')
  AND ?6 IS NOT NULL AND ?7 IS NOT NULL AND ?8 IS NOT NULL AND ?9 IS NOT NULL;
