SELECT member_key, managed_flow_id, status
FROM ticket_review_attempts
WHERE ticket_id = ?1 AND stage_number = ?2 AND execution_id = ?3
  AND purpose = 'agent_review' AND status IN ('pending', 'launched', 'launch_unknown', 'quiescing');
