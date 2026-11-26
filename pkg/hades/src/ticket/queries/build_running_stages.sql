SELECT t.id, s.stage_number, s.child_flow_id, s.execution_id
FROM tickets t
JOIN ticket_stages s ON s.ticket_id = t.id AND s.stage_number = t.current_stage
WHERE t.state = '"active"' AND s.status = '"running"'
  AND s.child_flow_id IS NOT NULL AND s.execution_id IS NOT NULL
  AND s.delegation_id IS NULL
LIMIT ?1;
