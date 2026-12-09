UPDATE ticket_archives SET sessions_stopped = 1
WHERE ticket_id = ?1 AND finalized = 0
AND EXISTS (SELECT 1 FROM ticket_archive_index WHERE ticket_id = ?1 AND sessions_done = 1)
AND NOT EXISTS (SELECT 1 FROM ticket_archive_sessions WHERE ticket_id = ?1 AND cancelled = 0);
