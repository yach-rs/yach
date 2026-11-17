UPDATE ticket_review_attempts SET status = ?2, updated_at = unixepoch()
WHERE managed_flow_id = ?1 AND purpose = 'agent_review'
  AND status IN ('launched', 'launch_unknown');
