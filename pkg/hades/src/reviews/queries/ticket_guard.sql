SELECT state, EXISTS(SELECT 1 FROM ticket_archives WHERE ticket_id = tickets.id)
FROM tickets
WHERE id = ?1;
