UPDATE ticket_review_attempts SET status = ?2, updated_at = unixepoch()
WHERE managed_flow_id = ?1 AND purpose = 'human_request' AND status = 'pending';
