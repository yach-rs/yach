INSERT INTO ticket_review_attempts (
    ticket_id, stage_number, execution_id, purpose, member_key, attempt_number,
    status, managed_flow_id, node_id, flow_definition_json, request_correlation, created_at, updated_at
)
VALUES (?1, ?2, ?3, 'human_request', 'user', ?4, 'pending', ?5, ?6, ?7, ?5, unixepoch(), unixepoch());
