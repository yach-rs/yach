INSERT INTO ticket_archives (ticket_id, finalized) VALUES (?1, 0)
ON CONFLICT(ticket_id) DO NOTHING;
