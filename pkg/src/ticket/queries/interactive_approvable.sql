SELECT s.definition
FROM ticket_stages AS s
JOIN tickets AS t ON t.id = s.ticket_id AND t.current_stage = s.stage_number
JOIN ticket_interactive_sessions AS i ON i.ticket_id = s.ticket_id AND i.stage_number = s.stage_number
WHERE s.ticket_id = ?1 AND s.stage_number = ?2 AND s.execution_id = ?3
  AND i.execution_id = s.execution_id AND s.child_flow_id IS NOT NULL
  AND s.status = '"running"' AND t.state = '"active"' AND i.failure_json IS NULL;
