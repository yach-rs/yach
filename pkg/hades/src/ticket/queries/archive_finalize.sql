UPDATE ticket_archives SET finalized = 1 WHERE ticket_id = ?1 AND finalized = 0 AND sessions_stopped = 1;
