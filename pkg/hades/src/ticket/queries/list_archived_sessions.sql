SELECT session_id FROM ticket_archive_sessions
UNION
SELECT r.session_id FROM ticket_interrupted_runs AS r
JOIN ticket_archives AS a ON a.ticket_id = r.ticket_id WHERE r.session_id IS NOT NULL
UNION
SELECT v.discuss_session_id FROM gate_votes AS v
JOIN ticket_archives AS a ON a.ticket_id = v.ticket_id WHERE v.discuss_session_id IS NOT NULL;
