UPDATE tickets SET title = ?2 WHERE id = ?1
AND NOT EXISTS (SELECT 1 FROM ticket_archives WHERE ticket_id = ?1)
