SELECT stage_number, execution_id, member_key, managed_flow_id, status, created_at, flow_definition_json
FROM ticket_review_attempts
WHERE ticket_id = ?1 AND purpose = 'agent_review'
  AND status IN ('pending', 'launched', 'launch_unknown');
