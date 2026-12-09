SELECT stage_number, reason FROM ticket_reopen_sources WHERE ticket_id = ?1 ORDER BY stage_number;
