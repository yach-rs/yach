WITH owned(session_id) AS (
    SELECT session_id FROM sonya_scope_sessions WHERE scope_kind = 'ticket' AND ticket_id = ?1
    UNION SELECT session_id FROM ticket_interactive_sessions WHERE ticket_id = ?1
    UNION SELECT session_id FROM ticket_merge_back WHERE ticket_id = ?1 AND session_id IS NOT NULL
    UNION SELECT automated_session_id FROM ticket_merge_back WHERE ticket_id = ?1 AND automated_session_id IS NOT NULL
    UNION SELECT session_id FROM ticket_interrupted_runs WHERE ticket_id = ?1 AND session_id IS NOT NULL
    UNION SELECT d.discuss_session_id FROM delegated_sessions AS d
        JOIN ticket_stages AS s ON s.delegation_id = d.delegation_id WHERE s.ticket_id = ?1
)
SELECT captured.session_id,
       EXISTS(SELECT 1 FROM ticket_interrupted_runs AS r WHERE r.ticket_id = ?1 AND r.session_id = captured.session_id)
FROM ticket_archive_sessions AS captured
JOIN owned ON owned.session_id = captured.session_id
WHERE captured.ticket_id = ?1
ORDER BY captured.session_id;
