SELECT t.project_id, s.execution_id, s.child_flow_id, s.status, t.state, t.current_stage,
       c.flow_id, c.status
FROM tickets t
JOIN ticket_stages s ON s.ticket_id = t.id AND s.stage_number = ?2
LEFT JOIN flow_completions c ON c.execution_id = s.execution_id
WHERE t.id = ?1
