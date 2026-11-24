SELECT a.ticket_id FROM ticket_arrangements AS a
WHERE a.project_id = ?1 AND a.group_key = ?2
AND NOT EXISTS (SELECT 1 FROM ticket_archives AS x WHERE x.ticket_id = a.ticket_id)
ORDER BY a.position
