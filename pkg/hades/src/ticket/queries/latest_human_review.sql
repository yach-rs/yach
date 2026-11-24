SELECT attempt_number FROM ticket_review_attempts
WHERE ticket_id = ?1 AND stage_number = ?2 AND execution_id = ?3
  AND purpose = 'human_request' AND member_key = 'user'
ORDER BY attempt_number DESC LIMIT 1;
