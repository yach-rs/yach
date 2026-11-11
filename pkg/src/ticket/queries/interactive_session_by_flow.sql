SELECT s.ticket_id, s.stage_number, i.session_id, i.failure_json
FROM ticket_stages AS s
JOIN ticket_interactive_sessions AS i ON i.ticket_id = s.ticket_id AND i.stage_number = s.stage_number
JOIN tickets AS t ON t.id = s.ticket_id AND t.current_stage = s.stage_number
WHERE s.child_flow_id = ?1 AND i.execution_id = ?2
