INSERT INTO ticket_review_attempts (
    ticket_id, stage_number, execution_id, purpose, member_key, attempt_number,
    status, managed_flow_id, node_id, flow_definition_json, request_correlation,
    created_at, updated_at
)
VALUES (?1, ?2, ?3, 'agent_review', ?4, ?5, 'pending', ?6, ?7, ?8, ?6, unixepoch(), unixepoch());
