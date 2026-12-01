SELECT child_flow_id, execution_id
FROM ticket_stages
WHERE ticket_id = ?1 AND stage_number = ?2;
