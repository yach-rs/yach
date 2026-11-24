SELECT attempt_number, status FROM ticket_review_attempts
WHERE ticket_id = ?1 AND stage_number = ?2 AND execution_id = ?3
  AND purpose = 'agent_review' AND member_key = ?4
ORDER BY attempt_number DESC LIMIT 1;
