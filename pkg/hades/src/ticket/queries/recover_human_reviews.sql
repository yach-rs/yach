SELECT stage_number, execution_id, managed_flow_id, node_id, flow_definition_json, request_correlation, status
FROM ticket_review_attempts
WHERE ticket_id = ?1 AND purpose = 'human_request' AND member_key = 'user'
  AND status IN ('pending', 'launched', 'launch_unknown');
