UPDATE ticket_review_attempts SET status = 'superseded', updated_at = unixepoch()
WHERE ticket_id = ?1 AND stage_number = ?2 AND execution_id = ?3
  AND purpose = 'human_request' AND member_key = 'user'
  AND status IN ('pending', 'launched', 'launch_unknown', 'quiescing');
