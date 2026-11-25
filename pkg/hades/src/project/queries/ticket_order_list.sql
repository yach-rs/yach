SELECT o.ticket_id FROM project_ticket_order AS o
WHERE o.project_id = ?1
AND NOT EXISTS (SELECT 1 FROM ticket_archives AS x WHERE x.ticket_id = o.ticket_id)
ORDER BY o.position
