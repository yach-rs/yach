SELECT ticket_id, stage_number, execution_id
FROM ticket_stages WHERE child_flow_id = ?1;
