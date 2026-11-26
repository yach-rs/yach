SELECT id FROM reviews WHERE ticket_id = ?1 ORDER BY requested_at DESC, id;
