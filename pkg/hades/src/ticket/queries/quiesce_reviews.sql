UPDATE ticket_review_attempts SET status = 'quiescing', updated_at = unixepoch()
WHERE ticket_id = ?1 AND stage_number = ?2 AND execution_id = ?3
  AND status IN ('pending', 'launched', 'launch_unknown');
