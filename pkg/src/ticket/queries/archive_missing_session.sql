INSERT INTO ticket_interrupted_runs (ticket_id, stage_number, flow_id, execution_id, session_id, execution_root, failure_json)
SELECT ?1, ?2, ?3, ?4, session_id, execution_root, failure_json
FROM ticket_interactive_sessions WHERE ticket_id = ?1 AND stage_number = ?2 AND execution_id = ?4
ON CONFLICT(ticket_id, stage_number, execution_id) DO NOTHING;
