SELECT ticket_id, stage_number FROM ticket_review_attempts
WHERE managed_flow_id = ?1 AND purpose = 'human_request' AND member_key = 'user'
  AND status IN ('pending', 'launched', 'launch_unknown');
