SELECT EXISTS(SELECT 1 FROM ticket_archive_sessions WHERE ticket_id = ?1 AND cancelled = 0);
