UPDATE ticket_review_attempts SET status = 'closed', updated_at = unixepoch()
WHERE managed_flow_id = ?1 AND status = 'quiescing';
