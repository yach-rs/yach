UPDATE ticket_archives SET sessions_stopped = 1
WHERE ticket_id = ?1 AND finalized = 0
AND NOT EXISTS (SELECT 1 FROM ticket_archive_sessions WHERE ticket_id = ?1 AND cancelled = 0);
