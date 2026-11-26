SELECT t.id FROM tickets t JOIN ticket_stages s ON s.ticket_id = t.id AND s.stage_number = t.current_stage
WHERE t.state = '"active"' AND s.status = '"running"' AND s.delegation_id = ?1 AND s.execution_id = ?2 LIMIT 2;
