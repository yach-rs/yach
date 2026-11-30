INSERT OR IGNORE INTO ticket_archive_sessions (ticket_id, session_id)
SELECT ?1, session_id FROM (
    SELECT session_id FROM sonya_scope_sessions WHERE scope_kind = 'ticket' AND ticket_id = ?1
    UNION
    SELECT session_id FROM ticket_interactive_sessions WHERE ticket_id = ?1
    UNION
    SELECT session_id FROM ticket_merge_back WHERE ticket_id = ?1 AND session_id IS NOT NULL
    UNION
    SELECT automated_session_id FROM ticket_merge_back WHERE ticket_id = ?1 AND automated_session_id IS NOT NULL
    UNION
    SELECT session_id FROM ticket_interrupted_runs WHERE ticket_id = ?1 AND session_id IS NOT NULL
    UNION
    SELECT discuss_session_id AS session_id FROM gate_votes WHERE ticket_id = ?1 AND discuss_session_id IS NOT NULL
    UNION
    SELECT d.discuss_session_id AS session_id FROM delegated_sessions AS d
    JOIN ticket_stages AS s ON s.delegation_id = d.delegation_id WHERE s.ticket_id = ?1
);
