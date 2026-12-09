SELECT EXISTS(SELECT 1 FROM ticket_archives WHERE ticket_id = ?1 AND finalized = 0);
