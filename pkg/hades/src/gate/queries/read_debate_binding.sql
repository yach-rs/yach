SELECT ticket_id, stage_number, execution_id, flow_id, node_id, definition_json, roster_json,
       state, block_reason, child_flow_execution_id, child_node_execution_id, room_id,
       participants_json, outcome_kind, outcome_json, created_at, updated_at
FROM gate_debate_bindings
WHERE ticket_id = ?1 AND stage_number = ?2 AND execution_id = ?3;
