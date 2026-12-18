INSERT OR IGNORE INTO gate_debate_bindings (
    ticket_id, stage_number, execution_id, flow_id, node_id, definition_json, roster_json,
    state, created_at, updated_at
) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'reserved', unixepoch(), unixepoch());
