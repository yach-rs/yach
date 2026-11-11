UPDATE ticket_stages SET status = ?3
WHERE ticket_id = ?1 AND stage_number >= ?2 AND status = '"upcoming"';
