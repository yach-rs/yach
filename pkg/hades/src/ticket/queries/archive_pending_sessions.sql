WITH owned(session_id) AS (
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
    SELECT d.discuss_session_id FROM delegated_sessions AS d
    JOIN ticket_stages AS s ON s.delegation_id = d.delegation_id WHERE s.ticket_id = ?1
)
SELECT pending.session_id, owned.session_id IS NOT NULL
FROM ticket_archive_sessions AS pending
LEFT JOIN owned ON owned.session_id = pending.session_id
WHERE pending.ticket_id = ?1 AND pending.cancelled = 0;
