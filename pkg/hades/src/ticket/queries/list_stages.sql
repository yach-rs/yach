SELECT s.stage_number, s.definition, s.status, s.child_flow_id, s.execution_id, i.session_id, s.launch_failure, q.landing, q.gate_state, d.landing_effect, r.reason
FROM ticket_stages AS s
LEFT JOIN ticket_interactive_sessions AS i ON i.ticket_id = s.ticket_id AND i.stage_number = s.stage_number
LEFT JOIN ticket_stage_sequence_state AS q ON q.ticket_id = s.ticket_id AND q.stage_number = s.stage_number
LEFT JOIN ticket_landing_dispositions AS d ON d.execution_id = s.execution_id
LEFT JOIN ticket_reopen_sources AS r ON r.ticket_id = s.ticket_id AND r.stage_number = s.stage_number
WHERE s.ticket_id = ?1 ORDER BY s.stage_number
