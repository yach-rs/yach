SELECT t.state FROM ticket_stages AS s JOIN tickets AS t ON t.id = s.ticket_id
WHERE s.child_flow_id = ?1 AND s.execution_id = ?2 LIMIT 1;
