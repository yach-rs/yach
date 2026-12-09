SELECT t.id, t.title, t.state
FROM tickets t
JOIN ticket_archive_index i ON i.ticket_id = t.id
WHERE t.project_id = ?1
ORDER BY t.title, t.id
