UPDATE ticket_review_attempts SET status = 'closed', updated_at = unixepoch()
WHERE managed_flow_id = ?1 AND purpose = 'agent_review' AND status IN ('pending', 'launched', 'launch_unknown', 'quiescing');
