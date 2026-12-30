SELECT ticket_id FROM ticket_stages
WHERE child_flow_id = ?1 AND (execution_id IS NULL OR execution_id = ?2);
