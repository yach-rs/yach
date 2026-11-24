SELECT t.id FROM tickets AS t
WHERE (?1 IS NULL OR t.project_id = ?1)
  AND NOT EXISTS (SELECT 1 FROM ticket_archives AS a WHERE a.ticket_id = t.id)
ORDER BY t.rowid
